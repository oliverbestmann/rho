//! Extension API: hooks into the agent loop, plus the `Context` handle that hooks
//! and tools use to talk to the session (send messages, ask the user, call a
//! model).
//!
//! Modeled on pi's extension events; see `docs` in the README for the mapping.

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use futures::StreamExt;
pub use futures::future::BoxFuture;
use serde_json::Value;

use crate::engine::agent::AgentEvent;
use crate::engine::feature::{Feature, FeatureId, Reason, decide};
pub use crate::engine::form::{
    Answers, Choice, ChoiceValue, Field, FieldKey, FieldKind, Form, FormReply,
};
pub use crate::engine::profile::{Profile, ProfileId};
use crate::engine::sandbox::{Access, Policy};
use crate::engine::tools::DynTool;
pub use crate::provider::NoteType;
use crate::provider::{
    Content, Event, Message, ModelSpec, Provider, Registry, Request, StopReason, Thinking,
    ToolCallId, ToolName, Usage,
};
use crate::store::{SessionId, Store};

/// The stored paths of `Context::grant_read_saved`.
const SAVED_GRANTS: &str = "sandbox.read";

/// What a session runs with and has used so far, see `Context::session_info`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    /// `None` for a `Context` outside an agent session.
    pub model: Option<ModelSpec>,
    /// For `/compact` with a cold cache (`compact` in the `models` config,
    /// `RHO_COMPACT_MODEL`); `None` if the session model compacts.
    pub compact_model: Option<ModelSpec>,
    pub context_window: u64,
    pub thinking: Thinking,
    /// The current profile's id.
    pub profile: ProfileId,
    /// Usage of the latest request.
    pub last_usage: Usage,
    /// Usage of all requests so far.
    pub usage: Usage,
    /// USD so far, 0 if the price is unknown.
    pub cost: f64,
    /// Model requests so far.
    pub requests: u32,
}

impl SessionInfo {
    /// Context in use: the latest prompt plus its output.
    pub fn context_used(&self) -> u64 {
        self.last_usage.prompt() + self.last_usage.output
    }

    /// For cheap one-off calls (`Context::complete`): the compaction model,
    /// else the session model.
    pub fn cheap_model(&self) -> Option<&ModelSpec> {
        self.compact_model.as_ref().or(self.model.as_ref())
    }
}

/// Hooks into the agent loop. Every method is optional; implement them with
/// `async fn`.
///
/// Hooks run in registration order. Extensions handle their own errors (for
/// example by `ctx.notify(..)`); a hook cannot fail the turn.
pub trait Extension: Send + Sync {
    /// A session was created: register tools, add to the system prompt.
    fn session_start(&self, _session: &mut SessionSetup) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// Set what comes from the config: profiles, features and their part
    /// of the system prompt. Runs after `session_start`, and again before a
    /// run when the config changed (ADR 0091), so it must not have other
    /// effects.
    fn configure(&self, _setup: &mut ConfigSetup) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// The session is being dropped: clean up (kill background work).
    fn session_end(&self, _ctx: &Context) {}

    /// A user prompt (or a triggered message) is about to start a run.
    fn before_prompt(
        &self,
        _ctx: &Context,
        _prompt: &mut PromptSetup,
    ) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// Last chance to edit a model request (context pruning, extra params).
    fn before_request(
        &self,
        _ctx: &Context,
        _request: &mut Request,
    ) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// Mask secrets in a text that enters the history or the store without
    /// `before_prompt` or `tool_result`: messages, streamed tool output.
    fn mask(&self, _text: &mut String) {}

    /// The JSON body of a model request, right before it is posted. Runs for
    /// every request: the agent loop, compaction and `Context::complete`.
    fn before_send(&self, _ctx: &Context, _body: &mut Value) {}

    /// The model wants to call a tool. Can change the input or block it; the
    /// block reason is returned to the model as a tool error.
    fn tool_call(
        &self,
        _ctx: &Context,
        _call: &mut ToolCall,
    ) -> impl Future<Output = Decision> + Send {
        async { Decision::Allow }
    }

