# API: rho sessions for other applications

This document describes an HTTP API that lets other applications start a preconfigured rho session with a prompt and get a result back: validated JSON or the raw answer. It covers API users and their tokens, presets, the endpoints, result validation, storage and how API sessions show in the web UI. It is a design for implementation after the restructure in `docs/restructure.md`. Paths below use that layout.

## Overview

- An **API user** is an application or person with a token. A user is bound to a directory and may only use the features, presets and models in their settings. You create users with `rho user add`.
- A **preset** is a session setup you configure: allowed tools, skills, MCP servers, features, model and extra system prompt text. A request picks a preset by name and cannot bring its own tools, MCP servers or features.
- A **run** is one prompt and its result. The first run starts a session; follow-up runs continue it.
- A request either waits for the result (sync) or returns at once with a run id to poll (async).
- API sessions are normal rho sessions. They show in the web UI with the tags `api` and `user:<name>`. Permission requests and questions in them are denied automatically.

Presets are the security boundary. An MCP server or a feature path gives the session access beyond its directory. If a request could define them, any token holder could read or run anything the preset author never meant to allow.

## Users and tokens

### CLI

```
rho user add <name> --dir <path> [--preset p]... [--feature f]... [--allow-model pattern]...
                    [--max-runs n] [--run-timeout secs] [--max-cost usd] [--temp-days n]
rho user set <name> <same options>   replaces the given settings
rho user token <name>                new token; the old one stops working
rho user list                        names, directories, presets, last use
rho user remove <name>
```

The model flag is `--allow-model`, because `--model` is rho's global flag for the session model. `add` and `token` print the token once. A token is `rho_` followed by 32 random bytes in base64url. The prefix makes leaked tokens easy to find with secret scanners. The CLI writes to `sessions.db` (`store::default_path`). The daemon reads the table on each request, so changes take effect without a restart.

A user name follows the project name rules: ASCII letters, digits, `.`, `_` and `-`, starting with a letter or digit, at most 64 characters.

### Settings

| Setting | Meaning | Default |
| --- | --- | --- |
| `dir` | directory all sessions of the user work in | required |
| `presets` | presets the user may start | none |
| `features` | most features a session may turn on | none |
| `models` | model patterns a request may choose | the preset's model only |
| `max_runs` | runs at the same time | 2 |
| `run_timeout` | seconds before a run is cancelled | 1800 |
| `max_cost` | USD per run before it is cancelled | none |
| `temp_days` | days before temporary directories are deleted | 7 |

`dir` must exist and must be an absolute path. `add` and `set` check that every listed preset exists in the config and that every preset's features are within the user's features.

### Authentication

Requests send `Authorization: Bearer <token>`. rho hashes the token with SHA-256 and looks up the hash, which has a unique index. API tokens are valid only for `/rho/v1/*`. They do not open the ACP WebSocket, the model APIs (`/v1`, `/api`) or `/tts`. The ACP token does not open `/rho/v1/*` either, so each API call belongs to exactly one user.

Each user sees only their own sessions and runs. Another user's id gets `404`, the same answer as a missing id, so ids cannot be probed.

`rho user remove` deletes the user row and so the token. Their sessions stay, and the `user:<name>` tag keeps showing. If a user with the same name is added again, that user can reach the old sessions.

## Presets

Presets live in the config, under `presets` in a `config.d/*.json` file. They hold nested settings and longer texts, which are easier to edit in a file than through CLI flags.

```json
{
  "presets": {
    "summarize-ticket": {
      "description": "Summarize a support ticket",
      "model": "anthropic/claude-sonnet-5-5",
      "thinking": "low",
      "tools": ["Read", "Grep", "Glob", "mcp__jira__*"],
      "skills": ["deslop"],
      "mcps": { "jira": { "url": "https://mcp.example.com/jira" } },
      "features": [],
      "system": "You summarize tickets for the support team.",
      "output": { "type": "json", "schema": { "type": "object", "required": ["summary"] } }
    }
  }
}
```

