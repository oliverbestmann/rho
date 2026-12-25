//! `History`: searches the earlier conversations of a project (ADR 0032).
//! The root is the nearest directory above the cwd with a
//! `.rho-project-root` file, else the cwd; sessions whose cwd is in it are
//! searched, and the sessions of the project the session joined with
//! `/project` (ADR 0078), older epochs (compacted away) included.
//!
//! The index is `history.db` in `$XDG_CACHE_HOME/rho`, built from the
//! session store: each epoch's text is cut into overlapping windows,
//! embedded like `Memory` and put into FTS5. Search merges the semantic and
//! keyword rankings (reciprocal rank fusion). After each run, the session's
//! last chunk and the messages after it are indexed; search does the same for
//! sessions that changed since, for example by a cancelled run. A chunk is embedded with the title the
//! session had then; a later title does not change it.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::engine::extension::{
    CommandName, Context, Extension, NoteType, RunEnd, SessionSetup, SlashCommand, ToolOutput,
};
use crate::engine::tools::{Tool, input_schema, parse, truncate};
use crate::provider::{Content, Message, Role, ToolName, ToolSpec};
use crate::store::{SessionId, SessionInfo, Store, StoredMessage};
use anyhow::{Context as _, Result, bail};
use rusqlite::{Connection, params};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::features::index;

pub const MARKER: &str = ".rho-project-root";
/// `/history <query>`: the user searches; the results are not shown to the model.
const HISTORY: CommandName = CommandName::from_static("history");
/// Window size and overlap in bytes; ~200 tokens suits MiniLM.
const CHUNK: usize = 800;
const OVERLAP: usize = 150;
/// Tool call inputs and outputs are cut to this many bytes.
const MAX_CALL: usize = 300;
/// Candidates taken from each ranking before fusing.
const CANDIDATES: u32 = 50;
const RRF_K: f64 = 60.0;
/// Messages shown by `read`.
const READ: usize = 10;
const ANSWER_SYSTEM: &str = "You get search results from earlier conversations between a user and a coding agent, and a query. Answer the query from the results only, briefly. Keep exact file paths, names, commands and error messages. Cite each point as (session <id>, seq <first>-<last>). If the results don't answer it, say so.";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT NOT NULL PRIMARY KEY,
    cwd TEXT NOT NULL,
    title TEXT,
    -- From the session store, to find changed sessions.
    updated_at INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS chunks (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    first_seq INTEGER NOT NULL,
    last_seq INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    text TEXT NOT NULL,
    -- SHA-256 of the text (not the title), to reuse embeddings.
    hash TEXT NOT NULL,
    -- f32 little-endian, as sqlite-vec reads it.
    embedding BLOB NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS chunks_by_session ON chunks (session_id);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text, content='chunks', content_rowid='id');
CREATE TRIGGER IF NOT EXISTS chunks_insert AFTER INSERT ON chunks BEGIN
    INSERT INTO chunks_fts (rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER IF NOT EXISTS chunks_delete AFTER DELETE ON chunks BEGIN
    INSERT INTO chunks_fts (chunks_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
"#;

type Embed = Box<dyn Fn(&[String]) -> Result<Vec<Vec<f32>>> + Send + Sync>;

/// One instance serves all sessions; the index is opened on first use.
pub struct History(Arc<Inner>);

struct Inner {
    path: PathBuf,
    conn: Mutex<Option<Connection>>,
    embed: Embed,
    /// One indexing pass at a time in this process.
    syncing: tokio::sync::Mutex<()>,
}

impl Default for History {
    fn default() -> Self {
        History::new(
            index::cache_dir().join("history.db"),
            Box::new(index::embed),
        )
    }
}

impl History {
    fn new(path: PathBuf, embed: Embed) -> History {
        History(Arc::new(Inner {
            path,
            conn: Mutex::new(None),
            embed,
            syncing: Default::default(),
        }))
    }
}

/// The nearest directory at or above `cwd` with the marker file, else `cwd`.
fn project_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|d| d.join(MARKER).exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

/// The sessions a session searches: those under `root`, and those of its
/// `project`.
pub(crate) struct Scope {
    root: PathBuf,
    project: Option<String>,
}

impl Scope {
    pub(crate) fn of(ctx: &Context) -> Scope {
        Scope {
            root: project_root(ctx.cwd()),
            project: ctx.project(),
        }
    }

    pub(crate) fn contains(&self, s: &SessionInfo) -> bool {
        s.cwd.starts_with(&self.root) || self.project.is_some() && s.project == self.project
    }
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.root.display())?;
        match &self.project {
            Some(p) => write!(f, " and project {p}"),
            None => Ok(()),
        }
    }
}

impl Extension for History {
    async fn session_start(&self, session: &mut SessionSetup) {
        if session.ctx.store().is_none() {
            return;
        }
        session.commands.push(SlashCommand {
            name: HISTORY,
            description: "Search earlier conversations of the project (not shown to the model)"
                .into(),
            hint: Some("query".into()),
        });
        session.tools.push(Arc::new(HistoryTool {
            inner: self.0.clone(),
            root: project_root(session.ctx.cwd()),
        }));
    }

