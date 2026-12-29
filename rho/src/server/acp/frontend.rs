//! One session's frontend, for every connection that opened it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use agent_client_protocol::v1::schema::{
    ConfigOptionUpdate, Content, ContentBlock, ContentChunk, CreateElicitationRequest,
    ElicitationAction, ElicitationFormMode, ElicitationSessionScope, ImageContent,
    PermissionOption, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    SessionConfigOption, SessionId, SessionInfoUpdate, SessionNotification, SessionUpdate,
    ToolCallContent, ToolCallUpdate, ToolCallUpdateFields,
};
use agent_client_protocol::{Client, JsonRpcRequest, v1::ConnectionTo};
use futures::StreamExt;
use futures::future::{AbortHandle, Abortable};
use futures::stream::FuturesUnordered;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::engine::agent::AgentEvent;
use crate::engine::extension::{
    BoxFuture, Context, Form, FormReply, Frontend, NoteType, RunningTask, STREAM_CAP, STREAM_CUT,
    red,
};
use crate::engine::tools::DynTool;
use crate::provider::{ToolCallId, ToolName};
use crate::store::SavedTranscript;

use super::queue::Queued;
use super::update::{
    LastUsage, Shown, api_run_update, at_update, busy_update, form_answers, form_schema, meta,
    queue_update, reset_update, tasks_update, terminal_output, to_update, usage_update,
};
use super::{ConnId, shell};

/// What a running terminal call has shown: `$ command`, then the output.
struct Streamed {
    text: String,
    /// The tool streamed output, so `ToolEnd` need not send it.
    from_tool: bool,
}

/// A connection that opened the session.
#[derive(Clone)]
pub(super) struct Viewer {
    pub(super) conn: ConnId,
    /// The id the connection knows the session by: an alias that joined
    /// it (ADR 0065), or its own.
    pub(super) sid: SessionId,
    pub(super) cx: ConnectionTo<Client>,
    /// The client can show elicitation forms, see `Frontend::ask`.
    pub(super) forms: bool,
    /// The client shows `Bash` calls as terminals.
    pub(super) terminal: bool,
    /// The client fetches tool call images with `_rho/image`, see `image_refs`.
    pub(super) image_refs: bool,
    /// A browser: shared files get `/share/...` links signed with this key,
    /// see `web_links`.
    pub(super) share_key: Option<[u8; 32]>,
    /// The web client: it reports what the user sees, see `watched`.
    pub(super) web: bool,
    /// The client knows the session: it gets confirmations and forms.
    pub(super) ready: bool,
    /// Updates held while the session starts, until `ready`: a client does
    /// not know a new session before the `session/new` response. Replays
    /// (`To::Only`) are not held.
    pub(super) held: Option<Vec<SessionNotification>>,
}

/// Where a viewer is in a transcript, sent as `_meta.rho.cursor` with each
/// update the transcript has. A client that loads again sends back the last
/// one as `_meta.rho.since` and gets only what came after it.
/// The default is in no transcript: `session/load` sends everything.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Cursor {
    /// `AcpFrontend::id`: another one after an unload or a restart, unless
    /// the saved transcript was still valid (ADR 0074).
    transcript: String,
    #[serde(flatten)]
    pos: Pos,
}

/// An entry of a transcript, counted from its start (also the dropped
/// ones), and how many bytes of it were sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Pos {
    entry: u64,
    len: usize,
    /// Where the previous epoch starts: entries before it are gone, a
    /// client that keeps them can drop them. Not read from `since`.
    #[serde(default)]
    start: u64,
}

/// Which viewers an update goes to. `All` and `Record` also add it to the
/// transcript.
#[derive(Clone, Copy)]
pub(super) enum To {
    All,
    Only(ConnId),
    Except(ConnId),
    /// Nobody: the history of a session that opens, for later viewers.
    Record,
}

impl To {
    fn includes(self, conn: ConnId) -> bool {
        match self {
            To::All => true,
            To::Only(c) => c == conn,
            To::Except(c) => c != conn,
            To::Record => false,
        }
    }

    fn records(self) -> bool {
        matches!(self, To::All | To::Record)
    }
}

/// What the session showed, for viewers that attach: the current and the
/// previous epoch. They get it from here, not from the store, so it has
/// what is not saved yet (streamed text, a running call's output), and
/// nothing comes twice or goes missing between a read and a save.
#[derive(Default)]
struct Transcript {
    entries: Vec<Entry>,
    /// Where the previous and the current epoch start in `entries`.
    epochs: [usize; 2],
    /// Entries dropped by `new_epoch`, so `Pos::entry` stays the same.
    dropped: u64,
    /// Entries before it are in the store as they are, see
    /// `AcpFrontend::save_transcript`.
    clean: u64,
    /// It was saved: later saves write only what changed.
    saved: bool,
}

#[derive(Serialize, Deserialize)]
enum Entry {
    Text(String),
    Thinking(String),
    /// For terminal viewers, and for the others.
    Update {
        terminal: Box<SessionUpdate>,
        plain: Box<SessionUpdate>,
    },
    /// Output of a call shown as a terminal, for terminal viewers.
    Output {
        id: ToolCallId,
        data: String,
    },
}

impl Entry {
    /// Bytes of text or output; `Update`s are sent whole.
    fn len(&self) -> usize {
        match self {
            Entry::Text(s) | Entry::Thinking(s) | Entry::Output { data: s, .. } => s.len(),
            Entry::Update { .. } => 0,
        }
    }

