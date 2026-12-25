//! Session persistence in SQLite.
//!
//! Every session opens its own [`Store`] (its own connection), so sessions can
//! use different database files (`Agent::sessions_db`). Several connections
//! and processes can share one file: WAL mode plus a busy timeout.
//!
//! Compaction does not delete anything: it starts a new `epoch` and writes the
//! summary history under it. A session's history is the messages of its
//! current epoch; older epochs stay for search. `seq` grows across epochs.
//!
//! Extensions get read access through `Context::store`; writes are crate-only,
//! except for projects (`projects.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use crate::engine::extension::{Diff, ProfileId};
use crate::engine::feature::FeatureId;
use crate::provider::{Content, Message, ModelSpec, Role, Thinking, ToolCallId, Usage};

mod features;
pub(crate) mod migrations;
mod requests;
mod stats;
pub use requests::RequestRecord;
pub(crate) use requests::{Sent, parse_turn, recorded};
pub use stats::{SessionUsage, Stats};

/// Edit diffs and streamed outputs older than this are deleted; the call
/// then shows its output for the model only.
const DIFF_DAYS: i64 = 7;

const COLUMNS: &str = "id, cwd, additional_dirs, title, model, thinking, input_tokens, \
    output_tokens, cache_read_tokens, cache_write_tokens, last_input_tokens, last_output_tokens, \
    last_cache_read_tokens, last_cache_write_tokens, cost, epoch, profile, features, \
    extension_state, created_at, updated_at, alias_of, epoch_requests, project, unread, forked_from";

pub const MASK: &str = "REDACTED";

/// A session database. Cheap to clone; clones share the connection.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    conn: Arc<Mutex<Connection>>,
}

/// A stored session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub cwd: PathBuf,
    pub additional_dirs: Vec<PathBuf>,
    pub title: Option<String>,
    pub model: ModelSpec,
    pub thinking: Thinking,
    pub usage: Usage,
    /// Usage of the latest request.
    pub last_usage: Usage,
    pub cost: f64,
    /// Number of compactions.
    pub epoch: i64,
    /// Model requests since the epoch started.
    pub epoch_requests: u32,
    pub profile: ProfileId,
    /// The features that are on.
    pub features: Vec<FeatureId>,
    /// Values extensions keep with the session, see `Context::set_stored`.
    pub extension_state: serde_json::Map<String, serde_json::Value>,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
    /// The session this one joined, see `Store::join`.
    pub alias_of: Option<SessionId>,
    /// The project it belongs to (ADR 0078).
    pub project: Option<String>,
    /// A turn ended and the user has not seen it, see `Store::set_unread`.
    pub unread: bool,
    /// The session it is a fork of (ADR 0098).
    pub forked_from: Option<SessionId>,
}

/// A title the model set and where its turn starts (ADR 0097).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TitleStart {
    /// `seq` of the first block of the turn; what came before has a smaller
    /// one, also in older epochs.
    pub seq: i64,
    pub title: String,
    /// When the turn started, Unix milliseconds.
    pub at: i64,
    /// Prompts until the next title.
    pub prompts: i64,
    /// A `SetSessionTitle` call of the turn, so clients find it in their transcript.
    pub call: Option<ToolCallId>,
}

/// A title that is not the session's last one: an earlier task in it (ADR 0099).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EarlierTitle {
    /// See `TitleStart`.
    pub seq: i64,
    pub title: String,
    /// When its last answer came, Unix milliseconds.
    pub ended_at: i64,
}

/// Tags rho derives from the session: `project:<name>` from its project,
/// `api`, `user:<name>` and `preset:<name>` from its row in `api_sessions`,
/// `agent` and `parent:<id>` from its row in `agent_sessions`.
pub(crate) fn derived_tag(tag: &str) -> bool {
    tag == "api"
        || tag == "agent"
        || ["project:", "user:", "preset:", "parent:"]
            .iter()
            .any(|p| tag.starts_with(p))
}

/// A session's tags (ADR 0083): its `own` ones, from `Store::tags`, plus
/// `project:<name>` while it belongs to a project, sorted.
pub fn tags(mut own: Vec<String>, project: Option<&str>) -> Vec<String> {
    if let Some(project) = project {
        own.push(format!("project:{project}"));
    }
    own.sort();
    own
}

/// The ACP frontend's transcript, see `Store::save_transcript`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedTranscript {
    pub id: String,
    /// Entries before it are no longer kept.
    pub dropped: i64,
    /// Where the current epoch starts in `entries`.
    pub current: i64,
    /// The entries from `dropped` on (from `from` when saved), as JSON.
    pub entries: Vec<String>,
}

/// One page of `Store::list`, newest first.
#[derive(Debug)]
pub struct Page {
    pub sessions: Vec<SessionInfo>,
    /// Pass to `Store::list` for the next page; `None` on the last one.
    pub next: Option<String>,
}

/// A stored message of any epoch, see `Store::messages`.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredMessage {
    pub seq: i64,
    pub epoch: i64,
    pub message: Message,
    /// Unix milliseconds.
    pub created_at: i64,
}

/// What `Store::save_state` writes besides messages.
pub(crate) struct State {
    pub id: SessionId,
    pub cwd: PathBuf,
    pub additional_dirs: Vec<PathBuf>,
    pub title: Option<String>,
    pub model: ModelSpec,
    pub thinking: Thinking,
    pub usage: Usage,
    pub last_usage: Usage,
    pub cost: f64,
    pub epoch_requests: u32,
    pub profile: ProfileId,
    pub features: Vec<FeatureId>,
    pub extension_state: serde_json::Map<String, serde_json::Value>,
    pub project: Option<String>,
}

/// A stored session ready to continue: its info, the `seq` of the first
/// item of the current epoch, and that epoch's messages.
pub(crate) struct Loaded {
    pub info: SessionInfo,
    pub base: i64,
    pub history: Vec<Message>,
    /// Tool calls of the epoch that started to run, see `Store::mark_started`.
    pub started: Vec<ToolCallId>,
}

/// A stored block with its row's `seq`, `epoch` and `created_at`.
type BlockRow = (i64, i64, Role, Content, i64);

/// Joins consecutive blocks of one role and epoch into messages; a
/// message's `seq` and `created_at` are its first block's.
fn group(rows: Vec<BlockRow>) -> Vec<StoredMessage> {
    let mut out: Vec<StoredMessage> = vec![];
    for (seq, epoch, role, block, created_at) in rows {
        match out.last_mut() {
            Some(m) if m.epoch == epoch && m.message.role == role => m.message.content.push(block),
            _ => out.push(StoredMessage {
                seq,
                epoch,
                message: Message {
                    role,
                    content: vec![block],
                },
                created_at,
            }),
        }
    }
    out
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

/// Reads `seq, epoch, role, block, created_at` rows.
fn read_blocks(rows: &mut rusqlite::Rows, id: &SessionId) -> Result<Vec<BlockRow>> {
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let role = match row.get_ref(2)?.as_str()? {
            "user" => Role::User,
            _ => Role::Assistant,
        };
        let block = serde_json::from_str(row.get_ref(3)?.as_str()?)
            .with_context(|| format!("session {id}: item {seq}"))?;
        out.push((seq, row.get(1)?, role, block, row.get(4)?));
    }
    Ok(out)
}

fn tool_call_id(block: &Content) -> Option<&ToolCallId> {
    match block {
        Content::ToolUse { id, .. } => Some(id),
        Content::ToolResult { tool_use_id, .. } => Some(tool_use_id),
        _ => None,
    }
}

/// `$RHO_SESSIONS_DB`, else `sessions.db` in the config dir.
pub fn default_path() -> PathBuf {
    std::env::var_os("RHO_SESSIONS_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::config_dir().join("sessions.db"))
}

crate::id_type! {
    /// A session's id; ACP clients and the store address sessions by it.
    pub SessionId
}

impl SessionId {
    /// A UUIDv7: unique across processes, sorts by creation time.
    pub fn generate() -> Self {
        Self::new(new_session_id())
    }
}

fn new_session_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("random session id");
    b[..6].copy_from_slice(&(now_ms() as u64).to_be_bytes()[2..]);
    b[6] = 0x70 | (b[6] & 0x0f);
    b[8] = 0x80 | (b[8] & 0x3f);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Lock files of the databases this process opened, held until it exits.
static LOCKS: Mutex<Vec<(PathBuf, std::fs::File)>> = Mutex::new(vec![]);

/// Takes `<path>.lock` for this process: one process writes a database, so
/// open sessions are never written by two. Several stores of one process
/// share it.
fn lock(path: &Path) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let dir = dir
        .canonicalize()
        .with_context(|| format!("resolving {}", dir.display()))?;
    let mut name = path
        .file_name()
        .context("no database file name")?
        .to_owned();
    name.push(".lock");
    let lock_path = dir.join(name);
    let mut locks = LOCKS.lock().unwrap();
    if locks.iter().any(|(p, _)| *p == lock_path) {
        return Ok(());
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => bail!(
            "{} is in use by another rho process (the daemon?); connect through it with `rho acp --daemon`",
            path.display()
        ),
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("locking {}", lock_path.display()));
        }
    }
    locks.push((lock_path, file));
    Ok(())
}

