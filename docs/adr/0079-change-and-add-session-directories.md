# 79. Commands to change and add session directories

- Status: Accepted
- Date: 2026-11-28

## Context

A session keeps the working directory (cwd) it started in. Moving work to
another repository meant starting a new session and losing the
conversation. Additional directories came only from the client: Zed sends
its workspace folders, and the web client sends none.

## Decision

- `/cwd:change <dir>` and `/cwd:add <dir>` are slash commands in the ACP
  layer (`rho/src/acp/cwd.rs`), like `/session:join`. They are not tools,
  so only the user can run them. Both refuse while a turn or queued prompts
  run.
- `<dir>` may be relative to the current cwd or start with `~`. It must be a
  directory. For the web client it must be under `$HOME` or `/tmp`, like its
  new sessions (ADR 0057).
- `/cwd:change` saves the session, stores the new cwd with no additional
  directories (`Store::set_cwd`), ends the open session and opens it again
  in the new cwd with a full replay. Extensions start again, so the system
  prompt, sandbox, project context and model policy follow the new
  directory. The user sees a note, and the model gets a system note with the
  old and new cwd. The client gets the new cwd in `_meta.rho.cwd` of a
  `session_info_update`.
- `/cwd:add` calls `Agent::set_additional_dirs` on the open session and
  saves it.
- `session/load` and `session/resume` of a stored session use its stored
  cwd, whatever the client sends, as aliases already did. An empty
  `additionalDirectories` keeps the stored ones; a non-empty list replaces
  them.

## Consequences

- Each change starts with a cold prompt cache.
- `/cwd:change` kills the session's background tasks and drops sandbox
  grants, like a daemon restart. Other clients that view the session lose
  it until they load it again.
- The stats count a session's requests under its current cwd, so a moved
  session's earlier cost counts under the new directory.
- A client cannot clear the additional directories by sending an empty
  list. There is no `/cwd:remove`.
