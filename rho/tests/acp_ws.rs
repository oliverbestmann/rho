//! ACP over WebSocket: the token is required, browsers send it as a
//! subprotocol, and a frame may carry several messages. The daemon's Unix
//! socket needs no token and is held by one daemon only.

use std::sync::Arc;

use futures::{SinkExt, StreamExt};
use rho::engine::agent::Agent;
use rho::provider::{ModelSpec, NoteType};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

mod common;

fn agent() -> Agent {
    Agent::new(common::Scripted::new(vec![]), ModelSpec::new("test", "m"))
}

async fn server() -> String {
    let agent = agent();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent),
        Arc::default(),
        listener,
        Some("secret".into()),
        None,
    ));
    url
}

fn initialize(id: u64) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {"protocolVersion": 1}})
        .to_string()
}

#[tokio::test]
async fn needs_the_token() {
    let url = server().await;
    let mut wrong = url.as_str().into_client_request().unwrap();
    wrong
        .headers_mut()
        .insert("Authorization", "Bearer nope".parse().unwrap());
    for request in [url.as_str().into_client_request().unwrap(), wrong] {
        let err = tokio_tungstenite::connect_async(request).await.unwrap_err();
        assert!(err.to_string().contains("401"), "{err}");
    }
    let upload = format!("{}upload/a.txt", url.replacen("ws", "http", 1));
    let r = reqwest::Client::new().post(upload).body("a").send().await;
    assert_eq!(r.unwrap().status(), 401);

    let mut header = url.as_str().into_client_request().unwrap();
    header
        .headers_mut()
        .insert("Authorization", "Bearer secret".parse().unwrap());
    tokio_tungstenite::connect_async(header).await.unwrap();
}

#[tokio::test]
async fn browser_style_subprotocol_and_batched_frames() {
    let url = server().await;
    let mut request = url.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        "acp.v1, bearer.secret".parse().unwrap(),
    );
    let (mut ws, response) = tokio_tungstenite::connect_async(request).await.unwrap();
    assert_eq!(response.headers()["sec-websocket-protocol"], "acp.v1");

    // Two messages in one frame, as stdio bridges forward them.
    let frame = format!("{}\n{}\n", initialize(1), initialize(2));
    ws.send(Message::text(frame)).await.unwrap();
    let mut ids = vec![];
    while ids.len() < 2 {
        let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
            continue;
        };
        let reply: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(reply["result"]["agentInfo"]["name"], "rho");
        ids.push(reply["id"].as_u64().unwrap());
    }
    ids.sort();
    assert_eq!(ids, [1, 2]);
}

#[tokio::test]
async fn daemon_socket_through_the_stdio_pump() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = dir.path().join("daemon");
    let (_lock, listener) = rho::server::acp_ws::bind_daemon(&daemon).unwrap().unwrap();
    // A second daemon finds the lock taken.
    assert!(rho::server::acp_ws::bind_daemon(&daemon).unwrap().is_none());
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent()),
        Arc::default(),
        listener,
        None,
        None,
    ));

    let stream = tokio::net::UnixStream::connect(rho::server::acp_ws::socket_path(&daemon))
        .await
        .unwrap();
    let (ws, _) = tokio_tungstenite::client_async("ws://localhost/", stream)
        .await
        .unwrap();
    let (mut editor, stdio) = tokio::io::duplex(1 << 16);
    let (stdin, stdout) = tokio::io::split(stdio);
    tokio::spawn(rho::server::acp_ws::pump(stdin, stdout, ws));

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    editor
        .write_all(format!("{}\n{}\n", initialize(1), initialize(2)).as_bytes())
        .await
        .unwrap();
    let mut lines = tokio::io::BufReader::new(editor).lines();
    let mut ids = vec![];
    while ids.len() < 2 {
        let line = lines.next_line().await.unwrap().unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["result"]["agentInfo"]["name"], "rho");
        ids.push(reply["id"].as_u64().unwrap());
    }
    ids.sort();
    assert_eq!(ids, [1, 2]);
}