    /// The update for the entry from byte `from` on; terminal output only
    /// for `terminal` viewers.
    fn update(&self, from: usize, terminal: bool) -> Option<SessionUpdate> {
        match self {
            Entry::Text(t) => Some(SessionUpdate::AgentMessageChunk(ContentChunk::new(
                t[from..].into(),
            ))),
            Entry::Thinking(t) => Some(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
                t[from..].into(),
            ))),
            Entry::Update { terminal: t, .. } if terminal => Some((**t).clone()),
            Entry::Update { plain, .. } => Some((**plain).clone()),
            Entry::Output { id, data } => terminal.then(|| terminal_output(id, &data[from..])),
        }
    }
}

impl Transcript {
    /// Adds `entry`, merged into the last one if it continues it. Returns
    /// where it ends.
    fn push(&mut self, entry: Entry) -> Pos {
        // Not into the previous epoch.
        let before = self.entries.len();
        let last = (before > self.epochs[1])
            .then(|| self.entries.last_mut())
            .flatten();
        match (last, entry) {
            (Some(Entry::Text(s)), Entry::Text(t))
            | (Some(Entry::Thinking(s)), Entry::Thinking(t)) => s.push_str(&t),
            (
                Some(Entry::Output { id, data }),
                Entry::Output {
                    id: next,
                    data: more,
                },
            ) if *id == next => data.push_str(&more),
            (_, entry) => self.entries.push(entry),
        }
        let last_entry = self.dropped + self.entries.len() as u64 - 1;
        // Merged: the saved one is shorter.
        if self.entries.len() == before {
            self.clean = self.clean.min(last_entry);
        }
        Pos {
            entry: last_entry,
            len: self.entries.last().expect("pushed").len(),
            start: self.dropped,
        }
    }

    /// `entry` merges into the last entry when pushed.
    fn continues(&self, entry: &Entry) -> bool {
        let last = (self.entries.len() > self.epochs[1])
            .then(|| self.entries.last())
            .flatten();
        matches!(
            (last, entry),
            (Some(Entry::Text(_)), Entry::Text(_)) | (Some(Entry::Thinking(_)), Entry::Thinking(_))
        )
    }

    /// A compaction: the epoch before the current one is dropped.
    fn new_epoch(&mut self) {
        self.dropped += self.epochs[1] as u64;
        self.clean = self.clean.max(self.dropped);
        self.entries.drain(..self.epochs[1]);
        self.epochs = [0, self.entries.len()];
    }

    /// The updates after `since` (all without it), each with where it ends.
    /// `None` if `since` is not in the transcript (dropped, or not from it).
    fn updates(
        &self,
        terminal: bool,
        since: Option<Pos>,
    ) -> Option<impl Iterator<Item = (SessionUpdate, Pos)> + '_> {
        let (start, from) = match since {
            None => (0, 0),
            Some(pos) => {
                let i = usize::try_from(pos.entry.checked_sub(self.dropped)?).ok()?;
                let entry = self.entries.get(i)?;
                let fits = match entry {
                    Entry::Text(s) | Entry::Thinking(s) | Entry::Output { data: s, .. } => {
                        s.is_char_boundary(pos.len)
                    }
                    Entry::Update { .. } => pos.len == 0,
                };
                if !fits {
                    return None;
                }
                if pos.len == entry.len() {
                    (i + 1, 0)
                } else {
                    (i, pos.len)
                }
            }
        };
        let updates = self.entries[start..].iter().enumerate();
        Some(updates.filter_map(move |(j, e)| {
            let from = if j == 0 { from } else { 0 };
            let pos = Pos {
                entry: self.dropped + (start + j) as u64,
                len: e.len(),
                start: self.dropped,
            };
            e.update(from, terminal).map(|u| (u, pos))
        }))
    }
}

/// One session's frontend, for every connection that opened it.
pub(super) struct AcpFrontend {
    /// Tells this transcript from the session's earlier ones, see `Cursor`.
    /// A saved one's after `restore`.
    id: Mutex<String>,
    /// For `Bash` calls shown as terminals.
    cwd: PathBuf,
    notices: AtomicU64,
    pub(super) viewers: Mutex<Vec<Viewer>>,
    /// Viewers that got ready, for the confirmations and forms waiting for
    /// an answer.
    ready: broadcast::Sender<Viewer>,
    /// Locked after `viewers`, so a viewer gets each update once: from
    /// here when it attaches, or live.
    transcript: Mutex<Transcript>,
    /// How running tool calls were shown, by id. `ToolEnd` replaces the
    /// call's content, so it has to repeat the command or the questions.
    /// Terminals stay terminals here, see `Shown::for_viewer`.
    shown: Mutex<HashMap<ToolCallId, Shown>>,
    /// By id, for viewers that attach while the call runs.
    streamed: Mutex<HashMap<ToolCallId, Streamed>>,
    published: Mutex<Published>,
    /// A run is registered (see `Hub::start_run`).
    busy: AtomicBool,
    /// A run of the API is active: nobody answers, and clients may not
    /// prompt (ADR 0089).
    api_run: AtomicBool,
    /// The queue as last sent, see `Hub::enqueue`.
    queue: Mutex<Vec<Queued>>,
    /// The background tasks as last sent, see `Frontend::tasks`.
    tasks: Mutex<Vec<RunningTask>>,
    /// The session's tools by name, for replays (also while a turn holds
    /// the session). Set by `register`.
    pub(super) tools: OnceLock<HashMap<ToolName, Arc<dyn DynTool>>>,
}