    async fn command(&self, ctx: &Context, name: &CommandName, query: &str) -> Option<String> {
        if *name != HISTORY {
            return None;
        }
        if query.trim().is_empty() {
            return Some("Usage: /history <query>".into());
        }
        let found = self
            .0
            .find(ctx, &Scope::of(ctx), query, Mode::Hybrid, 10)
            .await;
        Some(found.map_or_else(|e| format!("{e:#}"), |(_, results)| results))
    }

    /// Runs after the session store is redacted: indexes the changed
    /// sessions again.
    async fn redact(&self, ctx: &Context, phrase: &str) -> Option<String> {
        Some(match self.0.redact(ctx.store()?, phrase).await {
            Ok(n) => format!("History index: {n} sessions indexed again"),
            Err(e) => format!("History index: failed: {e:#}"),
        })
    }

    async fn run_end(&self, ctx: &Context, _run: &RunEnd) {
        let Some(store) = ctx.store().cloned() else {
            return;
        };
        let (inner, ctx) = (self.0.clone(), ctx.clone());
        tokio::spawn(async move {
            if let Err(e) = inner.update(&store, ctx.session_id()).await {
                ctx.notify(
                    NoteType::Info,
                    "History not indexed",
                    &format!("{e:#}"),
                    true,
                );
            }
        });
    }
}

#[derive(Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Search,
    Read,
}

#[derive(Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Hybrid,
    Semantic,
    Keyword,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Input {
    action: Action,
    /// What to look for (search)
    query: Option<String>,
    /// hybrid (default): by meaning and by keywords; semantic; keyword
    mode: Option<Mode>,
    /// Result limit (search, default: 10)
    #[schemars(range(min = 1, max = 50))]
    limit: Option<u32>,
    /// Session id from a search result (read)
    session: Option<SessionId>,
    /// First message to show, from a search result (read)
    seq: Option<i64>,
    /// With more results than this, a cheap model answers the query from them
    /// (citing session and seq) instead of showing them all (search)
    summarize_over: Option<u32>,
    /// what this call is for, at most 10 words; shown to the user as its title
    // Required for the model; calls without it (older sessions) still run.
    #[schemars(required, with = "String")]
    #[expect(dead_code, reason = "only for the schema, read by the frontend")]
    description: Option<String>,
}

struct HistoryTool {
    inner: Arc<Inner>,
    /// For the description; calls use `Scope::of`.
    root: PathBuf,
}

impl Tool for HistoryTool {
    fn kind(&self) -> crate::engine::tools::ToolKind {
        crate::engine::tools::ToolKind::Search
    }

    fn titled(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::from_static("History"),
            description: format!(
                "Search earlier conversations of the project in {root}: all sessions whose working directory is {root} or below it, \
                 and the sessions of the project this session joined with /project, including parts that were compacted away. Use it to find what was decided, tried, or fixed before. \
                 Search matches by meaning and by keywords; overlapping hits are merged. `summarizeOver` gets a short answer with citations instead of many results. `read` shows the {READ} messages from a result's session and message number on. \
                 Output is cut at {kb}KB.",
                root = self.root.display(),
                kb = crate::engine::tools::MAX_OUTPUT / 1024
            ),
            input_schema: input_schema::<Input>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: Input = parse(input)?;
        let store = ctx.store().context("sessions are not saved")?;
        let out = match i.action {
            Action::Search => {
                let query = i
                    .query
                    .filter(|q| !q.trim().is_empty())
                    .context("query is required for search")?;
                let limit = i.limit.unwrap_or(10).clamp(1, 50) as usize;
                let mode = i.mode.unwrap_or_default();
                let (hits, results) = self
                    .inner
                    .find(ctx, &Scope::of(ctx), &query, mode, limit)
                    .await?;
                let info = ctx.session_info();
                match (i.summarize_over, info.cheap_model()) {
                    (Some(over), Some(model)) if hits.len() > over as usize => {
                        let prompt = format!("<results>\n{results}\n</results>\n\nQuery: {query}");
                        match ctx.complete(model, ANSWER_SYSTEM, &prompt).await {
                            Ok(answer) => format!(
                                "Answer from {model} over {} results for {query:?}:\n\n{}",
                                hits.len(),
                                answer.trim()
                            ),
                            Err(e) => format!("Could not summarize ({e:#}).\n\n{results}"),
                        }
                    }
                    _ => results,
                }
            }
            Action::Read => {
                let id = i.session.context("session is required for read")?;
                let seq = i.seq.context("seq is required for read")?;
                let scope = Scope::of(ctx);
                let info = store.session(&id).await?;
                let Some(info) = info.filter(|s| scope.contains(s)) else {
                    bail!("no session {id} in {scope}");
                };
                let messages = store.messages(&id).await?;
                // `seq` counts blocks, so messages have gaps.
                let from = messages.partition_point(|m| m.seq < seq);
                let page = &messages[from..(from + READ).min(messages.len())];
                let shown: Vec<String> = page
                    .iter()
                    // Messages of only notes render empty.
                    .filter_map(|m| {
                        let text = render(&m.message, true);
                        (!text.is_empty()).then(|| format!("[{}] {text}", m.seq))
                    })
                    .collect();
                let more = messages.get(from + page.len());
                let mut out = format!(
                    "{} · {} · session {id}\n\n{}",
                    info.title.as_deref().unwrap_or("(untitled)"),
                    info.cwd.display(),
                    shown.join("\n\n")
                );
                if let Some(next) = more {
                    out += &format!("\n\n(more from seq {})", next.seq);
                }
                out
            }
        };
        Ok(truncate(out).into())
    }
}