| Field | Meaning |
| --- | --- |
| `tools` | allowlist of tool names; a trailing `*` matches a prefix |
| `skills` | skills listed to the model; others stay hidden |
| `mcps` | MCP servers, same shape as `mcps` (ADR 0081) |
| `features` | features turned on at start |
| `model`, `thinking` | model and thinking level |
| `system` | text appended to the system prompt |
| `output` | default output, see "Results" |
| `read_only` | `true`: no `Write` or `Edit`, and the sandbox only reads |

These are the effects on the session:

- **Tools:** the session gets a locked profile that allows only the tools in `tools` (`Profile::allowed_tools`), also MCP tools that arrive later. A preset with `skills` also gets `ReadSkill`. The profile is the one from `engine/profile.rs`, so a hidden tool fails like any hidden tool. AskUserQuestion, RequestAccess, RequestFeature and PresentPlan are always hidden, because nobody can answer them. The model cannot switch profiles. With `read_only`, the profile is read-only like the core `read-only` profile: it also hides `Write` and `Edit`, the sandbox only reads, and the model is told not to change anything.
- **Skills:** the skills feature lists only the named skills for this session.
- **MCP servers:** they are added as a new source, `preset`, in the MCP sync. Stdio servers run in the session's sandbox, as all stdio servers do.
- **Features:** the preset's features must be within the user's features, else the run fails at start with `403`. A request can turn on more features, but only ones the user is allowed. Other features stay off, also those the config turns on by default.

## Directories

A session works in the user's `dir`, or in a directory the request chooses with `workdir`:

- **Omitted:** `dir` itself.
- **A relative path:** a subdirectory of `dir`. It must exist. Paths starting with `~` or `/` are refused. rho checks the canonical path (with `..` and symlinks resolved), so it must stay under `dir`.
- **`"temp"`:** a new directory `dir/.rho-api/<session id>`. rho has no periodic cleanup job, so when it starts an API session, it deletes the user's temporary directories whose sessions were last updated more than `temp_days` ago, but never within `run_timeout`, so a running session keeps its directory.

The sandbox (Landlock, which limits which files a process may touch) allows writes in that directory, in the paths of the features that are on, and in whatever the `sandbox` config allows for every session. Check that config before you give out tokens. Follow-up runs use the same directory.

## Unattended sessions

An API session is opened in the Hub like a web session, so the web UI can watch it live. Its frontend is marked unattended:

- `confirm` returns "deny" at once and adds the note "Denied automatically (API session)".
- `ask` returns `FormReply::Declined`.
- The system prompt says that the session runs unattended, that nobody can answer questions or approve actions, and that the model must finish with what it has.

While an API run is active, the server refuses prompts and slash commands from ACP clients for that session with an error, so a prompt from the web UI cannot change the result. The web composer shows as disabled with "API run in progress". After the run, you can continue the session by hand like any other session.

## HTTP API

All endpoints are under `/rho/v1` on the daemon's listeners and take and return JSON. Errors are `{"error": {"code": "...", "message": "..."}}`.

### Start a session

`POST /rho/v1/sessions`

```json
{
  "preset": "summarize-ticket",
  "prompt": "Ticket text …",
  "output": { "type": "json", "schema": { … } },
  "workdir": "temp",
  "features": [],
  "model": "anthropic/claude-sonnet-5-5",
  "title": "Ticket 4711",
  "tags": ["ticket"],
  "wait": 120
}
```

Only `preset` and `prompt` are required. `output` defaults to the preset's output, then to text. `tags` follow the `/tag:add` rules, and the reserved names `api`, `project:*` and `user:*` are refused.

`wait` sets how long the request waits for the result, in seconds, up to 600 (more is `400`):

- **Without `wait` (async):** the answer is `202` with the run at once.
- **With `wait` (sync):** the answer is `200` with the finished run, or `202` with the running run if `wait` ran out first.