impl AcpFrontend {
    pub(super) fn new(cwd: &Path) -> Arc<Self> {
        Arc::new(Self {
            id: Mutex::new(format!("{:016x}", getrandom::u64().unwrap_or_default())),
            cwd: cwd.to_path_buf(),
            notices: AtomicU64::new(0),
            viewers: Mutex::default(),
            ready: broadcast::channel(16).0,
            transcript: Mutex::default(),
            shown: Mutex::default(),
            streamed: Mutex::default(),
            published: Mutex::default(),
            busy: AtomicBool::new(false),
            api_run: AtomicBool::new(false),
            queue: Mutex::default(),
            tasks: Mutex::default(),
            tools: OnceLock::new(),
        })
    }

    /// Tells all viewers whether a turn runs, as `_meta.rho.running` of a
    /// `session_info_update`: ACP has no update for it.
    pub(super) fn set_busy(&self, on: bool) {
        self.busy.store(on, Ordering::Relaxed);
        self.send_update(busy_update(on), To::All);
    }

    /// Marks a run of the API as active or over, and tells all viewers, as
    /// `_meta.rho.api_run`.
    pub(super) fn set_api_run(&self, on: bool) {
        self.api_run.store(on, Ordering::Relaxed);
        self.send_update(api_run_update(on), To::All);
    }

    pub(super) fn api_run(&self) -> bool {
        self.api_run.load(Ordering::Relaxed)
    }

    /// Answers a question nobody can answer during a run of the API, and
    /// shows that.
    fn unattended(&self, what: &str) -> bool {
        if !self.api_run() {
            return false;
        }
        let ev = AgentEvent::Notice {
            kind: NoteType::Info,
            title: "Denied automatically (API session)",
            text: what,
            is_error: false,
            card: None,
        };
        self.send(ev, To::All);
        true
    }

    /// Tells all viewers the queued prompts, as `_meta.rho.queue`.
    pub(super) fn set_queue(&self, queue: Vec<Queued>) {
        let update = queue_update(&queue);
        *self.queue.lock().unwrap() = queue;
        self.send_update(update, To::All);
    }

    /// `viewer` gets the updates from now on.
    pub(super) fn attach(&self, viewer: Viewer) {
        let mut viewers = self.viewers.lock().unwrap();
        viewers.retain(|v| v.conn != viewer.conn);
        viewers.push(viewer);
    }

    /// `attach`, after sending `viewer` the transcript: with `since` what
    /// came after it. A `since` that is not in it gets `_meta.rho.reset`
    /// and everything.
    pub(super) fn attach_replayed(&self, mut viewer: Viewer, since: Option<Cursor>) {
        let mut viewers = self.viewers.lock().unwrap();
        let (conn, terminal) = (viewer.conn, viewer.terminal);
        let asked = since.is_some();
        {
            let transcript = self.transcript.lock().unwrap();
            let id = self.id.lock().unwrap().clone();
            let after = since
                .filter(|c| c.transcript == id)
                .and_then(|c| transcript.updates(terminal, Some(c.pos)));
            let updates = match after {
                Some(updates) => updates,
                None => {
                    if asked {
                        self.deliver(&mut viewer, reset_update(), To::Only(conn), None);
                    }
                    transcript.updates(terminal, None).expect("from the start")
                }
            };
            for (update, pos) in updates {
                self.deliver(&mut viewer, update, To::Only(conn), Some(pos));
            }
        }
        viewers.retain(|v| v.conn != conn);
        viewers.push(viewer);
    }

    /// Runs `record` (which sends `To::Record`) so that what it records goes
    /// before the transcript so far: the stored history goes before the
    /// notices of the session's start.
    pub(super) fn record_first(&self, record: impl FnOnce()) {
        let later = std::mem::take(&mut *self.transcript.lock().unwrap());
        record();
        let mut t = self.transcript.lock().unwrap();
        for entry in later.entries {
            t.push(entry);
        }
    }