impl Inner {
    /// Syncs the index and searches it, without the session's current
    /// epoch (it is in the context already). Returns the hits and them as text.
    async fn find(
        self: &Arc<Self>,
        ctx: &Context,
        scope: &Scope,
        query: &str,
        mode: Mode,
        limit: usize,
    ) -> Result<(Vec<Hit>, String)> {
        let store = ctx.store().context("sessions are not saved")?;
        let ids = self.sync(store, scope).await?;
        let epoch = store
            .session(ctx.session_id())
            .await?
            .map_or(-1, |s| s.epoch);
        let current = (ctx.session_id().to_string(), epoch);
        let (inner, r, q) = (self.clone(), scope.root.clone(), query.to_string());
        let hits =
            tokio::task::spawn_blocking(move || inner.search(&r, &ids, &current, &q, mode, limit))
                .await??;
        let found = format!("Found {} results for {query:?} in {scope}.", hits.len());
        let mut parts = vec![found];
        parts.extend(hits.iter().enumerate().map(|(n, h)| h.show(n + 1)));
        Ok((hits, parts.join("\n\n")))
    }

    fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut conn = self.conn.lock().unwrap();
        if conn.is_none() {
            let mut c = index::open(&self.path, SCHEMA)?;
            rehash(&mut c)?;
            *conn = Some(c);
        }
        f(conn.as_mut().unwrap())
    }

    /// Indexes the sessions that changed in the store from their start on, so
    /// parts of `phrase` that a chunk's end cut off go too. Returns their
    /// number.
    async fn redact(self: &Arc<Self>, store: &Store, phrase: &str) -> Result<usize> {
        let _one = self.syncing.lock().await;
        self.with_conn(|c| Ok(c.pragma_update(None, "secure_delete", true)?))?;
        let mut n = 0;
        for (id, updated_at) in self.indexed().await? {
            let session = store.session(&id).await?;
            if let Some(s) = session.filter(|s| s.updated_at != updated_at) {
                let messages = store.messages(&id).await?;
                let inner = self.clone();
                tokio::task::spawn_blocking(move || inner.index(&s, 0, &messages)).await??;
                n += 1;
            }
        }
        let (inner, phrase) = (self.clone(), phrase.to_string());
        tokio::task::spawn_blocking(move || inner.purge(&phrase)).await??;
        Ok(n)
    }

    /// Deletes the chunks and index rows of sessions that still contain
    /// `phrase`, for example since the store no longer has them.
    fn purge(&self, phrase: &str) -> Result<()> {
        self.with_conn(|c| {
            index::purge(c, |tx| {
                let ids: Vec<String> = tx
                    .prepare(
                        "SELECT session_id FROM chunks WHERE instr(text, ?1) > 0
                         UNION SELECT id FROM sessions WHERE instr(title, ?1) > 0",
                    )?
                    .query_map([phrase], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for id in &ids {
                    tx.execute("DELETE FROM chunks WHERE session_id = ?1", [id])?;
                    tx.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
                }
                // Merges the FTS segments, so deleted terms are gone too.
                tx.execute(
                    "INSERT INTO chunks_fts (chunks_fts) VALUES ('optimize')",
                    [],
                )?;
                Ok(())
            })
        })
    }

    /// Indexes the new messages of session `id`, after a run.
    async fn update(self: &Arc<Self>, store: &Store, id: &SessionId) -> Result<()> {
        let _one = self.syncing.lock().await;
        match store.session(id).await? {
            Some(s) => self.index_new(store, s).await,
            None => Ok(()),
        }
    }

    /// The indexed sessions and their `updated_at` at that time.
    async fn indexed(self: &Arc<Self>) -> Result<HashMap<SessionId, i64>> {
        let inner = self.clone();
        tokio::task::spawn_blocking(move || {
            inner.with_conn(|c| {
                let mut stmt = c.prepare("SELECT id, updated_at FROM sessions")?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
        })
        .await?
    }

    /// Indexes the sessions in `scope` that are missing from the index or
    /// changed since, and returns the ids of all sessions in it.
    async fn sync(self: &Arc<Self>, store: &Store, scope: &Scope) -> Result<Vec<SessionId>> {
        let _one = self.syncing.lock().await;
        let mut sessions = vec![];
        let mut cursor = None;
        loop {
            let page = store.list(None, cursor.as_deref(), 500).await?;
            sessions.extend(page.sessions.into_iter().filter(|s| scope.contains(s)));
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let indexed = self.indexed().await?;
        let ids = sessions.iter().map(|s| s.id.clone()).collect();
        for s in sessions {
            if indexed.get(&s.id) != Some(&s.updated_at) {
                self.index_new(store, s).await?;
            }
        }
        Ok(ids)
    }

    /// Indexes the session from its last chunk on (it may have grown), or
    /// all of it if it has none.
    async fn index_new(self: &Arc<Self>, store: &Store, s: SessionInfo) -> Result<()> {
        let start = Instant::now();
        let (inner, id) = (self.clone(), s.id.clone());
        let from: i64 = tokio::task::spawn_blocking(move || {
            inner.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT coalesce(max(first_seq), 0) FROM chunks WHERE session_id = ?1",
                    [&id],
                    |r| r.get(0),
                )?)
            })
        })
        .await??;
        let messages = store.messages_from(&s.id, from).await?;
        let (inner, id) = (self.clone(), s.id.clone());
        let n = tokio::task::spawn_blocking(move || inner.index(&s, from, &messages)).await??;
        if start.elapsed() > Duration::from_secs(1) {
            eprintln!(
                "History: indexed session {id} from seq {from} in {} ms, {n} chunks embedded",
                start.elapsed().as_millis()
            );
        }
        Ok(())
    }

    /// Replaces the session's chunks from seq `from` on with those of
    /// `messages`; unchanged ones keep their embedding. Returns the number
    /// of chunks embedded.
    fn index(&self, s: &SessionInfo, from: i64, messages: &[StoredMessage]) -> Result<usize> {
        let chunks = chunks(messages);
        let hashes: Vec<ChunkHash> = chunks.iter().map(|c| text_hash(&c.text)).collect();
        let mut known: HashMap<ChunkHash, Vec<u8>> = self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT hash, embedding FROM chunks WHERE session_id = ?1 AND first_seq >= ?2",
            )?;
            let rows = stmt.query_map(params![s.id, from], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        let missing: Vec<usize> = (0..chunks.len())
            .filter(|&n| !known.contains_key(&hashes[n]))
            .collect();
        if !missing.is_empty() {
            // The title of now goes with the text of now.
            let texts: Vec<String> = missing
                .iter()
                .map(|&n| match &s.title {
                    Some(t) => format!("{t}\n\n{}", chunks[n].text),
                    None => chunks[n].text.clone(),
                })
                .collect();
            for (n, v) in missing.iter().zip((self.embed)(&texts)?) {
                known.insert(hashes[*n].clone(), index::blob(&v));
            }
        }
        self.with_conn(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM chunks WHERE session_id = ?1 AND first_seq >= ?2",
                params![s.id, from],
            )?;
            let mut insert = tx.prepare(
                "INSERT INTO chunks (session_id, epoch, first_seq, last_seq, created_at, text,
                     hash, embedding)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for (chunk, hash) in chunks.iter().zip(&hashes) {
                insert.execute(params![
                    s.id,
                    chunk.epoch,
                    chunk.first_seq,
                    chunk.last_seq,
                    chunk.created_at,
                    chunk.text,
                    hash,
                    known[hash],
                ])?;
            }
            drop(insert);
            tx.execute(
                "INSERT OR REPLACE INTO sessions (id, cwd, title, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    s.id,
                    s.cwd.to_str().context("cwd is not UTF-8")?,
                    s.title,
                    s.updated_at
                ],
            )?;
            tx.commit()?;
            Ok(missing.len())
        })
    }

    /// Chunks of the sessions `ids` best matching `query`, without the
    /// `current` (session, epoch). Directories are shown relative to `root`. Hits on consecutive chunks are merged
    /// into one, ranked by its best chunk; then the best `limit` are kept.
    fn search(
        &self,
        root: &Path,
        ids: &[SessionId],
        current: &(String, i64),
        query: &str,
        mode: Mode,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        let ids = serde_json::to_string(ids)?;
        let words = keywords(query);
        if mode == Mode::Keyword && words.is_none() {
            bail!("no keywords in {query:?}");
        }
        let embedding = match mode {
            Mode::Keyword => None,
            _ => Some(index::blob(&(self.embed)(&[query.to_string()])?.remove(0))),
        };
        self.with_conn(|c| {
            let scope = "c.session_id IN (SELECT value FROM json_each(?1))
                AND NOT (c.session_id = ?2 AND c.epoch = ?3)";
            let ranked = |sql: &str, query: &dyn rusqlite::ToSql| -> Result<Vec<i64>> {
                let mut stmt = c.prepare(sql)?;
                let rows = stmt
                    .query_map(params![ids, current.0, current.1, query, CANDIDATES], |r| {
                        r.get(0)
                    })?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            };
            let mut lists = vec![];
            if let Some(e) = &embedding {
                lists.push(ranked(
                    &format!(
                        "SELECT c.id FROM chunks c JOIN sessions s ON s.id = c.session_id
                         WHERE {scope} ORDER BY vec_distance_cosine(c.embedding, ?4) LIMIT ?5"
                    ),
                    e,
                )?);
            }
            if let Some(w) = words.as_ref().filter(|_| mode != Mode::Semantic) {
                lists.push(ranked(
                    &format!(
                        "SELECT c.id FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid
                         JOIN sessions s ON s.id = c.session_id
                         WHERE chunks_fts MATCH ?4 AND {scope} ORDER BY chunks_fts.rank LIMIT ?5"
                    ),
                    w,
                )?);
            }
            let mut stmt = c.prepare(
                "SELECT c.session_id, c.epoch, c.first_seq, c.last_seq, c.text, s.title, s.cwd,
                     date(c.created_at / 1000, 'unixepoch')
                 FROM chunks c JOIN sessions s ON s.id = c.session_id WHERE c.id = ?1",
            )?;
            let mut found = vec![];
            for (id, score) in fuse(&lists) {
                let (mut hit, cwd) = stmt.query_row([id], |r| {
                    let hit = Hit {
                        ids: id..id + 1,
                        session: r.get(0)?,
                        epoch: r.get(1)?,
                        first_seq: r.get(2)?,
                        last_seq: r.get(3)?,
                        text: r.get(4)?,
                        title: r.get(5)?,
                        dir: String::new(),
                        date: r.get(7)?,
                        score,
                    };
                    Ok((hit, r.get::<_, String>(6)?))
                })?;
                let dir = Path::new(&cwd)
                    .strip_prefix(root)
                    .unwrap_or(Path::new(&cwd));
                hit.dir = match dir.as_os_str().is_empty() {
                    true => ".".into(),
                    false => dir.display().to_string(),
                };
                found.push(hit);
            }
            Ok(merge(found, limit))
        })
    }
}

