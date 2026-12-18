# 87. MCP servers and skills from features

- Status: Accepted
- Date: 2026-12-12

## Context

A feature (`config.d` key `features`) bundles sandbox paths, gated tools and
instructions that the user turns on and off during a session. Work tools
such as a Jira MCP server and a team's skill directory belong to one
feature, but MCP servers came only from `mcps`, `/mcp:add`, the editor and
API presets, and skills only from the config dir and `~/.agents/skills`.
So they were in every session, also private ones.

## Decision

A feature can have `mcps` (entries as in the top-level `mcps`) and `skills`
(directories, absolute or starting with `~/`).

- **MCP servers** load only while their feature is on. `Mcp::wanted` adds
  the servers of the features that are on as source `feature <id>`, after
  project servers and before preset, editor and session servers.
  `before_prompt` syncs as before. `tool_result` syncs too when the features
  that are on changed since the last sync, so a `RequestFeature` approval
  brings the tools from the next model request on. `/mcp:remove` refuses a
  feature's server and points to `/disable`.
- **Skills** from a feature's directories are loaded at startup with the
  others and keep the feature's id. They are left out of `<skills>` in the
  system prompt. `Skills::session_start` appends them, in the same
  `<skill>` form, to the feature's instructions, which the model gets when
  the feature is turned on and again after a compaction. `ReadSkill` and
  `/skill:<name>` refuse them while the feature is off.

## Consequences

- Turning a feature with servers on or off changes the tool list, so the
  next request misses the prompt cache once. The system prompt itself stays
  the same.
- A skill whose name is already taken by an earlier skill is skipped with a
  notice, as before. Skills in `~/.agents/skills` load first, so a feature
  cannot replace one.
- A feature directory that is also below another skills root is scanned
  only once, and its skills then belong to no feature.
- Turning a feature off drops its servers' tools; a stdio server stops when
  the last tool that holds its connection is dropped.

## Amendment 1 (2026-12-17): the only home, and rules

ADR 0090 makes features the only configured source of MCP servers and
skills, and server names unique across features. The skills of a feature
that the config turns on for the session's cwd are listed in `<skills>`;
only the others go into the feature's instructions. `/mcp:remove` points to
`/feature:off` instead of `/disable`. With no other skill roots left, the
consequences about `~/.agents/skills` loading first and dirs below another
root apply between features: the first feature with a skill name wins.
