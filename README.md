# rho

A small ACP-native coding agent in Rust. Prototype.

## Features

- ACP agent for Zed and other clients, plus a one-shot CLI. No TUI.
- Claude through a Pro/Max subscription (OAuth), with adaptive thinking and
  prompt caching. Claude and GPT models through GitHub Copilot.
- The `models` config limits the models a session may use, by path.
- A web client in `web/` for following, answering and starting sessions
  from a phone, through the daemon.
- Built-in tools: `Read`, `ReadImage`, `ReadPdf`, `ShowImage`, `ShareFile`, `Write`, `Edit` (exact replacements),
  `Bash`, `RequestAccess`, `Compact`.
- Deny-by-default Landlock sandbox per session. The user approves more
  access.
- Sessions in SQLite: list, load, resume, close. Compaction keeps the old
  messages.
- Profiles: `write`, and `read-only` with a sandbox that only reads.
- Features: bundles of sandbox access, tools, MCP servers and skills, turned on with `/feature:on` or by rules in the config.
- An HTTP API (`/rho/v1`) for other applications: start a session from a
  preset with a prompt and get the answer or validated JSON back.
- Sub agents: the `Agent` tool runs a read-only task in a child session
  and returns its answer, or works in the background.
- Extensions with pi-style hooks, compiled into the binary. The `rho`
  binary brings a git commit/push gate, Go checks and docs, `Grep`, URL
  fetching, local memories, search over a project's past sessions, MCP
  tools over HTTP and stdio, background tasks and image input.

## Limitations

- Providers: Anthropic (only models with adaptive thinking, Claude 4.6+)
  and GitHub Copilot (Claude and GPT, no Gemini). Subscription billing and
  Copilot depend on undocumented request shaping that follows pi-ai.
- The sandbox is Linux only; elsewhere it must be disabled. Background tasks
  are Unix only. The network is not sandboxed, and extension code (`Memory`,
  `History`, `Mcp`) runs outside the sandbox. `GitGate` matches command
  text, so it is a guardrail, not a boundary.
- Without a UI (the CLI) git mutations, access requests and plans are always
  denied. One-shot runs are not saved and don't wait for background tasks.
- Changing the set of extensions needs a rebuild. Hooks see whole turns, not
  streamed text.
- Compaction is not automatic: `/compact`, or the model calls `Compact`. A run has no request limit; the user
  cancels a runaway run.
- Prompt files apply to new sessions only. A session is bound to its cwd;
  sandbox grants are not saved (except for uploads), edit diffs only for 7 days. The session
  database only grows.
- Builds need `nix develop` (onnxruntime). The first `Memory` or `History`
  use downloads the embedding model.
- `Mcp`: no OAuth, SSE transport, resources or prompts. A server's changed
  tool list needs a restart. Tools added during a session are not in the
  system prompt's `<tools>` list.
- `History`: needs a `.rho-project-root` file. The first search in a large
  project waits for the index. Vector search is a full scan, and the model
  is weak on code. Only one session database is searched.
- ACP over WebSocket: no TLS (put a `wss://` proxy or tunnel in front), one
  shared token. A connection that loads a session while a turn runs misses
  the chunks already streamed of the message in progress. A daemon restart ends all
  running turns; clients continue with `session/load`.
- Images: JPEG, PNG, GIF and WebP up to 5 MB after scaling; image files up to 20 MB.

The reasons behind these are in [docs/adr](docs/adr/README.md).

## Layout

Cargo workspace (ADR 0084):

- `crates/provider/` - the `rho-provider` crate: model providers, auth and `id_type!`. It knows nothing about sessions.
- `rho/` - the `rho` crate: the application, library and `rho` binary (`src/main.rs` calls `rho::run`). The features beyond the core are extensions in `rho/src/features/` (`GitGate`,
  `GoCheck`, `RipgrepFind`, `GoDoc`, `FetchUrl`, `WebSearch`, `ImageGen`, `Mcp`, `Memory`, `History`, `SessionTitle`,
  `SessionMessage`, `BackgroundTasks`, `ContextNotice`, `AskUser`, `Plans`, `Review`, `Projects`, `Ponytail`,
  `Skills`, `ProjectContext`, `Secrets`); `features::extensions()` lists them in hook order. A feature keeps its own SQL and migration in its module (`features/project/store.rs`, `features/mcp/store.rs`).
- `web/` - the Angular web client (ADR 0043, `web/README.md`).

Provider crate (`crates/provider/src/`, re-exported as `rho::provider`):

- `lib.rs` - `Provider` trait (streamed `Event`s), a `provider/model` registry and model `Pattern`s
- `anthropic.rs` - Anthropic Messages API with Claude Pro/Max subscription shaping
- `copilot.rs` - GitHub Copilot: login, token exchange, Claude via `anthropic`, GPT via `openai.rs` (Responses API)
- `openai_chat.rs` - Chat Completions client: another rho's `/v1` as provider (`"remotes"` config)
- `auth.rs` - OAuth PKCE login (copy-code flow), refresh, credential file

Application (`rho/src/`):

