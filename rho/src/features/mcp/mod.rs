//! `Mcp`: tools from MCP servers over Streamable HTTP or stdio, with the
//! rmcp SDK (ADR 0081). A server is an entry of Claude's `mcpServers`:
//!
//! ```json
//! { "mcps": {
//!     "github": { "type": "http", "url": "https://...",
//!       "headers": { "Authorization": "Bearer ${GITHUB_TOKEN}" } },
//!     "playwright": { "command": "npx", "args": ["@playwright/mcp"],
//!       "env": { "DEBUG": "1" }, "paths": { "~/.npm": "readwrite" } } } }
//! ```
//!
//! Servers come from, lowest precedence first (the later of two with the
//! same name wins): the `mcps` config in `config.d`, `/mcp:add --dir` for
//! this directory or a parent, `/mcp:add --project`, the `mcps` of the
//! features that are on (ADR 0087), the preset of a session of the API, the ACP client (`ClientMcpServers`), and `/mcp:add`
//! for the session.
//!
//! `${VAR}` in url, headers, command, args and env comes from the
//! environment. A stdio server runs once per session, in its cwd, under its
//! sandbox plus `paths`, and stops with the session. Each remote tool becomes
//! `mcp__<server>__<tool>`, with a `description` input for its title unless
//! it has its own (ADR 0044). Tool lists are cached by config, so later
//! sessions start without connecting and stdio servers start on their first
//! call.
//!
//! Config and directory servers are tools from the session's start. The
//! others are added before the next prompt, a feature's also after the tool
//! call that turned it on or off (the stored values of a resumed
//! session come back after `session_start`) or by the commands, from the
//! next model request on. Problems are shown as notices.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::engine::extension::{
    ClientMcpServers, CommandName, Context, Extension, NoteType, PromptSetup, SessionSetup,
    SlashCommand, ToolCall, ToolOutput,
};
use crate::engine::feature::FeatureId;
use crate::engine::sandbox::{Access, Paths};
use crate::engine::tools::{DynTool, Tool, truncate};
use crate::provider::{ImageSource, ToolName, ToolSpec};
pub(crate) mod store;

use anyhow::{Context as _, Result, anyhow, bail};
use reqwest::header::{HeaderName, HeaderValue};
use rmcp::model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{Peer, RoleClient, ServiceExt};
use serde::Deserialize;
use serde_json::{Value, json};
use store::McpScope;
use tokio::io::{AsyncRead, AsyncReadExt};

/// The config key.
const KEY: &str = "mcps";
/// The session's own servers (`/mcp:add`): name -> config.
const STORED: &str = "mcp.servers";
const LIST: CommandName = CommandName::from_static("mcp");
const ADD: CommandName = CommandName::from_static("mcp:add");
const REMOVE: CommandName = CommandName::from_static("mcp:remove");
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// `npx` may download the server first.
const STDIO_TIMEOUT: Duration = Duration::from_secs(60);
const USAGE: &str = "usage: /mcp:add [--session | --project | --dir[=PATH]] <name> \
                     <url | command args... | {JSON as in Claude's mcpServers}>";

/// Where a server comes from, lowest precedence first.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    Config,
    Dir(PathBuf),
    Project(String),
    /// A feature that is on.
    Feature(FeatureId),
    /// The preset of a session of the API.
    Preset(String),
    Client,
    Session,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Config => f.write_str("config.d"),
            Source::Dir(d) => write!(f, "directory {}", d.display()),
            Source::Project(p) => write!(f, "project {p}"),
            Source::Feature(id) => write!(f, "feature {id}"),
            Source::Preset(p) => write!(f, "preset {p}"),
            Source::Client => f.write_str("editor"),
            Source::Session => f.write_str("session"),
        }
    }
}

#[derive(Deserialize)]
struct ServerConfig {
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Extra sandbox paths for a stdio server.
    #[serde(default)]
    paths: Paths,
}

/// `"http"` or `"stdio"`: the `type`, or what the config has.
fn kind(config: &Value) -> &str {
    config["type"]
        .as_str()
        .unwrap_or(if config.get("url").is_some() {
            "http"
        } else {
            "stdio"
        })
}

/// A server config with `${VAR}` expanded.
enum Transport {
    Http {
        url: String,
        headers: HashMap<HeaderName, HeaderValue>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        read: Vec<PathBuf>,
        read_write: Vec<PathBuf>,
    },
}

impl Transport {
    fn new(config: &Value) -> Result<Self> {
        let c: ServerConfig = serde_json::from_value(config.clone())?;
        match kind(config) {
            "http" => {
                let url = expand(&c.url.context("no url")?)?;
                let mut headers = HashMap::new();
                for (k, v) in &c.headers {
                    let mut value =
                        HeaderValue::from_str(&expand(v).with_context(|| format!("header {k}"))?)
                            .with_context(|| format!("header {k}"))?;
                    value.set_sensitive(true);
                    headers.insert(HeaderName::from_bytes(k.as_bytes())?, value);
                }
                Ok(Self::Http { url, headers })
            }
            "stdio" => {
                let (read, read_write) = crate::engine::sandbox::split(c.paths)?;
                Ok(Self::Stdio {
                    command: expand(&c.command.context("no url or command")?)?,
                    args: c.args.iter().map(|a| expand(a)).collect::<Result<_>>()?,
                    env: c
                        .env
                        .iter()
                        .map(|(k, v)| Ok((k.clone(), expand(v)?)))
                        .collect::<Result<_>>()?,
                    read,
                    read_write,
                })
            }
            other => bail!("type {other:?} is not supported, only \"http\" and \"stdio\""),
        }
    }
}

