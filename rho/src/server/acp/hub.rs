//! The open sessions, shared by connections.

use std::any::{Any, TypeId};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{AvailableCommand, SessionId};
use futures::future::{AbortHandle, AbortRegistration};

use crate::engine::extension::{Context, NoteType};

use super::frontend::AcpFrontend;
use super::queue::Queued;
use super::{ConnId, SharedSession};

pub(super) struct Entry {
    pub(super) session: SharedSession,
    /// Runs that `session/cancel` aborts: a prompt, and a run for a
    /// triggered message (`watch_inbox`) it may be waiting for.
    pub(super) running: Vec<(u64, AbortHandle)>,
    /// Reachable while a turn holds the session, e.g. to switch profiles.
    pub(super) ctx: Context,
    pub(super) frontend: Arc<AcpFrontend>,
    /// For connections that attach while a turn holds the session.
    pub(super) commands: Vec<AvailableCommand>,
    pub(super) watch: AbortHandle,
    /// Prompts that start one by one when turns end.
    /// shortcut: in memory, lost on a restart; save them with the session
    /// if that loses messages that matter.
    pub(super) queue: VecDeque<Queued>,
    /// A turn was stopped or failed: the queue waits until one ends normally.
    pub(super) held: bool,
}

impl Entry {
    fn idle(&self) -> bool {
        self.running.is_empty() && self.queue.is_empty()
    }

    /// Nobody looks at it, nothing runs and nothing waits: it can go.
    fn unused(&self) -> bool {
        self.idle() && !self.ctx.kept_alive() && self.frontend.viewers.lock().unwrap().is_empty()
    }

    fn abort_runs(&mut self) {
        for (_, abort) in self.running.drain(..) {
            abort.abort();
        }
    }

    fn publish_queue(&self) {
        self.frontend
            .set_queue(self.queue.iter().cloned().collect());
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.watch.abort();
    }
}

/// The open sessions, shared by the connections that use the same hub (all
/// connections of `rho daemon`). Every connection that opened a session sees
/// its updates; a turn keeps running when its connection drops. A session
/// that is unused for `idle_timeout` is saved and unloaded.
pub struct Hub {
    pub(super) sessions: Mutex<HashMap<SessionId, Entry>>,
    /// Sessions that joined another one (ADR 0065), to it. Every method
    /// that takes a client's id resolves it.
    aliases: Mutex<HashMap<SessionId, SessionId>>,
    next_run: AtomicU64,
    next_queued: AtomicU64,
    /// Held while a stored session opens, so two connections that open it at
    /// once share one session. shortcut: all opens wait for each other; a
    /// lock per session if session starts get slow.
    pub(super) opening: tokio::sync::Mutex<()>,
    idle_timeout: Duration,
    /// Signs `ShareFile` links for the web client, see `with_share_key`.
    pub(super) share_key: Option<[u8; 32]>,
    /// See `state`.
    states: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            sessions: Mutex::default(),
            aliases: Mutex::default(),
            next_run: AtomicU64::default(),
            next_queued: AtomicU64::default(),
            opening: tokio::sync::Mutex::default(),
            idle_timeout: Duration::from_secs(30 * 60),
            share_key: None,
            states: Mutex::default(),
        }
    }
}

impl Hub {
    /// How long an unused session stays loaded, 30 minutes by default.
    pub fn with_idle_timeout(self, idle_timeout: Duration) -> Self {
        Self {
            idle_timeout,
            ..self
        }
    }

    /// Web connections get `ShareFile` links signed with a key from `token`,
    /// which `share_key` returns to check them.
    pub fn with_share_key(self, token: &str) -> Self {
        Self {
            share_key: Some(crate::engine::tools::share_file::share_key(token)),
            ..self
        }
    }

    pub fn share_key(&self) -> Option<&[u8; 32]> {
        self.share_key.as_ref()
    }

