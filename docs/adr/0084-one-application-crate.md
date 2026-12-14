# 84. One application crate

- Status: Accepted
- Date: 2026-12-10
- Supersedes: [0002](0002-library-and-binary-split.md)

## Context

ADR 0002 split rho into a library (`rho/`) and a binary that picks the
extensions (`agent/`), so that other agents could be built on the library.
There is only one agent, and the split cost more than it gave:

- Features were spread over both crates. Projects kept their SQL in the
  library and their logic in the binary; MCP servers lived in three files
  across both.
- Only the library could write to the store, with projects as the one
  exception. So extensions kept shared data in `extension_state`, a JSON
  object per session, instead of tables with indexes.
- The ACP server and the HTTP routes were in the library, while skills, MCP
  servers and History were in the binary. The planned HTTP API
  (`docs/api.md`) needs both sides.
- The library had 371 `pub` items. The compiler does not report unused
  `pub` items in a library, so dead code went unnoticed.

## Decision

The workspace has two crates:

- `crates/provider` (`rho-provider`): the model providers and what they
  need: conversation types, `Provider`, Anthropic, OpenAI, GitHub Copilot,
  the auth store, `models.json`, `id_type!` and model `Pattern`s. It knows
  nothing about sessions: it takes paths and settings as arguments and
  never reads rho's config or store.
- `rho/`: the application, library and `rho` binary, grouped by purpose:
  `engine/` (agent loop, extension hooks, compaction, profiles, sandbox,
  tools), `store/` (sessions, migrations, requests, stats), `server/` (ACP,
  WebSocket, OpenAI-compatible API, TTS) and `features/` (one module per
  feature). `main.rs` only sets the allocator and calls `rho::run`.

Rules:

- A feature owns its data: its SQL and migration live in its module (for
  example `features/project/store.rs`), and `store/migrations.rs` lists all
  migrations in order.
- A value that other sessions or other parts of rho read, filter on, or use
  for authorization gets a table or column. `extension_state` keeps values
  one feature reads for its own session. Session tags (ADR 0083) and the
  session's project (ADR 0078) moved out of it.
- The `Extension` trait stays as the way features hook into the loop;
  `features::extensions()` sets the hook order. It is no longer a public
  plugin API and may change.
- The server may call features directly, without a hook.
- Items are `pub(crate)` unless `tests/` needs them.

## Consequences

- An incremental test build after touching `rho/src/lib.rs` takes about
  24 s, against 17 s with two crates; one larger crate compiles longer.
  Extracting the providers brought it down from 33 s.
- Another agent built on rho would have to fork it.
- Older ADRs keep their paths as they were. Where they went:

| Old path | New path |
|---|---|
| `agent/src/main.rs` | `rho/src/main.rs`, hook order in `rho/src/features/mod.rs` |
| `agent/src/*.rs`, `gitleaks.toml`, `ponytail.md` | `rho/src/features/` |
| `agent/src/{project,mcp}.rs` | `rho/src/features/{project,mcp}/mod.rs` |
| `agent/tests/` | `rho/tests/` |
| `rho/src/{agent,extension,compact,prompt,profile,feature,form,models,sandbox}.rs`, `tools/` | `rho/src/engine/` |
| `rho/src/{acp,acp_ws,api,tts}` | `rho/src/server/` |
| `rho/src/store/projects.rs`, `store/mcps.rs` | `rho/src/features/{project,mcp}/store.rs` |
| `rho/src/{provider,anthropic,openai,openai_chat,copilot,auth,id}.rs` | `crates/provider/src/` |

Code: `Cargo.toml`, `crates/provider/`, `rho/src/lib.rs`,
`rho/src/features/mod.rs`, `docs/restructure.md`.

## Amendment 1 (2026-12-14): plan documents removed

The plan in `docs/restructure.md` and the API design in `docs/api.md` were
removed once the work was done. ADR 0089 holds the API decisions. Notes
from the work that still apply:

- `rho-provider` depends on `rusqlite`, because the id types and
  `ModelSpec` implement the SQLite conversions, and only the crate that
  defines a type may implement a foreign trait for it.
- `AuthStore::default_path` takes rho's config dir as an argument, so the
  provider crate never looks up rho's config location.
- rho re-exports `anthropic`, `auth`, `copilot`, `id`, `id_type` and
  `openai_chat` at the crate root, so `crate::anthropic` paths still work.