pub(crate) fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("path is not UTF-8: {}", path.display()))
}

fn int(n: u64) -> Result<i64> {
    Ok(i64::try_from(n)?)
}

impl Store {
    /// Opens (or creates) the database and brings its schema up to date.
    pub fn open(path: impl Into<PathBuf>) -> Result<Store> {
        let path = path.into();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        lock(&path)?;
        let conn =
            Connection::open(&path).with_context(|| format!("opening {}", path.display()))?;
        Self::init(conn, path)
    }

    /// `open`, or if another process (the daemon) holds the database, a
    /// connection without the process lock, for short writes from the CLI.
    /// SQLite's own locking keeps those safe. That connection does not
    /// migrate, so the schema must be this build's.
    pub(crate) fn open_beside_daemon(path: PathBuf) -> Result<Store> {
        if let Ok(store) = Self::open(&path) {
            return Ok(store);
        }
        let conn =
            Connection::open(&path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if usize::try_from(version)? != migrations::MIGRATIONS.len() {
            bail!(
                "{} has schema version {version}, this rho needs {}: restart the daemon with this build first",
                path.display(),
                migrations::MIGRATIONS.len()
            );
        }
        Ok(Store {
            path,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// A private in-memory database, for tests.
    pub fn memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?, ":memory:".into())
    }

    fn init(mut conn: Connection, path: PathBuf) -> Result<Store> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // One that reads first and then writes fails at once if another
        // process wrote in between, so all wait for the lock at their start.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        let fk: bool = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        if !fk {
            bail!("SQLite was built without foreign key support");
        }
        let tx = conn.transaction()?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = usize::try_from(version)?;
        if version > migrations::MIGRATIONS.len() {
            bail!(
                "{} has schema version {version}, this rho knows {}",
                path.display(),
                migrations::MIGRATIONS.len()
            );
        }
        for (i, sql) in migrations::MIGRATIONS.iter().enumerate().skip(version) {
            tx.execute_batch(sql)
                .with_context(|| format!("migrating {} to {}", path.display(), i + 1))?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
        }
        if version < migrations::REQUESTS_MIGRATION {
            requests::backfill(&tx).context("filling requests from turn notes")?;
        }
        tx.commit()?;
        Ok(Store {
            path,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `f` on the connection off the async runtime.
    pub(crate) async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || f(&mut conn.lock().unwrap())).await?
    }

    pub async fn session(&self, id: &SessionId) -> Result<Option<SessionInfo>> {
        let id = id.clone();
        self.call(move |c| {
            let sql = format!("SELECT {COLUMNS} FROM sessions WHERE id = ?1");
            c.query_row(&sql, [&id], read_info).optional()?.transpose()
        })
        .await
    }

    /// Sessions with messages by last update, newest first, optionally only
    /// those in `cwd`.
    /// `cursor` is `Page::next` of the previous page.
    pub async fn list(
        &self,
        cwd: Option<&Path>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Page> {
        let cwd = cwd.map(path_str).transpose()?.map(str::to_string);
        let after = match cursor {
            Some(c) => {
                let (at, id) = c.split_once(':').context("bad cursor")?;
                Some((at.parse::<i64>().context("bad cursor")?, id.to_string()))
            }
            None => None,
        };
        self.call(move |c| {
            let sql = format!(
                "SELECT {COLUMNS} FROM sessions
                 WHERE (?1 IS NULL OR cwd = ?1)
                   AND (?2 IS NULL OR (updated_at, id) < (?2, ?3))
                   AND EXISTS (SELECT 1 FROM items WHERE session_id = sessions.id)
                 ORDER BY updated_at DESC, id DESC LIMIT ?4"
            );
            let (at, id) = after.unzip();
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map(params![cwd, at, id, limit as i64 + 1], read_info)?;
            let mut sessions = rows.map(|r| r?).collect::<Result<Vec<_>>>()?;
            let next = (sessions.len() > limit).then(|| {
                sessions.truncate(limit);
                let last = sessions.last().unwrap();
                format!("{}:{}", last.updated_at, last.id)
            });
            Ok(Page { sessions, next })
        })
        .await
    }

    /// The session's current history (messages since the last compaction).
    pub async fn history(&self, id: &SessionId) -> Result<Vec<Message>> {
        Ok(self.load(id).await?.map(|l| l.history).unwrap_or_default())
    }

    /// All messages of the session, older epochs included, by `seq`. A
    /// message's `seq` is that of its first block, so they have gaps.
    pub async fn messages(&self, id: &SessionId) -> Result<Vec<StoredMessage>> {
        self.messages_from(id, 0).await
    }

    /// `messages` from `seq` on; `seq` should start a message.
    pub async fn messages_from(&self, id: &SessionId, seq: i64) -> Result<Vec<StoredMessage>> {
        let id = id.clone();
        self.call(move |c| {
            let mut stmt = c.prepare(
                "SELECT seq, epoch, role, block, created_at FROM items
                 WHERE session_id = ?1 AND seq >= ?2 ORDER BY seq",
            )?;
            let rows = read_blocks(&mut stmt.query(params![id, seq])?, &id)?;
            Ok(group(rows))
        })
        .await
    }

    /// The messages a fork before `seq` (see `fork`) starts with: those of
    /// its epoch and the one before.
    pub(crate) async fn messages_before(
        &self,
        id: &SessionId,
        seq: i64,
    ) -> Result<Vec<StoredMessage>> {
        let id = id.clone();
        self.call(move |c| {
            let (epoch, _) = last_said(c, &id, seq)?;
            let mut stmt = c.prepare(
                "SELECT seq, epoch, role, block, created_at FROM items
                 WHERE session_id = ?1 AND seq < ?2 AND epoch IN (?3 - 1, ?3) ORDER BY seq",
            )?;
            let rows = read_blocks(&mut stmt.query(params![id, seq, epoch])?, &id)?;
            Ok(group(rows))
        })
        .await
    }

    pub(crate) async fn load(&self, id: &SessionId) -> Result<Option<Loaded>> {
        let id = id.clone();
        self.call(move |c| {
            let tx = c.transaction()?;
            let sql = format!("SELECT {COLUMNS} FROM sessions WHERE id = ?1");
            let Some(info) = tx.query_row(&sql, [&id], read_info).optional()? else {
                return Ok(None);
            };
            let info = info?;
            let mut stmt = tx.prepare(
                "SELECT seq, epoch, role, block, created_at FROM items
                 WHERE session_id = ?1 AND epoch = ?2 ORDER BY seq",
            )?;
            let rows = read_blocks(&mut stmt.query(params![id, info.epoch])?, &id)?;
            drop(stmt);
            // Saves append and rewrite from a `seq` on, so a gap is a bug.
            for (i, (seq, ..)) in rows.iter().enumerate() {
                if *seq != rows[0].0 + i as i64 {
                    bail!("session {id}: items are not contiguous at seq {seq}");
                }
            }
            let base = match rows.first() {
                Some(r) => r.0,
                None => tx.query_row(
                    "SELECT COALESCE(MAX(seq) + 1, 0) FROM items WHERE session_id = ?1",
                    [&id],
                    |r| r.get(0),
                )?,
            };
            let mut stmt = tx.prepare(
                "SELECT tool_call_id FROM items WHERE session_id = ?1 AND epoch = ?2
                     AND started_at IS NOT NULL",
            )?;
            let started = stmt
                .query_map(params![id, info.epoch], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let history = group(rows).into_iter().map(|m| m.message).collect();
            Ok(Some(Loaded {
                info,
                base,
                history,
                started,
            }))
        })
        .await
    }

    /// Creates or updates the session row.
    pub(crate) async fn save_state(&self, s: State) -> Result<()> {
        self.call(move |c| {
            let now = now_ms();
            c.execute(
                "INSERT INTO sessions (id, cwd, additional_dirs, title, model, thinking,
                     input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                     last_input_tokens, last_output_tokens, last_cache_read_tokens,
                     last_cache_write_tokens, cost, profile, features, extension_state,
                     created_at, updated_at, epoch_requests, project)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15, ?17, ?18, ?19, ?16, ?16, ?20, ?21)
                 ON CONFLICT (id) DO UPDATE SET
                     additional_dirs = excluded.additional_dirs,
                     title = COALESCE(excluded.title, title),
                     model = excluded.model,
                     thinking = excluded.thinking,
                     input_tokens = excluded.input_tokens,
                     output_tokens = excluded.output_tokens,
                     cache_read_tokens = excluded.cache_read_tokens,
                     cache_write_tokens = excluded.cache_write_tokens,
                     last_input_tokens = excluded.last_input_tokens,
                     last_output_tokens = excluded.last_output_tokens,
                     last_cache_read_tokens = excluded.last_cache_read_tokens,
                     last_cache_write_tokens = excluded.last_cache_write_tokens,
                     cost = excluded.cost,
                     epoch_requests = excluded.epoch_requests,
                     profile = excluded.profile,
                     features = excluded.features,
                     extension_state = excluded.extension_state,
                     project = excluded.project,
                     updated_at = excluded.updated_at",
                params![
                    s.id,
                    path_str(&s.cwd)?,
                    serde_json::to_string(&s.additional_dirs)?,
                    s.title,
                    s.model,
                    s.thinking.as_str(),
                    int(s.usage.input)?,
                    int(s.usage.output)?,
                    int(s.usage.cache_read)?,
                    int(s.usage.cache_write)?,
                    int(s.last_usage.input)?,
                    int(s.last_usage.output)?,
                    int(s.last_usage.cache_read)?,
                    int(s.last_usage.cache_write)?,
                    s.cost,
                    now,
                    s.profile,
                    serde_json::to_string(&s.features)?,
                    serde_json::to_string(&s.extension_state)?,
                    s.epoch_requests,
                    s.project,
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Replaces the session's items from `seq` on with `blocks`; with `seq`
    /// past the end it appends. `epoch` becomes the session's epoch.
    pub(crate) async fn save_items(
        &self,
        id: &SessionId,
        epoch: i64,
        seq: i64,
        blocks: Vec<(Role, Content)>,
    ) -> Result<()> {
        let id = id.clone();
        self.call(move |c| {
            let now = now_ms();
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM items WHERE session_id = ?1 AND seq >= ?2",
                params![id, seq],
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO items (session_id, seq, epoch, role, block, text, tool_call_id,
                     created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for (i, (role, block)) in blocks.iter().enumerate() {
                insert.execute(params![
                    id,
                    seq + i as i64,
                    epoch,
                    role_str(*role),
                    serde_json::to_string(block)?,
                    plain_text(std::slice::from_ref(block)),
                    tool_call_id(block),
                    now,
                ])?;
            }
            drop(insert);
            tx.execute(
                "UPDATE sessions SET updated_at = ?2, epoch = ?3 WHERE id = ?1",
                params![id, now, epoch],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Saves the frontend's transcript `t`, whose `entries` start at
    /// `from`. `whole`: it was never saved, `t` has all of it. Otherwise
    /// only if the saved one is the same transcript; `false` if not saved
    /// (also when the session is not stored yet).
    pub(crate) async fn save_transcript(
        &self,
        id: &SessionId,
        t: SavedTranscript,
        from: i64,
        whole: bool,
    ) -> Result<bool> {
        let id = id.clone();
        self.call(move |c| {
            let tx = c.transaction()?;
            if whole {
                tx.execute("DELETE FROM transcripts WHERE session_id = ?1", [&id])?;
            } else {
                // Gone after a `redact`: what is in memory may hold the phrase.
                let same: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM transcripts WHERE session_id = ?1 AND id = ?2)",
                    params![id, t.id],
                    |r| r.get(0),
                )?;
                if !same {
                    return Ok(false);
                }
            }
            let saved = tx.execute(
                "INSERT INTO transcripts (session_id, id, dropped, current, epoch, updated_at)
                 SELECT id, ?2, ?3, ?4, epoch, updated_at FROM sessions WHERE id = ?1
                 ON CONFLICT (session_id) DO UPDATE SET dropped = excluded.dropped,
                     current = excluded.current, epoch = excluded.epoch,
                     updated_at = excluded.updated_at",
                params![id, t.id, t.dropped, t.current],
            )?;
            if saved == 0 {
                return Ok(false);
            }
            tx.execute(
                "DELETE FROM transcript_entries WHERE session_id = ?1 AND (entry < ?2 OR entry >= ?3)",
                params![id, t.dropped, from],
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO transcript_entries (session_id, entry, data) VALUES (?1, ?2, ?3)",
            )?;
            for (i, data) in t.entries.iter().enumerate() {
                insert.execute(params![id, from + i as i64, data])?;
            }
            drop(insert);
            tx.commit()?;
            Ok(true)
        })
        .await
    }

    /// The saved transcript of the session, if the session did not change
    /// since (same `epoch` and `updated_at`).
    pub async fn transcript(&self, id: &SessionId) -> Result<Option<SavedTranscript>> {
        let id = id.clone();
        self.call(move |c| {
            let saved = c
                .query_row(
                    "SELECT t.id, t.dropped, t.current FROM transcripts t
                     JOIN sessions s ON s.id = t.session_id
                     WHERE t.session_id = ?1 AND t.epoch = s.epoch AND t.updated_at = s.updated_at",
                    [&id],
                    |r| {
                        Ok(SavedTranscript {
                            id: r.get(0)?,
                            dropped: r.get(1)?,
                            current: r.get(2)?,
                            entries: vec![],
                        })
                    },
                )
                .optional()?;
            let Some(mut saved) = saved else {
                return Ok(None);
            };
            let mut stmt = c.prepare(
                "SELECT entry, data FROM transcript_entries WHERE session_id = ?1 ORDER BY entry",
            )?;
            let rows = stmt.query_map([&id], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))?;
            for (i, row) in rows.enumerate() {
                let (entry, data) = row?;
                // A gap: not what was saved.
                if entry != saved.dropped + i as i64 {
                    return Ok(None);
                }
                saved.entries.push(data);
            }
            if saved.current > saved.entries.len() as i64 {
                return Ok(None);
            }
            Ok(Some(saved))
        })
        .await
    }

    /// Saves the diffs of Edit calls, by tool call, and deletes diffs older
    /// than `DIFF_DAYS`.
    pub(crate) async fn save_diffs(
        &self,
        id: &SessionId,
        diffs: Vec<(ToolCallId, Diff)>,
    ) -> Result<()> {
        let id = id.clone();
        self.call(move |c| {
            let now = now_ms();
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM diffs WHERE created_at < ?1",
                [now - DIFF_DAYS * 24 * 3600 * 1000],
            )?;
            let mut insert = tx.prepare(
                "INSERT OR REPLACE INTO diffs (session_id, tool_use_id, path, old, new, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (call, d) in &diffs {
                insert.execute(params![id, call, path_str(&d.path)?, d.old, d.new, now])?;
            }
            drop(insert);
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// `save_items` with the blocks of `messages`.
    #[cfg(test)]
    async fn save_messages(
        &self,
        id: &SessionId,
        epoch: i64,
        seq: i64,
        messages: Vec<Message>,
    ) -> Result<()> {
        let blocks = messages
            .into_iter()
            .flat_map(|m| m.content.into_iter().map(move |b| (m.role, b)))
            .collect();
        self.save_items(id, epoch, seq, blocks).await
    }

    /// Notes that tool call `call` started to run: after a restart it must
    /// not run again unless its tool allows that.
    pub(crate) async fn mark_started(&self, id: &SessionId, call: &ToolCallId) -> Result<()> {
        let (id, call) = (id.clone(), call.clone());
        self.call(move |c| {
            c.execute(
                "UPDATE items SET started_at = ?3
                 WHERE session_id = ?1 AND tool_call_id = ?2
                     AND json_extract(block, '$.type') = 'tool_use'",
                params![id, call, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// Saves what tool calls streamed with their results, and deletes
    /// outputs older than `DIFF_DAYS`.
    pub(crate) async fn save_outputs(
        &self,
        id: &SessionId,
        outputs: Vec<(ToolCallId, String)>,
    ) -> Result<()> {
        let id = id.clone();
        self.call(move |c| {
            let tx = c.transaction()?;
            tx.execute(
                "UPDATE items SET display = NULL WHERE display IS NOT NULL AND created_at < ?1",
                [now_ms() - DIFF_DAYS * 24 * 3600 * 1000],
            )?;
            for (call, output) in &outputs {
                tx.execute(
                    "UPDATE items SET display = json_object('terminal', ?3)
                     WHERE session_id = ?1 AND tool_call_id = ?2
                         AND json_extract(block, '$.type') = 'tool_result'",
                    params![id, call, output],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The saved streamed outputs of the session's tool calls, by call.
    pub async fn outputs(&self, id: &SessionId) -> Result<HashMap<ToolCallId, String>> {
        let id = id.clone();
        self.call(move |c| {
            let mut stmt = c.prepare(
                "SELECT tool_call_id, json_extract(display, '$.terminal') FROM items
                 WHERE session_id = ?1 AND json_extract(display, '$.terminal') IS NOT NULL",
            )?;
            let rows = stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    /// The session's saved Edit diffs, by tool call.
    pub async fn diffs(&self, id: &SessionId) -> Result<HashMap<ToolCallId, Diff>> {
        let id = id.clone();
        self.call(move |c| {
            let mut stmt =
                c.prepare("SELECT tool_use_id, path, old, new FROM diffs WHERE session_id = ?1")?;
            let rows = stmt.query_map([&id], |r| {
                let path: String = r.get(1)?;
                let diff = Diff {
                    path: path.into(),
                    old: r.get(2)?,
                    new: r.get(3)?,
                };
                Ok((r.get(0)?, diff))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    /// Replaces `phrase` with `MASK` in everything stored for all sessions, see
    /// `redact_content`. Deleted bytes are zeroed and the WAL
    /// is checkpointed, so no copy stays in the files. Returns the number of
    /// changed blocks and sessions.
    pub(crate) async fn redact(&self, phrase: &str) -> Result<(usize, usize)> {
        let phrase = phrase.to_string();
        // The content column is serde_json output, so it holds the phrase escaped the same way.
        let escaped = serde_json::to_string(&phrase)?;
        let escaped = escaped[1..escaped.len() - 1].to_string();
        self.call(move |c| {
            c.pragma_update(None, "secure_delete", true)?;
            let tx = c.transaction()?;
            let mut rows = vec![];
            {
                let mut stmt = tx.prepare(
                    "SELECT session_id, seq, block FROM items WHERE instr(block, ?1) > 0",
                )?;
                let mut q = stmt.query([&escaped])?;
                while let Some(r) = q.next()? {
                    let (id, seq): (SessionId, i64) = (r.get(0)?, r.get(1)?);
                    let block: Content = serde_json::from_str(r.get_ref(2)?.as_str()?)
                        .with_context(|| format!("session {id}: item {seq}"))?;
                    let mut content = vec![block];
                    if redact_content(&mut content, &phrase) {
                        rows.push((id, seq, content));
                    }
                }
            }
            let mut sessions = std::collections::HashSet::new();
            for (id, seq, content) in &rows {
                tx.execute(
                    "UPDATE items SET block = ?3, text = ?4 WHERE session_id = ?1 AND seq = ?2",
                    params![
                        id,
                        seq,
                        serde_json::to_string(&content[0])?,
                        plain_text(content)
                    ],
                )?;
                sessions.insert(id.clone());
            }
            let mut stmt = tx.prepare(
                "UPDATE sessions SET title = replace(title, ?1, ?2) WHERE instr(title, ?1) > 0
                 RETURNING id",
            )?;
            for id in stmt.query_map([phrase.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            let mut stmt = tx.prepare(
                "UPDATE session_titles SET title = replace(title, ?1, ?2)
                 WHERE instr(title, ?1) > 0 RETURNING session_id",
            )?;
            for id in stmt.query_map([phrase.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            let mut stmt = tx.prepare(
                "UPDATE diffs SET path = replace(path, ?1, ?2), old = replace(old, ?1, ?2),
                     new = replace(new, ?1, ?2)
                 WHERE instr(path, ?1) > 0 OR instr(old, ?1) > 0 OR instr(new, ?1) > 0
                 RETURNING session_id",
            )?;
            for id in stmt.query_map([phrase.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            let mut stmt = tx.prepare(
                "UPDATE api_runs SET text = replace(text, ?1, ?2), error = replace(error, ?1, ?2)
                 WHERE instr(text, ?1) > 0 OR instr(error, ?1) > 0 RETURNING session_id",
            )?;
            for id in stmt.query_map([phrase.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            for (table, id, column) in [
                ("items", "session_id", "display"),
                ("sessions", "id", "extension_state"),
                ("api_runs", "session_id", "output"),
                ("api_runs", "session_id", "result"),
                // No longer read, but still there.
                ("messages", "session_id", "content"),
            ] {
                sessions.extend(redact_json(&tx, table, id, column, &phrase, &escaped)?);
            }
            tx.execute(
                "UPDATE messages SET text = replace(text, ?1, ?2) WHERE instr(text, ?1) > 0",
                [phrase.as_str(), MASK],
            )?;
            // Changed thinking has no valid signature.
            tx.execute(
                "DELETE FROM api_thinking WHERE instr(blocks, ?1) > 0",
                [&escaped],
            )?;
            // Saved transcripts may hold the phrase; the open ones are not saved again.
            tx.execute("DELETE FROM transcripts", [])?;
            // The History index reads the changed sessions again.
            let now = now_ms();
            for id in &sessions {
                tx.execute(
                    "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
                    params![id, now],
                )?;
            }
            tx.commit()?;
            c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            Ok((rows.len(), sessions.len()))
        })
        .await
    }

    /// Copies stored session `id` with all its epochs, diffs, outputs and
    /// title starts to a new session `to` with `title`, and appends `notes`
    /// to its history as user blocks. With `before`, the copy ends in the
    /// epoch of `last_said`: a compaction after it is left out.
    pub(crate) async fn fork(
        &self,
        id: &SessionId,
        to: &SessionId,
        title: &str,
        notes: Vec<Content>,
        before: Option<i64>,
    ) -> Result<()> {
        let (id, to, title) = (id.clone(), to.clone(), title.to_string());
        self.call(move |c| {
            let now = now_ms();
            let tx = c.transaction()?;
            let end = before.map(|seq| last_said(&tx, &id, seq)).transpose()?;
            let last_epoch = end.map(|(epoch, _)| epoch);
            // Every column but id, title, the timestamps and what is only about the original.
            let own = [
                "id",
                "title",
                "created_at",
                "updated_at",
                "alias_of",
                "unread",
                "forked_from",
            ];
            let copied = COLUMNS
                .split(", ")
                .filter(|c| !own.contains(c))
                .collect::<Vec<_>>()
                .join(", ");
            let n = tx.execute(
                &format!(
                    "INSERT INTO sessions (id, title, created_at, updated_at, forked_from, {copied})
                     SELECT ?2, ?3, ?4, ?4, ?1, {copied} FROM sessions WHERE id = ?1"
                ),
                params![id, to, title, now],
            )?;
            if n == 0 {
                bail!("unknown session {id}");
            }
            tx.execute(
                "INSERT INTO items (session_id, seq, epoch, role, block, text, tool_call_id,
                     started_at, display, created_at)
                 SELECT ?2, seq, epoch, role, block, text, tool_call_id, started_at, display,
                     created_at
                 FROM items WHERE session_id = ?1
                     AND (?3 IS NULL OR seq < ?3 AND epoch <= ?4)",
                params![id, to, before, last_epoch],
            )?;
            if let Some((epoch, at)) = end {
                rewind(&tx, &id, &to, epoch, at)?;
            }
            tx.execute(
                "INSERT INTO session_tags (session_id, tag)
                 SELECT ?2, tag FROM session_tags WHERE session_id = ?1",
                params![id, to],
            )?;
            tx.execute(
                "INSERT INTO session_titles (session_id, seq, title)
                 SELECT ?2, seq, title FROM session_titles
                 WHERE session_id = ?1 AND (?3 IS NULL OR seq < ?3)",
                params![id, to, before],
            )?;
            tx.execute(
                "INSERT INTO diffs (session_id, tool_use_id, path, old, new, created_at)
                 SELECT ?2, tool_use_id, path, old, new, created_at
                 FROM diffs WHERE session_id = ?1 AND tool_use_id IN (
                     SELECT tool_call_id FROM items WHERE session_id = ?2)",
                params![id, to],
            )?;
            for note in &notes {
                tx.execute(
                    "INSERT INTO items (session_id, seq, epoch, role, block, text, created_at)
                     SELECT ?1, COALESCE(MAX(i.seq) + 1, 0), s.epoch, 'user', ?2, ?3, ?4
                     FROM sessions s LEFT JOIN items i ON i.session_id = s.id WHERE s.id = ?1",
                    params![
                        to,
                        serde_json::to_string(note)?,
                        plain_text(std::slice::from_ref(note)),
                        now
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// The own tags of each of `ids` that has any (ADR 0083), plus `api`,
    /// `user:<name>` and `preset:<name>` for sessions of the API, and
    /// `agent` and `parent:<id>` for sub agents (ADR 0095), sorted.
    pub async fn tags(&self, ids: &[SessionId]) -> Result<HashMap<SessionId, Vec<String>>> {
        let ids = serde_json::to_string(ids)?;
        self.call(move |c| {
            let mut stmt = c.prepare(
                "WITH ids AS (SELECT value FROM json_each(?1))
                 SELECT session_id, tag FROM session_tags WHERE session_id IN ids
                 UNION SELECT session_id, 'api' FROM api_sessions WHERE session_id IN ids
                 UNION SELECT session_id, 'user:' || user FROM api_sessions
                     WHERE session_id IN ids
                 UNION SELECT session_id, 'preset:' || preset FROM api_sessions
                     WHERE session_id IN ids
                 UNION SELECT session_id, 'agent' FROM agent_sessions WHERE session_id IN ids
                 UNION SELECT session_id, 'parent:' || parent FROM agent_sessions
                     WHERE session_id IN ids
                 ORDER BY tag",
            )?;
            let mut tags = HashMap::<SessionId, Vec<String>>::new();
            for row in stmt.query_map([ids], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (id, tag) = row?;
                tags.entry(id).or_default().push(tag);
            }
            Ok(tags)
        })
        .await
    }

    /// Whether a turn ended that the user has not seen (ADR 0096). Keeps
    /// `updated_at`: the session itself did not change.
    pub(crate) async fn set_unread(&self, id: &SessionId, unread: bool) -> Result<()> {
        let id = id.clone();
        self.call(move |c| {
            c.execute(
                "UPDATE sessions SET unread = ?2 WHERE id = ?1 AND unread <> ?2",
                params![id, unread],
            )?;
            Ok(())
        })
        .await
    }

    /// Replaces the session's own tags; derived ones in `tags` are skipped.
    pub(crate) async fn set_tags(&self, id: &SessionId, mut tags: Vec<String>) -> Result<()> {
        tags.retain(|t| !derived_tag(t));
        let id = id.clone();
        self.call(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM session_tags WHERE session_id = ?1", [&id])?;
            for tag in tags {
                tx.execute(
                    "INSERT OR IGNORE INTO session_tags (session_id, tag) VALUES (?1, ?2)",
                    params![id, tag],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Makes `id` an alias of the session whose id starts with `prefix`:
    /// clients that use `id` get that one. A target that is an alias stands
    /// for its session, and aliases of `id` move along, so aliases point at
    /// no alias. Returns the session `id` stands for now.
    pub(crate) async fn join(&self, id: &SessionId, prefix: &str) -> Result<SessionInfo> {
        let (id, prefix) = (id.clone(), prefix.to_string());
        self.call(move |c| {
            let tx = c.transaction()?;
            let mut stmt = tx.prepare(
                "SELECT DISTINCT COALESCE(alias_of, id) FROM sessions
                 WHERE substr(id, 1, length(?1)) = ?1 LIMIT 2",
            )?;
            let found = stmt
                .query_map([&prefix], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<SessionId>>>()?;
            drop(stmt);
            let target = match <[SessionId; 1]>::try_from(found) {
                Ok([target]) => target,
                Err(found) if found.is_empty() => bail!("no session starts with {prefix}"),
                Err(_) => bail!("more than one session starts with {prefix}"),
            };
            if target == id {
                bail!("session {id} cannot join itself");
            }
            tx.execute(
                "UPDATE sessions SET alias_of = ?2 WHERE id = ?1 OR alias_of = ?1",
                params![id, target],
            )?;
            let sql = format!("SELECT {COLUMNS} FROM sessions WHERE id = ?1");
            let info = tx.query_row(&sql, [&target], read_info)??;
            tx.commit()?;
            Ok(info)
        })
        .await
    }

    /// Moves session `id` to `cwd`, without additional directories
    /// (`/cwd:change`). Its requests count there in the stats from now on.
    pub(crate) async fn set_cwd(&self, id: &SessionId, cwd: &Path) -> Result<()> {
        let (id, cwd) = (id.clone(), path_str(cwd)?.to_string());
        self.call(move |c| {
            let n = c.execute(
                "UPDATE sessions SET cwd = ?2, additional_dirs = '[]' WHERE id = ?1",
                params![id, cwd],
            )?;
            if n == 0 {
                bail!("unknown session {id}");
            }
            Ok(())
        })
        .await
    }

    /// Saves the thinking blocks of an API response under `key`.
    pub(crate) async fn save_api_thinking(&self, key: String, blocks: Vec<Content>) -> Result<()> {
        let blocks = serde_json::to_string(&blocks)?;
        self.call(move |c| {
            c.execute(
                "INSERT OR REPLACE INTO api_thinking (key, blocks, created_at) VALUES (?1, ?2, ?3)",
                params![key, blocks, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// The saved thinking blocks for each of `keys`.
    pub(crate) async fn api_thinking(
        &self,
        keys: Vec<String>,
    ) -> Result<Vec<Option<Vec<Content>>>> {
        self.call(move |c| {
            let mut stmt = c.prepare_cached("SELECT blocks FROM api_thinking WHERE key = ?1")?;
            let mut out = vec![];
            for key in keys {
                let blocks: Option<String> = stmt.query_row([&key], |r| r.get(0)).optional()?;
                out.push(blocks.map(|b| serde_json::from_str(&b)).transpose()?);
            }
            Ok(out)
        })
        .await
    }

    /// Deletes saved API thinking blocks older than `days`; returns how many.
    pub(crate) async fn prune_api_thinking(&self, days: i64) -> Result<usize> {
        let before = now_ms() - days * 24 * 60 * 60 * 1000;
        self.call(move |c| {
            Ok(c.execute("DELETE FROM api_thinking WHERE created_at < ?1", [before])?)
        })
        .await
    }

    /// Sets the title of a stored session; no-op if it is not stored yet.
    pub(crate) async fn set_title(&self, id: &SessionId, title: &str) -> Result<()> {
        let (id, title) = (id.clone(), title.to_string());
        self.call(move |c| {
            c.execute(
                "UPDATE sessions SET title = ?2 WHERE id = ?1",
                params![id, title],
            )?;
            Ok(())
        })
        .await
    }

    /// Records that the turn starting at `seq` set `title` (ADR 0097); the
    /// last title of a turn counts.
    pub(crate) async fn add_title_start(
        &self,
        id: &SessionId,
        seq: i64,
        title: &str,
    ) -> Result<()> {
        let (id, title) = (id.clone(), title.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO session_titles (session_id, seq, title) VALUES (?1, ?2, ?3)
                 ON CONFLICT (session_id, seq) DO UPDATE SET title = excluded.title",
                params![id, seq, title],
            )?;
            Ok(())
        })
        .await
    }

    /// The titles of `ids` before their last ones, oldest first. A fork has
    /// only the title it goes on with from the original, and a title that
    /// was forked after its part ended is missing: the fork stands for it.
    pub(crate) async fn earlier_titles(
        &self,
        ids: &[SessionId],
    ) -> Result<HashMap<SessionId, Vec<EarlierTitle>>> {
        let ids = serde_json::to_string(ids)?;
        self.call(move |c| {
            // Copied items keep their time, so a fork's copied titles are
            // the ones that start before it was made.
            let mut stmt = c.prepare(
                "WITH ids AS (SELECT value FROM json_each(?1)),
                 starts AS (
                     SELECT t.session_id, t.seq, t.title, s.forked_from, s.created_at AS made,
                         COALESCE((SELECT created_at FROM items
                             WHERE session_id = t.session_id AND seq = t.seq), 0) AS at
                     FROM session_titles t JOIN sessions s ON s.id = t.session_id
                     WHERE t.session_id IN ids OR s.forked_from IN ids),
                 parts AS (
                     SELECT *, lead(seq) OVER w AS end, lead(at) OVER w AS end_at,
                         forked_from IS NOT NULL AND at <= made AS copied
                     FROM starts WINDOW w AS (PARTITION BY session_id ORDER BY seq))
                 SELECT session_id, seq, title, COALESCE((SELECT created_at FROM items
                         WHERE session_id = p.session_id AND seq < p.end AND role = 'assistant'
                         ORDER BY seq DESC LIMIT 1), at)
                 FROM parts p
                 WHERE session_id IN ids AND end IS NOT NULL AND NOT (copied AND end_at <= made)
                     AND NOT EXISTS (SELECT 1 FROM parts f
                         WHERE f.forked_from = p.session_id AND f.seq = p.seq
                             AND f.made >= p.end_at
                             AND f.copied AND (f.end IS NULL OR f.end_at > f.made))
                 ORDER BY session_id, seq",
            )?;
            let mut titles = HashMap::<SessionId, Vec<EarlierTitle>>::new();
            let mut rows = stmt.query([ids])?;
            while let Some(r) = rows.next()? {
                titles.entry(r.get(0)?).or_default().push(EarlierTitle {
                    seq: r.get(1)?,
                    title: r.get(2)?,
                    ended_at: r.get(3)?,
                });
            }
            Ok(titles)
        })
        .await
    }

    /// The titles the model set in the session, oldest first.
    pub async fn title_starts(&self, id: &SessionId) -> Result<Vec<TitleStart>> {
        let id = id.clone();
        self.call(move |c| {
            // Only prompts are user text, besides the summary after a compaction.
            let mut stmt = c.prepare(
                "WITH parts AS (
                     SELECT seq AS start, title,
                         lead(seq, 1, 9223372036854775807) OVER (ORDER BY seq) AS end
                     FROM session_titles WHERE session_id = ?1)
                 SELECT start, title,
                     COALESCE((SELECT created_at FROM items
                         WHERE session_id = ?1 AND seq = start), 0),
                     (SELECT COUNT(*) FROM items
                         WHERE session_id = ?1 AND seq >= start AND seq < end
                             AND role = 'user' AND tool_call_id IS NULL
                             AND json_extract(block, '$.type') = 'text'
                             AND substr(text, 1, length(?2)) <> ?2),
                     (SELECT tool_call_id FROM items
                         WHERE session_id = ?1 AND seq >= start AND seq < end
                             AND role = 'assistant' AND tool_call_id IS NOT NULL
                             AND text LIKE 'SetSessionTitle %'
                         ORDER BY seq LIMIT 1)
                 FROM parts ORDER BY start",
            )?;
            let summary = crate::engine::compact::SUMMARY_START;
            let rows = stmt.query_map(params![id, summary], |r| {
                Ok(TitleStart {
                    seq: r.get(0)?,
                    title: r.get(1)?,
                    at: r.get(2)?,
                    prompts: r.get(3)?,
                    call: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }
}

/// The epoch and time of the last prompt or answer of session `id` before
/// `seq`: tool results, notes and compaction summaries do not count.
fn last_said(c: &Connection, id: &SessionId, seq: i64) -> Result<(i64, i64)> {
    c.query_row(
        "SELECT epoch, created_at FROM items
         WHERE session_id = ?1 AND seq < ?2 AND (role = 'assistant'
             OR json_extract(block, '$.type') IN ('text', 'image')
                 AND substr(text, 1, length(?3)) <> ?3)
         ORDER BY seq DESC LIMIT 1",
        params![id, seq, crate::engine::compact::SUMMARY_START],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .with_context(|| format!("nothing was said in session {id} before {seq}"))
}

/// Sets the state of `to`, a new copy of session `id`, back to what it was
/// at `at` in `epoch`, as far as rho knows it: usage and cost come from the
/// recorded requests. The original may be running a turn; the copy is not.
fn rewind(c: &Connection, id: &SessionId, to: &SessionId, epoch: i64, at: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET epoch = ?2,
             extension_state = json_remove(extension_state, '$.\"' || ?3 || '\"')
         WHERE id = ?1",
        params![to, epoch, crate::engine::agent::RUNNING],
    )?;
    c.execute(
        "UPDATE sessions SET (input_tokens, output_tokens, cache_read_tokens,
                 cache_write_tokens, cost, epoch_requests) = (
             SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0),
                 COALESCE(SUM(cache_read_tokens), 0), COALESCE(SUM(cache_write_tokens), 0),
                 COALESCE(SUM(cost), 0.0),
                 COALESCE(SUM(requests) FILTER (WHERE created_at >= (
                     SELECT MIN(created_at) FROM items WHERE session_id = ?1 AND epoch = ?3)), 0)
             FROM requests WHERE session_id = ?2 AND created_at <= ?4),
         (last_input_tokens, last_output_tokens, last_cache_read_tokens,
                 last_cache_write_tokens) = (
             SELECT COALESCE(MAX(input_tokens), 0), COALESCE(MAX(output_tokens), 0),
                 COALESCE(MAX(cache_read_tokens), 0), COALESCE(MAX(cache_write_tokens), 0)
             FROM (SELECT * FROM requests
                 WHERE session_id = ?2 AND created_at <= ?4 AND NOT estimated
                 ORDER BY id DESC LIMIT 1))
         WHERE id = ?1",
        params![to, id, epoch, at],
    )?;
    Ok(())
}

fn read_info(r: &Row) -> rusqlite::Result<Result<SessionInfo>> {
    let thinking: String = r.get("thinking")?;
    let dirs: String = r.get("additional_dirs")?;
    let features: String = r.get("features")?;
    let extension_state: String = r.get("extension_state")?;
    let usage = |col| r.get::<_, i64>(col).map(|n| n as u64);
    let info = SessionInfo {
        id: r.get("id")?,
        cwd: PathBuf::from(r.get::<_, String>("cwd")?),
        additional_dirs: vec![],
        title: r.get("title")?,
        model: r.get("model")?,
        thinking: Thinking::Off,
        usage: Usage {
            input: usage("input_tokens")?,
            output: usage("output_tokens")?,
            cache_read: usage("cache_read_tokens")?,
            cache_write: usage("cache_write_tokens")?,
        },
        last_usage: Usage {
            input: usage("last_input_tokens")?,
            output: usage("last_output_tokens")?,
            cache_read: usage("last_cache_read_tokens")?,
            cache_write: usage("last_cache_write_tokens")?,
        },
        cost: r.get("cost")?,
        epoch: r.get("epoch")?,
        epoch_requests: r.get("epoch_requests")?,
        profile: r.get("profile")?,
        features: vec![],
        extension_state: Default::default(),
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        alias_of: r.get("alias_of")?,
        project: r.get("project")?,
        unread: r.get("unread")?,
        forked_from: r.get("forked_from")?,
    };
    Ok((|| {
        Ok(SessionInfo {
            additional_dirs: serde_json::from_str(&dirs)?,
            features: serde_json::from_str(&features)?,
            extension_state: serde_json::from_str(&extension_state)?,
            thinking: thinking.parse()?,
            ..info
        })
    })())
}

/// Replaces `phrase` with `MASK` in text, tool calls and tool results.
/// Thinking blocks containing it become a `MASK` text: changed thinking
/// would break its signature, and keeping the block count keeps the stored
/// items in line with the history. Returns whether anything changed.
pub(crate) fn redact_content(content: &mut [Content], phrase: &str) -> bool {
    let mut changed = false;
    for c in content.iter_mut() {
        changed |= match c {
            Content::Thinking { thinking, .. } if thinking.contains(phrase) => {
                *c = Content::text(MASK);
                true
            }
            Content::Text { text } | Content::SystemNote { text } => replace(text, phrase),
            Content::UserNote { title, text, .. } => replace(title, phrase) | replace(text, phrase),
            Content::ToolUse { input, .. } => redact_value(input, phrase),
            Content::ToolResult { content, .. } => replace(content, phrase),
            _ => false,
        };
    }
    changed
}

fn replace(s: &mut String, phrase: &str) -> bool {
    let hit = s.contains(phrase);
    if hit {
        *s = s.replace(phrase, MASK);
    }
    hit
}

/// Replaces `phrase` with `MASK` in the strings of `v`, not in object keys.
pub(crate) fn redact_value(v: &mut serde_json::Value, phrase: &str) -> bool {
    use serde_json::Value;
    match v {
        Value::String(s) => replace(s, phrase),
        Value::Array(a) => (a.iter_mut()).fold(false, |hit, v| redact_value(v, phrase) | hit),
        Value::Object(o) => (o.values_mut()).fold(false, |hit, v| redact_value(v, phrase) | hit),
        _ => false,
    }
}

/// `redact_value` for a JSON column; `escaped` is `phrase` as in JSON.
/// Returns the changed rows' sessions, from the column `id`.
fn redact_json(
    tx: &rusqlite::Transaction,
    table: &str,
    id: &str,
    column: &str,
    phrase: &str,
    escaped: &str,
) -> Result<Vec<SessionId>> {
    let mut select = tx.prepare(&format!(
        "SELECT rowid, {id}, {column} FROM {table} WHERE instr({column}, ?1) > 0"
    ))?;
    let mut changed = vec![];
    let mut rows = select.query([escaped])?;
    while let Some(r) = rows.next()? {
        let mut value = serde_json::from_str(r.get_ref(2)?.as_str()?)?;
        if redact_value(&mut value, phrase) {
            changed.push((r.get::<_, i64>(0)?, r.get(1)?, value.to_string()));
        }
    }
    let mut update = tx.prepare(&format!(
        "UPDATE {table} SET {column} = ?2 WHERE rowid = ?1"
    ))?;
    let mut ids = vec![];
    for (row, id, json) in changed {
        update.execute(params![row, json])?;
        ids.push(id);
    }
    Ok(ids)
}

/// Text and tool calls of a message, for search. Thinking and tool output
/// are left out.
fn plain_text(content: &[Content]) -> String {
    let parts: Vec<String> = content
        .iter()
        .filter_map(|c| match c {
            Content::Text { text } => Some(text.clone()),
            Content::Image { .. } => Some("[image]".into()),
            Content::ToolUse { name, input, .. } => Some(format!("{name} {input}")),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::provider::{ToolCallId, ToolName};

    fn msg(role: Role, text: &str) -> Message {
        Message {
            role,
            content: vec![Content::text(text)],
        }
    }

    pub(crate) fn state(id: &str, cwd: &str) -> State {
        State {
            id: SessionId::new(id),
            cwd: cwd.into(),
            additional_dirs: vec!["/extra".into()],
            title: None,
            model: ModelSpec::new("p", "m"),
            thinking: Thinking::Low,
            usage: Usage {
                input: 1,
                output: 2,
                cache_read: 3,
                cache_write: 4,
            },
            last_usage: Usage {
                input: 5,
                output: 6,
                cache_read: 7,
                cache_write: 8,
            },
            cost: 0.5,
            epoch_requests: 3,
            profile: ProfileId::new("plan"),
            features: vec![FeatureId::new("ssh")],
            extension_state: serde_json::json!({"go-check.off": true})
                .as_object()
                .unwrap()
                .clone(),
            project: None,
        }
    }

    #[tokio::test]
    async fn tags_and_project_move_out_of_extension_state() {
        let conn = Connection::open_in_memory().unwrap();
        let before = migrations::MIGRATIONS
            .iter()
            .position(|m| m.contains("CREATE TABLE session_tags"))
            .unwrap();
        for sql in &migrations::MIGRATIONS[..before] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", before as i64)
            .unwrap();
        conn.execute(
            r#"INSERT INTO sessions (id, cwd, model, thinking, created_at, updated_at, extension_state)
               VALUES ('s', '/w', 'p/m', 'low', 0, 0, '{"tags":["web","a:b"],"project.name":"rho","x":1}')"#,
            [],
        )
        .unwrap();
        let store = Store::init(conn, ":memory:".into()).unwrap();
        let s = SessionId::new("s");
        let tags = |ids: &[&str]| {
            let ids: Vec<_> = ids.iter().map(|i| SessionId::new(*i)).collect();
            let store = store.clone();
            async move { store.tags(&ids).await.unwrap() }
        };
        assert_eq!(tags(&["s"]).await[&s], ["a:b", "web"]);
        let info = store.session(&s).await.unwrap().unwrap();
        assert_eq!(info.project.as_deref(), Some("rho"));
        assert_eq!(
            info.extension_state,
            serde_json::json!({"x": 1}).as_object().unwrap().clone()
        );

        store
            .set_tags(&s, vec!["z".into(), "api".into()])
            .await
            .unwrap();
        let to = SessionId::new("f");
        store
            .fork(&s, &to, "fork", vec![Content::text("n")], None)
            .await
            .unwrap();
        let all = tags(&["s", "f", "none"]).await;
        assert_eq!(
            (&all[&s], &all[&to], all.len()),
            (&vec!["z".into()], &vec!["z".into()], 2)
        );
        let fork = store.session(&to).await.unwrap().unwrap();
        assert_eq!(fork.project.as_deref(), Some("rho"));
        assert_eq!(fork.forked_from, Some(s));
    }

    #[tokio::test]
    async fn round_trip_with_rewrites_and_epochs() {
        let store = Store::memory().unwrap();
        store.save_state(state("s", "/w")).await.unwrap();
        let history = vec![msg(Role::User, "a"), msg(Role::Assistant, "b")];
        store
            .save_messages(&SessionId::new("s"), 0, 0, history.clone())
            .await
            .unwrap();
        // Rewrite the last message and add one.
        let more = vec![msg(Role::Assistant, "b2"), msg(Role::User, "c")];
        store
            .save_messages(&SessionId::new("s"), 0, 1, more)
            .await
            .unwrap();
        let loaded = store.load(&SessionId::new("s")).await.unwrap().unwrap();
        assert_eq!(loaded.base, 0);
        assert_eq!(loaded.history[1], msg(Role::Assistant, "b2"));
        assert_eq!(loaded.history.len(), 3);
        assert_eq!(loaded.info.thinking, Thinking::Low);
        assert_eq!(loaded.info.additional_dirs, [PathBuf::from("/extra")]);
        assert_eq!(loaded.info.usage.cache_write, 4);
        assert_eq!(loaded.info.last_usage.cache_write, 8);
        assert_eq!(loaded.info.epoch_requests, 3);
        assert_eq!(loaded.info.profile, ProfileId::new("plan"));
        assert_eq!(loaded.info.features, [FeatureId::new("ssh")]);
        assert_eq!(
            loaded.info.extension_state["go-check.off"],
            serde_json::json!(true)
        );

        store
            .save_messages(&SessionId::new("s"), 1, 3, vec![msg(Role::User, "summary")])
            .await
            .unwrap();
        let loaded = store.load(&SessionId::new("s")).await.unwrap().unwrap();
        assert_eq!((loaded.base, loaded.info.epoch), (3, 1));
        assert_eq!(loaded.history, [msg(Role::User, "summary")]);
        let all = store.messages(&SessionId::new("s")).await.unwrap();
        let seqs: Vec<_> = all.iter().map(|m| (m.seq, m.epoch)).collect();
        assert_eq!(seqs, [(0, 0), (1, 0), (2, 0), (3, 1)]);
        assert_eq!(all[1].message, msg(Role::Assistant, "b2"));

        store
            .set_title(&SessionId::new("s"), "Title")
            .await
            .unwrap();
        // A later save without a title keeps it.
        store.save_state(state("s", "/w")).await.unwrap();
        let info = store.session(&SessionId::new("s")).await.unwrap().unwrap();
        assert_eq!(info.title.as_deref(), Some("Title"));
        assert!(
            store
                .session(&SessionId::new("nope"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn transcripts_are_saved_in_parts_and_valid_while_the_session_is_unchanged() {
        let store = Store::memory().unwrap();
        let id = SessionId::new("s");
        let t = |dropped, entries: &[&str]| SavedTranscript {
            id: "t1".into(),
            dropped,
            current: 0,
            entries: entries.iter().map(|e| e.to_string()).collect(),
        };
        let entries = async || store.transcript(&id).await.unwrap().map(|t| t.entries);
        // The session is not stored yet.
        assert!(
            !store
                .save_transcript(&id, t(0, &["1"]), 0, true)
                .await
                .unwrap()
        );
        store.save_state(state("s", "/w")).await.unwrap();
        assert!(
            store
                .save_transcript(&id, t(0, &["1", "2"]), 0, true)
                .await
                .unwrap()
        );
        // What changed, from entry 1 on.
        assert!(
            store
                .save_transcript(&id, t(0, &["22", "3"]), 1, false)
                .await
                .unwrap()
        );
        assert_eq!(entries().await.unwrap(), ["1", "22", "3"]);
        // Entries before `dropped` go.
        assert!(
            store
                .save_transcript(&id, t(1, &[]), 3, false)
                .await
                .unwrap()
        );
        assert_eq!(entries().await.unwrap(), ["22", "3"]);
        // Not over another transcript, unless whole.
        let other = SavedTranscript {
            id: "t2".into(),
            ..t(1, &[])
        };
        assert!(!store.save_transcript(&id, other, 3, false).await.unwrap());

        // A compaction makes it out of date.
        store.save_items(&id, 1, 0, vec![]).await.unwrap();
        assert_eq!(entries().await, None);

        // A redact deletes it; the open one is not saved again.
        assert!(
            store
                .save_transcript(&id, t(0, &["1"]), 0, true)
                .await
                .unwrap()
        );
        assert!(entries().await.is_some());
        store.redact("zzz").await.unwrap();
        assert_eq!(entries().await, None);
        assert!(
            !store
                .save_transcript(&id, t(0, &[]), 1, false)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn redact_replaces_the_phrase_everywhere() {
        let store = Store::memory().unwrap();
        let id = SessionId::new("s");
        store.save_state(state("s", "/w")).await.unwrap();
        store.set_title(&id, "about s3cr\"et").await.unwrap();
        store.add_title_start(&id, 0, "old s3cr\"et").await.unwrap();
        let assistant = Message {
            role: Role::Assistant,
            content: vec![
                Content::Thinking {
                    thinking: "s3cr\"et".into(),
                    signature: "sig".into(),
                },
                Content::ToolUse {
                    id: ToolCallId::new("t"),
                    name: ToolName::new("Bash"),
                    input: serde_json::json!({"command": ["echo s3cr\"et"]}),
                },
            ],
        };
        let result = Message {
            role: Role::User,
            content: vec![Content::ToolResult {
                tool_use_id: ToolCallId::new("t"),
                content: "s3cr\"et".into(),
                is_error: false,
                images: vec![],
                shown: vec![],
            }],
        };
        let history = vec![msg(Role::User, "x s3cr\"et y"), assistant, result];
        store.save_messages(&id, 0, 0, history).await.unwrap();
        // Four blocks: the assistant message has two.
        store
            .save_messages(
                &id,
                1,
                4,
                vec![msg(Role::User, "s3cr\"et"), msg(Role::Assistant, "ok")],
            )
            .await
            .unwrap();
        let blocks = vec![Content::text("s3cr\"et")];
        store.save_api_thinking("k".into(), blocks).await.unwrap();
        let more = r#"
            UPDATE sessions SET extension_state = '{"s3cr\"et": 1, "x": ["s3cr\"et"]}';
            UPDATE items SET display = '{"terminal": "s3cr\"et"}' WHERE seq = 0;
            INSERT INTO api_runs (id, session_id, user, status, output, result, text, error, created_at)
                VALUES ('r', 's', 'u', 'done', '["s3cr\"et"]', '"s3cr\"et"', 's3cr"et', 's3cr"et', 0);
            INSERT INTO messages (session_id, seq, epoch, role, content, text, created_at)
                VALUES ('s', 0, 0, 'user', '["s3cr\"et"]', 's3cr"et', 0);"#;
        store
            .call(move |c| Ok(c.execute_batch(more)?))
            .await
            .unwrap();

        assert_eq!(store.redact("s3cr\"et").await.unwrap(), (5, 1));
        let left: String = store
            .call(|c| {
                let sql = "SELECT extension_state || display || output || result || r.text || error
                        || m.content || m.text || (SELECT count(*) FROM api_thinking)
                    FROM sessions s, items i, api_runs r, messages m WHERE i.seq = 0";
                Ok(c.query_row(sql, [], |r| r.get(0))?)
            })
            .await
            .unwrap();
        // Keys stay, their owner looks for them.
        assert_eq!(left.matches("s3cr").count(), 1, "{left}");
        assert_eq!(left.matches(MASK).count(), 8, "{left}");
        assert!(left.ends_with('0'), "{left}");
        let all = store.messages(&id).await.unwrap();
        let json =
            serde_json::to_string(&all.iter().map(|m| &m.message).collect::<Vec<_>>()).unwrap();
        assert!(!json.contains("s3cr"), "{json}");
        assert!(!json.contains("thinking"), "{json}");
        assert_eq!(all[0].message, msg(Role::User, &format!("x {MASK} y")));
        let info = store.session(&id).await.unwrap().unwrap();
        assert_eq!(info.title, Some(format!("about {MASK}")));
        let starts = store.title_starts(&id).await.unwrap();
        assert_eq!(starts[0].title, format!("old {MASK}"));
        // Still loads: seq is contiguous.
        assert_eq!(store.history(&id).await.unwrap().len(), 2);
        assert_eq!(store.redact("s3cr\"et").await.unwrap(), (0, 0));
    }

    #[tokio::test]
    async fn diffs_are_kept_for_a_while_and_redacted() {
        let store = Store::memory().unwrap();
        let id = SessionId::new("s");
        store.save_state(state("s", "/w")).await.unwrap();
        let diff = |old: &str| Diff {
            path: "/w/f".into(),
            old: old.into(),
            new: "new".into(),
        };
        let save =
            |call: &str, old: &str| store.save_diffs(&id, vec![(ToolCallId::new(call), diff(old))]);
        save("old", "x").await.unwrap();
        store
            .call(|c| Ok(c.execute("UPDATE diffs SET created_at = 0", [])?))
            .await
            .unwrap();
        save("t", "a s3cret").await.unwrap();
        // Rewriting messages leaves diffs alone.
        store
            .save_messages(&id, 0, 0, vec![msg(Role::User, "a")])
            .await
            .unwrap();
        let diffs = store.diffs(&id).await.unwrap();
        assert_eq!(diffs.len(), 1, "the old one is deleted");
        assert_eq!(diffs[&ToolCallId::new("t")], diff("a s3cret"));

        assert_eq!(store.redact("s3cret").await.unwrap(), (0, 1));
        let diffs = store.diffs(&id).await.unwrap();
        assert_eq!(diffs[&ToolCallId::new("t")], diff(&format!("a {MASK}")));
    }

    #[tokio::test]
    async fn constraints_are_enforced() {
        let store = Store::memory().unwrap();
        // No session row: foreign key.
        let err = store
            .save_messages(&SessionId::new("ghost"), 0, 0, vec![msg(Role::User, "x")])
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("FOREIGN KEY"), "{err:#}");
        // STRICT: wrong types are rejected, not coerced.
        let conn = store.conn.lock().unwrap();
        let err = conn
            .execute(
                "INSERT INTO sessions (id, cwd, model, thinking, created_at, updated_at)
                 VALUES ('x', '/w', 'p/m', 'high', 'yesterday', 0)",
                [],
            )
            .unwrap_err();
        assert!(err.to_string().contains("cannot store TEXT"), "{err}");
        let err = conn
            .execute(
                "INSERT INTO sessions (id, cwd, model, thinking, created_at, updated_at)
                 VALUES ('x', '/w', 'p/m', 'loud', 0, 0)",
                [],
            )
            .unwrap_err();
        assert!(err.to_string().contains("CHECK"), "{err}");
    }

    #[tokio::test]
    async fn list_pages_by_cwd() {
        let store = Store::memory().unwrap();
        for (id, cwd) in [("a", "/w"), ("b", "/other"), ("c", "/w"), ("d", "/w")] {
            store.save_state(state(id, cwd)).await.unwrap();
            let hi = vec![msg(Role::User, "hi")];
            store
                .save_messages(&SessionId::new(id), 0, 0, hi)
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        // Newest, but empty: not listed.
        store.save_state(state("e", "/w")).await.unwrap();
        let ids = |p: &Page| {
            p.sessions
                .iter()
                .map(|s| s.id.to_string())
                .collect::<Vec<_>>()
        };
        let page = store.list(Some(Path::new("/w")), None, 2).await.unwrap();
        assert_eq!(ids(&page), ["d", "c"]);
        let page = store
            .list(Some(Path::new("/w")), page.next.as_deref(), 2)
            .await
            .unwrap();
        assert_eq!(ids(&page), ["a"]);
        assert!(page.next.is_none());
        assert_eq!(store.list(None, None, 10).await.unwrap().sessions.len(), 4);
    }

    #[tokio::test]
    async fn aliases_point_at_no_alias() {
        let store = Store::memory().unwrap();
        for id in ["a", "b", "c"] {
            store.save_state(state(id, "/w")).await.unwrap();
        }
        let id = SessionId::new;
        let alias = async |s| store.session(&id(s)).await.unwrap().unwrap().alias_of;
        assert_eq!(store.join(&id("a"), "b").await.unwrap().id, id("b"));
        // b's alias a moves along to c.
        store.join(&id("b"), "c").await.unwrap();
        assert_eq!(alias("a").await, Some(id("c")));
        assert_eq!(alias("b").await, Some(id("c")));
        // Joining an alias joins its session.
        let err = store.join(&id("c"), "a").await.unwrap_err();
        assert!(format!("{err:#}").contains("itself"), "{err:#}");
        assert!(store.join(&id("c"), "nope").await.is_err());
        assert_eq!(alias("c").await, None);

        // By prefix; one that matches only a session and its aliases is
        // that session.
        for s in ["x1", "x2", "y"] {
            store.save_state(state(s, "/w")).await.unwrap();
        }
        let err = store.join(&id("y"), "x").await.unwrap_err();
        assert!(format!("{err:#}").contains("more than one"), "{err:#}");
        store.join(&id("x2"), "x1").await.unwrap();
        assert_eq!(store.join(&id("y"), "x").await.unwrap().id, id("x1"));
    }

    #[test]
    fn session_ids_are_uuid_v7() {
        let (a, b) = (new_session_id(), new_session_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "7");
    }

    #[test]
    fn a_database_is_locked_for_other_processes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.db");
        let lock_path = dir.path().join("sessions.db.lock");
        // Another process: its own open file description on the lock file.
        let other = std::fs::File::create(&lock_path).unwrap();
        other.lock().unwrap();
        let err = Store::open(&path).err().expect("locked");
        assert!(
            format!("{err:#}").contains("another rho process"),
            "{err:#}"
        );
        other.unlock().unwrap();

        let _a = Store::open(&path).unwrap();
        // This process opens it again; another one cannot.
        let _b = Store::open(&path).unwrap();
        let other = std::fs::File::open(&lock_path).unwrap();
        assert!(other.try_lock().is_err());
    }

    #[test]
    fn reopening_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/sessions.db");
        let store = Store::open(&path).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(store.save_state(state("s", "/w"))).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(
            rt.block_on(store.session(&SessionId::new("s")))
                .unwrap()
                .is_some()
        );
    }
}