### Continue a session

`POST /rho/v1/sessions/{session_id}/runs` takes `{prompt, output?, features?, wait?}` and answers like the start. If a run of the session is still active, the answer is `409`.

### Read and cancel

- **`GET /rho/v1/user`** returns the token's user and settings, so a client can check its token.

- **`GET /rho/v1/runs/{run_id}?wait=30`** returns the run. `wait` holds the request until the run ends or the time runs out, so a client can poll in a loop without sleeping.
- **`GET /rho/v1/sessions/{session_id}`** returns the session (id, preset, workdir, title, tags) and its runs, newest first.
- **`POST /rho/v1/runs/{run_id}/cancel`** stops the run. It answers with the run, status `cancelled`.

### The run

```json
{
  "id": "run_…",
  "session_id": "…",
  "status": "done",
  "result": { "summary": "…" },
  "text": "the model's last answer",
  "attempts": 1,
  "error": null,
  "usage": { "input_tokens": 0, "output_tokens": 0, "cache_read_tokens": 0, "cache_write_tokens": 0 },
  "cost": 0.012,
  "created_at": "2026-12-10T12:00:00.000Z",
  "finished_at": "2026-12-10T12:00:42.000Z"
}
```

`status` is one of these:

- `running`
- `done`
- `failed`: the result did not validate after the retries, a limit was hit, or a restart interrupted the run. `error` says which.
- `cancelled`

`result` is set only for JSON output.

### Status codes

| Code | When |
| --- | --- |
| 200 | finished run |
| 202 | run still running |
| 400 | invalid body, schema, workdir or tag |
| 401 | missing or unknown token |
| 403 | preset, feature or model not allowed for the user |
| 404 | unknown id, or another user's id |
| 409 | the session already has an active run |
| 429 | the user has `max_runs` active runs |

## Results

### JSON

For `{"type": "json", "schema": …}` the session gets a `SubmitResult` tool whose input schema is the caller's schema. rho checks the schema when the request arrives (`400` if it is invalid) and validates each `SubmitResult` call with the `jsonschema` crate (version 0.65.0 as of 2026-12-07, a new dependency):

1. **Valid input:** it becomes `result`, the tool answers "Result accepted", and rho ends the run after that turn.
2. **Invalid input:** the tool answers with the validation errors as an error result, and the model corrects it in the same turn.
3. **No submission:** if the turn ends without a valid call, rho sends a system note asking for `SubmitResult`.

Steps 2 and 3 each count as a correction. After 2 corrections the run fails, with the last validation errors in `error` and the last answer in `text`. `attempts` is the number of `SubmitResult` calls plus reminders.

Returning the result as a tool call means the model does not have to put JSON in text, so there is no parsing of code fences or prose around the JSON.

### Text

For `{"type": "text"}` the run ends with the first turn, and `text` holds the model's last answer. No tool is added.

## Storage

New tables in `sessions.db`, owned by `features/api/store.rs`:

```sql
CREATE TABLE api_users (
    name TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    dir TEXT NOT NULL,
    presets TEXT NOT NULL DEFAULT '[]' CHECK (json_type(presets) = 'array'),
    features TEXT NOT NULL DEFAULT '[]' CHECK (json_type(features) = 'array'),
    models TEXT NOT NULL DEFAULT '[]' CHECK (json_type(models) = 'array'),
    max_runs INTEGER NOT NULL DEFAULT 2,
    run_timeout INTEGER NOT NULL DEFAULT 1800,
    max_cost REAL,
    temp_days INTEGER NOT NULL DEFAULT 7,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
) STRICT;

-- The user is kept as plain text, so a removed user's sessions keep their tag.
-- No foreign key: the row is written before the session starts, so no
-- session of the API exists without it.
CREATE TABLE api_sessions (
    session_id TEXT PRIMARY KEY,
    user TEXT NOT NULL,
    preset TEXT NOT NULL,
    workdir TEXT NOT NULL,
    temp INTEGER NOT NULL CHECK (temp IN (0, 1))
) STRICT;
CREATE INDEX api_sessions_by_user ON api_sessions (user);

CREATE TABLE api_runs (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    user TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'done', 'failed', 'cancelled')),
    output TEXT NOT NULL CHECK (json_valid(output)),
    result TEXT CHECK (result IS NULL OR json_valid(result)),
    text TEXT,
    error TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;
CREATE INDEX api_runs_by_session ON api_runs (session_id, created_at);
CREATE INDEX api_runs_active ON api_runs (user) WHERE status = 'running';
CREATE UNIQUE INDEX api_runs_one_active ON api_runs (session_id) WHERE status = 'running';
```

