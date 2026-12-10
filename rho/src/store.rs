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

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

use crate::engine::extension::{Diff, ProfileId};
use crate::engine::feature::FeatureId;
use crate::provider::{Content, Message, ModelSpec, Role, Thinking, ToolCallId, Usage};

mod requests;
mod stats;
pub use requests::RequestRecord;
pub use stats::{SessionUsage, Stats};

/// Schema migrations; `PRAGMA user_version` is the number applied.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE sessions (
    id TEXT NOT NULL PRIMARY KEY CHECK (id <> ''),
    cwd TEXT NOT NULL CHECK (cwd <> ''),
    additional_dirs TEXT NOT NULL DEFAULT '[]'
        CHECK (json_valid(additional_dirs) AND json_type(additional_dirs) = 'array'),
    title TEXT,
    model TEXT NOT NULL CHECK (model <> ''),
    thinking TEXT NOT NULL
        CHECK (thinking IN ('off', 'low', 'medium', 'high', 'xhigh', 'max')),
    input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    cache_read_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cache_read_tokens >= 0),
    cache_write_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cache_write_tokens >= 0),
    cost REAL NOT NULL DEFAULT 0 CHECK (cost >= 0),
    epoch INTEGER NOT NULL DEFAULT 0 CHECK (epoch >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX sessions_by_cwd ON sessions (cwd, updated_at DESC, id DESC);
CREATE INDEX sessions_by_update ON sessions (updated_at DESC, id DESC);

CREATE TABLE messages (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 0),
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    -- Vec<Content> as JSON, the provider wire format.
    content TEXT NOT NULL CHECK (json_valid(content) AND json_type(content) = 'array'),
    -- Text and tool calls as plain text, for search.
    text TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, seq)
) STRICT;

CREATE INDEX messages_by_epoch ON messages (session_id, epoch, seq);
"#,
    r#"
-- The latest request, for the context in use.
ALTER TABLE sessions ADD COLUMN last_input_tokens INTEGER NOT NULL DEFAULT 0
    CHECK (last_input_tokens >= 0);
ALTER TABLE sessions ADD COLUMN last_output_tokens INTEGER NOT NULL DEFAULT 0
    CHECK (last_output_tokens >= 0);
ALTER TABLE sessions ADD COLUMN last_cache_read_tokens INTEGER NOT NULL DEFAULT 0
    CHECK (last_cache_read_tokens >= 0);
ALTER TABLE sessions ADD COLUMN last_cache_write_tokens INTEGER NOT NULL DEFAULT 0
    CHECK (last_cache_write_tokens >= 0);
"#,
    r#"
-- `Profile::id`, e.g. 'write' or 'plan'.
ALTER TABLE sessions ADD COLUMN profile TEXT NOT NULL DEFAULT 'write' CHECK (profile <> '');
"#,
    r#"
-- Ids of the features that are on, a JSON array.
ALTER TABLE sessions ADD COLUMN features TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(features) AND json_type(features) = 'array');
"#,
    r#"
-- Edit diffs, for the replay; kept for `DIFF_DAYS`.
CREATE TABLE diffs (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    tool_use_id TEXT NOT NULL,
    path TEXT NOT NULL,
    old TEXT NOT NULL,
    new TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, tool_use_id)
) STRICT;

CREATE INDEX diffs_by_age ON diffs (created_at);
"#,
    r#"
-- `Context::set_stored` values of extensions, a JSON object.
ALTER TABLE sessions ADD COLUMN extension_state TEXT NOT NULL DEFAULT '{}'
    CHECK (json_valid(extension_state) AND json_type(extension_state) = 'object');
"#,
    r#"