- `cli.rs` - command line, `rho::Options`, one-shot mode
- `config.rs` - `config.d`: merged JSON config and prompt files
- `engine/agent.rs` - sessions and the agent loop (stream, run tools, repeat); saving in `agent/persist.rs`, slash commands in `agent/commands.rs`, usage reports in `agent/usage.rs`
- `engine/extension.rs` - `Extension` hooks, `Context` session handle, `Frontend` trait
- `engine/models.rs` - `"models"` config: allowed, default and compaction models by path
- `engine/compact.rs` - `/compact` and the `Compact` tool
- `engine/prompt.rs` - the system prompt
- `engine/sandbox.rs`, `engine/feature.rs` - Landlock sandbox, `/grant-*`; features and `/feature:on`
- `engine/profile.rs` - `Profile`s and the note that tells the model about a switch
- `engine/form.rs` - forms an extension shows the user (`Context::ask`)
- `engine/tools/` - `Tool` trait and `builtin()` in `mod.rs`; one file per built-in tool (`Read`, `ReadImage` and `ShowImage`, `ReadPdf`, `ShareFile`, `Write`, `Edit`, `Bash`, `RequestAccess`); `ToolExtension::from(tool)` makes a tool an extension (ADR 0067)
- `engine/tools/edit.rs` - `Edit`: exact text replacements (pi's edit tool without fuzzy matching); the change goes to ACP clients as a diff
- `store.rs`, `store/` - session persistence in SQLite; all migrations in order in `store/migrations.rs`
- `server/acp/` - Agent Client Protocol server: handlers (initialize, session/new, load, resume, list, close, prompt, cancel) in `mod.rs`, load/resume and replay in `load.rs`, config options in `config.rs`, open sessions in `hub.rs`, per-session frontend in `frontend.rs`, the ACP messages in `update.rs`
- `server/acp_ws.rs` - ACP over WebSocket: `rho daemon` (Unix socket, `--listen` with a bearer token) and `rho acp --daemon`
- `server/api/` - OpenAI-compatible `/v1` and Ollama's `/api` on the daemon (`"api"` config), thinking store for API clients

## Use

```sh
nix develop path:.        # or `nix develop` once tracked by git
cargo build

rho login anthropic                        # sign in with your Claude subscription
rho login github-copilot                   # sign in with GitHub Copilot
rho login work                             # sign in to a configured account alias
rho "what does src/main.rs do?"            # one-shot, prints the answer
rho -m anthropic/claude-opus-4-8 "..."     # pick a model
rho -t low "..."                           # thinking: off|low|medium|high|xhigh|max (default high)
rho acp                                    # ACP on stdio
rho acp --daemon                           # ACP on stdio, through the shared daemon
rho daemon --listen 127.0.0.1:8788         # the daemon, also on ws://127.0.0.1:8788/
rho proxy --listen 127.0.0.1:8789          # only the model API, see below
```

`RHO_MODEL` and `RHO_THINKING` set the defaults for `-m` and `-t`.

The one-shot mode prints the answer to stdout, and thinking (dimmed), tool calls
and a token usage line to stderr. In ACP mode, thinking goes out as
`agent_thought_chunk` and usage as `usage_update` after every model request.
After each run a "Turn" notice sums up its requests, tokens, time and cost.

## Thinking and caching

- Adaptive thinking with `output_config.effort` (Claude 4.6+ only; no
  `budget_tokens` models). Thinking blocks are kept in history with their
  signatures.
- Cache breakpoints: last tool, last system block, last block of the final
  user message (5 minute TTL). Prompts below the model's minimum cacheable
  size (1-4k tokens) are not cached. Every request reads the full previous
  prefix.

To check caching and thinking live (uses subscription quota):

```sh
RHO_AUTH_FILE=$PWD/_rho-auth.json cargo test -p rho --test live -- --ignored --nocapture
```

Credentials live in `~/.config/rho/auth.json` (`RHO_AUTH_FILE` overrides). The
layout is the same as pi's `~/.pi/agent/auth.json`.

## Configuration

Configuration lives in `~/.config/rho/config.d` (`rho/src/config.rs`, ADR
0066). Its `*.json` files are read in file name order and each one
is applied on top of the earlier ones as a JSON merge patch (RFC 7396):
objects merge, other values (arrays too) replace, and `null` deletes a key.
The result has one key per subsystem:

```json
{
  "accounts": { "work": { "provider": "anthropic" }, "private": { "provider": "anthropic" } },
  "sandbox":  { "paths": { "~/go": "readwrite" } },
  "features": { "ssh": { "paths": { "~/.ssh": "read" } },
                "github": { "mcps": { "github": { "type": "http", "url": "https://..." } } } },
  "models":   { "~/github": { "allow": ["work/*", "github-copilot/*"], "default": "work/claude-sonnet-5-5" } },
  "api":      { "enabled": true, "models": ["anthropic/*"], "token": "..." },
  "remotes":  { "home": { "url": "http://host:8080/v1", "token": "..." } },
  "metrics":  { "url": "https://influx:8086", "org": "home", "bucket": "rho", "token": "..." }
}
```

So `10-base.json` can define everything and `50-work.json` add a feature,
change one field of a rule or remove a feature with `"github": null`.
An invalid file stops rho. The old files (`sandbox.json`, `features.json`,
`models.json`, `mcp.json`, `PREAMBLE_SYSTEM.md` and `APPEND_SYSTEM.md`
directly in `~/.config/rho`) stop rho too, with a hint where they go. State
that rho writes itself (`auth.json`, `sessions.db`, `memory.db`,
`project_context.json`, `acp-token`) stays in `~/.config/rho`.

rho checks the files before each turn of a session and before a new
session starts (ADR 0091). If one changed, the session takes `features`
(with their MCP servers and skills), `sandbox`, `models`, `presets` and the
prompt files from the next turn on. Sandbox access granted during the
session stays. If the new `models` rules forbid the session's model, it
switches to the default model and says so. The system prompt is built
again, so a change that alters it costs one uncached request. A broken
change is reported in the daemon's log and the last good config stays.
`accounts`, `api`, `remotes`, `metrics`, `tts` and `images` are read only at startup.
New `/skill:` commands show up in sessions started (or resumed) after the
change.

`rho config` shows and changes the files:

```sh
rho config show [PATH] [--origin]   # merged config; --origin: each value with its file
rho config set features.ssh.enabled true
rho config set features.ssh.paths.'"~/.ssh"' read   # quote keys with dots
rho config remove features.ssh.paths.'"~/.ssh"'
rho config edit [PATH]              # in $VISUAL or $EDITOR; changes are written back
rho config check
```

A path is keys joined with dots. `set` takes JSON; text that is not JSON is
a string. The value goes into the file that sets it now, else into the
last file that has the longest part of the path, else into a new
`50-<section>.json`. `remove` deletes the value from every file that has it.
Before writing, rho checks the whole merged config (every section, and no
unknown top-level keys) and refuses a change that is invalid, that a later
file would hide, or that races with another write. A file that is a
symlink (for example into a dotfiles repository) is replaced at its target.
Files are written whole with two-space indents, so comments or custom
formatting are lost. `show` masks values of keys that look like secrets
(`key`, `token`, `secret`, `password`, `authorization`); `edit` shows them
in full, in a temporary file only you can read.

### Metrics

With `metrics` set, rho sends points to InfluxDB 2 (`rho/src/metrics.rs`,
ADR 0086). Every model request with a usage report writes `rho_request`:

- **Tags:** `model` (`provider/id`), `provider`, and `source`. `source` is the
  session's project, else its directory, or `proxy` for the model API and
  `tts` for speech.
- **Fields:** `input_tokens`, `cache_write_tokens`, `cache_read_tokens`,
  `output_tokens`, `cost_usd` (the API price, also on a subscription),
  `duration_ms` and `request_bytes` (the JSON body sent).

An Anthropic subscription response also writes `rho_limits` (tag
`provider`): `five_hour` and `seven_day` (share used, 1.0 is the limit), and
`five_hour_reset` and `seven_day_reset` (Unix ms). Points queue in memory
(at most 10,000) and go out every 10 s or at 500. Nothing waits for them:
a full queue drops new points, and a failed post is tried again at the next
tick.

## System prompt

Built per session like pi's (`rho/src/prompt.rs`), after the extensions'
`session_start` and `configure`, and again when the config changes: preamble, `<tools>` (every tool, also the extensions'),
`<rules>` (each tool's `Tool::rules`, e.g. `Grep` over `rg` in `Bash`),
then `<addendum>` from `config.d/*APPEND_SYSTEM.md`, `<project_context>`
from the config dir's `AGENTS.md`/`CLAUDE.md` and `<cwd>`, then what
extensions added to `SessionSetup::system`, then to `ConfigSetup::system`. Context files in the cwd and its
parents are added last, by the `ProjectContext` extension, only if the user
approves them; the answer is remembered per directory in
`~/.config/rho/project_context.json`.
`config.d/*PREAMBLE_SYSTEM.md` replaces the preamble. Files with the same
suffix are joined in file name order, with a blank line between them, and
are read for every session. Without any preamble file,
`config.d/00-rho.PREAMBLE_SYSTEM.md` is written with the built-in preamble
on startup. Empty files are ignored. To reuse pi's addendum:

    ln -sf ~/.dotfiles/pia/config/APPEND_SYSTEM.md ~/.config/rho/config.d/APPEND_SYSTEM.md

## Compaction

`/compact [focus]` in Zed (advertised via ACP `available_commands_update`)
replaces the history with a pi-style structured summary (`rho/src/compact.rs`).
If the last request was less than 4.5 minutes ago, the prompt cache is
assumed warm: the session model summarizes with the exact same prefix, so the
history is billed as cache reads. Otherwise `RHO_COMPACT_MODEL` or the path's
`compact` model (`models` config) gets the conversation as text, without tool
outputs and with tool arguments cut to 2000 chars; without one, the session
model does. The notice shows which path
ran and its token usage.

Above 95% context use, or if the provider rejects the request as too large, the
history is summarized in two requests: the first half, then that summary with
the second half (ADR 0104).

The model can compact too, with the `Compact` tool: only if it is sure it
does not need the earlier content, or if the user asked. It does nothing
below 10% context use. The loop compacts after the response's tool calls and
the run goes on from the summary (ADR 0061). Text the model puts in its
`verbatim` field is appended to the summary unchanged. A hidden note tells
the model the context size from 200k tokens and the history size from 10 MB,
with a hint to compact as soon as earlier details are not needed: at the start of each run and whenever
it crosses another 100k tokens or (from 10 MB) another MB.

## Models by path

`"models"` in the config limits the models a session may use, and sets the
model it starts with and the compaction model, by the session's cwd
(`rho/src/models.rs`). Rules are keyed by path:

```json
{
  "models": {
    "~/github": { "allow": ["github-copilot/*"],
      "default": "github-copilot/claude-sonnet-5.5",
      "compact": "github-copilot/claude-haiku-5.5" },
    "~/github/sandbox-repo": { "allow": ["*"] }
  }
}
```

- `allow`: model names `provider/model` where `*` matches anything, `/`
  included: `*`, `anthropic/*`, `*/claude-*`. Without a matching rule
  every model is allowed.
- `allow`, `default` and `compact` are inherited separately: for each, the
  longest rule path containing the cwd that sets it wins.
- `-m` / `RHO_MODEL` and `RHO_COMPACT_MODEL` win over `default` and
  `compact`; a session whose path forbids them fails to start. At startup rho
  checks that every rule path allows its non-explicit default and compaction
  model.
- Everything goes through the session's restricted `Registry`: the model
  picker lists only allowed models, switching to others fails, and so do
  compaction and extension calls (`Context::complete`) with a forbidden model.
- Resuming a session whose model is forbidden now falls back to the start
  model, with a notice.
- The model option's ACP config id is `model:<rule path>` under a rule with
  `allow` or `default` (else `model`), so Zed's `default_config_options`
  remember a pick per rule (ADR 0040).

## Sessions

ACP sessions are saved to SQLite, `~/.config/rho/sessions.db`
(`RHO_SESSIONS_DB` overrides), from `session/new` on: history, title,
model, thinking level, profile, usage and cost. One-shot CLI runs are not saved.
Clients can list them (`session/list`, filtered by cwd), continue them
(`session/load` replays the current and the previous epoch, each compaction
summary as a "Compacted" notice, or only what came after the client's
`_meta.rho.since` cursor, ADR 0064; `session/resume` replays nothing) and
`session/close` them. Sandbox grants are not saved, except for uploads: a continued session
starts from the `"sandbox"` config again. Edit diffs and the streamed output of
terminal calls are stored for 7 days and replayed with the call; older
calls show only their output for the model (ADR 0041, 0060).

What a session showed is saved with it when a turn ends and when it
unloads, so cursors stay valid after a restart while the session is
unchanged. The web client keeps the transcripts in IndexedDB: a reload
shows the last 50 entries at once ("Show earlier" adds more) and asks rho
only for what came after (ADR 0074).

The history is saved block by block as it grows (ADR 0060): a model
response before its tool calls run, each result when its call ends. After
a restart a session loads with its open tool calls closed: one that was
cut off while it ran gets an "interrupted" result. If rho stopped in a call
that can run again (a question, a permission prompt, a read), opening the
session goes on from there: it asks again and the turn continues after the
answer. A cancelled call gets a "cancelled" result.

Every session opens its own connection; `Options::sessions_db` maps a cwd
to a database file (default: the same file for all). One process uses a
database: it holds `<file>.lock`, and another rho fails to start sessions
on it. Tables are `STRICT` with foreign keys and checks, in WAL mode.
`/compact` keeps the old messages: it starts a new epoch, and a session's
history is the blocks of its latest epoch (table `items`, one row per
block; consecutive blocks of one role are a message). Each block also
stores its text and tool calls as plain text, ready for full-text search.
The older `messages` table is no longer read; sessions saved before ADR
0060 are not listed.

`/clear` (an agent extension) starts a new epoch with no messages, so the
model only has the system prompt. An extension's command asks for this
with `Context::request_clear`; the old messages stay for search.

`/fork` saves the session and copies it under a new id: all epochs, diffs,
streamed outputs, title starts, model, usage, profile, features and extension
state. Only the title changes, to "fork of <title>". The fork shows up in
the session lists; the current session stays open, and the reply links to the
fork in the web client. The fork's history ends with a system note that goes to the
model with the next prompt and asks it to give the fork a new title. If nothing was
said since a compaction, the fork ends before it and has the full conversation.

`/sessions:list` shows the 10 sessions updated last, with id, title and
cwd. `/session:join <id>` (or a start of the id that only one session
has) in a new session (say, one started in Zed) makes
it an alias of that session (say, one started in the web client): the
client gets its history and from then on talks to it, also after a
restart, in the joined session's cwd. The alias's own rows stay in the
database for History; `session/list` leaves aliases out (ADR 0065).

`/redact <phrase>` replaces an exact phrase with the secrets marker
(`store::MASK`) in every stored session (all epochs, titles), in the open
session, and through each extension's `redact` hook in the `History`
index (changed sessions are indexed again) and `Memory` (matching memories
are deleted). Thinking blocks with the phrase become the marker as text,
since their signature covers the text. The databases zero deleted bytes and truncate
their WAL. Other open sessions keep the phrase in memory until reopened
(ADR 0035).

Extensions read the database through `ctx.store()` (`session`, `list`,
`history`, `messages` for all epochs); writing is up to rho. `SessionSetup::resumed` tells
`session_start` that a stored session continues.

## Sandbox

`Bash`, `Read`, `ReadImage`, `ReadPdf`, `ShowImage`, `ShareFile`, `Write` and `Edit` run under Landlock (via the `nono` crate, Linux
only), deny by default. A session starts with system directories (`/nix/store`,
`/etc`, `/usr`, ...) read-only, a few `/dev` files read-write, and its
workspace directories read-write: the cwd plus ACP `additionalDirectories`.

More access is configured under `"sandbox"` in the config; paths are
absolute or start with `~/`:

```json
{
  "sandbox": {
    "paths": {
      "~/.config/git/config": "read",
      "~/.ssh/known_hosts": "read",
      "~/go": "readwrite",
      "/tmp": "readwrite"
    }
  }
}
```

`"disabled": true` turns the sandbox off. During a session the model can
ask for more with the `RequestAccess` tool; the user approves via ACP
`request_permission` (the CLI always denies) and the grant lasts for the
session. The `GrantCommands` extension (enabled in the `rho` binary) adds
`/grant-read <path>` and `/grant-write <path>` for the user; the model is
told about the grant with the next prompt, and `/sandbox` to list the
paths the sandbox allows now. Extensions can use `ctx.grant` / `ctx.set_sandbox`, and run their own code
under the session's rules:

```rust
// file access on a throwaway thread restricted by Landlock
let text = ctx.run_sandboxed(move || std::fs::read_to_string(path)).await??;
// a child process, restricted before exec
let mut cmd = tokio::process::Command::new("go");
ctx.sandbox_command(&mut cmd)?;
```

Both are no-ops without a sandbox.

### Features

A feature bundles sandbox access, tools, MCP servers and skills (ADR 0033,
0087, 0090). Features are the only place for MCP servers and skills. They
are defined by id under `"features"` in the config, with paths like in
`"sandbox"`:

```json
{
  "features": {
    "ssh": {
      "description": "SSH keys for git",
      "paths": { "~/.ssh": "read" },
      "tools": ["mcp__github__create_pull_request"],
      "instructions": "Use SSH remotes."
    },
    "work": {
      "enabled": { "dirs": ["~/github"] },
      "api": false,
      "mcps": { "jira": { "url": "https://mcp.example.com/jira" } },
      "skills": ["~/github/team/agent-skills"]
    }
  }
}
```

Whether a feature is on is decided in this order:

1. The session's choice: `/feature:on ssh git`, `/feature:off ssh`. It is
   saved with the session. `/feature:reset ssh` removes it.
2. The project's entry: `/feature:on --project ssh` (also `off` and
   `reset`) applies to every session of the project, from their next
   prompt on. Entries are in the `project_features` table.
3. The config's `enabled`: `true`, or `{ "dirs": [...] }` for sessions whose
   directory is one of these or below. Directory rules exist only in the
   config.
4. Otherwise the feature is off.

The rules are evaluated again on every resume, so a changed config or
directory applies to old sessions too. `/features` lists each feature, its
state and what decided it, for example `on (project rho)`, `off (you)`,
`on (dir /home/me/github)` or `on (default)`.

The system prompt lists the features with their paths, tools, MCP servers
and skill directories (not their state, so the prompt cache holds). The
model can ask for one with `RequestFeature`; the user turns it on for this
session or for the session's project. A tool entry that ends in `*` matches
by prefix, e.g. `mcp__jflow__*`. A tool listed by any feature can only be
called while one of those features is on; the profile still decides first.
Paths are added on top of the session's sandbox (still read-only in a
read-only profile) and removed when the feature is turned off; commands
that are already running keep their access. The model is told with the next
request, like a profile switch. Extensions add features through
`ConfigSetup::features` and switch them with `ctx.set_feature(&id, on)`;
register them before `FeatureCommands`, or their features are missing from
the prompt and the tool.

A feature's MCP servers (`mcps`, entries as in Claude's `mcpServers`) run
only while it is on; a server name may appear in only one feature. The
skills of features that the config turns on for the session's directory
are listed in the system prompt. The skills of other features are listed
in the note that tells the model the feature is on. `ReadSkill` and
`/skill:<name>` refuse a skill while its feature is off. The built-in
feature `agent-skills` (on) holds the skills in `~/.config/rho/skills` and
`~/.agents/skills`; a config feature with the same id replaces it.
`"api": false` keeps a feature out of sessions of the API.