The settings that are only a value or a short list sit in the user row, so the CLI is the one place to manage users.

`api_runs` holds the run's metadata and result only. The conversation stays in `items` like in every session. Usage and cost come from the `requests` table: the rows of the session between `created_at` and `finished_at`. A session has at most one active run, so that time range belongs to exactly one run.

Before the first API request after a start, rho marks every run still `running` as `failed` with the error "interrupted by a restart". The unique index `api_runs_one_active` lets the insert of a second active run fail, which is the `409`.

## Tags and the web UI

`api` and `user:<name>` are derived tags, like `project:<name>`. They come from `api_sessions`, and `session/list` reads them with the same query that loads `session_tags` (`docs/restructure.md`, step 5). The `tags` of a request are stored in `session_tags` like tags from `/tag:add`.

In the chip row of the session overview, `projectOf` becomes `tagKind(tag)`, which returns an icon and a label:

| Tag | Icon | Label |
| --- | --- | --- |
| `project:rho` | `folder_special` | `rho` |
| `user:crm` | `person` | `crm` |
| `api` | `api` | `api` |

All three use the rounded chip shape that project chips have now. Session rows keep the plain tag text.

## Limits

- A user has at most `max_runs` active runs. More get `429`.
- A run is cancelled after `run_timeout` seconds, or when the cost of its requests passes `max_cost`. rho checks the cost after each model request. The run then fails with the limit in `error`.
- A request body is at most 1 MB.

## Security notes

- Prompts may contain text from outside, such as emails or tickets, and that text can try to give the model new instructions (prompt injection). The tool allowlist is what limits the damage. Bash still has network access inside the sandbox, so presets that handle untrusted text should leave Bash out.
- Tokens are stored only as hashes and are never written to sessions or logs. [Unverified] The gitleaks rules may not match `rho_` tokens; if they do not, add a rule to `gitleaks.toml` so the Secrets feature masks tokens that end up in a prompt.
- The API is on the same listeners as ACP. On the TCP listener, run it behind TLS like the web client.

## Build order

Each step is its own commit with tests, after restructure steps 1 to 5:

1. Add the `api_users` table and `rho user` CLI, and the token check for `/rho/v1`.
2. Load presets from the config and set up a session from a preset: locked profile, skills filter, MCP source `preset`, features checked against the user, the system text, and workdir handling.
3. Mark the frontend unattended, refuse ACP prompts during API runs, and disable the web composer.
4. Add `api_sessions` and `api_runs` and the endpoints, with sync and async waiting, cancel, follow-ups and the restart cleanup.
5. Add JSON output with `SubmitResult`, `jsonschema` validation and the two corrections.
6. Add the limits: `max_runs`, `run_timeout` and `max_cost`.
7. Add the derived tags and the `tagKind` chips in the web UI.
8. Write an ADR "API sessions for other applications" and a README section with a curl example.

## Not planned

- **Webhooks:** a callback URL for finished runs. Polling with `wait` covers the need first.
- **Streaming:** sending partial answers while a run is active.
- **Deleting sessions** through the API.
- **Per-request tools, MCP servers or system prompts.** These stay in presets.
