//! ACP over WebSocket (`rho daemon --listen ADDR`): one JSON-RPC message per
//! text frame, as acp-ui sends it. Every connection is its own ACP
//! connection to the shared agent, like a separate `rho acp` on stdio.
//!
//! Every client needs the token, also from this machine: any website can
//! open a WebSocket to localhost. It comes as `Authorization: Bearer <token>`
//! or, from browsers (which cannot set headers), as a `bearer.<token>`
//! subprotocol next to `acp.v1`.
//!
//! `rho daemon` serves it on a Unix socket in a private directory, without a
//! token, and `rho acp --daemon` pumps an editor's stdio into that socket.
//!
//! The listener also serves the web client (`web/`) if `web_dir` has it:
//! `/` without a WebSocket upgrade is its page. The files are public, only
//! the WebSocket needs the token.
//!
//! `/share/<session>/<mac>/<path>` serves files shared with `ShareFile`:
//! the mac stands in for the token, and the file is opened under the open
//! session's sandbox.
//!
//! `POST /tts` reads its body aloud (`crate::server::tts`), with the token.
//!
//! `POST /upload/<name>` stores its body for a prompt (`crate::server::uploads`),
//! with the token.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use agent_client_protocol::{ConnectTo, Lines};
use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Request, State};
use axum::handler::HandlerWithoutStateExt;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::Listener;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures::{SinkExt, StreamExt, TryStreamExt, stream};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::tungstenite;
use tower_http::services::ServeDir;

use crate::engine::agent::Agent;
use crate::server::acp::Hub;

/// In the config dir, unless `RHO_ACP_TOKEN` is set.
pub const TOKEN_FILE: &str = "acp-token";
/// How often a client is pinged. One that answers none of `MAX_PINGS` is
/// gone: a phone that lost its network never closes its connection.
const PING: Duration = Duration::from_secs(30);
const MAX_PINGS: u32 = 3;
/// How many pings long one message may take: a slow client gets a large one, a
/// gone one whose buffers are full does not hold the connection for long.
const MAX_SEND: u32 = 10;
const SUBPROTOCOL: &str = "acp.v1";
const BEARER: &str = "bearer.";

/// The daemon's directory in the config dir: socket, lock and log.
pub const DAEMON_DIR: &str = "daemon";
const SOCKET_FILE: &str = "acp.sock";
const LOCK_FILE: &str = "lock";

struct Server {
    agent: Arc<Agent>,
    hub: Arc<Hub>,
    /// `None` lets everyone in who can reach the listener.
    token: Option<String>,
    /// The web client's files, see `web_dir`.
    web: Option<PathBuf>,
    http: reqwest::Client,
}

/// The built web client: `RHO_WEB_DIR`, else the one the build was given
/// (the nix package sets it).
pub fn web_dir() -> Option<PathBuf> {
    std::env::var_os("RHO_WEB_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or(option_env!("RHO_WEB_DIR").map(PathBuf::from))
}

/// Serves ACP on `/` until the listener fails, and the web client from
/// `web`. Connections share the open sessions of `hub`.
pub async fn serve<L>(
    agent: Arc<Agent>,
    hub: Arc<Hub>,
    listener: L,
    token: Option<String>,
    web: Option<PathBuf>,
) -> Result<()>
where
    L: Listener,
    L::Addr: std::fmt::Debug,
{
    let mut app = Router::new()
        .route("/", get(upgrade))
        .route("/share/{sid}/{mac}/{*path}", get(shared_file))
        .route("/tts", post(tts))
        .route("/upload/{name}", post(upload));
    if agent.api.enabled {
        app = app.merge(api_router(agent.clone(), token.as_deref()));
    }
    if let Some(api) = crate::features::api::router(&agent, &hub) {
        app = app.merge(api);
    }
    if let Some(dir) = &web {
        // The client's routes (`/session/...`) are its page too, but a missing
        // hashed file (an old chunk after an update) is a 404, not the page.
        let page_dir = dir.clone();
        let index = async move |uri: Uri| {
            if is_hashed(uri.path()) {
                return StatusCode::NOT_FOUND.into_response();
            }
            page(&page_dir).await
        };
        // The nix package has a `.zst` and `.gz` next to each script and style.
        let files = ServeDir::new(dir)
            .precompressed_zstd()
            .precompressed_gzip()
            .fallback(index.into_service());
        app = app
            .fallback_service(files)
            .layer(middleware::from_fn(web_headers));
    }
    let app = app.with_state(Arc::new(Server {
        agent,
        hub,
        token,
        web,
        http: crate::provider::http::client(),
    }));
    axum::serve(listener, app).await.context("acp websocket")
}

/// The model API routes (`crate::server::api`). With `token`, requests need
/// `api.token` if set, else `token`.
pub fn api_router<S: Clone + Send + Sync + 'static>(
    agent: Arc<Agent>,
    token: Option<&str>,
) -> Router<S> {
    let api_token = agent.api.token.clone();
    let api = crate::server::api::router(agent);
    let Some(token) = token else {
        return api;
    };
    let token = api_token.as_deref().unwrap_or(token);
    api.layer(middleware::from_fn_with_state(
        Arc::<str>::from(token),
        require_token,
    ))
}