## Extensions

Implement `rho::engine::extension::Extension` (all hooks optional) in a module of
`rho/src/features/` and add it to `features::extensions()`. `rho::Options` also
sets providers, the default model and the compaction model; its
`Default` is anthropic and github-copilot + `rho::builtin()`, the built-in
tools, each its own extension. Tools come only from extensions
(`SessionSetup::tools`); `Arc::new(ToolExtension::from(MyTool))` registers a
single tool. A tool returns `ToolOutput` (`.into()` from a `String`); set
its `diff` to show a file change to ACP clients. `Tool::kind` picks the
client's icon, and `Tool::titled` makes the `description` input the card
title (ADR 0050).

Hooks and `Tool::run` are plain `async fn` (no `async-trait`):

```rust
impl Extension for GitGate {
    async fn tool_call(&self, _ctx: &Context, call: &mut ToolCall) -> Decision { ... }
}
```

Since `async fn` traits cannot be `dyn` yet, rho stores them through the
object-safe twins `DynExtension` / `DynTool`, implemented automatically;
`Arc::new(MyExtension)` converts on its own.

```rust
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    rho::run(rho::Options {
        extensions: rho::features::extensions(),
        ..Default::default()
    })
    .await
}
```

| rho hook | pi event | use |
|---|---|---|
| `session_start(&mut SessionSetup)` | `session_start` + `registerTool` | add tools and commands, add to the system prompt |
| `configure(&mut ConfigSetup)` | - | profiles, features and system prompt text from the config; runs after `session_start` and again when the config changed, so no other effects |
| `session_end(&Context)` | `session_shutdown` | cleanup (runs when the session is dropped) |
| `before_prompt(&mut PromptSetup)` | `before_agent_start` | add context, per-run system prompt |
| `before_request(&mut Request)` | `context` / `before_provider_request` | prune or edit the request |
| `before_send(&Context, &mut Value)` | `before_provider_request` | the JSON body right before it is posted; every request, also compaction and `Context::complete` (sync) |
| `tool_call(&mut ToolCall) -> Decision` | `tool_call` | block (reason goes to the model) or edit input |
| `tool_result(&ToolCall, &mut ToolOutput)` | `tool_result` | rewrite output |
| `turn_end(&TurnEnd)` | `turn_end` | observe content, results, usage (once per model request) |
| `run_end(&RunEnd)` | `agent_end` | the run (prompt until the model stops) ended; `before` has the session info at its start |
| `before_settle(&Settle) -> Option<String>` | `agent_before_settle` / `agent_settled` | continue the run with a message |
| `command(name, args) -> Option<String>` | `registerCommand` | handle a `/name` the extension pushed to `SessionSetup::commands` (advertised over ACP); the reply goes to the user only |
| `redact(&Context, phrase) -> Option<String>` | - | `/redact`: remove the phrase from the extension's own stores; the reply is a line of the summary |