#[tokio::test]
async fn serves_the_web_client_without_token() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<app-root>").unwrap();
    std::fs::write(dir.path().join("main.js"), "go()").unwrap();
    std::fs::write(dir.path().join("main.js.gz"), "gzip").unwrap();
    std::fs::write(dir.path().join("main.js.zst"), "zstd").unwrap();
    std::fs::write(dir.path().join("plain.js"), "plain()").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent()),
        Arc::default(),
        listener,
        Some("secret".into()),
        Some(dir.path().into()),
    ));

    // `/session/x` is a client route: the page again.
    for (path, body) in [
        ("/", "<app-root>"),
        ("/main.js", "go()"),
        ("/session/x", "<app-root>"),
    ] {
        let r = reqwest::get(format!("http://{addr}{path}")).await.unwrap();
        assert_eq!(r.status(), 200, "{path}");
        let csp = r.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"), "{path}: {csp}");
        assert_eq!(r.text().await.unwrap(), body, "{path}");
    }
    // Compressed files go only to browsers that take them.
    for (path, accept, encoding, body) in [
        ("/main.js", "gzip, deflate, br, zstd", Some("zstd"), "zstd"),
        ("/main.js", "gzip, deflate, br", Some("gzip"), "gzip"),
        ("/main.js", "br", None, "go()"),
        ("/plain.js", "gzip, deflate, br, zstd", None, "plain()"),
    ] {
        let get = reqwest::Client::new().get(format!("http://{addr}{path}"));
        let r = get.header("accept-encoding", accept).send().await.unwrap();
        let sent = r.headers().get("content-encoding");
        assert_eq!(sent.map(|v| v.to_str().unwrap()), encoding, "{accept}");
        assert_eq!(r.headers()["content-type"], "text/javascript", "{accept}");
        assert_eq!(r.text().await.unwrap(), body, "{path}: {accept}");
    }
    // Asked with a token, the page says whether that is the right one.
    for (token, status) in [("secret", 200), ("wrong", 401)] {
        let page = reqwest::Client::new().get(format!("http://{addr}/"));
        let r = page.bearer_auth(token).send().await.unwrap();
        assert_eq!(r.status(), status, "{token}");
    }
    // The WebSocket on `/` still needs the token.
    let err = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401"), "{err}");
}

struct Greeter;

impl rho::engine::extension::Extension for Greeter {
    async fn session_start(&self, s: &mut rho::engine::extension::SessionSetup) {
        s.ctx
            .notify(NoteType::Info, "hello", "from session_start", false);
    }
}

#[tokio::test]
async fn session_start_notices_follow_the_new_session_response() {
    let mut agent = agent();
    agent.extensions.push(Arc::new(Greeter));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent),
        Arc::default(),
        listener,
        None,
        None,
    ));
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();

    let cwd = std::env::current_dir().unwrap();
    let new = json!({"jsonrpc": "2.0", "id": 2, "method": "session/new",
        "params": {"cwd": cwd, "mcpServers": []}});
    // ACP rejects session/new until the initialize response is out.
    ws.send(Message::text(initialize(1))).await.unwrap();
    ws.next().await.unwrap().unwrap();
    ws.send(Message::text(new.to_string())).await.unwrap();
    let mut sid = None;
    let read = async {
        loop {
            let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                continue;
            };
            let msg: Value = serde_json::from_str(&text).unwrap();
            if msg["id"] == 2 {
                sid = Some(msg["result"]["sessionId"].clone());
            } else if msg["method"] == "session/update"
                && msg["params"]["update"]["title"] == "hello"
            {
                assert_eq!(sid.as_ref(), Some(&msg["params"]["sessionId"]), "{msg}");
                break;
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), read)
        .await
        .expect("no notice");
}