crate::id_type! {
    /// SHA-256 of a chunk's embedded text; chunks with the same hash reuse the embedding.
    ChunkHash
}

/// A search result: one chunk or several consecutive ones.
#[derive(Debug)]
struct Hit {
    /// Chunk ids. A session's chunks get consecutive ids in window order.
    ids: Range<i64>,
    session: SessionId,
    epoch: i64,
    first_seq: i64,
    last_seq: i64,
    text: String,
    title: Option<String>,
    /// The session's cwd relative to the project root.
    dir: String,
    date: String,
    /// The best fused score of its chunks.
    score: f64,
}

impl Hit {
    fn show(&self, n: usize) -> String {
        format!(
            "{n}. {} · {} · {} · session {}, seq {}-{}\n{}",
            self.date,
            self.title.as_deref().unwrap_or("(untitled)"),
            self.dir,
            self.session,
            self.first_seq,
            self.last_seq,
            self.text
        )
    }
}

/// Joins hits on consecutive chunks of the same epoch (their texts overlap),
/// then keeps the best `limit` by score.
fn merge(mut hits: Vec<Hit>, limit: usize) -> Vec<Hit> {
    hits.sort_by_key(|h| h.ids.start);
    let mut out: Vec<Hit> = vec![];
    for h in hits {
        match out.last_mut() {
            Some(last)
                if last.ids.end == h.ids.start
                    && (&last.session, last.epoch) == (&h.session, h.epoch) =>
            {
                last.text.truncate(overlap_start(&last.text));
                last.text.push_str(&h.text);
                (last.ids.end, last.last_seq) = (h.ids.end, h.last_seq);
                last.score = last.score.max(h.score);
            }
            _ => out.push(h),
        }
    }
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.ids.start.cmp(&b.ids.start))
    });
    out.truncate(limit);
    out
}