`Context` is passed to hooks and tools and can be cloned into background tasks:

- `send(text, trigger_turn)` - message for the model (pi `sendMessage`), saved as a
  `SystemNote`: the replay does not show it. During a
  run it is added at the next tool-result boundary. When idle it waits for the
  next prompt, or with `trigger_turn` starts a run right away; in ACP that run
  streams `session/update`s without an open prompt, as pi-acp does.
- `notify(kind, title, text, is_error)` - shown to the user only, and saved with
  the session for the replay (not while it is set up). `NoteType::Info`: a finished
  tool call in ACP, like turn reports. `NoteType::Text`: longer messages like slash
  command replies, an `agent_message_chunk` with `_meta.rho.note`, in italics on the web.
- `confirm(tool_call_id, title)` - ACP `session/request_permission`; `false` without a UI (CLI).
- `ask(form)` - a form for the user (ACP elicitation), if the client supports it.
- `complete(&ModelSpec, system, prompt)` - one-off LLM call, e.g. session titles.
- `set_title(title)` - ACP `session_info_update`.
- `session_info()` - model, context window, thinking, profile, usage, cost and
  request count right now.
- `stop(reason)` - end the current run cleanly (pi `ctx.abort()`), from any hook,
  tool or background task. Checked after `before_prompt` (prompt dropped, like
  pi `input` -> `handled`), after `before_request` (request not sent), between
  tool calls (rest skipped; with `Decision::Block` this is pi's `terminate`)
  and before continuing. The run returns `StopReason::Stopped` (ACP: `cancelled`).
- `state::<T>()` - the session's `T` (created with `Default`, dropped with the
  session), for per-session extension state; use a type private to the extension.