-- One row per content block, saved as soon as it is in the history (ADR
-- 0060). Consecutive blocks of one role are one message. `messages` is no
-- longer read or written; its rows were not moved.
CREATE TABLE items (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    seq INTEGER NOT NULL CHECK (seq >= 0),
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
    -- One Content as JSON, the provider wire format.
    block TEXT NOT NULL CHECK (json_valid(block) AND json_type(block) = 'object'),
    -- Text and tool calls as plain text, for search.
    text TEXT NOT NULL,
    -- Of tool_use and tool_result blocks.
    tool_call_id TEXT,
    -- When a tool_use started to run, after its hooks allowed it.
    started_at INTEGER,
    -- What clients show besides the block, a JSON object, kept for
    -- `DIFF_DAYS`: `{"terminal": ...}`, the output a tool_result's call
    -- streamed.
    display TEXT CHECK (display IS NULL OR json_valid(display)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (session_id, seq)
) STRICT;

CREATE INDEX items_by_epoch ON items (session_id, epoch, seq);
CREATE INDEX items_by_call ON items (session_id, tool_call_id)
    WHERE tool_call_id IS NOT NULL;
CREATE INDEX items_with_display ON items (created_at) WHERE display IS NOT NULL;
"#,
    r#"
-- The session this one joined (ADR 0065): clients that use this id get
-- that one. Always a session that is no alias itself.
ALTER TABLE sessions ADD COLUMN alias_of TEXT REFERENCES sessions (id) ON DELETE SET NULL;
"#,
    r#"
-- Thinking blocks of API responses with tool calls, for clients that do not
-- send them back (ADR 0072). Keyed by a hash of the response's tool calls.
CREATE TABLE api_thinking (
    key TEXT PRIMARY KEY,
    -- The blocks, a JSON array of Content.
    blocks TEXT NOT NULL CHECK (json_valid(blocks) AND json_type(blocks) = 'array'),
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX api_thinking_by_age ON api_thinking (created_at);
"#,
    r#"
-- What the ACP frontend showed (ADR 0074), so web client cursors stay
-- valid after an unload or a restart. Valid while the session's `epoch`
-- and `updated_at` are the ones it was saved with.
CREATE TABLE transcripts (
    session_id TEXT NOT NULL PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    -- Entries before the previous epoch, no longer kept.
    dropped INTEGER NOT NULL CHECK (dropped >= 0),
    -- Where the current epoch starts, counted from `dropped`.
    current INTEGER NOT NULL CHECK (current >= 0),
    epoch INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE transcript_entries (
    session_id TEXT NOT NULL REFERENCES transcripts (session_id) ON DELETE CASCADE,
    entry INTEGER NOT NULL CHECK (entry >= 0),
    data TEXT NOT NULL CHECK (json_valid(data)),
    PRIMARY KEY (session_id, entry)
) STRICT;
"#,
    r#"
-- Model requests since the epoch started.
ALTER TABLE sessions ADD COLUMN epoch_requests INTEGER NOT NULL DEFAULT 0
    CHECK (epoch_requests >= 0);
"#,
    r#"
-- Model requests, for stats (ADR 0075). Rows `estimated` from turn notes
-- are one per turn, with `requests` the turn's count.
CREATE TABLE requests (
    id INTEGER PRIMARY KEY,
    created_at INTEGER NOT NULL,
    -- NULL for API proxy requests.
    session_id TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    requests INTEGER NOT NULL DEFAULT 1 CHECK (requests >= 1),
    estimated INTEGER NOT NULL DEFAULT 0 CHECK (estimated IN (0, 1)),
    input_tokens INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL CHECK (output_tokens >= 0),
    cache_read_tokens INTEGER NOT NULL CHECK (cache_read_tokens >= 0),
    cache_write_tokens INTEGER NOT NULL CHECK (cache_write_tokens >= 0),
    -- USD in total, and per token type when the price is known.
    cost REAL NOT NULL CHECK (cost >= 0),
    input_cost REAL,
    output_cost REAL,
    cache_read_cost REAL,
    cache_write_cost REAL,
    -- Subscription limits the response reported: share used and reset time.
    limit_5h REAL,
    limit_5h_reset INTEGER,
    limit_7d REAL,
    limit_7d_reset INTEGER
) STRICT;

CREATE INDEX requests_by_time ON requests (created_at);
"#,
    requests::SPLIT_ESTIMATED_COSTS,
    r#"
-- For a session's usage, and the ON DELETE SET NULL of sessions.
CREATE INDEX requests_by_session ON requests (session_id);
"#,
    crate::features::project::store::MIGRATION,
    crate::features::mcp::store::MIGRATION,
];

/// The migration that adds `requests`; it is filled from turn notes once.
const REQUESTS_MIGRATION: usize = 12;

/// Edit diffs and streamed outputs older than this are deleted; the call
/// then shows its output for the model only.
const DIFF_DAYS: i64 = 7;

const COLUMNS: &str = "id, cwd, additional_dirs, title, model, thinking, input_tokens, \
    output_tokens, cache_read_tokens, cache_write_tokens, last_input_tokens, last_output_tokens, \
    last_cache_read_tokens, last_cache_write_tokens, cost, epoch, profile, features, \
    extension_state, created_at, updated_at, alias_of, epoch_requests";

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
}

/// The `extension_state` key of a session's own tags (ADR 0083), a sorted
/// array set by `/tag:add` and `/tag:remove`.
pub const TAGS_KEY: &str = "tags";

/// A session's tags from its `extension_state`: its own plus
/// `project:<name>` while it belongs to a project, sorted.
pub fn tags(state: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let own = state.get(TAGS_KEY).and_then(|v| v.as_array());
    let mut tags: Vec<String> = own
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(Into::into))
        .collect();
    if let Some(project) = state
        .get(crate::features::project::PROJECT_KEY)
        .and_then(|v| v.as_str())
    {
        tags.push(format!("project:{project}"));
    }
    tags.sort();
    tags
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

    /// A private in-memory database, for tests.
    pub fn memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?, ":memory:".into())
    }

    fn init(mut conn: Connection, path: PathBuf) -> Result<Store> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        let fk: bool = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        if !fk {
            bail!("SQLite was built without foreign key support");
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = usize::try_from(version)?;
        if version > MIGRATIONS.len() {
            bail!(
                "{} has schema version {version}, this rho knows {}",
                path.display(),
                MIGRATIONS.len()
            );
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            tx.execute_batch(sql)
                .with_context(|| format!("migrating {} to {}", path.display(), i + 1))?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
        }
        if version < REQUESTS_MIGRATION {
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
                     created_at, updated_at, epoch_requests)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                     ?15, ?17, ?18, ?19, ?16, ?16, ?20)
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
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Replaces the session's items from `seq` on with `blocks`; with `seq`
    /// past the end it appends.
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
                "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Starts a new epoch (after compaction). Returns it and the `seq` its
    /// first message gets.
    pub(crate) async fn next_epoch(&self, id: &SessionId) -> Result<(i64, i64)> {
        let id = id.clone();
        self.call(move |c| {
            let tx = c.transaction()?;
            let epoch = tx.query_row(
                "UPDATE sessions SET epoch = epoch + 1 WHERE id = ?1 RETURNING epoch",
                [&id],
                |r| r.get(0),
            )?;
            let base = tx.query_row(
                "SELECT COALESCE(MAX(seq) + 1, 0) FROM items WHERE session_id = ?1",
                [&id],
                |r| r.get(0),
            )?;
            tx.commit()?;
            Ok((epoch, base))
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

    /// Replaces `phrase` with `MASK` in all items, diffs and titles of all
    /// sessions, see `redact_content`. Deleted bytes are zeroed and the WAL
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
                "UPDATE diffs SET path = replace(path, ?1, ?2), old = replace(old, ?1, ?2),
                     new = replace(new, ?1, ?2)
                 WHERE instr(path, ?1) > 0 OR instr(old, ?1) > 0 OR instr(new, ?1) > 0
                 RETURNING session_id",
            )?;
            for id in stmt.query_map([phrase.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            // As JSON, the phrase is escaped like in the blocks.
            let mut stmt = tx.prepare(
                "UPDATE items SET display = replace(display, ?1, ?2) WHERE instr(display, ?1) > 0
                 RETURNING session_id",
            )?;
            for id in stmt.query_map([escaped.as_str(), MASK], |r| r.get(0))? {
                sessions.insert(id?);
            }
            drop(stmt);
            // Saved transcripts may hold the phrase; the open ones are not saved again.
            tx.execute("DELETE FROM transcripts", [])?;
            // A new `updated_at` makes the History index rebuild the session.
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

    /// Copies stored session `id` with all its epochs, diffs and outputs to
    /// a new session `to` with `title`, and appends `note` to its history as
    /// a user block.
    pub(crate) async fn fork(
        &self,
        id: &SessionId,
        to: &SessionId,
        title: &str,
        note: Content,
    ) -> Result<()> {
        let (id, to, title) = (id.clone(), to.clone(), title.to_string());
        self.call(move |c| {
            let now = now_ms();
            let tx = c.transaction()?;
            // Every column but id, title and the timestamps.
            let copied = COLUMNS
                .split(", ")
                .filter(|c| !["id", "title", "created_at", "updated_at", "alias_of"].contains(c))
                .collect::<Vec<_>>()
                .join(", ");
            let n = tx.execute(
                &format!(
                    "INSERT INTO sessions (id, title, created_at, updated_at, {copied})
                     SELECT ?2, ?3, ?4, ?4, {copied} FROM sessions WHERE id = ?1"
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
                 FROM items WHERE session_id = ?1",
                params![id, to],
            )?;
            tx.execute(
                "INSERT INTO diffs (session_id, tool_use_id, path, old, new, created_at)
                 SELECT ?2, tool_use_id, path, old, new, created_at
                 FROM diffs WHERE session_id = ?1",
                params![id, to],
            )?;
            tx.execute(
                "INSERT INTO items (session_id, seq, epoch, role, block, text, created_at)
                 SELECT ?1, COALESCE(MAX(i.seq) + 1, 0), s.epoch, 'user', ?2, ?3, ?4
                 FROM sessions s LEFT JOIN items i ON i.session_id = s.id WHERE s.id = ?1",
                params![
                    to,
                    serde_json::to_string(&note)?,
                    plain_text(std::slice::from_ref(&note)),
                    now
                ],
            )?;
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
}

/// Stored as "provider/model".
impl FromSql for ModelSpec {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e: anyhow::Error| FromSqlError::Other(e.into()))
    }
}

impl ToSql for ModelSpec {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.to_string().into())
    }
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
    fn replace(s: &mut String, phrase: &str) -> bool {
        let hit = s.contains(phrase);
        if hit {
            *s = s.replace(phrase, MASK);
        }
        hit
    }
    fn walk(v: &mut serde_json::Value, phrase: &str) -> bool {
        match v {
            serde_json::Value::String(s) => replace(s, phrase),
            serde_json::Value::Array(a) => a.iter_mut().fold(false, |h, v| walk(v, phrase) | h),
            serde_json::Value::Object(o) => o.values_mut().fold(false, |h, v| walk(v, phrase) | h),
            _ => false,
        }
    }
    let mut changed = false;
    for c in content.iter_mut() {
        changed |= match c {
            Content::Thinking { thinking, .. } if thinking.contains(phrase) => {
                *c = Content::text(MASK);
                true
            }
            Content::Text { text } | Content::SystemNote { text } => replace(text, phrase),
            Content::UserNote { title, text, .. } => replace(title, phrase) | replace(text, phrase),
            Content::ToolUse { input, .. } => walk(input, phrase),
            Content::ToolResult { content, .. } => replace(content, phrase),
            _ => false,
        };
    }
    changed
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
        }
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

        assert_eq!(
            store.next_epoch(&SessionId::new("s")).await.unwrap(),
            (1, 3)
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
        store.next_epoch(&id).await.unwrap();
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
        assert_eq!(store.next_epoch(&id).await.unwrap(), (1, 4));
        store
            .save_messages(
                &id,
                1,
                4,
                vec![msg(Role::User, "s3cr\"et"), msg(Role::Assistant, "ok")],
            )
            .await
            .unwrap();

        assert_eq!(store.redact("s3cr\"et").await.unwrap(), (5, 1));
        let all = store.messages(&id).await.unwrap();
        let json =
            serde_json::to_string(&all.iter().map(|m| &m.message).collect::<Vec<_>>()).unwrap();
        assert!(!json.contains("s3cr"), "{json}");
        assert!(!json.contains("thinking"), "{json}");
        assert_eq!(all[0].message, msg(Role::User, &format!("x {MASK} y")));
        let info = store.session(&id).await.unwrap().unwrap();
        assert_eq!(info.title, Some(format!("about {MASK}")));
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