    /// The hub's value of type `T`, created on first use, like
    /// `Context::state`: for state that all listeners of a daemon share.
    pub(crate) fn state<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut states = self.states.lock().unwrap();
        let state = states
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()));
        state.clone().downcast().expect("slots are keyed by type")
    }

    /// The open session `sid`'s context, e.g. for its sandbox.
    pub fn context(&self, sid: &str) -> Option<Context> {
        let sid = &self.resolve(&SessionId::new(sid));
        let sessions = self.sessions.lock().unwrap();
        sessions.get(sid).map(|e| e.ctx.clone())
    }

    /// The session `sid` stands for: the one it joined, or itself.
    fn resolve(&self, sid: &SessionId) -> SessionId {
        let aliases = self.aliases.lock().unwrap();
        aliases.get(sid).unwrap_or(sid).clone()
    }

    pub(super) fn is_alias(&self, sid: &SessionId) -> bool {
        self.aliases.lock().unwrap().contains_key(sid)
    }

    /// From now on `sid` stands for `target`. The open session `sid` goes;
    /// it is returned, so it ends (`session_end`) outside the lock.
    pub(super) fn alias(&self, sid: &SessionId, target: &SessionId) -> Option<Entry> {
        let mut sessions = self.sessions.lock().unwrap();
        let entry = sessions.remove(sid);
        let mut aliases = self.aliases.lock().unwrap();
        // Aliases of `sid` move along, like in the store.
        for t in aliases.values_mut().filter(|t| *t == sid) {
            *t = target.clone();
        }
        aliases.insert(sid.clone(), target.clone());
        entry
    }

    /// Takes the open session `sid` stands for out of the hub, with its id,
    /// if nothing runs or waits in its queue: a prompt that comes later
    /// finds no session, instead of running in one that ends. It ends
    /// (`session_end`) when the entry is dropped, outside the lock.
    pub(super) fn remove_idle(&self, sid: &SessionId) -> Option<(SessionId, Entry)> {
        let sid = self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let entry = sessions.remove(&sid)?;
        if !entry.idle() {
            sessions.insert(sid, entry);
            return None;
        }
        Some((sid, entry))
    }

    /// Puts an entry of `remove_idle` back.
    pub(super) fn restore(&self, sid: SessionId, entry: Entry) {
        self.sessions.lock().unwrap().insert(sid, entry);
    }

    /// The session, if `conn` opened it.
    pub(super) fn session(
        &self,
        sid: &SessionId,
        conn: ConnId,
    ) -> Option<(SharedSession, Context, Arc<AcpFrontend>)> {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        let e = sessions.get(sid)?;
        e.frontend
            .viewing(conn)
            .then(|| (e.session.clone(), e.ctx.clone(), e.frontend.clone()))
    }

    /// `name` is one of the open session's slash commands.
    pub(super) fn is_command(&self, sid: &SessionId, name: &str) -> bool {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        sessions
            .get(sid)
            .is_some_and(|e| e.commands.iter().any(|c| c.name == name))
    }

    /// An open session, for a connection that attaches to it.
    pub(super) fn open(
        &self,
        sid: &SessionId,
    ) -> Option<(
        SharedSession,
        Context,
        Arc<AcpFrontend>,
        Vec<AvailableCommand>,
    )> {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        let e = sessions.get(sid)?;
        Some((
            e.session.clone(),
            e.ctx.clone(),
            e.frontend.clone(),
            e.commands.clone(),
        ))
    }

    /// Registers a run that a cancel notification should abort, until the
    /// returned `Run` is dropped. With `conn`, only if that connection
    /// opened the session.
    pub(super) fn start_run(
        self: &Arc<Self>,
        sid: &SessionId,
        conn: Option<ConnId>,
    ) -> Option<(SharedSession, Arc<AcpFrontend>, Run, AbortRegistration)> {
        let sid = &self.resolve(sid);
        let (abort, registration) = AbortHandle::new_pair();
        let id = self.next_run.fetch_add(1, Ordering::Relaxed);
        let mut sessions = self.sessions.lock().unwrap();
        let entry = sessions.get_mut(sid)?;
        if conn.is_some_and(|c| !entry.frontend.viewing(c)) {
            return None;
        }
        if entry.running.is_empty() {
            entry.frontend.set_busy(true);
        }
        entry.running.push((id, abort));
        let run = Run {
            hub: self.clone(),
            sid: sid.clone(),
            id,
        };
        Some((
            entry.session.clone(),
            entry.frontend.clone(),
            run,
            registration,
        ))
    }

    /// Adds a prompt to the queue of `sid`, if `conn` opened it: to its
    /// front if it is to run `first` or nothing runs, else to its end.
    pub(super) fn enqueue(&self, sid: &SessionId, conn: ConnId, text: String, first: bool) -> bool {
        let sid = &self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.get_mut(sid).filter(|e| e.frontend.viewing(conn)) else {
            return false;
        };
        let id = self.next_queued.fetch_add(1, Ordering::Relaxed);
        if first || entry.running.is_empty() {
            let first = true;
            entry.queue.push_front(Queued { id, text, first });
        } else {
            entry.queue.push_back(Queued { id, text, first });
        }
        entry.publish_queue();
        true
    }

    /// Moves queued prompt `id` of `sid` to the front and aborts the runs,
    /// if `conn` opened it; the ended run starts it. `false`: not opened. A
    /// prompt that started or is gone already changes nothing.
    pub(super) fn run_now(&self, sid: &SessionId, conn: ConnId, id: u64) -> bool {
        let sid = &self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.get_mut(sid).filter(|e| e.frontend.viewing(conn)) else {
            return false;
        };
        let pos = entry.queue.iter().position(|q| q.id == id);
        if let Some(mut next) = pos.and_then(|i| entry.queue.remove(i)) {
            next.first = true;
            entry.queue.push_front(next);
            entry.publish_queue();
            entry.abort_runs();
        }
        true
    }

    /// Removes queued prompt `id` of `sid` and returns its text, if `conn`
    /// opened it. `Some(None)`: it started or is gone already.
    pub(super) fn unqueue(&self, sid: &SessionId, conn: ConnId, id: u64) -> Option<Option<String>> {
        let sid = &self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let entry = sessions.get_mut(sid).filter(|e| e.frontend.viewing(conn))?;
        let pos = entry.queue.iter().position(|q| q.id == id);
        let text = pos.and_then(|i| entry.queue.remove(i)).map(|q| q.text);
        entry.publish_queue();
        Some(text)
    }

    /// The next queued prompt; from a held queue only one to run first. `ended`: a turn
    /// just ended, normally or not; `None`: only if nothing runs.
    pub(super) fn take_queued(&self, sid: &SessionId, ended: Option<bool>) -> Option<String> {
        let sid = &self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let entry = sessions.get_mut(sid)?;
        match ended {
            Some(normally) => entry.held = !normally,
            None if !entry.running.is_empty() => return None,
            None => {}
        }
        if entry.held && !entry.queue.front().is_some_and(|q| q.first) {
            return None;
        }
        let next = entry.queue.pop_front()?;
        entry.publish_queue();
        Some(next.text)
    }

    /// A run is registered for the session.
    pub(super) fn busy(&self, sid: &SessionId) -> bool {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        sessions.get(sid).is_some_and(|e| !e.running.is_empty())
    }

    /// A question of the session waits for an answer.
    pub(super) fn asking(&self, sid: &SessionId) -> bool {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        sessions.get(sid).is_some_and(|e| e.frontend.asking())
    }

    /// A run of the API is active in the session; clients may not prompt.
    pub(super) fn api_run(&self, sid: &SessionId) -> bool {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        sessions.get(sid).is_some_and(|e| e.frontend.api_run())
    }

    /// The session is open, and nothing runs or waits in its queue.
    pub(super) fn idle(&self, sid: &SessionId) -> bool {
        let sid = &self.resolve(sid);
        let sessions = self.sessions.lock().unwrap();
        sessions.get(sid).is_some_and(Entry::idle)
    }

    /// Aborts the session's runs, if `conn` opened it.
    pub(super) fn cancel(&self, sid: &SessionId, conn: ConnId) {
        let sid = &self.resolve(sid);
        if let Some(entry) = self.sessions.lock().unwrap().get_mut(sid)
            && entry.frontend.viewing(conn)
        {
            entry.held = true;
            entry.abort_runs();
        }
    }

    /// `conn` stops looking at `sid` (`session/close`). The last one to go
    /// cancels the runs.
    pub(super) fn close(self: &Arc<Self>, sid: &SessionId, conn: ConnId) {
        let sid = &self.resolve(sid);
        let mut sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.get_mut(sid) else {
            return;
        };
        let mut viewers = entry.frontend.viewers.lock().unwrap();
        let before = viewers.len();
        viewers.retain(|v| v.conn != conn);
        if viewers.len() == before || !viewers.is_empty() {
            return;
        }
        drop(viewers);
        // Nobody is left to see the queue run.
        entry.queue.clear();
        entry.abort_runs();
        // A run saves it when it ends, see `Run::drop`.
        if entry.unused() {
            self.save(sid);
        }
    }

    /// The connection ended: it stops looking at all sessions. Their runs
    /// go on, and so does a held queue: nobody is left to let it go.
    /// Returns the sessions whose queue may start now.
    pub(super) fn detach(self: &Arc<Self>, conn: ConnId) -> Vec<SessionId> {
        let mut released = vec![];
        for (sid, e) in self.sessions.lock().unwrap().iter_mut() {
            let mut viewers = e.frontend.viewers.lock().unwrap();
            let before = viewers.len();
            viewers.retain(|v| v.conn != conn);
            if viewers.len() == before || !viewers.is_empty() {
                continue;
            }
            drop(viewers);
            if !e.queue.is_empty() {
                e.held = false;
                released.push(sid.clone());
            }
            if e.unused() {
                self.save(sid);
            }
        }
        released
    }

    /// Saves an idle session: notices since the last save, e.g. a
    /// background task's, survive a restart. Then its transcript.
    fn save(self: &Arc<Self>, sid: &SessionId) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (hub, sid) = (self.clone(), sid.clone());
        rt.spawn(async move {
            if let Some((session, ctx, frontend, _)) = hub.open(&sid) {
                let mut session = session.lock().await;
                session.save().await;
                frontend.save_transcript(&ctx).await;
            }
        });
    }

    fn unused(&self, sid: &SessionId) -> Option<bool> {
        self.sessions.lock().unwrap().get(sid).map(Entry::unused)
    }

    /// Runs while `sid` is open: once it was unused for `idle_timeout`,
    /// notes that, saves it and lets go of it. Polls, so the timeout is
    /// up to a 30th longer.
    pub(super) async fn unload_when_idle(hub: Weak<Self>, sid: SessionId) {
        let mut since = None;
        loop {
            let Some(timeout) = hub.upgrade().map(|h| h.idle_timeout) else {
                return;
            };
            tokio::time::sleep(timeout / 30).await;
            let Some(hub) = hub.upgrade() else { return };
            match hub.unused(&sid) {
                None => return,
                Some(false) => since = None,
                Some(true) => {
                    let since = *since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= timeout && hub.unload(&sid, timeout).await {
                        return;
                    }
                }
            }
        }
    }

    /// Unloads `sid` if it is still unused; `false` if it stays. Until the
    /// save is done it stays open: a client that opens it meanwhile
    /// attaches to it instead of loading a store the save has not reached.
    async fn unload(&self, sid: &SessionId, idle: Duration) -> bool {
        let Some((session, ctx, frontend, _)) = self.open(sid) else {
            return true;
        };
        let mut session = session.lock().await;
        if self.unused(sid) != Some(true) {
            return false;
        }
        session.save().await;
        // A session only looked at stays as it was.
        if session.changed() {
            let minutes = idle.as_secs() / 60;
            let text = format!("Unloaded after {minutes} minutes without a client.");
            ctx.notify(NoteType::Info, "Session idle", &text, false);
            session.save().await;
        }
        frontend.save_transcript(&ctx).await;
        let mut sessions = self.sessions.lock().unwrap();
        let unused = sessions.get(sid).is_some_and(Entry::unused);
        if unused {
            sessions.remove(sid);
        }
        unused
    }
}

/// A run registered with `Hub::start_run`.
pub(super) struct Run {
    hub: Arc<Hub>,
    sid: SessionId,
    id: u64,
}

impl Drop for Run {
    fn drop(&mut self) {
        let mut sessions = self.hub.sessions.lock().unwrap();
        if let Some(entry) = sessions.get_mut(&self.sid) {
            entry.running.retain(|(id, _)| *id != self.id);
            // A turn ended: the transcript is saved with the session, so a
            // restart keeps the clients' cursors (ADR 0074).
            if entry.running.is_empty() {
                entry.frontend.set_busy(false);
                self.hub.save(&self.sid);
            }
        }
    }
}
