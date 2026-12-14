# Progress: restructure and API

Tracks the work from `docs/restructure.md` and `docs/api.md`. Each step is one or more small commits. Assumptions made along the way are listed at the end.

## Restructure

- [x] 1. Merge `agent` into `rho`: features in `rho/src/features/`, `features::extensions()` holds the hook order, `main.rs` only sets the allocator and calls `rho::run`
- [x] 2. Group the modules (`engine/`, `server/`, `features/`); project and MCP store code moved into `features/project/store.rs` and `features/mcp/store.rs`; migrations in `store/migrations.rs`
- [x] 3. Narrow visibility, delete dead code: no dead code found; modules the tests do not use are `pub(crate)`
- [x] 4. Extract `crates/provider` (`rho-provider`): providers, auth, `id_type!`, `Pattern`; rho re-exports it as `crate::provider`
- [x] 5. Tags in `session_tags`: migration with `json_each`, `Store::tags`/`set_tags`, fork copies tags, ADR 0083 amended
- [x] 6. Project as `sessions.project`: migration, `Context::project`/`set_project`, readers changed, `PROJECT_KEY` gone, ADR 0078 amended
- [x] Docs: ADR 0084 "One application crate" supersedes ADR 0002, README layout updated

## API

- [x] 1. `api_users` table, `rho user` CLI, token check for `/rho/v1` (`features/api/`)
- [x] 2. Presets and session setup from a preset (`features/api/{preset,start}.rs`)
- [x] 3. Unattended frontend, ACP prompts refused during API runs, web composer disabled
- [x] 4. `api_sessions`, `api_runs`, endpoints, sync/async waiting, cancel, follow-ups, restart cleanup
- [x] 5. JSON output with `SubmitResult` and `jsonschema`, two corrections (`features/api/submit.rs`)
- [x] 6. Limits: `max_runs`, `run_timeout`, `max_cost`, 1 MB bodies
- [x] 7. Derived tags `api` and `user:<name>`, `tagKind` chips
- [ ] 8. ADR and README section

## Measurements

Incremental `cargo test --workspace --no-run` before the merge (2026-12-10): 17 s after touching `rho/src/lib.rs`, 10 s after touching `agent/src/project.rs`.

After the merge: 33 s after touching `rho/src/lib.rs`, 23 s after touching a feature. A full `cargo test --workspace` takes 53 s. The extra time is compiling one larger crate, not linking ONNX Runtime, so an `embeddings` cargo feature would not help. Extracting the providers (step 4) takes some code out of the rebuild.

After step 4: 24 s after touching `rho/src/lib.rs`, 19 s after touching a feature.

## Assumptions

