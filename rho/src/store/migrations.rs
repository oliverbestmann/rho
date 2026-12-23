//! The schema of `sessions.db`. Applied in order, never changed once
//! released: a change is a new migration at the end. Features keep their
//! migrations next to their code and are listed here.

/// Schema migrations; `PRAGMA user_version` is the number applied.
pub(super) const MIGRATIONS: &[&str] = &[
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
    super::requests::SPLIT_ESTIMATED_COSTS,
    r#"
-- For a session's usage, and the ON DELETE SET NULL of sessions.
CREATE INDEX requests_by_session ON requests (session_id);
"#,
    crate::features::project::store::MIGRATION,
    r#"
-- MCP servers for the sessions in a directory (and below) or a project
-- (ADR 0081). Dropped again: they live only in features (ADR 0090).
CREATE TABLE mcp_servers (
    kind TEXT NOT NULL CHECK (kind IN ('dir', 'project')),
    -- The directory or the project name.
    scope TEXT NOT NULL CHECK (scope <> ''),
    name TEXT NOT NULL CHECK (name <> ''),
    -- The server as in Claude's `mcpServers`.
    config TEXT NOT NULL CHECK (json_valid(config) AND json_type(config) = 'object'),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (kind, scope, name)
) STRICT;
"#,
    r#"
-- A session's own tags (ADR 0083), moved out of `extension_state`.
CREATE TABLE session_tags (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    tag TEXT NOT NULL CHECK (tag <> ''),
    PRIMARY KEY (session_id, tag)
) STRICT, WITHOUT ROWID;

CREATE INDEX session_tags_by_tag ON session_tags (tag);

INSERT OR IGNORE INTO session_tags (session_id, tag)
    SELECT s.id, t.value FROM sessions s, json_each(s.extension_state, '$.tags') t
    WHERE json_type(s.extension_state, '$.tags') = 'array' AND t.type = 'text' AND t.value <> '';

UPDATE sessions SET extension_state = json_remove(extension_state, '$.tags')
    WHERE json_type(extension_state, '$.tags') IS NOT NULL;
"#,
    r#"
-- The project a session belongs to (ADR 0078), moved out of
-- `extension_state`. No foreign key: joining creates the project anyway.
ALTER TABLE sessions ADD COLUMN project TEXT CHECK (project <> '');

UPDATE sessions SET project = extension_state ->> '$."project.name"',
        extension_state = json_remove(extension_state, '$."project.name"')
    WHERE json_type(extension_state, '$."project.name"') IS NOT NULL;

CREATE INDEX sessions_by_project ON sessions (project, updated_at DESC)
    WHERE project IS NOT NULL;
"#,
    crate::features::api::store::MIGRATION,
    crate::features::api::store::RUNS_MIGRATION,
    super::features::MIGRATION,
    crate::features::agent::store::MIGRATION,
    r#"
-- A turn ended and the user has not seen it yet (ADR 0096).
ALTER TABLE sessions ADD COLUMN unread INTEGER NOT NULL DEFAULT 0
    CHECK (unread IN (0, 1));
"#,
    r#"
-- Where each title the model set starts (ADR 0097).
CREATE TABLE session_titles (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    -- `items.seq` of the first block of the turn that set the title.
    seq INTEGER NOT NULL CHECK (seq >= 0),
    title TEXT NOT NULL CHECK (title <> ''),
    PRIMARY KEY (session_id, seq)
) STRICT, WITHOUT ROWID;
"#,
    TITLE_STARTS_BACKFILL,
    r#"
-- The session this one is a fork of (ADR 0098).
ALTER TABLE sessions ADD COLUMN forked_from TEXT REFERENCES sessions (id) ON DELETE SET NULL;
"#,
];

pub(crate) const TITLE_STARTS_BACKFILL: &str = r#"
-- Rows for titles set from 2026-12-21 (00:00 CET) until `session_titles`
-- existed (ADR 0097), from the stored calls. The title is from the result.
WITH calls AS (
    SELECT c.session_id, c.seq, c.created_at,
        substr(json_extract(r.block, '$.content'), length('Title set to: ') + 1) AS title
    FROM sessions s
    CROSS JOIN items c ON c.session_id = s.id
    JOIN items r ON r.session_id = c.session_id AND r.tool_call_id = c.tool_call_id
        AND r.seq > c.seq
    WHERE s.updated_at >= 1797807600000
        AND c.text LIKE 'SetSessionTitle %'
        AND json_extract(c.block, '$.type') = 'tool_use'
        AND json_extract(r.block, '$.content') LIKE 'Title set to: _%'
),
changes AS (
    SELECT *, lag(title) OVER (PARTITION BY session_id ORDER BY seq) AS before FROM calls
),
-- After the report of the turn before; a cancelled turn has none.
turns AS (
    SELECT *, coalesce((
        SELECT i.seq FROM items i
        WHERE i.session_id = c.session_id AND i.seq < c.seq
            AND json_extract(i.block, '$.type') = 'user_note'
            AND json_extract(i.block, '$.title') LIKE 'Turn: %'
        ORDER BY i.seq DESC LIMIT 1), -1) AS ended
    FROM changes c
    WHERE created_at >= 1797807600000 AND title IS NOT before
),
-- The last block of the prompt. Only prompts are user text, besides the
-- summary after a compaction. A turn without a prompt starts with a note.
prompts AS (
    SELECT *, coalesce((
        SELECT i.seq FROM items i
        WHERE i.session_id = t.session_id AND i.seq > t.ended AND i.seq < t.seq
            AND i.role = 'user' AND json_extract(i.block, '$.type') IN ('text', 'image')
            AND i.text NOT LIKE 'The conversation history before this point was compacted%'
        ORDER BY i.seq DESC LIMIT 1), (
        SELECT min(i.seq) FROM items i
        WHERE i.session_id = t.session_id AND i.seq > t.ended AND i.seq < t.seq
            AND json_extract(i.block, '$.type') = 'system_note')) AS prompt
    FROM turns t
),
-- Its first block: a prompt can have several, like text and images.
starts AS (
    SELECT session_id, seq AS call, title, coalesce((
        SELECT i.seq + 1 FROM items i
        WHERE i.session_id = p.session_id AND i.seq < p.prompt
            AND (i.role <> 'user' OR json_extract(i.block, '$.type') NOT IN ('text', 'image'))
        ORDER BY i.seq DESC LIMIT 1), 0) AS seq
    FROM prompts p
    WHERE prompt IS NOT NULL
)
-- The last title of a turn counts (SQLite takes `title` from the max row).
INSERT INTO session_titles (session_id, seq, title)
    SELECT session_id, seq, title FROM (
        SELECT session_id, seq, title, max(call) FROM starts GROUP BY session_id, seq
    ) n
    WHERE NOT EXISTS (
        SELECT 1 FROM session_titles t
        WHERE t.session_id = n.session_id AND t.title = n.title
    )
    ON CONFLICT DO NOTHING;
"#;

/// The migration that adds `requests`; it is filled from turn notes once.
pub(super) const REQUESTS_MIGRATION: usize = 12;