pub struct Mcp {
    /// The `mcps` config, or why it cannot be read.
    config: Result<BTreeMap<String, Value>, String>,
    /// HTTP connections, shared by all sessions, by config.
    http: Mutex<HashMap<String, Arc<Conn>>>,
    /// Tool lists by config (and cwd for stdio servers).
    tools: Mutex<HashMap<String, Vec<Value>>>,
}

/// The session's servers by name.
#[derive(Default)]
struct Loaded(tokio::sync::Mutex<BTreeMap<String, Server>>);

/// The features that were on at the last `sync`.
#[derive(Default)]
struct Synced(Mutex<Vec<FeatureId>>);

struct Server {
    source: Source,
    config: Value,
    /// The names of its tools, or why it failed.
    tools: Result<Vec<ToolName>, String>,
}

impl Mcp {
    pub fn from_config() -> Self {
        Self::load(&crate::config_dir())
    }

    fn load(dir: &Path) -> Self {
        let config = crate::config::load(dir)
            .and_then(|c| crate::config::section::<BTreeMap<String, Value>>(&c, KEY))
            .map_err(|e| format!("{e:#}"));
        Self {
            config,
            http: Mutex::default(),
            tools: Mutex::default(),
        }
    }

    /// The servers the session should have, by name, and the problems
    /// finding them.
    async fn wanted(&self, ctx: &Context) -> (BTreeMap<String, (Source, Value)>, Vec<String>) {
        let (mut wanted, mut problems) = (BTreeMap::new(), vec![]);
        for (name, c) in self.config.iter().flatten() {
            wanted.insert(name.clone(), (Source::Config, c.clone()));
        }
        if let Some(store) = ctx.store() {
            let project = ctx.project();
            match store.mcp_servers(ctx.cwd(), project.as_deref()).await {
                Ok(entries) => {
                    for e in entries {
                        let source = match e.scope {
                            McpScope::Dir(d) => Source::Dir(d),
                            McpScope::Project(p) => Source::Project(p),
                        };
                        wanted.insert(e.name, (source, e.config));
                    }
                }
                Err(e) => problems.push(format!("saved MCP servers: {e:#}")),
            }
        }
        let active = ctx.active_features();
        for f in ctx
            .features()
            .into_iter()
            .filter(|f| active.contains(&f.id))
        {
            for (name, c) in f.mcps {
                wanted.insert(name, (Source::Feature(f.id.clone()), c));
            }
        }
        if let Some(preset) = crate::features::api::preset::Active::of(ctx) {
            for (name, c) in &preset.mcps {
                let source = Source::Preset(preset.name.clone());
                wanted.insert(name.clone(), (source, c.clone()));
            }
        }
        let client = ctx.state::<ClientMcpServers>().0.lock().unwrap().clone();
        for (name, c) in client {
            wanted.insert(name, (Source::Client, c));
        }
        let own = ctx.stored::<BTreeMap<String, Value>>(STORED);
        for (name, c) in own.unwrap_or_default() {
            wanted.insert(name, (Source::Session, c));
        }
        (wanted, problems)
    }

    /// Brings the session's servers in line with `wanted`. Returns the
    /// tools to add and the names of those to remove.
    async fn sync(&self, ctx: &Context) -> (Vec<Arc<dyn DynTool>>, Vec<ToolName>) {
        *ctx.state::<Synced>().0.lock().unwrap() = ctx.active_features();
        let (wanted, mut problems) = self.wanted(ctx).await;
        let state = ctx.state::<Loaded>();
        let mut loaded = state.0.lock().await;
        let mut removed = vec![];
        loaded.retain(|name, s| {
            let keep = wanted
                .get(name)
                .is_some_and(|(source, c)| *source == s.source && *c == s.config);
            if !keep {
                removed.extend(s.tools.iter().flatten().cloned());
            }
            keep
        });
        let new: Vec<_> = wanted
            .into_iter()
            .filter(|(name, _)| !loaded.contains_key(name))
            .collect();
        // Connected in parallel, added in name order so the tool order is stable.
        let activated =
            futures::future::join_all(new.iter().map(|(n, (_, c))| self.activate(ctx, n, c))).await;
        let mut added = vec![];
        for ((name, (source, config)), result) in new.into_iter().zip(activated) {
            let tools = match result {
                Ok(tools) => {
                    let names = tools.iter().map(|t| t.spec().name).collect();
                    added.extend(tools);
                    Ok(names)
                }
                Err(e) => {
                    let e = format!("{e:#}");
                    problems.push(format!("MCP server {name}: {e}"));
                    Err(e)
                }
            };
            let server = Server {
                source,
                config,
                tools,
            };
            loaded.insert(name, server);
        }
        for p in problems {
            ctx.notify(NoteType::Info, "MCP", &p, true);
        }
        (added, removed)
    }