    /// A tool finished (or was blocked). Can rewrite the result.
    fn tool_result(
        &self,
        _ctx: &Context,
        _call: &ToolCall,
        _result: &mut ToolOutput,
    ) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// One model request and its tool calls are done.
    fn turn_end(&self, _ctx: &Context, _turn: &TurnEnd<'_>) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// A run (a prompt or triggered message, until the model stops) ended,
    /// after its turn report. Not called when the run is cancelled.
    fn run_end(&self, _ctx: &Context, _run: &RunEnd) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// A new epoch started: the history is now the compaction `summary`, or
    /// empty after `/clear` (`None`). Messages the model saw are gone.
    fn compacted(&self, _ctx: &Context, _summary: Option<&str>) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// The model stopped. Return a message to continue the run with it
    /// (e.g. failing test output), or `None` to let the run end.
    fn before_settle(
        &self,
        _ctx: &Context,
        _settle: &Settle<'_>,
    ) -> impl Future<Output = Option<String>> + Send {
        async { None }
    }

    /// The user ran `/name args` for a command this extension added to
    /// `SessionSetup::commands`. Return the reply shown to the user, or
    /// `None` if the command is not this extension's. Not sent to the model.
    fn command(
        &self,
        _ctx: &Context,
        _name: &CommandName,
        _args: &str,
    ) -> impl Future<Output = Option<String>> + Send {
        async { None }
    }

    /// The user ran `/redact phrase`: remove the phrase from the extension's
    /// own stores. Return a line for the summary, `None` if it has none.
    fn redact(&self, _ctx: &Context, _phrase: &str) -> impl Future<Output = Option<String>> + Send {
        async { None }
    }
}

/// Object-safe form of [`Extension`], implemented for every extension.
/// `async fn` traits cannot be `dyn` (yet), so this boxes the futures.
/// Remove it once async fn in dyn traits is stable.
pub trait DynExtension: Send + Sync {
    fn session_start<'a>(&'a self, session: &'a mut SessionSetup) -> BoxFuture<'a, ()>;
    fn configure<'a>(&'a self, setup: &'a mut ConfigSetup) -> BoxFuture<'a, ()>;
    fn session_end(&self, ctx: &Context);
    fn before_prompt<'a>(
        &'a self,
        ctx: &'a Context,
        prompt: &'a mut PromptSetup,
    ) -> BoxFuture<'a, ()>;
    fn before_request<'a>(
        &'a self,
        ctx: &'a Context,
        request: &'a mut Request,
    ) -> BoxFuture<'a, ()>;
    fn mask(&self, text: &mut String);
    fn before_send(&self, ctx: &Context, body: &mut Value);
    fn tool_call<'a>(&'a self, ctx: &'a Context, call: &'a mut ToolCall)
    -> BoxFuture<'a, Decision>;
    fn tool_result<'a>(
        &'a self,
        ctx: &'a Context,
        call: &'a ToolCall,
        result: &'a mut ToolOutput,
    ) -> BoxFuture<'a, ()>;
    fn turn_end<'a>(&'a self, ctx: &'a Context, turn: &'a TurnEnd<'_>) -> BoxFuture<'a, ()>;
    fn run_end<'a>(&'a self, ctx: &'a Context, run: &'a RunEnd) -> BoxFuture<'a, ()>;
    fn compacted<'a>(&'a self, ctx: &'a Context, summary: Option<&'a str>) -> BoxFuture<'a, ()>;
    fn before_settle<'a>(
        &'a self,
        ctx: &'a Context,
        settle: &'a Settle<'_>,
    ) -> BoxFuture<'a, Option<String>>;
    fn command<'a>(
        &'a self,
        ctx: &'a Context,
        name: &'a CommandName,
        args: &'a str,
    ) -> BoxFuture<'a, Option<String>>;
    fn redact<'a>(&'a self, ctx: &'a Context, phrase: &'a str) -> BoxFuture<'a, Option<String>>;
}

impl<T: Extension> DynExtension for T {
    fn session_start<'a>(&'a self, session: &'a mut SessionSetup) -> BoxFuture<'a, ()> {
        Box::pin(Extension::session_start(self, session))
    }
    fn configure<'a>(&'a self, setup: &'a mut ConfigSetup) -> BoxFuture<'a, ()> {
        Box::pin(Extension::configure(self, setup))
    }
    fn session_end(&self, ctx: &Context) {
        Extension::session_end(self, ctx)
    }
    fn before_prompt<'a>(
        &'a self,
        ctx: &'a Context,
        prompt: &'a mut PromptSetup,
    ) -> BoxFuture<'a, ()> {
        Box::pin(Extension::before_prompt(self, ctx, prompt))
    }
    fn before_request<'a>(
        &'a self,
        ctx: &'a Context,
        request: &'a mut Request,
    ) -> BoxFuture<'a, ()> {
        Box::pin(Extension::before_request(self, ctx, request))
    }
    fn mask(&self, text: &mut String) {
        Extension::mask(self, text)
    }
    fn before_send(&self, ctx: &Context, body: &mut Value) {
        Extension::before_send(self, ctx, body)
    }
    fn tool_call<'a>(
        &'a self,
        ctx: &'a Context,
        call: &'a mut ToolCall,
    ) -> BoxFuture<'a, Decision> {
        Box::pin(Extension::tool_call(self, ctx, call))
    }
    fn tool_result<'a>(
        &'a self,
        ctx: &'a Context,
        call: &'a ToolCall,
        result: &'a mut ToolOutput,
    ) -> BoxFuture<'a, ()> {
        Box::pin(Extension::tool_result(self, ctx, call, result))
    }
    fn turn_end<'a>(&'a self, ctx: &'a Context, turn: &'a TurnEnd<'_>) -> BoxFuture<'a, ()> {
        Box::pin(Extension::turn_end(self, ctx, turn))
    }
    fn run_end<'a>(&'a self, ctx: &'a Context, run: &'a RunEnd) -> BoxFuture<'a, ()> {
        Box::pin(Extension::run_end(self, ctx, run))
    }
    fn compacted<'a>(&'a self, ctx: &'a Context, summary: Option<&'a str>) -> BoxFuture<'a, ()> {
        Box::pin(Extension::compacted(self, ctx, summary))
    }
    fn before_settle<'a>(
        &'a self,
        ctx: &'a Context,
        settle: &'a Settle<'_>,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(Extension::before_settle(self, ctx, settle))
    }
    fn command<'a>(
        &'a self,
        ctx: &'a Context,
        name: &'a CommandName,
        args: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(Extension::command(self, ctx, name, args))
    }
    fn redact<'a>(&'a self, ctx: &'a Context, phrase: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(Extension::redact(self, ctx, phrase))
    }
}

pub struct SessionSetup {
    pub ctx: Context,
    /// Starts with the agent's tools. The system prompt is built after
    /// `session_start`, so tools added here are listed in it too.
    pub tools: Vec<Arc<dyn DynTool>>,
    /// Appended to the system prompt (after `<cwd>`); starts empty.
    pub system: String,
    /// Slash commands to offer the user; handled by `Extension::command`.
    pub commands: Vec<SlashCommand>,
    /// The session continues a stored one (ACP `session/load` or
    /// `session/resume`); its history is in `ctx.store()`.
    pub resumed: bool,
}