/// Reciprocal rank fusion of ranked id lists: ids with scores, best first.
fn fuse(lists: &[Vec<i64>]) -> Vec<(i64, f64)> {
    let mut scores: HashMap<i64, f64> = HashMap::new();
    for list in lists {
        for (rank, id) in list.iter().enumerate() {
            *scores.entry(*id).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
    }
    let mut ids: Vec<(i64, f64)> = scores.into_iter().collect();
    ids.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    ids
}

/// The query's words as an FTS5 OR query; quoted, so no syntax errors.
fn keywords(query: &str) -> Option<String> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\""))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

fn text_hash(text: &str) -> ChunkHash {
    ChunkHash::new(hex(&Sha256::digest(text)))
}

/// Version 1: hashes are of the text only, so a new title does not
/// re-embed the chunks before it. Older embeddings keep their title.
fn rehash(c: &mut Connection) -> Result<()> {
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version >= 1 {
        return Ok(());
    }
    let tx = c.transaction()?;
    let rows: Vec<(i64, String)> = tx
        .prepare("SELECT id, text FROM chunks")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut update = tx.prepare("UPDATE chunks SET hash = ?2 WHERE id = ?1")?;
    for (id, text) in rows {
        update.execute(params![id, text_hash(&text)])?;
    }
    drop(update);
    tx.pragma_update(None, "user_version", 1)?;
    tx.commit()?;
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// At most `max` bytes of `s`, marked if cut.
fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    format!("{}…", &s[..s.floor_char_boundary(max)])
}