/// The daemon's socket: listening, plus the lock that keeps it the only
/// daemon (hold it as long as the listener). `None` if another daemon runs.
pub fn bind_daemon(dir: &Path) -> Result<Option<(std::fs::File, tokio::net::UnixListener)>> {
    private_dir(dir)?;
    let lock_path = dir.join(LOCK_FILE);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening {}", lock_path.display()))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("locking {}", lock_path.display()));
        }
    }
    // Left over from a daemon that died; we hold the lock, so nobody uses it.
    let socket = dir.join(SOCKET_FILE);
    match std::fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("removing {}", socket.display()));
        }
        _ => {}
    }
    let listener = tokio::net::UnixListener::bind(&socket)
        .with_context(|| format!("listening on {}", socket.display()))?;
    Ok(Some((lock, listener)))
}

/// Only the user may enter: the socket has no token.
pub(super) fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("securing {}", dir.display()))
}

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join(SOCKET_FILE)
}

/// `rho acp --daemon`: connects to the daemon in `dir` and pumps stdio
/// through until either side ends. The daemon runs on its own (a systemd
/// user service); this does not start one.
pub async fn connect_stdio(dir: &Path) -> Result<()> {
    let socket = socket_path(dir);
    let stream = tokio::net::UnixStream::connect(&socket)
        .await
        .with_context(|| format!("no rho daemon on {}; start `rho daemon`", socket.display()))?;
    let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
        .await
        .context("connecting to the rho daemon")?;
    pump(tokio::io::stdin(), tokio::io::stdout(), ws).await
}

/// Lines from `input` go out as text frames; frames come in as lines on
/// `output`. Ends when either side does.
pub async fn pump<S>(
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    ws: tokio_tungstenite::WebSocketStream<S>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    use tungstenite::Message;
    let (mut tx, mut rx) = ws.split();
    let up = async {
        let mut lines = tokio::io::BufReader::new(input).lines();
        while let Some(line) = lines.next_line().await? {
            if !line.trim().is_empty() {
                tx.send(Message::text(line)).await?;
            }
        }
        tx.close().await?;
        anyhow::Ok(())
    };
    let down = async {
        while let Some(frame) = rx.next().await {
            match frame? {
                Message::Text(text) => {
                    output.write_all(text.as_bytes()).await?;
                    if !text.ends_with('\n') {
                        output.write_all(b"\n").await?;
                    }
                    output.flush().await?;
                }
                Message::Binary(_) => anyhow::bail!("binary frames are not part of ACP"),
                // The stream ends when the daemon drops the connection.
                _ => {}
            }
        }
        anyhow::Ok(())
    };
    // After our close, wait for the daemon's, so it sees a clean end.
    tokio::pin!(down);
    tokio::select! {
        r = &mut down => r,
        r = up => {
            r?;
            down.await
        }
    }
}