- `stored::<T>(key)` / `set_stored(key, value)` - JSON values saved with the
  session and back after a resume; prefix the key with the extension.

`GoCheck` is off by default; `/go:check` turns it on or off for the
session, also after a resume. When on, it continues the run at most once in
a row per prompt, with the last 50 lines (at most 50 KB) of the failed
checks; pi's
go-check has no limit (neither pi nor rho limits the turns of a run).
`go test` / `go vet` run sandboxed like `Bash`, so the module cache,
`GOCACHE` and the temp dir must be writable; they are skipped in read-only
profiles.

`ContextNotice` tells the user once when a run takes the context past 25% of
the window.

`AskUser` adds `AskUserQuestion` (pi's ask-user-question): up to four
questions in one form, each a pick list with a text field for an answer of
the user's own.

`SessionTitle` adds `SetSessionTitle`: the system prompt tells the model to
set a title right away and to check it when a user message starts a new task.
After the first turn, every input reminds the model while there is no title. A
compaction summary ends with the current title. Each new title is stored with
the start of its turn (table `session_titles`, ADR 0097).

`SessionMessage` adds `SendMessage` (ADR 0088), daemon only: a session sends
a message to another one, which the hub opens without a client if it is not
loaded. The target's user sees the message as a note, its model gets it as a
system note, with a turn now (`start_turn`, the default) or with its next
prompt. Only with `expect_reply` does the target learn the sender's session
id. Sessions in the History scope and sessions the user mentioned as
`@<id>` need no approval; for others the user is asked.

`BackgroundTasks` adds `BackgroundTask`, `BackgroundTaskList` and
`BackgroundTaskCancel`: commands run sandboxed in their own process group, the
result (exit status + last 10 lines) is sent with `trigger_turn`, and running
tasks are killed when the session ends.

Ports of the other pi extensions:

- `GitGate` asks the user before `Bash` or `BackgroundTask` runs `git commit`,
  `git push` or `git tag`, titled with the call's `description` (else the
  command); without a UI (CLI) they are blocked.
