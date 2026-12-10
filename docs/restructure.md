# Restructure: one application crate

This plan describes how to merge rho's two crates into one application crate, organized by feature, with the model providers as a separate small crate. It is for whoever does the work, so it lists the moves, the order and the checks. The planned HTTP API for other applications (`docs/api.md`) builds on the result.

## Why

ADR 0002 split rho into a library (`rho/`, about 21,700 lines) and a binary that picks the extensions (`agent/`, about 9,000 lines), so that other agents could be built on the library. There will be only one agent, and the split now costs more than it gives:

- Features are spread over both crates. Projects keep their SQL in `rho/src/store/projects.rs` and their logic in `agent/src/project.rs`. MCP servers live in `rho/src/store/mcps.rs`, `rho/src/acp/mcp.rs` and `agent/src/mcp.rs`.
- Store writes are crate-only, with projects as the one exception. So extensions keep shared data in `extension_state`, a JSON object per session, instead of tables with indexes and foreign keys.
- The ACP server and the HTTP routes are in `rho`, while skills, MCP servers and History are in `agent`. The API needs both sides, which would mean new hooks only to cross the crate boundary.
- The library has 371 `pub` items. The compiler does not report unused `pub` items in a library, so dead code goes unnoticed.

## Target layout

```
Cargo.toml               workspace: crates/provider, rho
crates/provider/         rho-provider
  src/lib.rs             provider types (today rho/src/provider.rs), sse.rs
  src/anthropic.rs, openai.rs, openai_chat.rs, copilot.rs, auth.rs
  src/pattern.rs         models::Pattern, models::allows
  src/id.rs              the id_type! macro
  src/models.json
rho/                     the application: lib + `rho` bin
  src/main.rs            today agent/src/main.rs
  src/lib.rs, cli.rs, config.rs
  src/engine/            agent loop and what it needs
    agent.rs, agent/{commands,persist,usage}.rs
    extension.rs, compact.rs, prompt.rs, profile.rs, feature.rs, form.rs
    sandbox.rs, models.rs (Config, Policy), tools/
  src/store/             connection, migrations, sessions, items, transcripts,
                         requests, stats
  src/server/            acp/, acp_ws.rs, api/{openai, ollama}, tts.rs
  src/features/          one module per feature, today's agent/src/*
    projects/{mod.rs, store.rs}
    mcp/{mod.rs, store.rs}
    history/, memory/, skills/, plan_mode.rs, review.rs, discard.rs,
    git_gate.rs, go_check.rs, secrets.rs (+ gitleaks.toml),
    ponytail.rs (+ ponytail.md), image_gen.rs, …
  tests/                 today rho/tests/* and agent/tests/acp_daemon.rs
```

The binary stays `rho`, and the package becomes `rho` (today `rho-agent`).

## Rules after the change

- **A feature owns its data.** A feature keeps its SQL and its migration in its own module, for example `features/projects/store.rs`. `store/migrations.rs` lists all migrations in order and refers to them, as `projects::MIGRATION` already does. Migrations that were already applied keep their position in the list.
- **Shared values get tables.** A value that other sessions or other parts of rho read, filter on, or use for authorization gets a table or column. `extension_state` keeps values that one feature reads for its own session: `mcp.servers`, `discard.ids`, `git-gate.allowed`, `go-check.off`.
- **The `Extension` trait stays** as the way features hook into the loop (`before_request`, `tool_result`, `compacted` and the others), with the hook order set in `main.rs`. It is no longer a public plugin API, so it may change, for example to give features typed store access instead of `ctx.store()`.
- **The server may call features directly.** ACP and HTTP handlers call History, skills or MCP code without going through a hook.
- **`pub(crate)` by default.** `pub` stays only where `tests/` needs it.
- **The provider crate knows nothing about sessions.** It takes paths and settings as arguments, and it never reads rho's config or store.

## Steps

Each step is one commit. All tests, clippy and the web checks pass after each one. Steps 1 to 4 do not change behavior, so a reviewer can read them as moves.

### 1. Merge `agent` into `rho`