    /// Takes over a transcript `save_transcript` saved, with its id, so the
    /// cursors of clients stay valid. `false` if it cannot be read; the
    /// transcript stays as it was.
    pub(super) fn restore(&self, saved: SavedTranscript) -> bool {
        let entries: Result<Vec<Entry>, _> = saved
            .entries
            .iter()
            .map(|e| serde_json::from_str(e))
            .collect();
        let (Ok(entries), Ok(dropped), Ok(current)) = (
            entries,
            u64::try_from(saved.dropped),
            usize::try_from(saved.current),
        ) else {
            return false;
        };
        let clean = dropped + entries.len() as u64;
        // New notices must not reuse the ids of restored ones.
        let last_notice = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Update { plain, .. } => match &**plain {
                    SessionUpdate::ToolCall(c) => Some(&c.tool_call_id),
                    SessionUpdate::ToolCallUpdate(c) => Some(&c.tool_call_id),
                    _ => None,
                },
                _ => None,
            })
            .filter_map(|id| id.0.strip_prefix("notice-")?.parse::<u64>().ok())
            .max();
        if let Some(n) = last_notice {
            self.notices.fetch_max(n + 1, Ordering::Relaxed);
        }
        *self.transcript.lock().unwrap() = Transcript {
            entries,
            epochs: [0, current],
            dropped,
            clean,
            saved: true,
        };
        *self.id.lock().unwrap() = saved.id;
        true
    }

    /// Saves the transcript with the session in `ctx`'s store, what changed
    /// since the last save. Run after the session was saved: the saved
    /// transcript is valid while the stored session stays the same.
    pub(super) async fn save_transcript(&self, ctx: &Context) {
        let Some(store) = ctx.store() else { return };
        let (saved, from, whole) = {
            let mut t = self.transcript.lock().unwrap();
            let whole = !t.saved;
            let from = if whole {
                t.dropped
            } else {
                t.clean.max(t.dropped)
            };
            let skip = (from - t.dropped) as usize;
            let entries: Result<Vec<_>, _> = t.entries[skip..]
                .iter()
                .map(serde_json::to_string)
                .collect();
            let entries = match entries {
                Ok(entries) => entries,
                Err(e) => {
                    eprintln!("rho acp: transcript not saved: {e}");
                    return;
                }
            };
            let saved = SavedTranscript {
                id: self.id.lock().unwrap().clone(),
                dropped: t.dropped as i64,
                current: t.epochs[1] as i64,
                entries,
            };
            // What changes from now on lowers it again.
            t.clean = t.dropped + t.entries.len() as u64;
            (saved, from, whole)
        };
        match store
            .save_transcript(ctx.session_id(), saved, from as i64, whole)
            .await
        {
            Ok(written) => {
                if written {
                    self.transcript.lock().unwrap().saved = true;
                }
            }
            Err(e) => {
                eprintln!("rho acp: transcript not saved: {e:#}");
                let mut t = self.transcript.lock().unwrap();
                t.clean = t.clean.min(from);
            }
        }
    }

    /// The tool call image that `uri` stands for (see `image_refs`), while
    /// the transcript has it.
    pub(super) fn image(&self, uri: &str) -> Option<ImageContent> {
        let transcript = self.transcript.lock().unwrap();
        transcript.entries.iter().find_map(|e| match e {
            Entry::Update { plain, .. } => tool_content(plain).iter().find_map(|c| match c {
                ToolCallContent::Content(Content {
                    content: ContentBlock::Image(i),
                    ..
                }) if image_ref(&i.data) == uri => Some(i.clone()),
                _ => None,
            }),
            _ => None,
        })
    }

    /// Adds `update` to the transcript, for every viewer.
    pub(super) fn record(&self, update: SessionUpdate) -> Pos {
        self.transcript.lock().unwrap().push(Entry::Update {
            terminal: Box::new(update.clone()),
            plain: Box::new(update),
        })
    }

    /// A prompt from `conn`, or from the queue: the other viewers see it,
    /// later ones too. `conn` gets only the cursor, so loading again does
    /// not send it the prompt it shows already.
    pub(super) fn echo(&self, update: SessionUpdate, conn: Option<ConnId>) {
        let mut viewers = self.viewers.lock().unwrap();
        let pos = self.record(update.clone());
        let to = conn.map_or(To::All, To::Except);
        for v in viewers.iter_mut() {
            let update = if to.includes(v.conn) {
                update.clone()
            } else {
                SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new())
            };
            self.deliver(v, update, to, Some(pos));
        }
    }

    pub(super) fn new_epoch(&self) {
        self.transcript.lock().unwrap().new_epoch();
    }

    pub(super) fn viewing(&self, conn: ConnId) -> bool {
        self.viewers.lock().unwrap().iter().any(|v| v.conn == conn)
    }

    /// A client that cannot report what the user sees (`_rho/seen`) has the
    /// session open; that counts as watching.
    pub(super) fn watched(&self) -> bool {
        self.viewers.lock().unwrap().iter().any(|v| !v.web)
    }

    /// `conn` knows the session now: it gets the held updates (or the busy
    /// state) and the questions waiting for an answer.
    pub(super) fn ready(&self, conn: ConnId) {
        let mut viewers = self.viewers.lock().unwrap();
        let Some(v) = viewers.iter_mut().find(|v| v.conn == conn) else {
            return;
        };
        v.ready = true;
        let held = v.held.take();
        // With these it got the busy state.
        let caught_up = held.is_some();
        for notification in held.into_iter().flatten() {
            let _ = v.cx.send_notification(notification);
        }
        // Also when idle and empty: a client that loads again may still
        // show what it saw before.
        if !caught_up {
            let busy = self.busy.load(Ordering::Relaxed);
            self.deliver(v, busy_update(busy), To::Only(conn), None);
            let api_run = api_run_update(self.api_run());
            self.deliver(v, api_run, To::Only(conn), None);
            let queue = queue_update(&self.queue.lock().unwrap());
            self.deliver(v, queue, To::Only(conn), None);
            let tasks = tasks_update(&self.tasks.lock().unwrap());
            self.deliver(v, tasks, To::Only(conn), None);
        }
        // Nobody waiting is fine.
        let _ = self.ready.send(v.clone());
    }

    /// A confirmation or a form waits for an answer.
    pub(super) fn asking(&self) -> bool {
        // Only `first_answer` subscribes, for as long as it waits.
        self.ready.receiver_count() > 0
    }

    /// Sends `request` to every ready viewer that `fits`, also to those that
    /// get ready while it waits. The first answer wins; the other requests
    /// are dropped, which cancels them. Errors do not count: a client that
    /// went away does not answer for the others.
    async fn first_answer<R>(
        &self,
        fits: impl Fn(&Viewer) -> bool,
        request: impl Fn(&SessionId) -> R,
    ) -> R::Response
    where
        R: JsonRpcRequest,
    {
        // Under the lock, so a viewer is in the list or in `ready`.
        let (mut ready, viewers) = {
            let viewers = self.viewers.lock().unwrap();
            let fitting: Vec<_> = viewers
                .iter()
                .filter(|v| v.ready && fits(v))
                .cloned()
                .collect();
            (self.ready.subscribe(), fitting)
        };
        let mut asked: HashMap<ConnId, AbortHandle> = HashMap::new();
        let mut ask = |v: &Viewer| {
            let (abort, registration) = AbortHandle::new_pair();
            // Loaded again: the client may have dropped the old request.
            if let Some(old) = asked.insert(v.conn, abort) {
                old.abort();
            }
            let answer = v.cx.send_request(request(&v.sid)).block_task();
            Abortable::new(answer, registration)
        };
        let mut pending: FuturesUnordered<_> = viewers.iter().map(&mut ask).collect();
        loop {
            tokio::select! {
                Some(answer) = pending.next() => {
                    if let Ok(Ok(response)) = answer {
                        return response;
                    }
                }
                viewer = ready.recv() => {
                    if let Ok(v) = viewer && fits(&v) {
                        pending.push(ask(&v));
                    }
                }
            }
        }
    }

    pub(super) fn remember(&self, options: Vec<SessionConfigOption>) -> Vec<SessionConfigOption> {
        options.clone_into(&mut self.published.lock().unwrap().options);
        options
    }

    /// Remembers `options` and sends `ConfigOptionUpdate` to `to` if they changed.
    pub(super) fn publish_options(
        &self,
        options: Vec<SessionConfigOption>,
        to: To,
    ) -> Vec<SessionConfigOption> {
        let mut published = self.published.lock().unwrap();
        let changed = published.options != options;
        published.options.clone_from(&options);
        drop(published);
        if changed {
            self.send_update(
                SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options.clone())),
                to,
            );
        }
        options
    }

    pub(super) fn options(&self) -> Vec<SessionConfigOption> {
        self.published.lock().unwrap().options.clone()
    }

    pub(super) fn send(&self, ev: AgentEvent<'_>, to: To) {
        // Before session/new answered there are no options to update.
        if matches!(ev, AgentEvent::Profile(_)) && self.options().is_empty() {
            return;
        }
        if let AgentEvent::ToolStream { id, chunk, stderr } = ev {
            return self.stream(id, chunk, stderr, to);
        }
        let n = self.notices.fetch_add(1, Ordering::Relaxed);
        let shown = match &ev {
            AgentEvent::ToolStart {
                id,
                name,
                input,
                description,
                ..
            } => {
                let shown = Shown::of(name, input, *description, Some(&self.cwd));
                if let Some(shown) = &shown {
                    self.shown
                        .lock()
                        .unwrap()
                        .insert((*id).clone(), shown.clone());
                }
                shown
            }
            AgentEvent::ToolEnd { id, .. } => {
                let from_tool = self.streamed.lock().unwrap().remove(*id);
                let mut shown = self.shown.lock().unwrap().remove(*id);
                if let Some(Shown::Terminal { streamed, .. }) = &mut shown {
                    *streamed = from_tool.is_some_and(|s| s.from_tool);
                }
                shown
            }
            _ => None,
        };
        // Built even without viewers: it records what a later one is sent.
        let mut published = self.published.lock().unwrap();
        let terminal = to_update(ev, n, shown.as_ref(), &self.cwd, &mut published);
        let plain = match &shown {
            Some(s @ Shown::Terminal { .. }) => {
                to_update(ev, n, Some(&s.for_viewer(false)), &self.cwd, &mut published)
            }
            _ => terminal.clone(),
        };
        drop(published);
        // The history: what a later viewer must see too.
        let entry = match ev {
            AgentEvent::Text(t) => Some(Entry::Text(t.into())),
            AgentEvent::Thinking(t) => Some(Entry::Thinking(t.into())),
            AgentEvent::ToolStart { .. }
            | AgentEvent::ToolEnd { .. }
            | AgentEvent::Notice { .. }
            | AgentEvent::Progress { .. } => Some(Entry::Update {
                terminal: Box::new(terminal.clone()),
                plain: Box::new(plain.clone()),
            }),
            _ => None,
        };
        let mut viewers = self.viewers.lock().unwrap();
        // Live steps are dated, not the history of a session that opens.
        let dated = matches!(to, To::All)
            && match (&ev, &entry) {
                (AgentEvent::ToolStart { .. } | AgentEvent::ToolEnd { .. }, _) => true,
                (AgentEvent::Text(_) | AgentEvent::Thinking(_), Some(e)) => {
                    !self.transcript.lock().unwrap().continues(e)
                }
                _ => false,
            };
        if dated {
            let mark = at_update(SystemTime::now());
            let pos = self.record(mark.clone());
            for v in viewers.iter_mut() {
                self.deliver(v, mark.clone(), to, Some(pos));
            }
        }
        let pos = entry
            .filter(|_| to.records())
            .map(|entry| self.transcript.lock().unwrap().push(entry));
        for v in viewers.iter_mut() {
            if to.includes(v.conn) {
                let update = if v.terminal { &terminal } else { &plain };
                self.deliver(v, update.clone(), to, pos);
            }
        }
        drop(viewers);
        if let (AgentEvent::ToolStart { id, .. }, Some(Shown::Terminal { command, .. })) =
            (&ev, &shown)
        {
            // Later lines line up under the first, after the `$ `.
            let text = format!("$ {}\n", shell::format(command).replace('\n', "\n  "));
            self.send_terminal(id, &text, to);
            let started = Streamed {
                text,
                from_tool: false,
            };
            self.streamed.lock().unwrap().insert((*id).clone(), started);
        }
    }

    /// Streamed output of a terminal call, stderr in red, up to `STREAM_CAP`.
    fn stream(&self, id: &ToolCallId, chunk: &str, stderr: bool, to: To) {
        let data = {
            let mut streamed = self.streamed.lock().unwrap();
            // Not a terminal, or it ended.
            let Some(s) = streamed.get_mut(id) else {
                return;
            };
            s.from_tool = true;
            if s.text.len() >= STREAM_CAP {
                return;
            }
            let mut data = if stderr {
                red(chunk)
            } else {
                chunk.to_string()
            };
            if s.text.len() + data.len() >= STREAM_CAP {
                data.push_str(STREAM_CUT);
            }
            s.text.push_str(&data);
            data
        };
        self.send_terminal(id, &data, to);
    }

    fn send_terminal(&self, id: &ToolCallId, data: &str, to: To) {
        let update = terminal_output(id, data);
        let mut viewers = self.viewers.lock().unwrap();
        let pos = to.records().then(|| {
            self.transcript.lock().unwrap().push(Entry::Output {
                id: id.clone(),
                data: data.into(),
            })
        });
        for v in viewers.iter_mut() {
            if v.terminal && to.includes(v.conn) {
                self.deliver(v, update.clone(), to, pos);
            }
        }
    }

    /// Sends the usage last sent to all viewers to `conn` alone, if any.
    pub(super) fn resend_usage(&self, conn: ConnId, context_window: u64) {
        let published = self.published.lock().unwrap();
        if published.usage.is_empty() {
            return;
        }
        let update = usage_update(&published.usage, context_window);
        drop(published);
        self.send_update(update, To::Only(conn));
    }

    pub(super) fn send_update(&self, update: SessionUpdate, to: To) {
        for v in self.viewers.lock().unwrap().iter_mut() {
            if to.includes(v.conn) {
                self.deliver(v, update.clone(), to, None);
            }
        }
    }

    /// Sends `update` to `v`, or holds it while the session starts. `pos`:
    /// where it ends in the transcript, sent as `_meta.rho.cursor`.
    fn deliver(&self, v: &mut Viewer, mut update: SessionUpdate, to: To, pos: Option<Pos>) {
        if v.image_refs {
            image_refs(&mut update);
        }
        if let Some(key) = &v.share_key {
            web_links(&mut update, key, &v.sid.0);
        }
        let mut notification = SessionNotification::new(v.sid.clone(), update);
        if let Some(pos) = pos {
            let cursor = Cursor {
                transcript: self.id.lock().unwrap().clone(),
                pos,
            };
            notification =
                notification.meta(meta(serde_json::json!({ "rho": { "cursor": cursor } })));
        }
        match &mut v.held {
            Some(held) if !matches!(to, To::Only(_)) => held.push(notification),
            // Dropped updates only affect display; the turn continues.
            _ => {
                let _ = v.cx.send_notification(notification);
            }
        }
    }
}