/// `RHO_ACP_TOKEN`, else the token file, created with a random token.
pub fn token(config_dir: &Path) -> Result<String> {
    if let Ok(t) = std::env::var("RHO_ACP_TOKEN")
        && !t.is_empty()
    {
        return Ok(t);
    }
    let path = config_dir.join(TOKEN_FILE);
    match std::fs::read_to_string(&path) {
        Ok(t) if !t.trim().is_empty() => return Ok(t.trim().to_string()),
        Ok(_) => anyhow::bail!("{} is empty", path.display()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    let token = URL_SAFE_NO_PAD.encode(bytes);
    std::fs::create_dir_all(config_dir)?;
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(token.as_bytes()))
            .with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(token)
}

async fn upgrade(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let refused = server
        .token
        .as_ref()
        .is_some_and(|token| !authorized(&headers, token));
    let ws = match (ws, &server.web) {
        (Ok(ws), _) => ws,
        // The web client asks this way why its WebSocket failed.
        (Err(_), Some(_)) if refused && headers.contains_key(header::AUTHORIZATION) => {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        (Err(_), Some(dir)) => return page(dir).await,
        (Err(rejection), None) => return rejection.into_response(),
    };
    if refused {
        eprintln!("rho acp: rejected connection, missing or wrong token");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Only `acp.v1` is echoed, never the token.
    ws.protocols([SUBPROTOCOL])
        .on_upgrade(async move |socket| {
            eprintln!("rho acp: connection opened");
            // Only the TCP listener, where the web client connects, has a token.
            let web_limits = server.token.is_some();
            let acp =
                crate::server::acp::agent_in(server.agent.clone(), server.hub.clone(), web_limits);
            // A peer on the Unix socket cannot vanish without closing it.
            let ping = web_limits.then_some(PING);
            match acp.connect_to(lines(socket, ping)).await {
                Ok(()) => eprintln!("rho acp: connection closed"),
                Err(e) => eprintln!("rho acp: connection ended: {e}"),
            }
        })
        .into_response()
}

/// A file from `ShareFile`, see `tools::share_file::web_link`. Shown in
/// the browser, but sandboxed by CSP: scripts of a shared HTML page run with
/// an opaque origin, not with the web client's, which holds the token.
async fn shared_file(
    State(server): State<Arc<Server>>,
    UrlPath((sid, mac, path)): UrlPath<(String, String, String)>,
) -> Response {
    use crate::engine::tools::share_file;
    let path = PathBuf::from(format!("/{path}"));
    let Some(key) = server.hub.share_key() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(root) = share_file::verify(key, &sid, &mac, &path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(ctx) = server.hub.context(&sid) else {
        let msg = "the session is not open in rho, open it and follow the link again";
        return (StatusCode::NOT_FOUND, msg).into_response();
    };
    let file = match share_file::open_shared(&ctx, root, path.clone()).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::FORBIDDEN, format!("{e:#}")).into_response(),
    };
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let mime = match mime.type_() {
        mime_guess::mime::TEXT => format!("{}; charset=utf-8", mime.essence_str()),
        _ => mime.essence_str().to_string(),
    };
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(
        tokio::fs::File::from_std(file),
    ));
    (
        [
            (header::CONTENT_TYPE, mime.as_str()),
            (header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts"),
            // The page's modules, fonts and `fetch` ask as origin `null`. The
            // mac in the link guards the file, not the origin.
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

/// The body read aloud, streamed as it is generated.
async fn tts(State(server): State<Arc<Server>>, headers: HeaderMap, text: String) -> Response {
    if let Some(token) = &server.token
        && !authorized(&headers, token)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(config) = &server.agent.tts else {
        return (StatusCode::NOT_FOUND, "no \"tts\" in the config").into_response();
    };
    let spoken = crate::server::tts::describe_code(&server.agent, &text).await;
    let audio = match spoken {
        Ok(text) => crate::server::tts::speak(&server.http, config, &text).await,
        Err(e) => Err(e),
    };
    match audio {
        Ok(audio) => {
            let audio = audio.inspect(|r| {
                if let Err(e) = r {
                    eprintln!("rho tts: {e:#}");
                }
            });
            let body = axum::body::Body::from_stream(audio);
            (
                [(header::CONTENT_TYPE, crate::server::tts::CONTENT_TYPE)],
                body,
            )
                .into_response()
        }
        Err(e) => {
            eprintln!("rho tts: {e:#}");
            (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response()
        }
    }
}

/// Stores the body as a file for a later prompt and answers with its path.
async fn upload(
    State(server): State<Arc<Server>>,
    headers: HeaderMap,
    UrlPath(name): UrlPath<String>,
    body: axum::body::Body,
) -> Response {
    use crate::server::uploads;
    if let Some(token) = &server.token
        && !authorized(&headers, token)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let body = body.into_data_stream().map_err(io::Error::other);
    match uploads::save(&uploads::dir(), &name, body).await {
        Ok(path) => path.display().to_string().into_response(),
        Err(e) => {
            eprintln!("rho upload: {e:#}");
            (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response()
        }
    }
}

/// The web client's `index.html`.
async fn page(dir: &Path) -> Response {
    match tokio::fs::read_to_string(dir.join("index.html")).await {
        Ok(html) => Html(html).into_response(),
        Err(e) => {
            eprintln!("rho acp: web client in {}: {e}", dir.display());
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

/// What the web client's page may load, so text from a model or a tool that
/// gets past its sanitizers cannot run or load anything. Its server can be
/// another host (`connect-src`).
const PAGE_CSP: &str = "default-src 'self'; \
    style-src 'self' 'unsafe-inline'; \
    font-src 'self' data:; \
    img-src 'self' data: blob:; media-src 'self' data: blob:; \
    connect-src * ws: wss:; object-src 'none'; base-uri 'self'; \
    form-action 'self'; frame-ancestors 'none'";

/// Files named with a content hash (`main-TW4DQLKJ.js`) never change, so the
/// browser may keep them. Everything else, like `index.html`, is checked again
/// on each load; the client's routes fall back to it, so they are included.
/// Headers a route has set stay, like those of a shared file.
async fn web_headers(req: Request, next: Next) -> Response {
    let hashed = is_hashed(req.uri().path());
    let mut res = next.run(req).await;
    let value = if hashed && res.status().is_success() {
        HeaderValue::from_static("public, max-age=31536000, immutable")
    } else {
        HeaderValue::from_static("no-cache")
    };
    let headers = res.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, value),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(PAGE_CSP),
        ),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
    ] {
        headers.entry(name).or_insert(value);
    }
    res
}

/// Angular's `outputHashing` names: `<name>-<8 characters>.js`, `.css`
/// or `.woff2` (fonts in `media/`). The hash may contain `-` itself.
fn is_hashed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let hashed = stem.len() > 9
        && stem.is_char_boundary(stem.len() - 9)
        && stem[stem.len() - 9..]
            .strip_prefix('-')
            .is_some_and(|hash| {
                hash.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            });
    hashed && matches!(ext, "js" | "css" | "woff2")
}

/// The OpenAI API key: `api.token`, else the ACP token.
async fn require_token(
    State(token): State<Arc<str>>,
    headers: HeaderMap,
    req: Request,
    next: Next,
) -> Response {
    if !authorized(&headers, &token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let protocols = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|p| p.trim().strip_prefix(BEARER));
    // Comparing digests, so the time taken says nothing about the token.
    let want = Sha256::digest(token);
    bearer
        .into_iter()
        .chain(protocols)
        .any(|t| Sha256::digest(t.trim()) == want)
}

/// The socket as JSON-RPC lines. A frame may hold several lines (stdio
/// bridges forward stdout chunks as they come). With `ping`, it ends when the
/// client stops answering.
fn lines(
    socket: WebSocket,
    ping: Option<Duration>,
) -> Lines<
    impl futures::Sink<String, Error = io::Error> + Send + 'static,
    impl futures::Stream<Item = io::Result<String>> + Send + 'static,
> {
    let (mut tx, rx) = socket.split();
    let (out, mut lines) = futures::channel::mpsc::channel::<String>(0);
    let (alive, gone) = tokio::sync::oneshot::channel::<()>();
    let unanswered = Arc::new(AtomicU32::new(0));
    let answered = unanswered.clone();
    tokio::spawn(async move {
        // Dropped with the task, which ends the incoming side too.
        let _alive = alive;
        let mut tick = tokio::time::interval(ping.unwrap_or(PING));
        // A send that takes long delays the pings, so a slow client that is
        // still receiving does not count as gone.
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let message = tokio::select! {
                line = lines.next() => match line {
                    Some(line) => Message::Text(line.into()),
                    None => break,
                },
                _ = tick.tick(), if ping.is_some() => {
                    if unanswered.fetch_add(1, Ordering::Relaxed) == MAX_PINGS {
                        return;
                    }
                    Message::Ping(Default::default())
                }
            };
            // Without `ping` a client may take as long as it likes.
            let limit = ping.map_or(Duration::MAX, |ping| ping * MAX_SEND);
            match tokio::time::timeout(limit, tx.send(message)).await {
                Ok(Ok(())) => {}
                _ => return,
            }
        }
        let _ = tx.close().await;
    });
    let rx = rx.take_until(gone).flat_map(move |frame| {
        answered.store(0, Ordering::Relaxed);
        stream::iter(match frame {
            Ok(Message::Text(text)) => text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| Ok(l.to_string()))
                .collect(),
            Ok(Message::Binary(_)) => vec![Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "binary frames are not part of ACP",
            ))],
            // Ping, pong and close are handled by the socket.
            Ok(_) => vec![],
            Err(e) => vec![Err(io::Error::other(e))],
        })
    });
    Lines::new(out.sink_map_err(io::Error::other), rx)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use agent_client_protocol::UntypedMessage;
    use axum::Router;
    use axum::extract::ws::WebSocketUpgrade;
    use futures::StreamExt;
    use tokio::sync::mpsc;

    use super::{is_hashed, lines};

    #[tokio::test]
    async fn a_client_that_stops_answering_is_dropped() {
        let ping = Duration::from_millis(50);
        let (ended, mut end) = mpsc::channel(1);
        let app = Router::new().fallback(async move |ws: WebSocketUpgrade| {
            ws.on_upgrade(async move |socket| {
                let agent = agent_client_protocol::Agent.v1();
                let _ = agent.connect_to(lines(socket, Some(ping))).await;
                ended.send(()).await.unwrap();
            })
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, app).await });

        // Reading the socket answers the pings.
        let (mut client, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let answering = async { while client.next().await.is_some() {} };
        let kept = tokio::time::timeout(ping * 10, answering).await;
        assert!(kept.is_err() && end.try_recv().is_err());

        // Open, but no longer read.
        let ended = tokio::time::timeout(ping * 100, end.recv()).await;
        ended.expect("dropped").unwrap();
        drop(client);
    }

    #[tokio::test]
    async fn a_client_that_does_not_take_a_message_is_dropped() {
        let ping = Duration::from_millis(50);
        let (ended, mut end) = mpsc::channel(1);
        let app = Router::new().fallback(async move |ws: WebSocketUpgrade| {
            ws.on_upgrade(async move |socket| {
                let agent = agent_client_protocol::Agent.v1().with_spawned(async |cx| {
                    // More than the buffers of both ends hold.
                    let text = "x".repeat(64 << 20);
                    cx.send_notification(UntypedMessage::new("_rho/test", [text])?)
                });
                let _ = agent.connect_to(lines(socket, Some(ping))).await;
                ended.send(()).await.unwrap();
            })
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, app).await });

        let (client, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let ended = tokio::time::timeout(ping * 200, end.recv()).await;
        ended.expect("dropped").unwrap();
        drop(client);
    }

    #[test]
    fn only_hashed_build_files_are_cached() {
        for path in [
            "/main-TW4DQLKJ.js",
            "/chunk-BuJJfRT-.js",
            "/chunk-pYaf--lm.js",
            "/styles-CCIXP5GJ.css",
            "/media/iosevka-bold-italic-V6XYEWVI.woff2",
        ] {
            assert!(is_hashed(path), "{path}");
        }
        for path in [
            "/",
            "/index.html",
            "/favicon.ico",
            "/session/abc",
            "/chunk-short.js",
            "/main.js",
            "/main-TW4DQLKJ.map",
            "/media/iosevka.woff2",
            "/icon-192.png",
        ] {
            assert!(!is_hashed(path), "{path}");
        }
    }
}
