# 81. MCP servers per session, project or directory, over HTTP and stdio

- Status: Accepted
- Date: 2026-11-30
- Amends: ADR 0031, 0033, 0066

## Context

MCP servers came only from the `mcps` config in `config.d` (ADR 0066), over
Streamable HTTP only (ADR 0031), and were loaded when the process started.
Adding a server meant editing dotfiles and restarting the daemon. Many
servers run locally over stdio (`npx ...`). Zed sends its configured MCP
servers with `session/new`, `session/load` and `session/resume`, and rho
ignored them.

Feature tool lists (ADR 0033) also could not cover a server's tools:
`mcp__jflow__*` was compared as an exact name.

## Decision

- The `Mcp` extension uses the rmcp SDK (the official Rust MCP SDK) for
  Streamable HTTP and stdio. The hand-written JSON-RPC client is gone.
- A server is an entry of Claude's `mcpServers`: `{"type": "http", "url",
  "headers"}` or `{"command", "args", "env"}`. A stdio entry may add
  `"paths"` like the sandbox config. `${VAR}` in url, headers, command, args
  and env comes from the environment when rho connects.
- Servers come from five places. If two have the same name, the later one
  in this list wins:
  1. `mcps` in `config.d`.
  2. `/mcp:add --dir[=PATH]`: sessions in that directory and below.
  3. `/mcp:add --project`: sessions in the current project (ADR 0078).
  4. The ACP client's `mcpServers` (HTTP and stdio; SSE is not supported).
  5. `/mcp:add` (or `--session`): this session only, saved with it.
- Directory and project servers live in a `mcp_servers` table in
  `sessions.db`. rho never writes `config.d`, whose files are often links
  into dotfiles. Client servers are not saved: the client sends them again
  with every load.
- `/mcp:add [scope] <name> <url | command args... | {json}>` connects and
  lists the tools first and saves nothing if that fails. `/mcp:remove
  <name>` removes the server from where the session's one comes from;
  config and client servers cannot be removed there. `/mcp` lists the
  servers with their source, transport and tool count or error. These are
  slash commands only: the model cannot add servers.
- Config and directory servers are tools from the session's start. Before
  each prompt, the extension compares the servers the session should have
  with the loaded ones and adds or removes tools with
  `Context::add_tools`/`remove_tools`, from the next model request on. This
  covers servers saved with a resumed session (stored values come back after
  `session_start`), a project switch, client servers and servers that
  other sessions added. After `/mcp:add` and `/mcp:remove`, the model gets
  a note naming the new and removed tools.
- Tool lists are cached by config (plus cwd for stdio). HTTP connections are
  shared by all sessions. A stdio server runs once per session, in its cwd,
  under its sandbox (with features and profile) plus `paths`. It starts on
  the first call when the tool list is cached, and is killed when its tools
  are dropped. rmcp sends a call again after an HTTP 404, which means the
  server forgot the MCP session and did not run it. Other failures are not
  retried. A call without a result after 10 minutes fails.
- A server that fails to connect stays failed for the session, so a dead one
  does not delay every prompt. `/mcp:refresh` tries it again.
- An empty server list from a client keeps the servers of the client before
  it: the web client never sends any.
- A feature's `tools` entry that ends in `*` matches by prefix, so
  `mcp__jflow__*` covers a server's tools.

## Consequences

- A change of the MCP tools starts with a cold prompt cache. The `<tools>`
  list in the system prompt does not show tools added during a session.
- After a daemon restart, the ACP replay does not know tools that were
  added during the session, so their calls show without a title.
- A stdio server keeps the sandbox it started with. It is killed with
  SIGKILL; child processes that ignore the closed stdin (some `npx`
  wrappers) may outlive it.
- `/mcp:add` arguments, including tokens typed there, are saved in the
  session's history. `${VAR}` keeps secrets out.
- Project servers stay when a project is no longer used. A cached tool list
  stays until the process restarts.
- rmcp changes its API often; updates may need code changes.

## Amendment 1 (2026-12-17): servers only from features

ADR 0090 removes the top-level `mcps` config, `/mcp:add --dir` and
`--project`, and the `mcp_servers` table (dropped by a migration, not
exported). Configured servers live only in the `mcps` of features. The
editor's servers and `/mcp:add` for the session stay.