/// What `Extension::configure` sets.
pub struct ConfigSetup {
    pub ctx: Context,
    /// The merged config; `None` for an agent without a config dir.
    pub config: Option<Arc<Value>>,
    /// Profiles the user can switch between; starts with `Profile::write`
    /// and `Profile::read_only`.
    pub profiles: Vec<Profile>,
    /// Features the user can turn on and off; starts with the `features` config.
    pub features: Vec<Feature>,
    /// Appended to the system prompt after the `session_start` text;
    /// starts empty.
    pub system: String,
}

/// MCP servers the ACP client sent with `session/new`, `session/load` or
/// `session/resume`: name -> server in the format of the `mcps` config.
/// The ACP layer sets it in `Context::state` after the session started;
/// the `Mcp` extension reads it.
#[derive(Default)]
pub struct ClientMcpServers(pub Mutex<serde_json::Map<String, Value>>);

crate::id_type! {
    /// A slash command's name without the slash, e.g. `grant-read`.
    pub CommandName
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlashCommand {
    pub name: CommandName,
    pub description: String,
    /// Shown as a placeholder for the arguments; `None` takes no arguments.
    pub hint: Option<String>,
}

pub struct PromptSetup {
    pub content: Vec<Content>,
    /// System prompt for this run only. Changing it per run breaks caching.
    pub system: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: ToolCallId,
    pub name: ToolName,
    pub input: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Allow,
    Block(String),
}

/// What a tool returns (and what `tool_result` hooks can rewrite).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolOutput {
    /// Sent to the model.
    pub output: String,
    pub is_error: bool,
    /// Images for the model, sent with `output`, and shown to the user.
    pub images: Vec<crate::provider::ImageSource>,
    /// Images only for the user, never sent to the model.
    pub shown: Vec<crate::provider::ImageSource>,
    /// The images need detail: they are scaled to `ImageSource::LARGE_SIDE`
    /// instead of `MAX_SIDE`, for up to three times the tokens.
    pub large_images: bool,
    /// A file change to show the user (ACP diff); not sent to the model.
    pub diff: Option<Diff>,
}

impl ToolOutput {
    /// Scales the images down; fails if a provider would still reject one.
    pub(crate) fn fit_images(&mut self) -> Result<()> {
        use crate::provider::ImageSource;
        let max = if self.large_images {
            ImageSource::LARGE_SIDE
        } else {
            ImageSource::MAX_SIDE
        };
        self.images
            .iter_mut()
            .chain(&mut self.shown)
            .try_for_each(|i| i.fit_to(max))
    }
}

impl From<String> for ToolOutput {
    fn from(output: String) -> Self {
        Self {
            output,
            ..Default::default()
        }
    }
}

impl From<&str> for ToolOutput {
    fn from(output: &str) -> Self {
        output.to_string().into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diff {
    /// Absolute.
    pub path: PathBuf,
    pub old: String,
    pub new: String,
}

pub struct TurnEnd<'a> {
    pub assistant: &'a [Content],
    pub tool_results: &'a [Content],
    pub usage: Usage,
}

pub struct RunEnd {
    /// `None` if the run failed.
    pub stop: Option<StopReason>,
    /// `Context::session_info` when the run started.
    pub before: SessionInfo,
}

pub struct Settle<'a> {
    pub stop: StopReason,
    pub history: &'a [Message],
    /// Names of the tools that ran during this run.
    pub tools_called: &'a [ToolName],
}

/// Output a terminal card shows of one call (and the store keeps), so a
/// flood does not swamp the client; the model's copy is cut separately.
pub(crate) const STREAM_CAP: usize = 1024 * 1024;
/// Ends output cut at `STREAM_CAP`.
pub(crate) const STREAM_CUT: &str = "\n[more output not shown]\n";

/// `text` in red for a terminal, as stderr is shown.
pub(crate) fn red(text: &str) -> String {
    format!("\x1b[31m{text}\x1b[0m")
}

/// The user-facing side of a session (CLI printer, ACP connection).
pub trait Frontend: Send + Sync {
    fn event(&self, event: AgentEvent<'_>);

    /// Ask the user to approve something. Without a UI this is `false`.
    fn confirm<'a>(
        &'a self,
        _tool_call_id: Option<&'a ToolCallId>,
        _title: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    /// `confirm` with the labels of the two answers.
    fn confirm_with<'a>(
        &'a self,
        tool_call_id: Option<&'a ToolCallId>,
        title: &'a str,
        _allow: &'a str,
        _reject: &'a str,
    ) -> BoxFuture<'a, bool> {
        self.confirm(tool_call_id, title)
    }

    /// Ask the user to pick one of the `allow` answers or `reject`; the
    /// index of the picked answer, `None` for `reject`. By default only
    /// the first answer is offered.
    fn choose<'a>(
        &'a self,
        tool_call_id: Option<&'a ToolCallId>,
        title: &'a str,
        allow: &'a [&'a str],
        reject: &'a str,
    ) -> BoxFuture<'a, Option<usize>> {
        Box::pin(async move {
            (self
                .confirm_with(tool_call_id, title, allow[0], reject)
                .await)
                .then_some(0)
        })
    }

    /// Ask the user to fill in a form. Without a UI this is `Unsupported`.
    fn ask<'a>(&'a self, _form: &'a Form) -> BoxFuture<'a, FormReply> {
        Box::pin(async { FormReply::Unsupported })
    }

    /// The history was compacted; what follows is a new epoch.
    fn compacted(&self) {}

    /// The session's background tasks now; sent again on every change.
    fn tasks(&self, _tasks: &[RunningTask]) {}
}