- The feature modules are `pub(crate)`; only `features::extensions()` is public, for `main.rs`.
- `id_type!` allows unused constructors, because id types inside the crate no longer count as public API.
- Large single-file features (`history.rs`, `memory.rs`) stay single files; only `project` and `mcp` became directories, for their store code.
- Dead code check: with every module crate-private, the compiler reported only four unused items, and the tests use all four. So step 3 narrows whole modules (`config`, `openai`, `engine::{form, profile, prompt}`, `server::{api, tts}`) instead of rewriting 371 items one by one.
- `PROJECT_KEY` lives in `features::project`; `store::tags` reads it from there until step 6.
- `rho-provider` depends on `rusqlite`, because `id_type!` and `ModelSpec` implement the SQLite conversions, and the orphan rule (a crate can only implement a foreign trait for its own types) keeps those impls in the crate that defines the types.
- `AuthStore::default_path` takes rho's config dir as an argument, so the provider crate never reads rho's config location itself.
- rho re-exports `anthropic`, `auth`, `copilot`, `id`, `id_type` and `openai_chat` at the crate root, so existing `crate::anthropic` paths and the tests stay unchanged.
- `/tag:add` and `/tag:remove` save the session before writing tag rows, because a new session has no row until its first save.
- `Store::tags` takes a list of ids and returns a map, so `session/list` and the single-session commands use the same query.
- `sessions.project` has no foreign key to `projects`, unlike the plan: joining creates the project first, projects are never deleted, and the key would force every test that sets a project to create it.
- The project lives on `Context` (in memory, saved with the session) rather than being written by the projects feature directly, because a new session has no row until its first save.
- `features::project` is `pub(crate)` again, since the tests no longer use `PROJECT_KEY`.
- Older ADRs keep their old paths. ADR 0084 has a table of where the old paths went, instead of a path amendment in each of the 24 ADRs the plan listed: the ADR README says to add a new ADR rather than rewrite accepted ones.
- API step 1: `rho user` opens `sessions.db` without the process lock when the daemon holds it (`Store::open_beside_daemon`), and then refuses to run on an older schema instead of migrating under a running daemon.
- API users live in the database that `sessions_db` gives for `/`, because users have no cwd. Today every cwd maps to one database.
- The user's model flag is `--allow-model`, since `--model` is the global session model flag. `rho user set` replaces a list only when the flag is given; there is no way to empty a list yet.
- `GET /rho/v1/user` returns the token's user, to check a token. The preset check of `add` and `set` comes with presets in step 2.
- The API routes use `route_layer`, so unknown paths stay 404 instead of 401 (a plain `layer` also wrapped the merged router's fallback).
- API step 2: a profile can list `allowed_tools` (patterns like feature tools). A deny list computed at the start would miss MCP tools that arrive later, so the preset's `tools` became an allowlist on the profile instead of `hidden_tools`.
- The preset reaches the hooks through `Agent::start_session_with`, which runs a closure on the `Context` before the `session_start` hooks. Skills and MCP read it from `Context::state` (`preset::Active`); `preset::Lock`, after every extension that adds profiles, replaces the profiles with the one locked profile, sets which features are on, and appends `system`. Resumed sessions get their preset from `api_sessions` in step 4.
- A preset that lists skills also gets `ReadSkill`, so `skills` works without naming the tool in `tools`.
- In a session of the API only the preset's and the request's features are on; `enabled` features from the config stay off. Request features must be the user's (403) and exist in the config (400).
- A request may choose a model if it matches the user's `--allow-model` patterns or is the preset's model; the model policy of the workdir still applies (403).
- `workdir` uses its own check instead of `dirs::dir_in`, because that function's error names `~` and `/tmp`: canonical path, under the user's canonical `dir`, a directory.
- Temporary directories are kept for at least `run_timeout`, also with `--temp-days 0`, so a running session never loses its directory. A directory without a saved session goes by its own modification time.
- `rho user add/set` loads the presets from `config.d`, refuses presets missing there, and refuses presets whose features the user may not turn on.
- `start` is unused outside tests until step 4 (`#[allow(dead_code)]` on the module), as are `Preset::output` (step 5) and `description` (read only by people). Step 4 removed the markers on `start` and `output`.
- API step 3: one flag on the session's frontend, `AcpFrontend::set_api_run`, marks an active run of the API. While it is set, `confirm` denies and `ask` declines at once, and rho refuses `session/prompt` (slash commands included), `_rho/queue` and steering from ACP clients. Outside API runs a person can use the session as usual, so the unattended behaviour is tied to the run, not to the session. `set_api_run` is unused outside tests until step 4.
- The "Denied automatically (API session)" note is a live notice to the viewers; it is not saved in the history, because the frontend has no access to the session's notes.
- Cancelling and config changes (model, thinking) from the web stay allowed during an API run, so a person can stop a run that goes wrong.
- The unattended note goes into the system prompt of every session of the API (`preset::Lock`), before the preset's `system` text.
- Web: `_meta.rho.api_run` sets `SessionState.apiRun`; the composer gets `locked`, which disables the field and the send button and shows the reason as placeholder.
- API step 4: the routes and the run task are in `features/api/runs.rs`; the hub methods they call (`start_api_session`, `open_api_session`, `api_turn`, `abort`) are in `server/acp/api.rs`. An API session opens in the hub like a client's, so the web client can watch it.
- The daemon calls `serve` once per listener (socket and TCP). The runs to wait for are shared through `Hub::state`, a typed slot like `Context::state`, so `serve` keeps its signature.
- A unique partial index (`api_runs_one_active`) allows one running run per session; the insert that breaks it answers `409`, so two requests cannot both start a run.
- The restart cleanup runs before the first authenticated API request of the process (a `OnceCell` in the shared runs), not at daemon start, so both listeners and the tests get it without a separate startup call.
- API turns call `Agent::run` directly, not the ACP `turn`, so a prompt starting with `/` is text, not a slash command.
- A resumed session of the API gets its preset from `api_sessions` in `preset::Restore`, the first extension, so a session a web client opens after a restart stays locked too. A preset that is gone from the config leaves the session with no tools.
- Request features of a follow-up are checked like at the start and turned on in the session before the run; they stay on.
- `wait` above 600 is `400`. Without `wait` the answer is `202`; `GET /runs/{id}` without `wait` answers `200` for an ended run.
- A run's text is the last assistant text since its prompt. A cancelled API prompt stays in the history, and the next prompt joins it, as for ACP prompts.
- Cancel aborts only the API run (an abort handle per run), not a person's turn in the same session, and marks the run `cancelled`. A run cancelled while its session still opens never starts its turn. A client's `session/cancel` also stops an API run.
- The migrations ran on a copy of the live `sessions.db` (1.7 GB, user_version 16 to 20) in 5 ms: 14 projects and 1 tag moved, integrity and foreign key checks pass.
- The `api_sessions` row is written before the session starts (so it has no foreign key to `sessions`). If writing it fails, no session exists; if the start fails, an unused row stays. Written after the start, a failure would leave a session that a client could later open without its preset.
- A run's turn runs in its own task. If it panics, the run ends `failed` with "rho failed: ..." and the session takes new runs; a guard in `api_turn` clears the API run mark, so clients can prompt again.
- API step 5: `jsonschema` 0.66.1 (as of 2026-12-14) without default features, so it never fetches remote `$ref`s; such a schema is `400`.
- A JSON schema must have `"type": "object"` at the top, because providers take only object schemas as tool input. `output` objects with unknown fields are `400`.
- "After 2 corrections the run fails" means the model has two chances: the third invalid call, or the third turn end without a valid result, fails the run. A valid call stops the run at once (`Context::stop`), so viewers see a "Run stopped: result accepted" note.
- `SubmitResult` is a per-run tool (`Context::add_tools`/`remove_tools`); the API profile always allows the name. The reminder comes from `preset::Lock::before_settle`. A run cancelled or failed with an error keeps `attempts` at 0.
- API step 6: the run insert counts the user's running runs in the same statement, so two requests cannot pass `max_runs` together. `POST /sessions` also checks before it creates the session, so a full user gets `429` without a new session.
- `run_timeout` counts from the start of the run's task, including opening the session. When it passes, rho aborts the run like a cancel and saves it `failed`.
- `max_cost` compares the session's cost (`SessionInfo::cost`, updated as usage arrives) with its cost at the run's start, in `preset::Lock::turn_end`, so after each model request and its tool calls. A model whose price rho does not know costs 0 and never passes the limit.
- A body over 1 MB gets axum's `413` with a plain text body, not the JSON error format.
- API step 7: `Store::tags` returns the derived `api` and `user:<name>` with the own tags (one query with `UNION`), so `session/list`, `/tags:list` and `GET /rho/v1/sessions/{id}` show them. `project:<name>` is still added by `store::tags`, since it comes from `sessions.project`. `Store::set_tags` skips derived tags, because `/tag:add` writes back what `Store::tags` read; `/tag:add` and `/tag:remove` refuse them.
- Web: derived chips have the class `derived` (was `project`); the Material Symbols font has the `api` and `person` icons.
