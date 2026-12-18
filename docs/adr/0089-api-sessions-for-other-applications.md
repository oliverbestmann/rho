# 89. API sessions for other applications

- Status: Accepted
- Date: 2026-12-14

## Context

Other applications, such as a CRM or a ticket system, want to hand a task
to rho and get a result back: a summary as JSON, or a plain answer. The
OpenAI-compatible API (ADR 0068) only forwards requests to a provider, with
no tools, skills or sessions. ACP needs a client that answers permission
requests and keeps a connection open. Neither fits a program that sends a
prompt and waits for a result.

## Decision

The daemon serves an HTTP API under `/rho/v1` on its listeners
(`rho/src/features/api/`). A request starts a normal rho session from a
preset, runs a prompt in it and returns the result.

- **Users** (`rho user add|set|token|list|remove`) are rows in
  `api_users` in `sessions.db`. A token is `rho_` plus 32 random bytes in
  base64url; rho keeps only its SHA-256 hash and reads the table on each
  request, so changes need no restart. API tokens open only `/rho/v1`, and
  the ACP token does not open it. Each user has a directory, the presets,
  features and model patterns they may use, and limits. Another user's id
  answers `404`, like a missing id.
- **Presets** in the config (`presets` in `config.d`) are the security
  boundary: tools (an allowlist, `*` matches a prefix), skills, MCP
  servers, features, model, thinking, system text, default output and
  `read_only`. A request picks a preset and cannot bring its own tools, MCP
  servers or features, because those give access beyond the directory.
  The session gets one locked profile with the preset's tools;
  AskUserQuestion, RequestAccess, RequestFeature and PresentPlan stay
  hidden. Only the preset's and the request's features are on.
  `preset::Restore` gives a resumed session its preset from
  `api_sessions`, so it stays locked after a restart.
- **Directories**: the user's `dir`, a subdirectory of it (`workdir`,
  checked as a canonical path), or `"temp"`, a new `dir/.rho-api/<session
  id>`. Starting a session deletes the user's temporary directories older
  than `temp_days`, never within `run_timeout`.
- **Unattended runs**: the session opens in the hub like a client's, so
  the web client can watch it. While a run is active, permission requests
  are denied, questions are declined, and ACP clients cannot prompt the
  session; the web composer shows "API run in progress". The system prompt
  says that nobody watches. After the run a person can continue the session.
- **Runs**: `POST /sessions` starts a session with its first run, `POST
  /sessions/{id}/runs` continues it, `GET /runs/{id}` and `GET
  /sessions/{id}` read, `POST /runs/{id}/cancel` stops a run. `wait` (up to
  600 s) holds the request until the run ends (`200`) or the time runs out
  (`202`). A session has one active run at a time (`409`). A run is
  `running`, `done`, `failed` or `cancelled`; a restart marks running runs
  `failed`.
- **JSON results**: with `{"type": "json", "schema": {...}}` the run gets
  a `SubmitResult` tool whose input schema is the caller's (it must be an
  object schema). The `jsonschema` crate validates each call. A valid call
  becomes `result` and stops the run. An invalid call answers with the
  errors, and a turn that ends without a valid call gets a reminder; each
  counts as a correction, and the third fails the run with the last errors.
  With `{"type": "text"}` the run ends with the first turn and `text` holds
  the last answer.
- **Storage**: `api_sessions` (user, preset, workdir) and `api_runs`
  (status, output, result, text, error, attempts) in `sessions.db`. The
  conversation stays in the session tables, and a run's usage and cost are
  the session's `requests` between its start and end.
- **Tags**: sessions of the API get the derived tags `api` and
  `user:<name>`, read from `api_sessions` with the own tags. The web
  overview shows them as chips with an icon, like `project:<name>`.
- **Limits**: at most `max_runs` running runs per user (`429`), a run
  fails after `run_timeout` seconds or when its cost passes `max_cost`
  (checked after each model request), and a request body is at most 1 MB.

## Consequences

- Prompts can carry text from outside, such as emails or tickets, that
  tries to give the model new instructions (prompt injection). The tool
  allowlist limits the damage. Bash has network access in the sandbox, so
  presets for untrusted text should leave it out.
- The sandbox also allows what the `sandbox` config allows for every
  session; check it before giving out tokens.
- The Secrets feature masks `rho_` tokens with an extra rule at the end of
  `gitleaks.toml` (`rho-api-token`), since gitleaks' own rules did not
  match them.
- The API is on the same listeners as ACP; on TCP, put it behind TLS.
- A removed user's sessions stay and keep their `user:<name>` tag. A new
  user with the same name can reach them.
- `max_cost` only works for models whose price rho knows.
- Not built: webhooks for finished runs, streaming partial answers,
  deleting sessions through the API, and tools, MCP servers or system
  prompts per request.

Code: `rho/src/features/api/` (`users.rs`, `preset.rs`, `start.rs`,
`runs.rs`, `submit.rs`, `store.rs`), `rho/src/server/acp/api.rs`,
`web/src/app/sessions/list.ts` (`tagKind`).

## Amendment 1 (2026-12-14): preset tag, hidden in the overview

Sessions of the API also get the derived tag `preset:<name>`, read from
`api_sessions` with the other tags, so the overview can filter by preset;
older sessions of the API get it too. The web overview hides sessions of
the API until an API tag (`api`, `user:<name>` or `preset:<name>`) is
selected, so they do not crowd out the sessions people work in.

## Amendment 2 (2026-12-14): hidden in the quick switch, `@` suggestions and session switcher

The Ctrl-K quick switch hides sessions of the API too, unless a word of
the query is `api`. It now also matches the query against a session's
tags, so `api crm` finds the sessions of the user `crm`.

The `@` session suggestions in the composer and the session switcher in
a session's toolbar leave them out as well; the switcher still shows the
current session if it is one.

## Amendment 3 (2026-12-17): features in presets

ADR 0090 removes the preset keys `mcps` and `skills`; rho refuses to
start while they are set. A session of the API gets the features the
config's rules turn on, plus the preset's `features`, minus the preset's
new `without` and the features with `"api": false`. `ReadSkill` is always
in the preset's profile. Features a request adds are checked against the
user's allowed features and become the session's choices. `rho user` no
longer checks the preset's own features against the user.