/// A command that runs in the background (`BackgroundTask`), for the user.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RunningTask {
    pub id: String,
    /// The call's description, else the command.
    pub title: String,
    /// Milliseconds since the Unix epoch.
    pub started: u64,
    /// The session of a sub agent in the background (ADR 0095).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The last output line; only when asked for, it changes too often to send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

/// A frontend that shows nothing and approves nothing.
pub struct NoFrontend;

impl Frontend for NoFrontend {
    fn event(&self, _event: AgentEvent<'_>) {}
}

/// Session handle for hooks and tools. Cheap to clone; keep it to send
/// messages later (e.g. from a background task).
#[derive(Clone)]
pub struct Context(Arc<Inner>);

struct Inner {
    session_id: SessionId,
    cwd: PathBuf,
    frontend: Arc<dyn Frontend>,
    /// Changes with the `models` config, see `Agent::run`.
    registry: Mutex<Registry>,
    /// Messages for the model: (content, trigger_turn).
    inbox: Mutex<Vec<(Vec<Content>, bool)>>,
    /// Set by `Context::stop`, read by the agent loop.
    stop: Mutex<Option<String>>,
    /// Set by the `Compact` tool (its focus and verbatim text), read by the agent loop.
    compact: Mutex<Option<(String, String)>>,
    /// Set by `Context::request_clear`, read after an extension's command.
    clear: AtomicBool,
    wake: tokio::sync::Notify,
    /// What `Bash` may touch; `None` runs commands unsandboxed.
    sandbox: Mutex<Option<Policy>>,
    /// Where the session is saved; unset if it is not.
    store: OnceLock<Store>,
    title: Mutex<Option<String>>,
    /// The project the session belongs to (ADR 0078).
    project: Mutex<Option<String>>,
    /// The available profiles and the index of the current one.
    profiles: Mutex<(Vec<Profile>, usize)>,
    features: Mutex<Features>,
    /// Kept up to date by the agent loop; `profile` is filled in on read.
    info: Mutex<SessionInfo>,
    /// Their `before_send` hooks run in `Context::stream`.
    extensions: OnceLock<Vec<Arc<dyn DynExtension>>>,
    /// Extension state by type, see `Context::state`.
    states: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    /// Extension values saved with the session, see `Context::stored`.
    stored: Mutex<serde_json::Map<String, Value>>,
    /// The tool call that runs now and what it streamed so far (stderr in
    /// red, up to `STREAM_CAP`), for `Context::stream_output`.
    tool_call: Mutex<Option<(ToolCallId, String)>>,
    /// Notices not in the history yet, as `Content::UserNote`; `None`
    /// until the session is set up, so setup notices are not saved again
    /// on every resume.
    notes: Mutex<Option<Vec<Content>>>,
    /// Live `KeepAlive` guards.
    alive: AtomicUsize,
    /// Tools to add (`Ok`) or remove (`Err`), in order, see `add_tools`.
    tool_changes: Mutex<Vec<ToolChange>>,
}

#[derive(Default)]
struct Features {
    /// The available features.
    all: Vec<Feature>,
    /// The ids of those that are on, in `all`'s order.
    active: Vec<FeatureId>,
    /// The entries of the session's project: on or off by id.
    project: BTreeMap<FeatureId, bool>,
}

/// A queued change of the session's tools: a tool to add, or the name of
/// one to remove.
pub(crate) type ToolChange = std::result::Result<Arc<dyn DynTool>, ToolName>;

/// Keeps the session loaded while it lives, see `Context::keep_alive`.
pub struct KeepAlive(Context);

impl Drop for KeepAlive {
    fn drop(&mut self) {
        self.0.0.alive.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Context {
    pub fn new(
        session_id: SessionId,
        cwd: impl Into<PathBuf>,
        frontend: Arc<dyn Frontend>,
        registry: Registry,
    ) -> Self {
        let cwd = cwd.into();
        Self(Arc::new(Inner {
            session_id,
            sandbox: Mutex::new(Some(Policy::base(std::slice::from_ref(&cwd)))),
            cwd,
            frontend,
            registry: Mutex::new(registry),
            inbox: Mutex::default(),
            stop: Mutex::default(),
            compact: Mutex::default(),
            clear: AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
            store: OnceLock::new(),
            title: Mutex::default(),
            project: Mutex::default(),
            profiles: Mutex::new((vec![Profile::write()], 0)),
            features: Mutex::default(),
            info: Mutex::default(),
            extensions: OnceLock::new(),
            states: Mutex::default(),
            stored: Mutex::default(),
            tool_call: Mutex::default(),
            notes: Mutex::default(),
            alive: AtomicUsize::new(0),
            tool_changes: Mutex::default(),
        }))
    }

    /// Adds tools to the running session, from its next model request on;
    /// a tool replaces one with the same name. The tool list changes, so
    /// that request starts with a cold prompt cache. The `<tools>` list in
    /// the system prompt stays as it is.
    pub fn add_tools(&self, tools: impl IntoIterator<Item = Arc<dyn DynTool>>) {
        let mut changes = self.0.tool_changes.lock().unwrap();
        changes.extend(tools.into_iter().map(Ok));
    }

    /// Removes tools from the running session, like `add_tools`.
    pub fn remove_tools(&self, names: impl IntoIterator<Item = ToolName>) {
        let mut changes = self.0.tool_changes.lock().unwrap();
        changes.extend(names.into_iter().map(Err));
    }

    pub(crate) fn take_tool_changes(&self) -> Vec<ToolChange> {
        std::mem::take(&mut *self.0.tool_changes.lock().unwrap())
    }

    /// Keeps the session loaded without a client until the guard is
    /// dropped, e.g. for background work that reports back later.
    pub fn keep_alive(&self) -> KeepAlive {
        self.0.alive.fetch_add(1, Ordering::Relaxed);
        KeepAlive(self.clone())
    }

    /// A `KeepAlive` guard lives.
    pub fn kept_alive(&self) -> bool {
        self.0.alive.load(Ordering::Relaxed) > 0
    }

    /// Shows output of the running tool call as it arrives. The tool's
    /// result still goes to the model; this is only for the user.
    pub fn stream_output(&self, chunk: &str, stderr: bool) {
        let id = {
            let mut call = self.0.tool_call.lock().unwrap();
            let Some((id, shown)) = call.as_mut() else {
                return;
            };
            if shown.len() < STREAM_CAP {
                let data = if stderr { red(chunk) } else { chunk.into() };
                shown.push_str(&data);
                if shown.len() >= STREAM_CAP {
                    shown.push_str(STREAM_CUT);
                }
            }
            id.clone()
        };
        self.emit(AgentEvent::ToolStream {
            id: &id,
            chunk,
            stderr,
        });
    }

    /// The id of the running tool call, `None` between calls.
    pub fn tool_call_id(&self) -> Option<ToolCallId> {
        (self.0.tool_call.lock().unwrap().as_ref()).map(|(id, _)| id.clone())
    }

    /// Set by the agent loop while a tool runs; tool calls run one at a time.
    /// Returns what the call that ends streamed, if anything.
    pub(crate) fn set_tool_call(&self, id: Option<ToolCallId>) -> Option<String> {
        let new = id.map(|id| (id, String::new()));
        let old = std::mem::replace(&mut *self.0.tool_call.lock().unwrap(), new);
        old.map(|(_, shown)| shown).filter(|s| !s.is_empty())
    }

    pub(crate) fn set_extensions(&self, extensions: Vec<Arc<dyn DynExtension>>) {
        let _ = self.0.extensions.set(extensions);
    }

    /// Sends `request` to `provider` (the one of `model`), with the
    /// extensions' `before_send` hooks, and records it in the store. Every
    /// model request of a session goes through here.
    pub fn stream(
        &self,
        provider: &dyn Provider,
        model: &ModelSpec,
        request: Request,
    ) -> futures::stream::BoxStream<'static, Result<Event>> {
        let exts = self.0.extensions.get().map_or(&[][..], Vec::as_slice);
        let bytes = Arc::default();
        let events = provider.stream(request, &|body| {
            for ext in exts {
                ext.before_send(self, body);
            }
            crate::metrics::measure(&bytes, body);
        });
        let source = self
            .project()
            .unwrap_or_else(|| self.cwd().display().to_string());
        let sent = crate::store::Sent {
            session_id: Some(self.0.session_id.clone()),
            model: model.clone(),
            info: provider.model_info(model.id()),
            source,
            bytes,
        };
        crate::store::recorded(self.store().cloned(), events, sent)
    }

    /// The session's model, thinking level, profile and usage right now.
    pub fn session_info(&self) -> SessionInfo {
        SessionInfo {
            profile: self.profile().id,
            ..self.0.info.lock().unwrap().clone()
        }
    }

    pub(crate) fn set_session_info(&self, info: SessionInfo) {
        *self.0.info.lock().unwrap() = info;
    }

    /// The current profile.
    pub fn profile(&self) -> Profile {
        let (profiles, current) = &*self.0.profiles.lock().unwrap();
        profiles[*current].clone()
    }

    pub fn profiles(&self) -> Vec<Profile> {
        self.0.profiles.lock().unwrap().0.clone()
    }

    /// Replaces the profiles; the current one is the first. Agent sessions
    /// get theirs from `SessionSetup::profiles`.
    pub fn set_profiles(&self, profiles: Vec<Profile>) {
        assert!(!profiles.is_empty(), "a session needs a profile");
        *self.0.profiles.lock().unwrap() = (profiles, 0);
    }

    /// Switches to profile `id`, from the next model request on (also in
    /// the middle of a run), and tells the frontend. The model is told
    /// with that request.
    pub fn set_profile(&self, id: &ProfileId) -> Result<()> {
        if self.restore_profile(id)? {
            self.emit(AgentEvent::Profile(id));
        }
        Ok(())
    }

    /// `set_profile` without telling the frontend. Returns whether it changed.
    pub(crate) fn restore_profile(&self, id: &ProfileId) -> Result<bool> {
        let (profiles, current) = &mut *self.0.profiles.lock().unwrap();
        let Some(i) = profiles.iter().position(|p| p.id == *id) else {
            anyhow::bail!("unknown profile {:?}", id.as_str());
        };
        Ok(std::mem::replace(current, i) != i)
    }

    pub fn features(&self) -> Vec<Feature> {
        self.0.features.lock().unwrap().all.clone()
    }

    /// The ids of the features that are on.
    pub fn active_features(&self) -> Vec<FeatureId> {
        self.0.features.lock().unwrap().active.clone()
    }

    /// Replaces the features and decides again which are on. Agent sessions
    /// get theirs from `SessionSetup::features`.
    pub fn set_features(&self, features: Vec<Feature>) {
        self.0.features.lock().unwrap().all = features;
        self.update_features();
    }

    /// The session's choices: on or off by feature id.
    fn feature_choices(&self) -> BTreeMap<FeatureId, bool> {
        self.stored(crate::engine::feature::CHOICES)
            .unwrap_or_default()
    }

    /// Whether feature `id` is on and what decided it; `None` if there is
    /// no such feature.
    pub fn feature_state(&self, id: &FeatureId) -> Option<(bool, Reason)> {
        let (choices, project) = (self.feature_choices(), self.project());
        let features = self.0.features.lock().unwrap();
        let f = features.all.iter().find(|f| f.id == *id)?;
        let entry = (project.as_deref()).zip(features.project.get(id).copied());
        Some(decide(f, choices.get(id).copied(), entry, self.cwd()))
    }

    /// Decides again which features are on. Returns whether that changed.
    pub(crate) fn update_features(&self) -> bool {
        let (choices, project) = (self.feature_choices(), self.project());
        let features = &mut *self.0.features.lock().unwrap();
        let active: Vec<_> = (features.all.iter())
            .filter(|f| {
                let entry = (project.as_deref()).zip(features.project.get(&f.id).copied());
                decide(f, choices.get(&f.id).copied(), entry, self.cwd()).0
            })
            .map(|f| f.id.clone())
            .collect();
        active != std::mem::replace(&mut features.active, active.clone())
    }

    /// Turns feature `id` on or off for this session, from the next tool
    /// call on; the choice is saved with the session. The model is told
    /// with the next model request. Returns whether it changed.
    pub fn set_feature(&self, id: &FeatureId, on: bool) -> Result<bool> {
        self.choose_feature(id, Some(on))
    }

    /// Sets the session's choice for feature `id`; `None` removes it, so
    /// the project and the config decide. Returns whether on/off changed.
    pub fn choose_feature(&self, id: &FeatureId, choice: Option<bool>) -> Result<bool> {
        if !self.features().iter().any(|f| f.id == *id) {
            anyhow::bail!("unknown feature {id}");
        }
        let mut choices = self.feature_choices();
        match choice {
            Some(on) => choices.insert(id.clone(), on),
            None => choices.remove(id),
        };
        self.set_stored(crate::engine::feature::CHOICES, choices);
        Ok(self.update_features())
    }

    /// Replaces the entries of the session's project and decides again.
    pub fn set_project_features(&self, entries: BTreeMap<FeatureId, bool>) -> bool {
        self.0.features.lock().unwrap().project = entries;
        self.update_features()
    }

    /// Whether the model may call `tool` now: the profile shows it and no
    /// feature that is off hides it.
    pub fn tool_available(&self, tool: &ToolName) -> bool {
        let features = &*self.0.features.lock().unwrap();
        self.profile().shows(tool)
            && crate::engine::feature::unlocks(&features.all, &features.active, tool)
    }

    /// The database this session is saved in, `None` if it is not saved.
    /// Use it to read past sessions; writing is up to rho.
    pub fn store(&self) -> Option<&Store> {
        self.0.store.get()
    }

    pub(crate) fn set_store(&self, store: Store) {
        let _ = self.0.store.set(store);
    }

    pub fn title(&self) -> Option<String> {
        self.0.title.lock().unwrap().clone()
    }

    /// Sets the title without showing or saving it (restored sessions).
    pub(crate) fn restore_title(&self, title: Option<String>) {
        *self.0.title.lock().unwrap() = title;
    }

    /// The project the session belongs to (ADR 0078), saved with it.
    pub fn project(&self) -> Option<String> {
        self.0.project.lock().unwrap().clone()
    }

    /// Sets the project; a new one has no feature entries until
    /// `feature::load_project_features` reads them.
    pub fn set_project(&self, name: Option<String>) {
        let old = std::mem::replace(&mut *self.0.project.lock().unwrap(), name.clone());
        if old != name {
            self.set_project_features(BTreeMap::new());
        }
    }

    /// The session's `T`, created with `T::default()` on first use and
    /// dropped with the session. Extensions keep per-session state here; use
    /// a type private to the extension, so no other one gets the same slot.
    pub fn state<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut states = self.0.states.lock().unwrap();
        let state = states
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()));
        state.clone().downcast().expect("slots are keyed by type")
    }

    /// The value an extension saved under `key` with `set_stored`, also in
    /// an earlier run of a resumed session. `None` if there is none or it does
    /// not parse as `T`. Prefix keys with the extension, e.g. `go-check.off`.
    pub fn stored<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        let stored = self.0.stored.lock().unwrap();
        serde_json::from_value(stored.get(key)?.clone()).ok()
    }

    /// Keeps `value` under `key` with the session: it is saved with the
    /// session and back after a resume. Use `state` for what need not last.
    pub fn set_stored(&self, key: &str, value: impl serde::Serialize) {
        let value = serde_json::to_value(value).expect("stored values serialize");
        self.0.stored.lock().unwrap().insert(key.into(), value);
    }

    pub(crate) fn remove_stored(&self, key: &str) {
        self.0.stored.lock().unwrap().remove(key);
    }

    pub(crate) fn all_stored(&self) -> serde_json::Map<String, Value> {
        self.0.stored.lock().unwrap().clone()
    }

    /// For `/redact`: replaces `phrase` in the stored values.
    pub(crate) fn redact_stored(&self, phrase: &str) {
        for value in self.0.stored.lock().unwrap().values_mut() {
            crate::store::redact_value(value, phrase);
        }
    }

    pub(crate) fn restore_stored(&self, values: serde_json::Map<String, Value>) {
        *self.0.stored.lock().unwrap() = values;
        let saved: Vec<PathBuf> = self.stored(SAVED_GRANTS).unwrap_or_default();
        for path in saved {
            self.grant(path, Access::Read);
        }
    }

    /// From now on, notices are kept for the history (see `take_notes`).
    pub(crate) fn record_notes(&self) {
        self.0.notes.lock().unwrap().get_or_insert_default();
    }

    /// The notices since the last call, for the history.
    pub(crate) fn take_notes(&self) -> Vec<Content> {
        self.0
            .notes
            .lock()
            .unwrap()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub fn session_id(&self) -> &SessionId {
        &self.0.session_id
    }

    pub fn cwd(&self) -> &Path {
        &self.0.cwd
    }

    /// The session's sandbox policy (`sandbox::Config::policy` for agent
    /// sessions, plus grants). Features that are on add to it and a
    /// read-only profile restricts it, see `effective_sandbox`.
    pub fn sandbox(&self) -> Option<Policy> {
        self.0.sandbox.lock().unwrap().clone()
    }

    /// What sandboxed code runs under: `sandbox` plus the features that are
    /// on, with the current profile applied.
    pub fn effective_sandbox(&self) -> Option<Policy> {
        let mut policy = self.sandbox()?;
        let features = &*self.0.features.lock().unwrap();
        for f in features
            .all
            .iter()
            .filter(|f| features.active.contains(&f.id))
        {
            f.allow(&mut policy);
        }
        Some(if self.profile().read_only {
            policy.read_only()
        } else {
            policy
        })
    }

    /// Replace the policy; `None` turns the sandbox off for this session.
    pub fn set_sandbox(&self, policy: Option<Policy>) {
        *self.0.sandbox.lock().unwrap() = policy;
    }

    /// Runs `f` (blocking file access) under the session's sandbox, on its
    /// own thread. Use it in tools and extensions to touch files with the
    /// same rules as Bash.
    pub async fn run_sandboxed<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        match self.effective_sandbox() {
            Some(policy) => policy.run(f).await,
            None => Ok(tokio::task::spawn_blocking(f).await?),
        }
    }

    /// Restricts a command to the session's sandbox before it is spawned.
    pub fn sandbox_command(&self, cmd: &mut tokio::process::Command) -> Result<()> {
        match self.effective_sandbox() {
            Some(policy) => policy.apply(cmd),
            None => Ok(()),
        }
    }

    /// Allow `path` (relative to the cwd) until the session is unloaded.
    pub fn grant(&self, path: impl AsRef<Path>, access: Access) {
        if let Some(policy) = self.0.sandbox.lock().unwrap().as_mut() {
            policy.allow(self.0.cwd.join(path), access);
        }
    }

    /// Read access to `path` that is saved with the session, unlike `grant`.
    pub fn grant_read_saved(&self, path: PathBuf) {
        let mut saved: Vec<PathBuf> = self.stored(SAVED_GRANTS).unwrap_or_default();
        if saved.contains(&path) {
            return;
        }
        self.grant(&path, Access::Read);
        saved.push(path);
        self.set_stored(SAVED_GRANTS, saved);
    }

    /// The providers and models the session may use.
    pub fn registry(&self) -> Registry {
        self.0.registry.lock().unwrap().clone()
    }

    pub(crate) fn set_registry(&self, registry: Registry) {
        *self.0.registry.lock().unwrap() = registry;
    }

    pub fn emit(&self, event: AgentEvent<'_>) {
        self.0.frontend.event(event);
    }

    pub(crate) fn compacted(&self) {
        self.0.frontend.compacted();
    }

    /// Tells the frontend the session's background tasks, see `Frontend::tasks`.
    pub fn show_tasks(&self, tasks: &[RunningTask]) {
        self.0.frontend.tasks(tasks);
    }

    /// Show something to the user without sending it to the model. It is
    /// saved with the session and shown again on resume, except while the
    /// session is set up.
    pub fn notify(&self, kind: NoteType, title: &str, text: &str, is_error: bool) {
        self.notify_card(None, kind, title, text, is_error);
    }

    /// `notify`, replacing the `AgentEvent::Progress` card `card` if set.
    pub(crate) fn notify_card(
        &self,
        card: Option<&str>,
        kind: NoteType,
        title: &str,
        text: &str,
        is_error: bool,
    ) {
        if let Some(notes) = self.0.notes.lock().unwrap().as_mut() {
            notes.push(Content::UserNote {
                kind,
                title: title.into(),
                text: text.into(),
                is_error,
            });
        }
        self.emit(AgentEvent::Notice {
            kind,
            title,
            text,
            is_error,
            card,
        });
    }

    /// Shows the title and saves it with the session.
    pub fn set_title(&self, title: &str) {
        self.restore_title(Some(title.into()));
        // Saved sessions also get it with their next save; this covers a
        // title that arrives after the last one.
        if let Some(store) = self.store().cloned()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let (id, title) = (self.session_id().clone(), title.to_string());
            rt.spawn(async move { store.set_title(&id, &title).await });
        }
        self.emit(AgentEvent::Title(title));
    }

    /// Send a message to the model. During a run it is added at the next tool
    /// result boundary. When idle it waits for the next prompt, or starts a
    /// run right away if `trigger_turn` is set.
    pub fn send(&self, text: impl Into<String>, trigger_turn: bool) {
        self.push_inbox(vec![Content::system_note(text)], trigger_turn);
    }

    /// Like `send`, for a message the user wrote: it shows in the replayed
    /// session. Starts a run when idle.
    pub(crate) fn send_user(&self, content: Vec<Content>) {
        self.push_inbox(content, true);
    }

    fn push_inbox(&self, content: Vec<Content>, trigger_turn: bool) {
        self.0.inbox.lock().unwrap().push((content, trigger_turn));
        self.0.wake.notify_one();
    }

    /// End the current run cleanly (like pi's `ctx.abort()`). The loop checks
    /// after `before_prompt` (the prompt and queued messages are dropped, like
    /// pi's `input` -> `handled`), after `before_request`
    /// (the request is not sent), between tool calls (remaining calls are
    /// skipped) and before continuing. The run returns `StopReason::Stopped`.
    pub fn stop(&self, reason: impl Into<String>) {
        *self.0.stop.lock().unwrap() = Some(reason.into());
    }

    pub fn is_stopped(&self) -> bool {
        self.0.stop.lock().unwrap().is_some()
    }

    pub(crate) fn take_stop(&self) -> Option<String> {
        self.0.stop.lock().unwrap().take()
    }

    /// Compacts the history once the current tool calls are done.
    pub(crate) fn request_compact(&self, focus: String, verbatim: String) {
        *self.0.compact.lock().unwrap() = Some((focus, verbatim));
    }

    pub(crate) fn take_compact(&self) -> Option<(String, String)> {
        self.0.compact.lock().unwrap().take()
    }

    /// Clears the history once the extension's slash command returns: a new
    /// epoch starts with no messages, only the system prompt stays. Only
    /// `Extension::command` may call this.
    pub fn request_clear(&self) {
        self.0.clear.store(true, Ordering::Relaxed);
    }

    pub(crate) fn take_clear(&self) -> bool {
        self.0.clear.swap(false, Ordering::Relaxed)
    }

    pub async fn confirm(&self, tool_call_id: Option<&ToolCallId>, title: &str) -> bool {
        self.0.frontend.confirm(tool_call_id, title).await
    }

    pub async fn confirm_with(
        &self,
        tool_call_id: Option<&ToolCallId>,
        title: &str,
        allow: &str,
        reject: &str,
    ) -> bool {
        self.0
            .frontend
            .confirm_with(tool_call_id, title, allow, reject)
            .await
    }

    /// Asks the user to pick one of `allow` or `reject`, see
    /// `Frontend::choose`.
    pub async fn choose(
        &self,
        tool_call_id: Option<&ToolCallId>,
        title: &str,
        allow: &[&str],
        reject: &str,
    ) -> Option<usize> {
        let pick = self.0.frontend.choose(tool_call_id, title, allow, reject);
        pick.await.filter(|i| *i < allow.len())
    }

    /// Shows a form and waits for the user to fill it in.
    pub async fn ask(&self, form: &Form) -> FormReply {
        self.0.frontend.ask(form).await
    }

    /// One-off completion outside the conversation, e.g. to answer from
    /// search results. `SessionInfo::cheap_model` is a good model for it.
    pub async fn complete(&self, model: &ModelSpec, system: &str, prompt: &str) -> Result<String> {
        let provider = self.registry().resolve(model)?;
        let mut stream = self.stream(
            &*provider,
            model,
            Request {
                model: model.id().clone(),
                system: system.into(),
                messages: vec![Message {
                    role: crate::provider::Role::User,
                    content: vec![Content::text(prompt)],
                }],
                tools: vec![],
                max_tokens: 1024,
                thinking: Thinking::Off,
            },
        );
        let mut text = String::new();
        while let Some(event) = stream.next().await {
            if let Event::TextDelta(t) = event? {
                text.push_str(&t);
            }
        }
        Ok(text)
    }

    /// Resolves when a message was sent; check `has_triggered` afterwards.
    pub async fn wait_inbox(&self) {
        self.0.wake.notified().await;
    }

    pub fn has_triggered(&self) -> bool {
        self.0.inbox.lock().unwrap().iter().any(|(_, t)| *t)
    }

    pub(crate) fn drain_inbox(&self) -> Vec<Content> {
        let msgs = std::mem::take(&mut *self.0.inbox.lock().unwrap());
        let mut content: Vec<_> = msgs.into_iter().flat_map(|(content, _)| content).collect();
        for block in &mut content {
            if let Content::Text { text } | Content::SystemNote { text } = block {
                self.mask(text);
            }
        }
        content
    }

    /// The extensions' `mask` hooks.
    pub(crate) fn mask(&self, text: &mut String) {
        for ext in self.0.extensions.get().into_iter().flatten() {
            ext.mask(text);
        }
    }

    pub(crate) fn drain_if_triggered(&self) -> Vec<Content> {
        if self.has_triggered() {
            self.drain_inbox()
        } else {
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[derive(Default)]
    struct Count(AtomicU32);

    #[test]
    fn state_is_per_session_and_type() {
        let ctx = |id| {
            Context::new(
                SessionId::new(id),
                "/",
                Arc::new(NoFrontend),
                Default::default(),
            )
        };
        let (a, b) = (ctx("a"), ctx("b"));
        a.state::<Count>().0.fetch_add(1, Ordering::Relaxed);
        assert_eq!(a.state::<Count>().0.load(Ordering::Relaxed), 1);
        assert_eq!(b.state::<Count>().0.load(Ordering::Relaxed), 0);
        assert_eq!(*a.state::<Mutex<u32>>().lock().unwrap(), 0);
    }
}