- `Secrets` masks secrets with the gitleaks rules (`rho/src/features/gitleaks.toml`,
  copied from gitleaks' `config/gitleaks.toml`) as `REDACTED`: prompts, the
  system prompt and tool output, then every request body again
  (`before_send`, with a notice on a hit). Write/Edit calls that would put
  `REDACTED` into a file are blocked unless the call sets `allowMasked: true`
  (ADR 0034).
- `RipgrepFind` adds `Glob` (file names, newest first) and `Grep` (contents;
  only file names unless `outputMode` is `content` or `count`), like Claude
  Code's. Both run `rg`, sandboxed like `Bash`, 50 lines by default.
- `GoDoc` adds `GoDoc` (pi's `go_doc`) in Go modules: `go doc [-src] [-all]`,
  sandboxed, so the module cache and `GOCACHE` must be accessible.
- `FetchUrl` (pi's `fetch_url`) fetches a URL; HTML becomes markdown via
  `htmd`. It stops after 60 seconds or 20 MB. The network is not sandboxed.
- `WebSearch` searches DuckDuckGo's HTML page and lists title, URL and
  snippet per result, at most one search per 10 seconds (ADR 0077).
- `ImageGen` adds `GenerateImage` if `config.d` has an `images` section,
  e.g. `{"images": {"provider": "openai"}}` (`model`, default
  `gpt-image-2.6-flare`; `key`, default `OPENAI_API_KEY`), or
  `{"provider": "copilot"}` for the Copilot login (`gpt-image-2.5-flare`,
  billed in AI credits). The model gives
  a prompt, the output path (.png, .jpg or .webp), up to 4 input images,
  size, quality, complexity and background, and sees the result with its
  estimated cost. Each call costs money (ADR 0082).
- `Memory` (pi's `memory`) stores memories in `memory.db` in the config dir,
  embedded locally with fastembed (all-MiniLM-L6-v2, downloaded on first use
  to `~/.cache/rho/fastembed`) and ranked with sqlite-vec (ADR 0030).
  onnxruntime comes from nixpkgs, so build inside `nix develop`.
- `History` searches earlier conversations of a project: every session
  whose cwd is in the root (the nearest directory above the cwd with a
  `.rho-project-root` file, else the cwd), and the sessions of the project
  joined with `/project` (older epochs included). Chunks of ~800 bytes with ~150 bytes overlap are embedded like
  `Memory` and put into FTS5 in `~/.cache/rho/history.db`; search fuses both
  rankings and merges hits on neighbouring chunks. `summarizeOver: n` lets
  the compaction model (else the session's) answer from more than n results
  instead. `read` shows the
  messages around a result (ADR 0032). The user can search too with
  `/history <query>`; the results are not shown to the model.
- `Projects` lets sessions join a named project (`/project <name>`) that
  keeps a shared text and a work log in `sessions.db`. The model gets the
  text and the last 50 log titles as a reminder after joining, a resume, a
  compaction or `/clear`, and changes it with the `Project` tool. A new
  session asks whether to join the last project used in its directory (ADR 0078).
- `Mcp` adds the tools of MCP servers over Streamable HTTP or stdio as
  `mcp__<server>__<tool>`. Servers are entries as in Claude's `mcpServers`
  (`url` and `headers`, or `command`, `args` and `env`; `${VAR}` from the
  environment; stdio servers may add sandbox `paths`). They come from
  features that are on, the editor's `mcpServers` (ACP), and `/mcp:add
  <name> <url | command args... | {json}>`, which saves a server with the
  session. `/mcp` lists them, `/mcp:refresh` connects again to those that
  failed, and `/mcp:remove <name>` removes one added with `/mcp:add`. Stdio servers run once per session under its sandbox (ADR
  0031, 0081, 0090).
- `Skills` loads [Agent Skills](https://agentskills.io) from the `skills`
  dirs of features (see Features). The system prompt lists some of them, the
  `ReadSkill` tool reads their files without sandbox access, and
  `/skill:<name> [request]` grants read access to the skill dir and sends the
  skill to the model (ADR 0036).

`Ponytail` adds the [ponytail](https://github.com/DietrichGebert/ponytail)
skill ("full" level, vendored in `rho/src/features/ponytail.md`) to the system prompt.

pi's `exit` extension is not ported: rho has no interactive TUI.

## Profiles

A profile decides what the model may do. rho itself has two: `write`
(every tool, the full sandbox) and `read-only` (no `Write` or `Edit`, and
the sandbox only reads). Only the user switches to `read-only`. An API
session gets its preset's `api` profile instead. Extensions add more in `configure`
(`ConfigSetup::profiles`):

Ids are newtypes (`SessionId`, `ToolName`, `ProfileId`, `ModelSpec`, ...); extensions declare
their own with `rho::id_type!`.

```rust
setup.profiles.push(Profile {
    id: ProfileId::from_static("explore"),
    name: "Explore".into(),
    description: "Read-only: look around, no changes".into(),
    hidden_tools: vec![rho::tools::WRITE, rho::tools::EDIT],
    read_only: true,                  // sandboxed tools can only read
    instructions: Some("...".into()), // told to the model on switching here
});
```

With more than one profile, ACP clients get a `mode` config option (category
`mode`) to switch. Extensions and tools switch with `ctx.set_profile(&id)`;
the client then gets a `config_option_update`. A switch applies from the
next model request, also in the middle of a run, and does not wait for a
running turn. Every request carries all tools, whatever the profile, so
a switch keeps the prompt cache (tools are its first part). Instead, the
history gets a note, appended to the next user message (prompt or tool
results): the new profile, which tools not to call now and which can be
called again, whether the sandbox is read-only, and the profile's
instructions. A new session gets one on its first request if its profile
restricts anything. Calls to
hidden tools fail. `read_only` turns every read-write sandbox rule into a
read-only one (except `/dev/null` and friends), for `Bash`, `Write`,
background tasks and anything else using `ctx.run_sandboxed` /
`ctx.sandbox_command`; grants made meanwhile are kept for later. Without a
sandbox (`"disabled": true`) only the hidden tools apply. The profile is
saved with the session. A stored profile that no longer exists falls back
to `write`, with a notice.

`PresentPlan { plan }` shows the plan on the tool call with a permission
request, Approve or "Skip, let me add something". Approved: the model
starts implementing. Skipped: the run stops, so the next message can add
to the plan (ADRs 0047, 0054). The read-only `plan` profile and
`EnterPlanMode` are gone (ADR 0085).

`PresentDiff { path }` asks the user to review a diff that the model wrote
to a file, for example before a push. It asks Approve or "Request changes"
like `PresentPlan`. The web client shows the diff on its own review page
with syntax highlighting and line comments, and lets you comment on the
blocks of a plan. Comments come back as the next prompt (ADR 0076).

## Images

rho advertises `promptCapabilities.image`, so ACP clients can attach images
(`image` blocks, or embedded `image/*` blob resources) to prompts. They go to
the model as Anthropic base64 image blocks. JPEG, PNG, GIF and WebP up to 5 MB
are accepted. Anything else fails the prompt before it reaches the history,
because a rejected image in the history would fail every later request.
The whole history, images included, goes up with every request, so images
longer than 1568 px (Anthropic scales them down to that anyway) or over 2 MB
are re-encoded as JPEG (quality 90). Smaller PNGs become JPEG too, if the
JPEG is smaller. GIFs and images with transparent pixels
stay as they are, or become PNG when they have to be scaled down.
Photos with an EXIF orientation, as phones store it, are turned upright.
Images are saved with the session and replayed by `session/load`; compaction
and search see them as `[image]`.

The `ReadImage` tool lets the model look at image files. It reads them
sandboxed like `Read`, detects the type from the file's bytes, and scales files
of up to 20 MB down to the same limits. The image goes back in the `tool_result` (as
`[text, image]` content blocks) and is shown in the client's tool call card.
Tools can return images too: set `ToolOutput::images`.

The `ReadPdf` tool reads pages of a PDF as text or as images (ADR 0103). It runs
poppler's command line tools in the session's sandbox. The heading of each page
counts its words, images and drawings, so the model can choose the pages
to look at. `resolution` sets the size of page images; `high` ones may be up to
2576 px, which costs about 4,800 tokens per page. The Nix package brings poppler
along; other builds need `pdfinfo`, `pdftotext`, `pdfimages`, `pdftocairo` and
`pdftoppm` in `PATH`.

The `ShowImage` tool shows the user an image file, like a chart the model
made, without sending it to the model: it goes in `ToolOutput::shown`, saved
in the result's `shown` field for the replay, and `provider::for_model` drops
it from every request.

The `ShareFile` tool gives the user a link to a file. ACP clients like Zed
get a `resource_link` to the local `file://` path. The web client gets a
`/share/<session>/<mac>/<path>` link instead; the daemon checks the mac (keyed
with the token) and serves the file under the open session's sandbox. `path`
can also be a directory: the link opens `open` in it (default `index.html`) and
is valid for all files below it except hidden ones, so an HTML page can load
its CSS and scripts. Shared pages can run scripts, but with
`Content-Security-Policy: sandbox allow-scripts`, so they cannot read the web
client's token (ADR 0073).

The web client can attach files of any type, images too (ADR 0101).
`POST /upload/<name>` stores one below `~/.cache/rho/uploads` and answers with
its path. A prompt that names the path, also a queued or steered one, lets its
session read the file from then on, also after a restart. rho adds PNG, JPEG,
GIF and WebP uploads to the prompt as images, so the model sees them and has
their path. One it cannot read or that is too large stays a path only. Uploads
are never deleted.

The web client sets `clientCapabilities._meta.rho.imageRefs`. It then gets
tool call images without data, with a `rho-image:<hash>` uri, and fetches each
one with `_rho/image {sessionId, uri}` when its card opens (ADR 0070). Other
clients get the data inline.

## Zed

```json
{
  "agent_servers": {
    "rho": { "command": "/path/to/rho", "args": ["acp"] }
  }
}
```

## Daemon and ACP over WebSocket

`rho daemon` is one rho for all editors. It serves ACP over WebSocket on
`~/.config/rho/daemon/acp.sock` (directory 0700, no token). `rho acp --daemon`
is what the editor runs: an ACP agent on stdio that only forwards lines to
the daemon and back. It does not start a daemon; run that on its own, e.g.
as a systemd user service. Tools run with the daemon's environment, not the
editor's. A lock file keeps it to one daemon. After a rebuild, restart it.

Sessions are shared within the daemon: any connection can `session/load` a
session that another one has open, gets its history and then every update
live, including the other clients' prompts. Permission requests and forms go
to every connection on the session (forms only to clients that support
them); the first answer counts and the others are withdrawn. A question
nobody answered waits, also when everyone left: the next client that loads
the session gets it. A client that attaches gets what the session showed so
far (the current and the previous epoch) from the daemon's memory, including
the text and output of a turn that is still running. A turn keeps running
when its connection drops. A session is unloaded 30 minutes after no connection has
it open, nothing runs, nothing is queued and no background task runs (ADR 0063);
it gets a "Session idle" note if it got user input or model text since it was loaded. `session/close` by the last one cancels its turn
and clears its queue.

The daemon also keeps a prompt queue per session (ADR 0062), so a message
queued from a phone is still sent after its screen turns off.
`_rho/queue {sessionId, text}` adds a prompt (it starts at once if the
session is idle), `_rho/unqueue {sessionId, id}` removes one. `steer: true`
on either sends the prompt into the running turn instead. `first: true` queues
a prompt before the others, and `now: true` on `_rho/unqueue` stops the turn and
runs that prompt next. Queued prompts
run one by one as turns end, also with no client connected; a stopped or
failed turn holds the queue until a turn ends normally or the last client
leaves. Every viewer gets
the queue as `_meta.rho.queue` in `session_info_update`. The web client
sends all prompts this way; Zed keeps its own queue. The queue is in memory only: a daemon
restart loses it.

A session whose turn ended while nobody watched is unread (ADR 0096):
`session/list` sends `_meta.rho.unread`, and the web list marks it. The web
client clears that with `_rho/seen {sessionId}` while the session is open on a
visible page.

`_rho/titles {sessionId}` lists the titles the model set in a session, and
`_rho/fork {sessionId, seq}` makes a new session of the conversation up to the
end of the part under one of them (ADR 0098). The web client shows the titles
while you are scrolled up. Files on disk stay as they are.

`session/list` sends the titles before a session's last one as
`_meta.rho.earlier: [{seq, title, endedAt}]`, and the web client lists them as
earlier tasks (ADR 0099). `session/load` with the id `<session id>~<seq>`
replays such a task without starting a session. The web client forks it when
you send the first message there.

`rho daemon --listen ADDR` also serves ACP on `ws://ADDR/`, for
clients like [acp-ui](https://github.com/formulahendry/acp-ui) (web, phone).
Each text frame carries one JSON-RPC message (several, split by newlines,
are accepted too). Every connection gets its own ACP connection to one
shared agent, so the extensions (memory, MCP, ...) and open sessions are
shared. It replaces the earlier web view (ADR 0020): to follow a Zed
session from a phone, load it in the web client (`web/`) or acp-ui. The
nix package bundles the web client and serves it on `http://ADDR/`
(`RHO_WEB_DIR` points to another build). Connections on this listener
start sessions only under `~` or `/tmp` (ADR 0057); the socket has no
such limit.

Every client needs the token, also from this machine, since any website can
open a WebSocket to localhost. It is `RHO_ACP_TOKEN`, else
`~/.config/rho/acp-token`, created with a random token on first start. Send
it as `Authorization: Bearer <token>`, or, from browsers, as a
`bearer.<token>` subprotocol next to `acp.v1` (acp-ui does this for an
`Authorization` header in its config). Only `acp.v1` is echoed back.

### OpenAI-compatible API

With `"api": {"enabled": true, "models": ["anthropic/*"]}` in the config,
the daemon also serves `GET /v1/models` and `POST /v1/chat/completions`
(streaming or not) on both listeners, so other clients can use rho's
providers (ADR 0068). `models` takes the same patterns as `models.allow`
(`*`, `anthropic/*`, `*/claude-*`); it is empty by default, which offers
nothing. Model ids are `provider/model`. On `--listen` the API key is
`api.token` if set, else the ACP token; the socket needs none.

`rho proxy --listen ADDR` serves only these endpoints on `http://ADDR/`,
with the same models and token: no ACP, no web client, no daemon socket.
It does not need `api.enabled`.

```sh
curl http://ADDR/v1/chat/completions -H "Authorization: Bearer $API_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"model": "anthropic/claude-opus-5-5", "messages": [{"role": "user", "content": "hi"}]}'
```

If the provider rejects a request with 400, 413 or 429, the client gets that
status; other provider errors are a 502 (ADR 0105).

Input is text, images as base64 `data:` URLs (remote URLs are rejected),
tools, tool calls and `tool` messages. `reasoning_effort` maps to rho's
thinking levels (default off). `usage` includes
`prompt_tokens_details.cached_tokens` (cache reads) and `cache_write_tokens`
(cache writes, named as OpenRouter does). Thinking blocks go out as
`reasoning_details` with their signatures. Clients that do not send them
back get them restored from a store in `sessions.db`, keyed by the tool
calls, kept 90 days (ADR 0072). Requests go straight to the provider: no
session, no system prompt of rho's, no extensions.

The same listeners serve Ollama's `/api/tags`, `/api/show`, `/api/chat`
(NDJSON stream by default, tools, `think`, images) and basic
`/api/generate`, with the same models and token. Point an Ollama client at
`http://ADDR` with the token as bearer.

### API for other applications

The daemon also serves `/rho/v1` on both listeners, so another
application can start a rho session from a preset, send a prompt and get
the answer or validated JSON back (ADR 0089). Sessions of the API are
normal sessions with the tags `api`, `user:<name>` and `preset:<name>`.
The web overview hides them until you select one of these tags, and the
web client can watch them live.

A preset in a `config.d` file says what such a session may do. A request
picks one by name and cannot add tools; it may turn on the features its
user is allowed (`--feature`):

```json
{
  "presets": {
    "summarize-ticket": {
      "description": "Summarize a support ticket",
      "model": "anthropic/claude-sonnet-5-5",
      "tools": ["Read", "Grep", "mcp__jira__*"],
      "features": ["jira"],
      "without": ["agent-skills"],
      "system": "You summarize tickets for the support team.",
      "output": { "type": "json", "schema": { "type": "object", "required": ["summary"] } }
    }
  }
}
```

A session of the API gets the features the config's rules turn on, plus
the preset's `features`, minus its `without` and the features with
`"api": false`. MCP servers and skills come only from these features; the
preset's `tools` still decides which tools the model may call. Other preset
fields are `thinking` and `read_only`. Then create a user with a directory and the presets it may
use. `add` and `token` print the token once:

```sh
rho user add crm --dir ~/work/tickets --preset summarize-ticket \
  [--feature f] [--allow-model 'anthropic/*'] [--max-runs 2] \
  [--run-timeout 1800] [--max-cost 1.5] [--temp-days 7]
rho user set crm --max-runs 4     # changes only the given settings
rho user token crm                # new token, the old one stops working
rho user list
rho user remove crm
```

Start a session and wait up to 120 seconds for the result:

```sh
curl http://ADDR/rho/v1/sessions -H "Authorization: Bearer $RHO_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"preset": "summarize-ticket", "prompt": "Ticket text ...", "wait": 120}'
```

```json
{
  "id": "run_5f0c...", "session_id": "01a2...", "status": "done",
  "result": { "summary": "..." }, "text": "the model's last answer",
  "attempts": 1, "error": null,
  "usage": { "input_tokens": 1200, "output_tokens": 80, "cache_read_tokens": 0, "cache_write_tokens": 0 },
  "cost": 0.012, "created_at": "...", "finished_at": "..."
}
```

Only `preset` and `prompt` are required. A request can also set `output`
(`{"type": "text"}` or `{"type": "json", "schema": {...}}` with an object
schema; the default is the preset's, else text), `workdir` (a
subdirectory of the user's directory, or `"temp"` for a new one),
`features`, `model`, `title` and `tags`. Without `wait` the answer is
`202` at once; with it, `202` means the run still runs. The other
endpoints:

- `POST /rho/v1/sessions/{id}/runs` with `{prompt, output?, features?, wait?}` continues a session (`409` while it has a running run).
- `GET /rho/v1/runs/{id}?wait=30` reads a run, waiting for it to end.
- `GET /rho/v1/sessions/{id}` returns the session and its runs.
- `POST /rho/v1/runs/{id}/cancel` stops a run.
- `GET /rho/v1/user` returns the token's user.

For JSON output the model calls a `SubmitResult` tool with the caller's
schema. rho validates each call and gives the model two corrections;
after that the run is `failed` with the validation errors in `error`. A
run also fails when it passes the user's `run_timeout` or `max_cost`. A
user with `max_runs` running runs gets `429`. Errors are `{"error":
{"code", "message"}}`.

Nobody watches these sessions: permission requests are denied and
questions declined while a run is active. Prompts can carry text that
tries to instruct the model, so keep the preset's tools to what the task
needs, and leave Bash out for untrusted text.

### Sub agents

In the daemon, the model can hand a read-only task to a sub agent with
the `Agent` tool (ADR 0095): `{description, prompt, schema?,
background}`. The child is a normal session in the parent's directories,
titled with `description`, and `prompt` is its first prompt. It gets the
parent's sandbox and active features, but features with MCP servers only
if its preset lists them in `features`. Nobody can answer its questions or
approve its actions.

Children are locked to the preset `explore`, built into rho: Read,
ReadImage, ReadPdf, Bash, Grep and Glob with a read-only sandbox. A preset named
`explore` in `presets` replaces it. Without `model` or `thinking` in the
preset, the child uses the parent's. Children never get the `Agent`
tool, and sessions of the API get it only if their preset lists it.

The result starts with `Agent session <id> (<n> steps, <cost> USD):`,
then the answer, or the JSON when the call has a `schema`. A run stops
after 600 s; its cost has no limit. Cancelling the parent's turn cancels the child.
With `background`, the tool returns at once and the child is listed with
the session's background tasks, its steps as output lines. When it ends,
the parent gets the answer as a message that starts a turn.

Children have the tags `agent` and `parent:<id>`. The web client hides
them until you select one of these tags, shows a running child's last
three steps under the parent's Agent step, and links to the child
session. You can continue a child session after its run.

### Multiple accounts

`"accounts"` registers named accounts (aliases) for `anthropic` and
`github-copilot` (ADR 0106):

```json
{
  "accounts": {
    "work": { "provider": "anthropic" },
    "private": { "provider": "anthropic" },
    "copilot-work": { "provider": "github-copilot" }
  }
}
```

The default `anthropic` and `github-copilot` accounts stay registered as
ordinary entries under their own names. Run `rho login <alias>` to sign in;
credentials are stored under `<alias>` in `auth.json` and renewed daily by
`rho daemon` and `rho proxy` (failures log a warning and send a
`rho_login_renewal_failed` metric). Models appear as `<alias>/<model>`, and
request logs, stats, rate-limit charts and metrics track each alias
separately. For `"images"` with `"provider": "copilot"`, an optional
`"account"` field picks the Copilot alias.

### Remote rho as provider

`"remotes": {"home": {"url": "http://host:8080/v1", "token": "..."}}`
makes another daemon's API a provider: its models show up as
`home/anthropic/claude-sonnet-5-5` and so on, with tools, thinking, images,
cache usage and prices intact. Put the token in its own `config.d` file
that stays on the machine. Any OpenAI-compatible server works for the
standard parts.

## Notes on subscription auth

Based on pi-ai's Anthropic OAuth and `@gotgenes/pi-anthropic-auth`, not
`ai-connect`: ai-connect only does the OAuth handshake, uses the old
`console.anthropic.com` token endpoint and fewer scopes, and does not shape
requests. Subscription requests need the Claude Code headers, the identity
system block and the `x-anthropic-billing-header` block, or Anthropic bills
them as extra usage.