/// Starts the `uri` that stands for an image's data, see `image_refs`.
const IMAGE_REF: &str = "rho-image:";

fn image_ref(data: &str) -> String {
    let hash = Sha256::digest(data.as_bytes());
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("{IMAGE_REF}{hex}")
}

/// A tool call's content, empty for other updates.
fn tool_content(update: &SessionUpdate) -> &[ToolCallContent] {
    match update {
        SessionUpdate::ToolCall(c) => &c.content,
        SessionUpdate::ToolCallUpdate(u) => u.fields.content.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

/// Width and height from the image's header, `None` if it cannot be read.
fn dimensions(data: &str) -> Option<(u32, u32)> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Tool call images get a `uri` to fetch them with `_rho/image` instead of
/// their data, so replays stay small and a client loads only the images it
/// shows. `_meta.rho.width`/`height` let it keep the space meanwhile.
fn image_refs(update: &mut SessionUpdate) {
    let content = match update {
        SessionUpdate::ToolCall(c) => Some(&mut c.content),
        SessionUpdate::ToolCallUpdate(u) => u.fields.content.as_mut(),
        _ => None,
    };
    for c in content.into_iter().flatten() {
        if let ToolCallContent::Content(Content {
            content: ContentBlock::Image(i),
            ..
        }) = c
        {
            i.uri = Some(image_ref(&i.data));
            if let Some((width, height)) = dimensions(&i.data) {
                i.meta = Some(meta(
                    serde_json::json!({ "rho": { "width": width, "height": height } }),
                ));
            }
            i.data.clear();
        }
    }
}

/// `file://` links of shared files become links the daemon serves, see
/// `tools::share_file::web_link`.
fn web_links(update: &mut SessionUpdate, key: &[u8; 32], sid: &str) {
    use crate::engine::tools::share_file;
    let content = match update {
        SessionUpdate::ToolCall(c) => Some(&mut c.content),
        SessionUpdate::ToolCallUpdate(u) => u.fields.content.as_mut(),
        _ => None,
    };
    for c in content.into_iter().flatten() {
        if let ToolCallContent::Content(Content {
            content: ContentBlock::ResourceLink(link),
            ..
        }) = c
        {
            let dir = link.meta.take();
            let dir = dir
                .as_ref()
                .and_then(|m| m.get("rho")?.get("dir")?.as_str());
            if let Some(web) = share_file::web_link(key, sid, &link.uri, dir) {
                link.uri = web;
            }
        }
    }
}

/// What the client was last sent, to send again with a change.
#[derive(Default)]
pub(super) struct Published {
    pub(super) usage: LastUsage,
    /// `config_option_update` carries the full set, so a profile switch
    /// sends these again.
    pub(super) options: Vec<SessionConfigOption>,
}

impl Frontend for AcpFrontend {
    fn event(&self, ev: AgentEvent<'_>) {
        self.send(ev, To::All);
    }

    fn compacted(&self) {
        self.new_epoch();
    }

    /// As `_meta.rho.tasks`, outside the transcript: rho's tasks end with it.
    fn tasks(&self, tasks: &[RunningTask]) {
        let update = tasks_update(tasks);
        *self.tasks.lock().unwrap() = tasks.to_vec();
        self.send_update(update, To::All);
    }

    fn confirm<'a>(
        &'a self,
        tool_call_id: Option<&'a ToolCallId>,
        title: &'a str,
    ) -> BoxFuture<'a, bool> {
        self.confirm_with(tool_call_id, title, "Allow", "Reject")
    }

    fn confirm_with<'a>(
        &'a self,
        tool_call_id: Option<&'a ToolCallId>,
        title: &'a str,
        allow: &'a str,
        reject: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let allow = [allow];
            (self.choose(tool_call_id, title, &allow, reject).await).is_some()
        })
    }

    fn choose<'a>(
        &'a self,
        tool_call_id: Option<&'a ToolCallId>,
        title: &'a str,
        allow: &'a [&'a str],
        reject: &'a str,
    ) -> BoxFuture<'a, Option<usize>> {
        Box::pin(async move {
            if self.unattended(title) {
                return None;
            }
            let mut fields = ToolCallUpdateFields::new().title(title.to_string());
            // Clients show one line of title; the rest goes into the card.
            // Only for our own card, so a real tool call keeps its content.
            if tool_call_id.is_none()
                && let Some((first, rest)) = title.split_once('\n')
            {
                fields = ToolCallUpdateFields::new()
                    .title(first.to_string())
                    .content(vec![rest.into()]);
            }
            // A fresh id per card: clients update a known id in place, so a
            // fixed one would show a new question at the first card's place.
            let id = match tool_call_id {
                Some(id) => id.as_str().to_string(),
                None => format!("confirm-{:016x}", getrandom::u64().unwrap_or_default()),
            };
            let call = ToolCallUpdate::new(id, fields);
            // "allow" for the first answer, as before there were more; the
            // others count as lasting choices.
            let mut options: Vec<_> = (allow.iter().enumerate())
                .map(|(i, name)| match i {
                    0 => PermissionOption::new("allow", *name, PermissionOptionKind::AllowOnce),
                    _ => PermissionOption::new(
                        format!("allow-{i}"),
                        *name,
                        PermissionOptionKind::AllowAlways,
                    ),
                })
                .collect();
            options.push(PermissionOption::new(
                "reject",
                reject,
                PermissionOptionKind::RejectOnce,
            ));
            let request = |sid: &SessionId| {
                RequestPermissionRequest::new(sid.clone(), call.clone(), options.clone())
            };
            let r = self.first_answer(|_| true, request).await;
            let RequestPermissionOutcome::Selected(s) = r.outcome else {
                return None;
            };
            (options[..allow.len()].iter()).position(|o| o.option_id == s.option_id)
        })
    }

    fn ask<'a>(&'a self, form: &'a Form) -> BoxFuture<'a, FormReply> {
        Box::pin(async move {
            if self.unattended(&form.message) {
                return FormReply::Declined;
            }
            // Without viewers it waits for one.
            let unsupported = {
                let viewers = self.viewers.lock().unwrap();
                !viewers.is_empty() && !viewers.iter().any(|v| v.forms)
            };
            if unsupported {
                return FormReply::Unsupported;
            }
            let request = |sid: &SessionId| {
                CreateElicitationRequest::new(
                    ElicitationFormMode::new(
                        ElicitationSessionScope::new(sid.clone()),
                        form_schema(form),
                    ),
                    form.message.clone(),
                )
            };
            match self.first_answer(|v| v.forms, request).await.action {
                ElicitationAction::Accept(a) => FormReply::Answers(form_answers(a.content)),
                _ => FormReply::Declined,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(t: &Transcript, terminal: bool) -> Vec<String> {
        texts_since(t, terminal, None).unwrap()
    }

    fn texts_since(t: &Transcript, terminal: bool, since: Option<Pos>) -> Option<Vec<String>> {
        let updates = t.updates(terminal, since)?;
        Some(
            updates
                .map(|(u, _)| match u {
                    SessionUpdate::AgentMessageChunk(c) | SessionUpdate::AgentThoughtChunk(c) => {
                        serde_json::to_value(&c.content).unwrap()["text"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    }
                    other => {
                        serde_json::to_value(&other).unwrap()["_meta"]["terminal_output"]["data"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn tool_images_are_sent_as_refs_and_found_again() {
        let mut png = vec![];
        image::RgbImage::new(3, 2)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        let image = ImageContent::new(data, "image/png");
        let content = ToolCallContent::Content(Content::new(ContentBlock::Image(image.clone())));
        let update = SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            "t1",
            ToolCallUpdateFields::new().content(vec![content]),
        ));
        let frontend = AcpFrontend::new(Path::new("/w"));
        frontend.record(update.clone());

        let mut sent = update;
        image_refs(&mut sent);
        let ToolCallContent::Content(Content {
            content: ContentBlock::Image(sent),
            ..
        }) = &tool_content(&sent)[0]
        else {
            panic!("not an image");
        };
        assert_eq!(sent.data, "");
        let size = &sent.meta.as_ref().unwrap()["rho"];
        assert_eq!(
            (size["width"].as_u64(), size["height"].as_u64()),
            (Some(3), Some(2))
        );
        let uri = sent.uri.as_deref().unwrap();
        assert!(uri.starts_with(IMAGE_REF));
        assert_eq!(frontend.image(uri), Some(image));
        assert_eq!(frontend.image("rho-image:00"), None);
    }

    #[test]
    fn live_blocks_and_tool_calls_are_dated() {
        let frontend = AcpFrontend::new(Path::new("/w"));
        let (id, name, input) = (
            ToolCallId::new("t1"),
            ToolName::new("Read"),
            serde_json::json!({}),
        );
        frontend.send(AgentEvent::Thinking("a"), To::All);
        frontend.send(AgentEvent::Thinking("b"), To::All);
        frontend.send(
            AgentEvent::ToolStart {
                id: &id,
                name: &name,
                input: &input,
                description: None,
                kind: Default::default(),
                titled: false,
            },
            To::All,
        );
        frontend.send(
            AgentEvent::ToolEnd {
                id: &id,
                output: "ok",
                is_error: false,
                diff: None,
                images: &[],
                shown: &[],
            },
            To::All,
        );
        frontend.send(AgentEvent::Text("c"), To::All);
        // The history of a session that opens has no times.
        frontend.send(AgentEvent::Thinking("d"), To::Record);
        let t = frontend.transcript.lock().unwrap();
        let kinds: Vec<String> = (t.updates(false, None).unwrap())
            .map(|(u, _)| {
                let u = serde_json::to_value(&u).unwrap();
                match u["_meta"]["rho"]["at"].as_u64() {
                    Some(at) => {
                        assert!(at > 1_700_000_000_000, "ms since the epoch");
                        "at".into()
                    }
                    None => u["sessionUpdate"].as_str().unwrap().into(),
                }
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "at",
                "agent_thought_chunk",
                "at",
                "tool_call",
                "at",
                "tool_call_update",
                "at",
                "agent_message_chunk",
                "agent_thought_chunk",
            ]
        );
    }

    #[test]
    fn transcript_merges_chunks_and_keeps_two_epochs() {
        let mut t = Transcript::default();
        let out = |id: &str, data: &str| Entry::Output {
            id: ToolCallId::new(id),
            data: data.into(),
        };
        t.push(Entry::Text("a".into()));
        t.push(Entry::Text("b".into()));
        t.push(Entry::Thinking("c".into()));
        t.push(out("t1", "x"));
        t.push(out("t1", "y"));
        t.push(out("t2", "z"));
        assert_eq!(texts(&t, true), ["ab", "c", "xy", "z"]);
        // Terminal output only for terminals.
        assert_eq!(texts(&t, false), ["ab", "c"]);

        t.new_epoch();
        t.push(Entry::Text("second".into()));
        t.new_epoch();
        t.push(Entry::Text("third".into()));
        // The first epoch is gone; text does not merge across epochs.
        assert_eq!(texts(&t, false), ["second", "third"]);
    }

    #[tokio::test]
    async fn nobody_answers_during_a_run_of_the_api() {
        let a = AcpFrontend::new(Path::new("/w"));
        a.set_api_run(true);
        // Without viewers both would wait for one.
        assert!(!a.confirm(None, "Run it?").await);
        let form = Form {
            message: "Which?".into(),
            fields: vec![],
        };
        assert!(matches!(a.ask(&form).await, FormReply::Declined));
    }

    #[test]
    fn a_restored_transcript_keeps_its_id_and_positions() {
        let a = AcpFrontend::new(Path::new("/w"));
        let pos = {
            let mut t = a.transcript.lock().unwrap();
            t.push(Entry::Text("Hel".into()));
            t.new_epoch();
            t.new_epoch();
            t.push(Entry::Thinking("hm".into()));
            t.push(Entry::Text("lo".into()))
        };
        let saved = {
            let t = a.transcript.lock().unwrap();
            SavedTranscript {
                id: a.id.lock().unwrap().clone(),
                dropped: t.dropped as i64,
                current: t.epochs[1] as i64,
                entries: t
                    .entries
                    .iter()
                    .map(|e| serde_json::to_string(e).unwrap())
                    .collect(),
            }
        };
        let b = AcpFrontend::new(Path::new("/w"));
        assert!(!b.restore(SavedTranscript {
            entries: vec!["{}".into()],
            ..saved.clone()
        }));
        assert!(b.restore(saved));
        assert_eq!(*b.id.lock().unwrap(), *a.id.lock().unwrap());
        let mut t = b.transcript.lock().unwrap();
        assert_eq!(texts(&t, false), ["hm", "lo"]);
        assert_eq!(texts_since(&t, false, Some(pos)).unwrap(), [] as [&str; 0]);
        // All of it is saved; a merge into the last entry changes that one.
        assert_eq!(t.clean, 3);
        t.push(Entry::Text("!".into()));
        assert_eq!(t.clean, 2);
    }

    #[test]
    fn a_cursor_resumes_mid_entry_and_counts_dropped_entries() {
        let mut t = Transcript::default();
        let pos = |entry, len| Pos {
            entry,
            len,
            start: 0,
        };
        let first = t.push(Entry::Text("Hel".into()));
        assert_eq!(first, pos(0, 3));
        assert_eq!(t.push(Entry::Text("lo".into())), pos(0, 5));
        let thought = t.push(Entry::Thinking("hm".into()));
        assert_eq!(thought, pos(1, 2));
        // The rest of the text, then what follows.
        assert_eq!(texts_since(&t, false, Some(first)).unwrap(), ["lo", "hm"]);
        assert_eq!(
            texts_since(&t, false, Some(thought)).unwrap(),
            [] as [&str; 0]
        );

        t.new_epoch();
        assert_eq!(t.push(Entry::Text("Next".into())), pos(2, 4));
        t.new_epoch();
        // The first epoch is gone, its positions with it.
        assert!(t.updates(false, Some(first)).is_none());
        assert_eq!(texts_since(&t, false, Some(pos(2, 2))).unwrap(), ["xt"]);
        assert_eq!(
            t.push(Entry::Text("!".into())),
            Pos {
                start: 2,
                ..pos(3, 1)
            }
        );
        // Past the end of an entry, or of the transcript.
        assert!(t.updates(false, Some(pos(2, 9))).is_none());
        assert!(t.updates(false, Some(pos(9, 0))).is_none());
    }
}