    /// `sync` for a running session: changes its tools and returns a note
    /// for the model if they changed.
    async fn sync_live(&self, ctx: &Context) -> Option<String> {
        let (added, removed) = self.sync(ctx).await;
        if added.is_empty() && removed.is_empty() {
            return None;
        }
        let names = |names: Vec<String>| names.join(", ");
        let mut note = String::from("The user changed the MCP servers.");
        if !removed.is_empty() {
            note += &format!(
                " Removed tools: {}.",
                names(removed.iter().map(ToString::to_string).collect())
            );
        }
        if !added.is_empty() {
            note += &format!(
                " New tools: {}.",
                names(added.iter().map(|t| t.spec().name.to_string()).collect())
            );
        }
        ctx.remove_tools(removed);
        ctx.add_tools(added);
        Some(note)
    }

    /// The tools of server `name`: from the cache, or connects and lists
    /// them.
    async fn activate(
        &self,
        ctx: &Context,
        name: &str,
        config: &Value,
    ) -> Result<Vec<Arc<dyn DynTool>>> {
        let transport = Transport::new(config)?;
        let mut key = config.to_string();
        let conn = match transport {
            Transport::Http { .. } => self
                .http
                .lock()
                .unwrap()
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Conn::new(transport)))
                .clone(),
            Transport::Stdio { .. } => {
                key = format!("{key} in {}", ctx.cwd().display());
                Arc::new(Conn::new(transport))
            }
        };
        let cached = self.tools.lock().unwrap().get(&key).cloned();
        let tools = match cached {
            Some(tools) => tools,
            None => {
                let tools = conn.tools(ctx).await?;
                self.tools.lock().unwrap().insert(key, tools.clone());
                tools
            }
        };
        Ok(tools
            .iter()
            .filter_map(|t| McpTool::new(name, &conn, t))
            .map(|t| Arc::new(t) as _)
            .collect())
    }

    /// `/mcp`: the session's servers.
    async fn list(&self, ctx: &Context) -> String {
        let loaded = ctx.state::<Loaded>();
        let loaded = loaded.0.lock().await;
        if loaded.is_empty() {
            return "No MCP servers. Add one with /mcp:add.".into();
        }
        loaded
            .iter()
            .map(|(name, s)| {
                let state = match &s.tools {
                    Ok(tools) => format!("{} tools", tools.len()),
                    Err(e) => format!("failed: {e}"),
                };
                format!("{name} ({}, {}): {state}", kind(&s.config), s.source)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `/mcp:add`: checks that the server answers, then saves it.
    async fn add(&self, ctx: &Context, args: &str) -> Result<String> {
        let (target, name, config) = parse_add(args, ctx.cwd())?;
        let scope = match target {
            Target::Session => None,
            Target::Project => {
                let project = ctx.project();
                Some(McpScope::Project(project.context(
                    "this session is in no project; join one with /project",
                )?))
            }
            Target::Dir(d) => Some(McpScope::Dir(d)),
        };
        let store = match &scope {
            Some(_) => Some(ctx.store().context("sessions are not saved here")?),
            None => None,
        };
        let tools = self
            .activate(ctx, &name, &config)
            .await
            .with_context(|| format!("{name} was not added"))?;
        match (&scope, store) {
            (Some(scope), Some(store)) => store.set_mcp_server(scope, &name, &config).await?,
            _ => {
                let mut own = ctx
                    .stored::<BTreeMap<String, Value>>(STORED)
                    .unwrap_or_default();
                own.insert(name.clone(), config);
                ctx.set_stored(STORED, own);
            }
        }
        self.tell(ctx).await;
        let source = match scope {
            Some(McpScope::Dir(d)) => Source::Dir(d),
            Some(McpScope::Project(p)) => Source::Project(p),
            None => Source::Session,
        };
        let mut reply = format!("Added {name} for the {source}, with {} tools.", tools.len());
        if let Some(winner) = self.source(ctx, &name).await
            && winner != source
        {
            reply += &format!(" The one from the {winner} is used instead.");
        }
        Ok(reply)
    }

    /// `/mcp:remove`: removes the server from where it comes from.
    async fn remove(&self, ctx: &Context, name: &str) -> Result<String> {
        if name.is_empty() {
            bail!("usage: /mcp:remove <name>");
        }
        self.tell(ctx).await;
        let source = self
            .source(ctx, name)
            .await
            .with_context(|| format!("there is no MCP server {name}"))?;
        let scope = match &source {
            Source::Config => bail!("{name} is in the {KEY} config in config.d; remove it there"),
            Source::Client => bail!("{name} comes from the editor; remove it there"),
            Source::Preset(p) => bail!("{name} comes from preset {p}; remove it there"),
            Source::Feature(f) => {
                bail!("{name} comes from feature {f}; turn it off with /disable {f}")
            }
            Source::Session => None,
            Source::Dir(d) => Some(McpScope::Dir(d.clone())),
            Source::Project(p) => Some(McpScope::Project(p.clone())),
        };
        match scope {
            Some(scope) => {
                let store = ctx.store().context("sessions are not saved here")?;
                store.remove_mcp_server(&scope, name).await?;
            }
            None => {
                let mut own = ctx
                    .stored::<BTreeMap<String, Value>>(STORED)
                    .unwrap_or_default();
                own.remove(name);
                ctx.set_stored(STORED, own);
            }
        }
        self.tell(ctx).await;
        let mut reply = format!("Removed {name} from the {source}.");
        if let Some(next) = self.source(ctx, name).await {
            reply += &format!(" The one from the {next} is used now.");
        }
        Ok(reply)
    }

    /// Where the session's server `name` comes from.
    async fn source(&self, ctx: &Context, name: &str) -> Option<Source> {
        let loaded = ctx.state::<Loaded>();
        let loaded = loaded.0.lock().await;
        loaded.get(name).map(|s| s.source.clone())
    }

    /// `sync_live`, the note queued for the model's next prompt.
    async fn tell(&self, ctx: &Context) {
        if let Some(note) = self.sync_live(ctx).await {
            ctx.send(note, false);
        }
    }
}

impl Extension for Mcp {
    async fn session_start(&self, session: &mut SessionSetup) {
        if let Err(e) = &self.config {
            session.ctx.notify(NoteType::Info, "MCP", e, true);
        }
        let (added, _) = self.sync(&session.ctx).await;
        session.tools.extend(added);
        session.commands.extend([
            SlashCommand {
                name: LIST,
                description: "List the MCP servers".into(),
                hint: None,
            },
            SlashCommand {
                name: ADD,
                description: "Add an MCP server for this session, the project or a directory"
                    .into(),
                hint: Some("[--project | --dir[=PATH]] name url | command args...".into()),
            },
            SlashCommand {
                name: REMOVE,
                description: "Remove an MCP server added with /mcp:add".into(),
                hint: Some("name".into()),
            },
        ]);
    }

    async fn before_prompt(&self, ctx: &Context, _prompt: &mut PromptSetup) {
        // Tool definitions are enough after a resume or a project switch.
        self.sync_live(ctx).await;
    }

    async fn tool_result(&self, ctx: &Context, _call: &ToolCall, _result: &mut ToolOutput) {
        // A feature turned on or off during the run (RequestFeature) brings
        // or takes its servers from the next model request on.
        let synced = ctx.state::<Synced>().0.lock().unwrap().clone();
        if synced != ctx.active_features() {
            self.sync_live(ctx).await;
        }
    }

    async fn command(&self, ctx: &Context, name: &CommandName, args: &str) -> Option<String> {
        let reply = if *name == LIST {
            self.tell(ctx).await;
            Ok(self.list(ctx).await)
        } else if *name == ADD {
            self.add(ctx, args).await
        } else if *name == REMOVE {
            self.remove(ctx, args.trim()).await
        } else {
            return None;
        };
        Some(reply.unwrap_or_else(|e| format!("{e:#}")))
    }
}

/// Where `/mcp:add` saves a server.
#[derive(Debug, PartialEq)]
enum Target {
    Session,
    Project,
    Dir(PathBuf),
}

/// `/mcp:add` arguments: the target, the name and the server config.
fn parse_add(args: &str, cwd: &Path) -> Result<(Target, String, Value)> {
    let (mut rest, mut target) = (args.trim(), Target::Session);
    loop {
        let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        target = match word {
            "--session" => Target::Session,
            "--project" => Target::Project,
            "--dir" => Target::Dir(cwd.to_path_buf()),
            _ => match word.strip_prefix("--dir=") {
                Some(d) => Target::Dir(
                    std::fs::canonicalize(cwd.join(d)).with_context(|| format!("directory {d}"))?,
                ),
                None => break,
            },
        };
        rest = tail.trim_start();
    }
    let (name, spec) = rest.split_once(char::is_whitespace).context(USAGE)?;
    if name.starts_with('-') {
        bail!("{USAGE}");
    }
    let spec = spec.trim();
    let config = if spec.starts_with('{') {
        serde_json::from_str(spec).context("invalid JSON")?
    } else if spec.starts_with("http://") || spec.starts_with("https://") {
        json!({"type": "http", "url": spec})
    } else {
        // `--` as in `claude mcp add name -- command`.
        let spec = spec
            .strip_prefix("--")
            .filter(|s| s.starts_with(char::is_whitespace))
            .unwrap_or(spec);
        let words = shlex::split(spec).context("unbalanced quotes")?;
        let (command, args) = words.split_first().context(USAGE)?;
        json!({"command": command, "args": args})
    };
    Ok((target, name.into(), config))
}

/// A connection to one server, made on first use and again after it closed.
struct Conn {
    transport: Transport,
    client: tokio::sync::Mutex<Option<Client>>,
}

struct Client {
    service: RunningService<RoleClient, ClientConfig>,
    /// The stdio server, killed when dropped.
    _child: Option<tokio::process::Child>,
}

impl Conn {
    fn new(transport: Transport) -> Self {
        Self {
            transport,
            client: tokio::sync::Mutex::default(),
        }
    }

    /// The client; connects (and for stdio starts the server in `ctx`'s
    /// cwd and sandbox) if there is none or it closed.
    async fn peer(&self, ctx: &Context) -> Result<Peer<RoleClient>> {
        let mut client = self.client.lock().await;
        if let Some(c) = &*client
            && !c.service.is_closed()
        {
            return Ok(c.service.peer().clone());
        }
        *client = None;
        let limit = match self.transport {
            Transport::Http { .. } => HTTP_TIMEOUT,
            Transport::Stdio { .. } => STDIO_TIMEOUT,
        };
        let c = tokio::time::timeout(limit, self.connect(ctx))
            .await
            .map_err(|_| anyhow!("no answer within {} s", limit.as_secs()))??;
        let peer = c.service.peer().clone();
        *client = Some(c);
        Ok(peer)
    }

    async fn connect(&self, ctx: &Context) -> Result<Client> {
        let info = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("rho", env!("CARGO_PKG_VERSION")),
        );
        let (command, args, env, read, read_write) = match &self.transport {
            Transport::Http { url, headers } => {
                // A server that forgot the MCP session (HTTP 404) gets a new one.
                let config = StreamableHttpClientTransportConfig::with_uri(url.as_str())
                    .custom_headers(headers.clone())
                    .reinit_on_expired_session(true);
                let transport = StreamableHttpClientTransport::from_config(config);
                return Ok(Client {
                    service: info.serve(transport).await?,
                    _child: None,
                });
            }
            Transport::Stdio {
                command,
                args,
                env,
                read,
                read_write,
            } => (command, args, env, read, read_write),
        };
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(args)
            .envs(env)
            .current_dir(ctx.cwd())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(mut policy) = ctx.effective_sandbox() {
            for p in read {
                policy.allow(p, Access::Read);
            }
            for p in read_write {
                policy.allow(p, Access::ReadWrite);
            }
            policy.apply(&mut cmd)?;
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("cannot start {command}"))?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stderr = child.stderr.take().map(|e| tokio::spawn(tail(e)));
        match info.serve((stdout, stdin)).await {
            Ok(service) => Ok(Client {
                service,
                _child: Some(child),
            }),
            Err(e) => {
                let _ = child.start_kill();
                let wait = Duration::from_secs(1);
                let stderr = match stderr {
                    Some(t) => tokio::time::timeout(wait, t)
                        .await
                        .ok()
                        .and_then(Result::ok),
                    None => None,
                };
                match stderr.filter(|s| !s.is_empty()) {
                    Some(stderr) => Err(anyhow!("{e}; stderr: {stderr}")),
                    None => Err(e.into()),
                }
            }
        }
    }

    /// `tools/list`, all pages, as JSON.
    async fn tools(&self, ctx: &Context) -> Result<Vec<Value>> {
        let peer = self.peer(ctx).await?;
        let tools = tokio::time::timeout(HTTP_TIMEOUT, peer.list_all_tools())
            .await
            .context("no tool list within 10 s")??;
        Ok(tools
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()?)
    }

    /// `tools/call`; its result as JSON. After an HTTP 404 (the server forgot
    /// the MCP session and did not run it) rmcp sends it again in a new
    /// session; other failures are not retried, as the call may have run.
    async fn call(&self, ctx: &Context, tool: &ToolName, input: Value) -> Result<Value> {
        let peer = self.peer(ctx).await?;
        let mut params = CallToolRequestParams::new(tool.to_string());
        if let Value::Object(args) = input {
            params = params.with_arguments(args);
        }
        Ok(serde_json::to_value(peer.call_tool(params).await?)?)
    }
}

/// The last 2 KB a stdio server wrote to stderr, read until it closes.
async fn tail(mut r: impl AsyncRead + Unpin) -> String {
    let (mut buf, mut out) = ([0u8; 1024], vec![]);
    while let Ok(n @ 1..) = r.read(&mut buf).await {
        out.extend_from_slice(&buf[..n]);
        out.drain(..out.len().saturating_sub(2048));
    }
    String::from_utf8_lossy(&out).trim().to_string()
}

/// `${VAR}` replaced with the environment variable.
fn expand(s: &str) -> Result<String> {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find('}').ok_or_else(|| anyhow!("unclosed ${{"))?;
        let var = &after[..end];
        out.push_str(&std::env::var(var).map_err(|_| anyhow!("${{{var}}} is not set"))?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `mcp__server__tool` with what the API allows: `[A-Za-z0-9_-]`, 64 chars.
fn tool_name(server: &str, tool: &ToolName) -> ToolName {
    let mut name: String = format!("mcp__{server}__{tool}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    name.truncate(64);
    ToolName::new(name)
}

struct McpTool {
    conn: Arc<Conn>,
    /// The tool's name on the server.
    remote: ToolName,
    spec: ToolSpec,
    /// rho added the `description` input; it titles the card and is not
    /// sent to the server. False when the tool has its own `description`.
    titled: bool,
}

impl McpTool {
    fn new(server: &str, conn: &Arc<Conn>, tool: &Value) -> Option<Self> {
        let remote = ToolName::new(tool["name"].as_str()?);
        let mut input_schema = tool
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"}));
        let titled = add_description(&mut input_schema);
        Some(Self {
            spec: ToolSpec {
                name: tool_name(server, &remote),
                description: tool["description"].as_str().unwrap_or_default().into(),
                input_schema,
            },
            conn: conn.clone(),
            remote,
            titled,
        })
    }
}

impl Tool for McpTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn run(&self, mut input: Value, ctx: &Context) -> Result<ToolOutput> {
        if self.titled
            && let Some(input) = input.as_object_mut()
        {
            input.remove("description");
        }
        Ok(to_output(&self.conn.call(ctx, &self.remote, input).await?))
    }

    fn titled(&self) -> bool {
        self.titled
    }
}

/// Adds a required `description` input (ADR 0044) unless the schema has
/// one; returns whether it did.
fn add_description(schema: &mut Value) -> bool {
    let Some(schema) = schema.as_object_mut() else {
        return false;
    };
    let properties = schema.entry("properties").or_insert_with(|| json!({}));
    let Some(properties) = properties.as_object_mut() else {
        return false;
    };
    if properties.contains_key("description") {
        return false;
    }
    properties.insert(
        "description".into(),
        json!({"type": "string", "description": "what this call is for, at most 10 words; shown to the user as its title"}),
    );
    let required = schema.entry("required").or_insert_with(|| json!([]));
    if let Some(required) = required.as_array_mut() {
        required.push("description".into());
    }
    true
}

/// A `tools/call` result: text and text resources as output, valid images
/// as images.
fn to_output(result: &Value) -> ToolOutput {
    let (mut text, mut images) = (vec![], vec![]);
    for item in result["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("text") => text.push(item["text"].as_str().unwrap_or_default().to_string()),
            Some("resource") => {
                if let Some(t) = item["resource"]["text"].as_str() {
                    text.push(t.to_string());
                }
            }
            Some("image") => {
                let mut source = ImageSource::Base64 {
                    media_type: item["mimeType"].as_str().unwrap_or_default().into(),
                    data: item["data"].as_str().unwrap_or_default().into(),
                };
                match source.fit() {
                    Ok(()) => images.push(source),
                    Err(e) => text.push(format!("[image left out: {e:#}]")),
                }
            }
            _ => {}
        }
    }
    if text.is_empty()
        && let Some(s) = result.get("structuredContent")
    {
        text.push(s.to_string());
    }
    let output = if text.is_empty() && images.is_empty() {
        "(no output)".into()
    } else {
        truncate(text.join("\n"))
    };
    ToolOutput {
        output,
        is_error: result["isError"].as_bool().unwrap_or(false),
        images,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::agent::{Agent, Session};
    use crate::engine::extension::NoFrontend;
    use crate::provider::{Content, Event, ModelSpec, Provider, Request, StopReason};
    use crate::store::SessionId;
    use axum::http::{HeaderMap as Headers, StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use futures::stream::{self, BoxStream, StreamExt};

    #[test]
    fn expands_env_vars() {
        // SAFETY: tests in this module do not read the variable concurrently.
        unsafe { std::env::set_var("RHO_MCP_TEST_TOKEN", "abc") };
        assert_eq!(
            expand("Bearer ${RHO_MCP_TEST_TOKEN}!").unwrap(),
            "Bearer abc!"
        );
        assert_eq!(expand("plain").unwrap(), "plain");
        assert!(expand("${RHO_MCP_UNSET_VAR}").is_err());
        assert!(expand("${OPEN").is_err());
    }

    #[test]
    fn cleans_tool_names() {
        let name = |s: &str, t: &str| tool_name(s, &ToolName::new(t));
        assert_eq!(
            name("git hub", "get.issue").as_str(),
            "mcp__git_hub__get_issue"
        );
        assert_eq!(name("s", &"x".repeat(100)).as_str().len(), 64);
    }

    #[test]
    fn adds_a_description_input() {
        let mut schema = json!({"type": "object", "required": ["a"]});
        assert!(add_description(&mut schema));
        assert_eq!(schema["required"], json!(["a", "description"]));
        assert_eq!(schema["properties"]["description"]["type"], "string");

        let mut own = json!({"type": "object", "properties": {"description": {"type": "string"}}});
        let before = own.clone();
        assert!(!add_description(&mut own));
        assert_eq!(own, before);
    }

    #[test]
    fn maps_results() {
        let out = to_output(&json!({"content": [
            {"type": "text", "text": "a"},
            {"type": "resource", "resource": {"uri": "x", "text": "b"}},
            {"type": "image", "mimeType": "image/bmp", "data": "AAAA"},
        ], "isError": true}));
        assert!(out.is_error);
        assert!(
            out.output.starts_with("a\nb\n[image left out"),
            "{}",
            out.output
        );
        assert_eq!(
            to_output(&json!({"content": [], "structuredContent": {"n": 1}})).output,
            r#"{"n":1}"#
        );
    }

    #[test]
    fn parses_add_arguments() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().canonicalize().unwrap();
        std::fs::create_dir(cwd.join("sub")).unwrap();
        let parse = |args: &str| parse_add(args, &cwd).unwrap();

        let (target, name, config) = parse("gh https://example.com/mcp");
        assert_eq!((target, name.as_str()), (Target::Session, "gh"));
        assert_eq!(
            config,
            json!({"type": "http", "url": "https://example.com/mcp"})
        );

        let (target, _, config) = parse("--project pw -- npx -y '@playwright/mcp' --headless");
        assert_eq!(target, Target::Project);
        assert_eq!(
            config,
            json!({"command": "npx", "args": ["-y", "@playwright/mcp", "--headless"]})
        );

        let (target, _, config) = parse(r#"--dir=sub x {"command": "a", "env": {"K": "v"}}"#);
        assert_eq!(target, Target::Dir(cwd.join("sub")));
        assert_eq!(config["env"]["K"], "v");
        assert_eq!(parse("--dir x cmd").0, Target::Dir(cwd.clone()));

        for bad in [
            "",
            "name",
            "--dir=missing x cmd",
            "x 'open",
            "--force x cmd",
            "x {",
        ] {
            assert!(parse_add(bad, &cwd).is_err(), "{bad}");
        }
    }

    /// A mock MCP server: answers with SSE when the path is `/sse`, forgets
    /// its session once on the second tool call.
    async fn mock(
        axum::extract::Path(mode): axum::extract::Path<String>,
        axum::extract::State(calls): axum::extract::State<Arc<Mutex<Vec<String>>>>,
        headers: Headers,
        axum::Json(msg): axum::Json<Value>,
    ) -> Response {
        let method = msg["method"].as_str().unwrap_or_default().to_string();
        let session = headers
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_string();
        let expired = {
            let mut calls = calls.lock().unwrap();
            calls.push(format!("{mode} {method} {session}"));
            method == "tools/call" && calls.iter().filter(|c| c.contains("tools/call")).count() == 2
        };
        if expired {
            return StatusCode::NOT_FOUND.into_response();
        }
        let result = match method.as_str() {
            "initialize" => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock", "version": "1"},
            }),
            m if m.starts_with("notifications/") => return StatusCode::ACCEPTED.into_response(),
            "tools/list" if msg["params"]["cursor"].is_null() => json!({
                "tools": [{"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}}],
                "nextCursor": "2",
            }),
            "tools/list" => json!({"tools": [{"name": "fail", "inputSchema": {"type": "object"}}]}),
            "tools/call" => json!({
                "content": [{"type": "text", "text": msg["params"]["arguments"].to_string()}],
                "isError": msg["params"]["name"] == "fail",
            }),
            _ => return StatusCode::BAD_REQUEST.into_response(),
        };
        let reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": result}).to_string();
        let session = [("mcp-session-id", "s1")];
        if mode == "sse" {
            let body = format!("event: message\ndata: {reply}\n\n");
            (session, [(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
        } else {
            (session, [(header::CONTENT_TYPE, "application/json")], reply).into_response()
        }
    }

    #[tokio::test]
    async fn lists_and_calls_tools_over_http() {
        let calls = Arc::new(Mutex::new(vec![]));
        let app = axum::Router::new()
            .route(
                "/{mode}",
                axum::routing::post(mock)
                    .get(async || StatusCode::METHOD_NOT_ALLOWED)
                    .delete(async || StatusCode::OK),
            )
            .with_state(calls.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let dir = tempfile::tempdir().unwrap();
        let config = json!({KEY: {
            "json": {"type": "http", "url": format!("{base}/json")},
            "sse": {"type": "http", "url": format!("{base}/sse")},
            "old": {"type": "sse", "url": format!("{base}/old")},
        }});
        let d = dir.path().join(crate::config::DIR);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("mcp.json"), config.to_string()).unwrap();
        let mcp = Mcp::load(dir.path());

        let ctx = Context::new(
            SessionId::new("s"),
            "/tmp",
            Arc::new(NoFrontend),
            Default::default(),
        );
        let mut setup = SessionSetup {
            ctx: ctx.clone(),
            tools: vec![],
            system: String::new(),
            commands: vec![],
            resumed: false,
            profiles: vec![],
            features: vec![],
        };
        mcp.session_start(&mut setup).await;
        let names: Vec<_> = setup
            .tools
            .iter()
            .map(|t| t.spec().name.to_string())
            .collect();
        assert_eq!(
            names,
            [
                "mcp__json__echo",
                "mcp__json__fail",
                "mcp__sse__echo",
                "mcp__sse__fail"
            ]
        );
        let list = mcp.list(&ctx).await;
        assert!(
            list.contains("old (sse, config.d): failed: type \"sse\""),
            "{list}"
        );

        for tool in &setup.tools[2..] {
            assert!(tool.titled());
            let input = json!({"text": "hi", "description": "say hi"});
            let out = tool.run(input, &ctx).await.unwrap();
            assert_eq!(out.output, r#"{"text":"hi"}"#);
            assert_eq!(out.is_error, tool.spec().name.as_str().ends_with("fail"));
        }
        let calls = calls.lock().unwrap();
        let sse: Vec<_> = calls.iter().filter(|c| c.starts_with("sse")).collect();
        // The second call got a 404: rmcp started a new MCP session and sent
        // it again (the server had not run it).
        assert_eq!(
            sse[4..],
            [
                "sse tools/call s1",
                "sse tools/call s1",
                "sse initialize -",
                "sse notifications/initialized s1",
                "sse tools/call s1"
            ]
        );
    }

    struct Echo;

    impl Provider for Echo {
        fn stream(&self, _: Request, _: &dyn Fn(&mut Value)) -> BoxStream<'static, Result<Event>> {
            let events = [
                Event::TextDelta("ok".into()),
                Event::Done(StopReason::EndTurn),
            ];
            stream::iter(events.map(Ok)).boxed()
        }
    }

    /// A stdio MCP server with one tool, `pwd`.
    const SERVER: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"t","version":"1"}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"pwd","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$(pwd)" ;;
  esac
done
"#;

    fn mcp_tools(s: &Session) -> Vec<String> {
        let mut names: Vec<_> = s
            .tools()
            .map(|(n, _)| n.to_string())
            .filter(|n| n.starts_with("mcp__"))
            .collect();
        names.sort();
        names
    }

    async fn pwd(s: &Session, server: &str) -> String {
        let name = format!("mcp__{server}__pwd");
        let (_, tool) = s.tools().find(|(n, _)| n.as_str() == name).unwrap();
        let out = tool.run(json!({"description": "x"}), &s.ctx).await;
        out.unwrap().output
    }

    #[tokio::test]
    async fn servers_for_the_session_directory_and_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let work = root.join("work");
        // In the cwd: the sandbox allows it.
        let script = work.join("server.sh");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(&script, SERVER).unwrap();
        let mcp = Arc::new(Mcp {
            config: Ok(BTreeMap::new()),
            http: Mutex::default(),
            tools: Mutex::default(),
        });
        let mut agent = Agent::new(Arc::new(Echo), ModelSpec::new("test", "m"));
        let db = root.join("sessions.db");
        agent.sessions_db = Some(Arc::new(move |_| db.clone()));
        agent.extensions.push(mcp.clone());
        let start = async |id: &str| {
            agent
                .start_session(SessionId::new(id), &work, vec![], Arc::new(NoFrontend))
                .await
                .unwrap()
        };
        let run = async |s: &mut Session| {
            agent.run(s, vec![Content::text("hi")]).await.unwrap();
        };
        let command = async |s: &Session, name: &CommandName, args: String| {
            mcp.command(&s.ctx, name, &args).await.unwrap()
        };
        let sh = script.display();

        let mut a = start("a").await;
        let reply = command(&a, &ADD, format!("one sh {sh}")).await;
        assert_eq!(reply, "Added one for the session, with 1 tools.");
        run(&mut a).await;
        assert_eq!(mcp_tools(&a), ["mcp__one__pwd"]);
        assert_eq!(pwd(&a, "one").await, work.display().to_string());

        // Sessions in the directory have it from the start; the cached
        // tool list starts the server on the first call.
        command(&a, &ADD, format!("--dir two sh {sh}")).await;
        let mut b = start("b").await;
        assert_eq!(mcp_tools(&b), ["mcp__two__pwd"]);
        assert_eq!(pwd(&b, "two").await, work.display().to_string());

        let reply = command(&a, &ADD, format!("--project three sh {sh}")).await;
        assert!(reply.contains("no project"), "{reply}");
        a.ctx.set_project(Some("p".into()));
        command(&a, &ADD, format!("--project three sh {sh}")).await;
        b.ctx.set_project(Some("p".into()));
        run(&mut b).await;
        assert_eq!(mcp_tools(&b), ["mcp__three__pwd", "mcp__two__pwd"]);

        // The session's own server wins over the directory's.
        let reply = command(&b, &ADD, format!("two sh {sh}")).await;
        assert_eq!(reply, "Added two for the session, with 1 tools.");
        let list = command(&b, &LIST, String::new()).await;
        assert!(list.contains("two (stdio, session): 1 tools"), "{list}");
        let reply = command(&b, &REMOVE, "two".into()).await;
        let dir = format!("directory {}", work.display());
        assert_eq!(
            reply,
            format!("Removed two from the session. The one from the {dir} is used now.")
        );
        let reply = command(&b, &REMOVE, "two".into()).await;
        assert_eq!(reply, format!("Removed two from the {dir}."));
        b.ctx.set_project(Some("q".into()));
        run(&mut b).await;
        assert!(mcp_tools(&b).is_empty(), "{:?}", mcp_tools(&b));
        let reply = command(&b, &REMOVE, "two".into()).await;
        assert_eq!(reply, "there is no MCP server two");
    }

    #[tokio::test]
    async fn feature_servers_load_while_the_feature_is_on() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().canonicalize().unwrap();
        let script = work.join("server.sh");
        std::fs::write(&script, SERVER).unwrap();
        let mcp = Arc::new(Mcp {
            config: Ok(BTreeMap::new()),
            http: Mutex::default(),
            tools: Mutex::default(),
        });
        let mut agent = Agent::new(Arc::new(Echo), ModelSpec::new("test", "m"));
        agent.extensions.push(mcp.clone());
        let id = FeatureId::new("work");
        agent.features = vec![crate::engine::feature::Feature {
            id: id.clone(),
            description: String::new(),
            enabled: false,
            read: vec![],
            read_write: vec![],
            tools: vec![],
            instructions: None,
            mcps: BTreeMap::from([("four".into(), json!({"command": "sh", "args": [script]}))]),
            skills: vec![],
        }];
        let mut s = agent
            .start_session(SessionId::new("s"), &work, vec![], Arc::new(NoFrontend))
            .await
            .unwrap();
        agent.run(&mut s, vec![Content::text("hi")]).await.unwrap();
        assert!(mcp_tools(&s).is_empty());

        // Turned on by a tool call: loaded right after it.
        s.ctx.set_feature(&id, true).unwrap();
        let call = ToolCall {
            id: crate::provider::ToolCallId::new("c"),
            name: ToolName::new("RequestFeature"),
            input: json!({}),
        };
        mcp.tool_result(&s.ctx, &call, &mut ToolOutput::default())
            .await;
        let list = mcp.list(&s.ctx).await;
        assert_eq!(list, "four (stdio, feature work): 1 tools");
        let reply = mcp.remove(&s.ctx, "four").await.unwrap_err().to_string();
        assert!(reply.contains("/disable work"), "{reply}");
        agent.run(&mut s, vec![Content::text("hi")]).await.unwrap();
        assert_eq!(mcp_tools(&s), ["mcp__four__pwd"]);

        s.ctx.set_feature(&id, false).unwrap();
        agent.run(&mut s, vec![Content::text("hi")]).await.unwrap();
        assert!(mcp_tools(&s).is_empty());
    }
}