/// "User: …" or "Assistant: …": text and cut tool calls, plus cut tool
/// outputs if `outputs`. Empty if there is nothing to show.
fn render(m: &Message, outputs: bool) -> String {
    let parts: Vec<String> = m
        .content
        .iter()
        .filter_map(|c| match c {
            Content::Text { text } => Some(text.clone()),
            Content::ToolUse { name, input, .. } => {
                Some(format!("[{name} {}]", cut(&input.to_string(), MAX_CALL)))
            }
            Content::ToolResult { content, .. } if outputs => {
                Some(format!("[output: {}]", cut(content, MAX_CALL)))
            }
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    let who = match m.role {
        Role::User => "User",
        Role::Assistant => "Assistant",
    };
    format!("{who}: {}", parts.join("\n"))
}

struct Chunk {
    epoch: i64,
    first_seq: i64,
    last_seq: i64,
    /// Of the first message.
    created_at: i64,
    text: String,
}

/// Each epoch's messages as text, cut into overlapping windows.
fn chunks(messages: &[StoredMessage]) -> Vec<Chunk> {
    let mut out = vec![];
    for epoch in messages.chunk_by(|a, b| a.epoch == b.epoch) {
        let mut text = String::new();
        // Where each message starts in `text`.
        let mut starts: Vec<(usize, &StoredMessage)> = vec![];
        for m in epoch {
            let t = render(&m.message, false);
            if t.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            starts.push((text.len(), m));
            text.push_str(&t);
        }
        let at = |offset| starts[starts.partition_point(|s| s.0 <= offset) - 1].1;
        for w in windows(&text) {
            let (first, last) = (at(w.start), at(w.end - 1));
            out.push(Chunk {
                epoch: first.epoch,
                first_seq: first.seq,
                last_seq: last.seq,
                created_at: first.created_at,
                text: text[w].to_string(),
            });
        }
    }
    out
}

/// Windows of about `CHUNK` bytes, cut at whitespace, each starting about
/// `OVERLAP` bytes before the previous one ends. A window depends only on
/// the text before its end, so appending text keeps all but the last.
fn windows(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    while start < text.len() {
        let mut end = text.floor_char_boundary(start + CHUNK);
        if end < text.len() {
            let mid = text.floor_char_boundary(start + CHUNK / 2);
            if let Some(i) = text[mid..end].rfind(char::is_whitespace) {
                end = mid + i;
            }
        }
        out.push(start..end);
        if end == text.len() {
            break;
        }
        start = overlap_start(&text[..end]);
    }
    out
}

/// Where the window after one ending at `text.len()` starts: about
/// `OVERLAP` bytes back, after whitespace.
fn overlap_start(text: &str) -> usize {
    let back = text.floor_char_boundary(text.len().saturating_sub(OVERLAP));
    text[back..]
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map_or(back, |(i, c)| back + i + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::agent::Agent;
    use crate::engine::extension::NoFrontend;
    use crate::provider::{Event, Provider, Request as ModelRequest, StopReason};
    use crate::provider::{ModelSpec, ProviderName};
    use futures::stream::{self, BoxStream, StreamExt};
    use serde_json::json;

    #[test]
    fn windows_overlap_and_survive_appends() {
        let text: String = (0..400).map(|n| format!("w{n} ")).collect();
        let w = windows(&text);
        assert!(w.len() > 2);
        assert_eq!((w[0].start, w.last().unwrap().end), (0, text.len()));
        for pair in w.windows(2) {
            let overlap = pair[0].end - pair[1].start;
            assert!((OVERLAP - 10..=OVERLAP).contains(&overlap), "{overlap}");
            assert!(text[..pair[0].end].ends_with(|c: char| !c.is_whitespace()));
        }
        let longer = windows(&format!("{text}more words"));
        assert_eq!(longer[..w.len() - 1], w[..w.len() - 1]);
        assert!(windows("").is_empty());
        assert_eq!(windows("short"), vec![0..5]);
    }

    #[test]
    fn fuse_prefers_ids_in_both_lists() {
        let ids: Vec<i64> = fuse(&[vec![1, 2, 3], vec![3, 4]])
            .iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(ids, [3, 1, 2, 4]);
        assert_eq!(keywords("a-b \"c\""), Some(r#""a" OR "b" OR "c""#.into()));
        assert_eq!(keywords("--"), None);
    }

    struct Scripted(Mutex<Vec<Vec<Event>>>);

    impl Provider for Scripted {
        fn stream(
            &self,
            _request: ModelRequest,
            _: &dyn Fn(&mut serde_json::Value),
        ) -> BoxStream<'static, Result<Event>> {
            let events = self.0.lock().unwrap().remove(0);
            stream::iter(events.into_iter().map(Ok)).boxed()
        }
    }

    /// Letter counts: texts sharing letters are similar.
    fn letters(texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts
            .iter()
            .map(|t| {
                let mut v = vec![0.0; 26];
                for b in t.to_lowercase().bytes().filter(u8::is_ascii_lowercase) {
                    v[usize::from(b - b'a')] += 1.0;
                }
                v
            })
            .collect())
    }

    #[tokio::test]
    async fn indexes_only_what_a_run_changed() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let answers = ["fine", "ok"]
            .map(|t| vec![Event::TextDelta(t.into()), Event::Done(StopReason::EndTurn)]);
        let mut agent = Agent::new(
            Arc::new(Scripted(Mutex::new(answers.to_vec()))),
            ModelSpec::new("test", "m"),
        );
        agent.sessions_db = Some(Arc::new(move |_| db.clone()));
        let embedded: Arc<Mutex<Vec<String>>> = Default::default();
        let seen = embedded.clone();
        let history = History::new(
            dir.path().join("history.db"),
            Box::new(move |t| {
                seen.lock().unwrap().extend_from_slice(t);
                letters(t)
            }),
        );
        let mut s = agent
            .start_session(
                SessionId::new("s"),
                dir.path(),
                vec![],
                Arc::new(NoFrontend),
            )
            .await
            .unwrap();
        let store = s.ctx.store().unwrap().clone();
        let long: String = (0..300).map(|n| format!("okapi w{n} ")).collect();
        agent.run(&mut s, vec![Content::text(&long)]).await.unwrap();
        history.0.update(&store, s.ctx.session_id()).await.unwrap();
        let first = std::mem::take(&mut *embedded.lock().unwrap());
        assert!(first.len() > 3, "{first:?}");

        s.ctx.set_title("new title");
        agent
            .run(&mut s, vec![Content::text("zebra")])
            .await
            .unwrap();
        history.0.update(&store, s.ctx.session_id()).await.unwrap();
        let second = std::mem::take(&mut *embedded.lock().unwrap());
        // Only the grown last chunk, under the new title.
        assert_eq!(second.len(), 1, "{second:?}");
        assert!(second[0].starts_with("new title\n\n"), "{second:?}");
        assert!(
            second[0].ends_with("User: zebra\n\nAssistant: ok"),
            "{second:?}"
        );

        // Version 0 hashes included the title.
        history
            .0
            .with_conn(|c| {
                c.execute_batch("UPDATE chunks SET hash = 'old'; PRAGMA user_version = 0;")?;
                rehash(c)?;
                let old: i64 =
                    c.query_row("SELECT count(*) FROM chunks WHERE hash = 'old'", [], |r| {
                        r.get(0)
                    })?;
                assert_eq!(old, 0);
                Ok(())
            })
            .unwrap();
        history.0.update(&store, s.ctx.session_id()).await.unwrap();
        assert!(embedded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn searches_sessions_under_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("foo/bar");
        let (sub, outside) = (root.join("baz"), dir.path().join("foo"));
        for d in [&sub, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(root.join(MARKER), "").unwrap();
        let answers = ["zebra crossing", "zebra outside", "nothing", "fine"]
            .map(|t| vec![Event::TextDelta(t.into()), Event::Done(StopReason::EndTurn)]);
        let long: String = (0..300).map(|n| format!("okapi w{n} ")).collect();
        let db = dir.path().join("sessions.db");
        let mut agent = Agent::new(
            Arc::new(Scripted(Mutex::new(answers.to_vec()))),
            ModelSpec::new("test", "m"),
        );
        agent.sessions_db = Some(Arc::new(move |_| db.clone()));
        // Answers `summarizeOver`.
        agent.compact_model = Some(ModelSpec::new("cheap", "m"));
        for (id, cwd, prompt) in [
            ("in", &sub, "about zebras"),
            ("out", &outside, "about zebras"),
            ("now", &root, "nothing"),
            ("long", &sub, &long),
        ] {
            let mut s = agent
                .start_session(SessionId::new(id), cwd, vec![], Arc::new(NoFrontend))
                .await
                .unwrap();
            if id == "out" {
                s.ctx.set_project(Some("rho".into()));
            }
            agent
                .run(&mut s, vec![Content::text(prompt)])
                .await
                .unwrap();
        }
        let cheap = vec![vec![
            Event::TextDelta("the answer".into()),
            Event::Done(StopReason::EndTurn),
        ]];
        agent.registry.register(
            ProviderName::new("cheap"),
            Arc::new(Scripted(Mutex::new(cheap))),
        );
        let history = History::new(dir.path().join("history.db"), Box::new(letters));
        agent.extensions.push(Arc::new(History(history.0.clone())));

        let mut session = agent
            .start_session(SessionId::new("s"), &root, vec![], Arc::new(NoFrontend))
            .await
            .unwrap();
        let tool = session
            .tool(&ToolName::from_static("History"))
            .expect("tool offered");
        let run = async |v: Value| tool.run(v, &session.ctx).await.map(|o| o.output);
        let out = run(json!({"action": "search", "query": "zebra", "mode": "keyword"}))
            .await
            .unwrap();
        assert!(out.starts_with("Found 1 results for \"zebra\""), "{out}");
        assert!(
            out.contains(
                " · baz · session in, seq 0-1\nUser: about zebras\n\nAssistant: zebra crossing"
            ),
            "{out}"
        );
        let out = run(json!({"action": "search", "query": "zebra"}))
            .await
            .unwrap();
        assert!(!out.contains("session out"), "{out}");
        assert!(out.contains("session now"), "{out}");

        assert!(session.commands.iter().any(|c| c.name == HISTORY));
        let ext = History(history.0.clone());
        let out = ext.command(&session.ctx, &HISTORY, "zebra").await.unwrap();
        assert!(out.contains("Assistant: zebra crossing"), "{out}");
        let out = ext.command(&session.ctx, &HISTORY, " ").await.unwrap();
        assert_eq!(out, "Usage: /history <query>");

        let out = run(json!({"action": "read", "session": "in", "seq": 1}))
            .await
            .unwrap();
        assert!(
            out.ends_with("session in\n\n[1] Assistant: zebra crossing"),
            "{out}"
        );
        let err = run(json!({"action": "read", "session": "out", "seq": 0}))
            .await
            .unwrap_err();
        assert!(err.to_string().starts_with("no session out in"), "{err}");
        // Unless it is in the same project.
        session.ctx.set_project(Some("rho".into()));
        let out = run(json!({"action": "read", "session": "out", "seq": 0}))
            .await
            .unwrap();
        assert!(out.contains("session out"), "{out}");
        let out = run(json!({"action": "search", "query": "zebra", "mode": "keyword"}))
            .await
            .unwrap();
        assert!(out.contains("/foo/bar and project rho."), "{out}");
        assert!(out.contains("session out"), "{out}");
        session.ctx.set_project(None);

        // Without a marker, the root is the cwd.
        let above = agent
            .start_session(SessionId::new("a"), &outside, vec![], Arc::new(NoFrontend))
            .await
            .unwrap();
        let tool = above.tool(&ToolName::from_static("History")).unwrap();
        let out = tool
            .run(
                json!({"action": "search", "query": "zebra", "mode": "keyword"}),
                &above.ctx,
            )
            .await
            .unwrap()
            .output;
        assert!(
            out.contains("session out") && out.contains("session in"),
            "{out}"
        );

        // All chunks of the long session match: one result, the whole text.
        let out = run(json!({"action": "search", "query": "okapi", "mode": "keyword"}))
            .await
            .unwrap();
        let text = format!("User: {long}\n\nAssistant: fine");
        assert!(out.starts_with("Found 1 results"), "{out}");
        assert!(
            out.ends_with(&format!("session long, seq 0-1\n{text}")),
            "{out}"
        );
        let out = run(
            json!({"action": "search", "query": "okapi", "mode": "keyword", "summarizeOver": 0}),
        )
        .await
        .unwrap();
        assert_eq!(
            out,
            "Answer from cheap/m over 1 results for \"okapi\":\n\nthe answer"
        );

        // A cancelled run has no `run_end`: the next search indexes it. The
        // call's input is cut in the middle of the phrase.
        let store = session.ctx.store().unwrap().clone();
        let input = json!({"command": format!("{} a zebra\"s stripes", "x".repeat(280))});
        let call = Content::ToolUse {
            id: crate::provider::ToolCallId::new("t"),
            name: ToolName::new("Bash"),
            input,
        };
        let id = SessionId::new("in");
        let blocks = vec![(Role::Assistant, call)];
        store.save_items(&id, 0, 2, blocks).await.unwrap();
        let sync = json!({"action": "search", "query": "stripes", "mode": "keyword"});
        run(sync).await.unwrap();
        let count = |text: &'static str| {
            history.0.with_conn(move |c| {
                let sql = "SELECT count(*) FROM chunks WHERE instr(text, ?1) > 0";
                Ok(c.query_row(sql, [text], |r| r.get::<_, i64>(0))?)
            })
        };
        assert_eq!(count("a zeb").unwrap(), 1);
        agent
            .redact(&mut session, "zebra\"s stripes")
            .await
            .unwrap();
        assert_eq!(count("a zeb").unwrap(), 0);

        agent.redact(&mut session, "zebra").await.unwrap();
        let raw: i64 = history
            .0
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM chunks WHERE instr(text, 'zebra') > 0",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(raw, 0);
        let tool = session.tool(&ToolName::from_static("History")).unwrap();
        let out = tool
            .run(
                json!({"action": "search", "query": "zebra", "mode": "keyword"}),
                &session.ctx,
            )
            .await
            .unwrap()
            .output;
        assert!(!out.contains("crossing"), "{out}");
        let out = tool
            .run(
                json!({"action": "read", "session": "in", "seq": 0}),
                &session.ctx,
            )
            .await
            .unwrap()
            .output;
        assert!(!out.contains("zebra"), "{out}");
        assert!(out.contains(crate::store::MASK), "{out}");
    }
}