#[tokio::test]
async fn shared_files_get_signed_links_for_the_browser() {
    use rho::provider::{Content, Event, StopReason, ToolCallId, ToolName};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("report.html"), "<p>hi</p>").unwrap();
    std::fs::create_dir(dir.path().join("site")).unwrap();
    std::fs::write(dir.path().join("site/index.html"), "<p>site</p>").unwrap();
    std::fs::write(dir.path().join("site/app.js"), "1").unwrap();
    std::fs::write(dir.path().join("site/.env"), "secret").unwrap();
    let call = |id, path| {
        Event::Block(Content::ToolUse {
            id: ToolCallId::new(id),
            name: ToolName::new("ShareFile"),
            input: json!({"path": path, "description": "Share it"}),
        })
    };
    let share = vec![
        call("t1", "report.html"),
        call("t2", "site"),
        Event::Done(StopReason::ToolUse),
    ];
    let done = vec![common::text("done"), Event::Done(StopReason::EndTurn)];
    let agent = Agent {
        extensions: rho::builtin(),
        ..Agent::new(
            common::Scripted::new(vec![share, done]),
            ModelSpec::new("test", "m"),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hub = Arc::new(rho::server::acp::Hub::default().with_share_key("secret"));
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent),
        hub,
        listener,
        Some("secret".into()),
        None,
    ));
    let mut request = format!("ws://{addr}/").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Authorization", "Bearer secret".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();

    ws.send(Message::text(initialize(1))).await.unwrap();
    ws.next().await.unwrap().unwrap();
    let new = json!({"jsonrpc": "2.0", "id": 2, "method": "session/new",
        "params": {"cwd": dir.path(), "mcpServers": []}});
    ws.send(Message::text(new.to_string())).await.unwrap();
    let links = async {
        let mut links = vec![];
        while links.len() < 2 {
            let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                continue;
            };
            let msg: Value = serde_json::from_str(&text).unwrap();
            if msg["id"] == 2 {
                let sid = &msg["result"]["sessionId"];
                let prompt = json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
                    "params": {"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]}});
                ws.send(Message::text(prompt.to_string())).await.unwrap();
            }
            let content = &msg["params"]["update"]["content"];
            let content = content.as_array().into_iter().flatten();
            let shared = content.map(|c| &c["content"]);
            links.extend(shared.filter(|c| c["type"] == "resource_link").cloned());
        }
        links
    };
    let mut links = tokio::time::timeout(std::time::Duration::from_secs(10), links)
        .await
        .expect("no links");
    links.sort_by_key(|l| l["name"].to_string());
    let [link, site] = &links[..] else {
        panic!("{links:?}")
    };
    assert_eq!(link["name"], "report.html");
    let uri = link["uri"].as_str().unwrap();
    assert!(
        uri.starts_with("/share/") && uri.ends_with("/report.html"),
        "{uri}"
    );

    let r = reqwest::get(format!("http://{addr}{uri}")).await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(
        r.headers()["content-security-policy"],
        "sandbox allow-scripts"
    );
    assert_eq!(r.headers()["access-control-allow-origin"], "*");
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert_eq!(r.text().await.unwrap(), "<p>hi</p>");

    // The mac is for this file in this session only.
    for bad in [
        uri.replace("report.html", "other.html"),
        uri.replacen("/share/", "/share/x", 1),
    ] {
        let r = reqwest::get(format!("http://{addr}{bad}")).await.unwrap();
        assert_eq!(r.status(), 404, "{bad}");
    }

    // The mac of a directory is for the files below it.
    assert_eq!(site["name"], "site/index.html");
    assert_eq!(site["_meta"], Value::Null);
    let uri = site["uri"].as_str().unwrap();
    for (file, status) in [
        ("site/index.html", 200),
        ("site/app.js", 200),
        ("site/.env", 404),
        ("site/%2e%2e/report.html", 404),
        ("report.html", 404),
    ] {
        let url = uri.replace("site/index.html", file);
        // `reqwest` resolves `%2e%2e` like a browser, so send it by hand.
        assert_eq!(raw_status(addr, &url).await, status, "{file}");
    }
}

async fn raw_status(addr: std::net::SocketAddr, path: &str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut res = String::new();
    s.read_to_string(&mut res).await.unwrap();
    res[9..12].parse().unwrap()
}

#[tokio::test]
async fn a_new_session_in_a_projects_directory_asks_to_join() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sessions.db");
    let mut agent = agent();
    agent.sessions_db = Some(Arc::new(move |_| db.clone()));
    agent
        .extensions
        .push(Arc::new(rho::features::project::Projects));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    tokio::spawn(rho::server::acp_ws::serve(
        Arc::new(agent),
        Arc::default(),
        listener,
        None,
        None,
    ));
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let request = |id: u64, method: &str, params: Value| {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        Message::text(request.to_string())
    };
    let new = json!({"cwd": dir.path(), "mcpServers": []});

    let talk = async {
        // The next message that `fits`.
        let next = async |ws: &mut tokio_tungstenite::WebSocketStream<_>,
                          fits: &dyn Fn(&Value) -> bool| {
            loop {
                let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                    continue;
                };
                let msg: Value = serde_json::from_str(&text).unwrap();
                if fits(&msg) {
                    return msg;
                }
            }
        };
        ws.send(Message::text(initialize(1))).await.unwrap();
        next(&mut ws, &|m| m["id"] == 1).await;
        ws.send(request(2, "session/new", new.clone()))
            .await
            .unwrap();
        let first = next(&mut ws, &|m| m["id"] == 2).await;
        let prompt = json!({"sessionId": first["result"]["sessionId"],
            "prompt": [{"type": "text", "text": "/project rho"}]});
        ws.send(request(3, "session/prompt", prompt)).await.unwrap();
        next(&mut ws, &|m| m["id"] == 3).await;

        ws.send(request(4, "session/new", new)).await.unwrap();
        // The question comes after the response: clients know the session then.
        let second = next(&mut ws, &|m| {
            m["id"] == 4 || m["method"] == "session/request_permission"
        })
        .await;
        let sid = &second["result"]["sessionId"];
        assert!(sid.is_string(), "{second}");
        let ask = next(&mut ws, &|m| m["method"] == "session/request_permission").await;
        assert_eq!(&ask["params"]["sessionId"], sid);
        assert_eq!(ask["params"]["toolCall"]["title"], "Join project rho?");
        let answer = json!({"jsonrpc": "2.0", "id": ask["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}});
        ws.send(Message::text(answer.to_string())).await.unwrap();
        next(&mut ws, &|m| {
            let update = &m["params"]["update"];
            &m["params"]["sessionId"] == sid
                && update["content"]["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("Joined the new project rho."))
        })
        .await;
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), talk)
        .await
        .expect("timed out");
}