- Move `agent/src/main.rs` to `rho/src/main.rs`, and every other file of `agent/src/` to `rho/src/features/`, including `gitleaks.toml` and `ponytail.md`.
- Move `agent/tests/acp_daemon.rs` to `rho/tests/`.
- Merge the dependencies of `agent/Cargo.toml` into `rho/Cargo.toml` (`fastembed`, `sqlite-vec`, `rmcp`, `htmd`, `gitleaks-rs`, `mimalloc`, `serde_norway`, `shlex`, and the dev-dependencies). Add the `[[bin]]` entry, and remove `agent` from the workspace.
- Replace `rho::` with `crate::` in the moved files. Add `mod features;` and make `main.rs` use the library crate by its name.
- In `flake.nix`, change `cargoBuildFlags` from `-p rho-agent` to `-p rho`.
- Update the commands in the project text: the clippy command touches `rho/src/main.rs` instead of `agent/src/main.rs`.
- Measure before and after: a clean `cargo test --workspace`, an incremental test run after touching one feature file, and the link time of one test binary. If every test binary now links fastembed and ONNX Runtime and the times get much worse, put the embedder behind a default cargo feature `embeddings` in a follow-up commit. Do not add it before the numbers show a need.

### 2. Group the modules

- Move the loop and what it needs into `engine/`, and the ACP server, WebSocket listener, model APIs and TTS into `server/`.
- Move `store/projects.rs` to `features/projects/store.rs` and `store/mcps.rs` to `features/mcp/store.rs`.
- Move `PROJECT_KEY` into `features/projects`. `store::tags` reads it from there until step 6 removes the key.
- Turn single-file features that grew large (`mcp.rs`, `history.rs`, `memory.rs`) into directories, if that makes them easier to read. Do not split code that is fine as one file.

### 3. Narrow visibility

- Change `pub` to `pub(crate)` across the crate, and keep `pub` only where `tests/` fails without it.
- Delete the dead code the compiler then reports. If something looks unused but might be wanted, ask before deleting it.

### 4. Extract `crates/provider`

- Move `provider.rs`, `provider/sse.rs`, `anthropic.rs`, `openai.rs`, `openai_chat.rs`, `copilot.rs`, `auth.rs` and `models.json`.
- Move the `id_type!` macro into the provider crate, and re-export it for the application.
- Move `models::Pattern` and `models::allows` into the provider crate, because `provider.rs` uses them. `models::Config` and `models::Policy` stay in `engine/models.rs`, because they read rho's config and the sandbox.
- `auth::AuthStore::default_path` uses `crate::config_dir()`. Pass the path in from the application instead.
- The application re-exports `rho_provider` as `crate::provider` where that keeps the diff small.

### 5. Tags in a table

- Add a migration that creates `session_tags (session_id REFERENCES sessions ON DELETE CASCADE, tag, PRIMARY KEY (session_id, tag))` with an index on `tag`, and copies the existing arrays with `json_each`. The migration then removes the `tags` key from `extension_state`.
- `/tag:add` and `/tag:remove` write rows. `session/list` loads the tags of all listed sessions with one query.
- Amend ADR 0083.

### 6. Project as a column

- Add a migration that creates `sessions.project TEXT REFERENCES projects (name)` with an index, copies the value from `extension_state["project.name"]`, and removes that key.
- Change every reader of `PROJECT_KEY`: the projects feature, `last_project`, the History scope, the MCP project scope and `store::tags`.
- Amend ADR 0078.

## Documentation

- **New ADR:** "One application crate". It replaces ADR 0002 and gives the reasons above.
- **Amendments** for the ADRs that name `agent/`, the agent crate or the library's public API. Most need one sentence or a path change. As of this plan, these are 0013, 0017, 0020, 0021, 0022, 0024, 0029, 0031, 0032, 0034, 0036, 0045, 0046, 0047, 0049, 0051, 0053, 0054, 0058, 0067, 0071, 0076, 0077 and 0078. ADR 0056 describes a removed feature and needs no change.
- **README:** update the layout section (`agent/`, `rho::run` and `rho::Options` for other binaries) and the paths of `gitleaks.toml` and `ponytail.md`.

## Risks

- **Build and test time:** see the measurement in step 1.
- **Merge conflicts:** steps 1 and 2 move almost every file. Do them when no other session has uncommitted work, and commit them quickly one after the other.
- **Migrations in steps 5 and 6** change the live `sessions.db`. Back up `~/.config/rho/sessions.db` before the first start with the new build. The migrations only add and copy, apart from removing the old JSON keys.
