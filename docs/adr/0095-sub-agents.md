# 95. Sub agents

- Status: Accepted
- Date: 2026-12-19

## Context

A model that searches a large codebase reads many files and long command
output to find a short answer. All of it stays in its context until a
compaction, the only context control since ADR 0094. Messages between
sessions (ADR 0088) connect long-lived sessions that the user owns; they
do not hand a task to a helper and return its result.

## Decision

The tool `Agent {description, prompt, schema?, background = false}`
starts a child session for a read-only task and returns its answer.

- **The child** is a normal stored session in the parent's cwd and
  additional directories, titled with `description`. Its first prompt is
  the brief from `prompt`. It runs like a run of the API (ADR 0089): the
  hub opens it without a client, nobody can answer questions or approve
  actions, and its composer in the web client is locked while it runs.
- **Preset**: children are locked to a preset, by default `explore`.
  `explore` is built into rho, and `presets.explore` in the config
  replaces it. It allows Read, Grep, Glob, Bash, ReadImage and ReadSkill,
  with `read_only`. Without a `model` the child uses the parent's model.
  The child gets the parent's sandbox policy, including granted paths,
  and the parent's feature choices, but no features that start MCP
  servers unless the preset lists them. A system text tells it that its
  last answer goes back to a parent agent.
- **No nesting**: children do not get the `Agent` tool. Sessions of the
  API get it only if their preset lists it.
- **Result**: the tool returns a first line with the child's session id,
  its steps and cost, then the answer. With `schema`, the child gets
  `SubmitResult` with the same corrections as API runs, and the tool
  returns the JSON.
- **Limits**: a child stops after 600 s or 1 USD. Cancelling the parent's
  turn cancels the child.
- **Background**: with `background`, the tool returns the session id at
  once. The child is listed with the background tasks, and its end sends
  the parent a note that starts a turn, like `BackgroundTask`. The
  background task tools and the web's stop button stop it too.
- **Storage**: `agent_sessions (session_id, parent, preset)` in
  `sessions.db`. Children get the derived tags `agent` and
  `parent:<id>`; a resumed child stays locked to its preset.
- **Progress**: while a child runs in the foreground, each of its steps
  updates the parent's tool call with `_meta.rho.agent` (session, step
  count, the last three steps). A background child's current step is its
  task's last line.
- **Web**: an Agent step shows its last three steps under its row while
  it runs (mockup note 52). Opened, a finished one shows the answer as
  markdown with its steps, cost and a link to the child session. The child
  session names its parent above the title and shows the brief as a
  message from it. The session list, Ctrl-K and `@` suggestions hide
  `agent` sessions unless asked for, like `api` sessions.

## Consequences

- Tool calls run one at a time, so several foreground agents run one
  after another. Parallel work needs `background`.
- The child starts with an empty prompt cache, so a small search costs
  more in a child than in the parent. The tool description says when not
  to use it.
- The parent trusts a summary. The tool description asks the model to
  request file:line references and to check claims before it edits code.
- The child's cost is not added to the parent's session cost; the step
  shows it.
- ACP's `subagent_update` and the forwarding of child events to the
  parent's connection are not used. The web client gets what it needs
  from rho's `_meta`.
- The user can continue a child session after its run. The parent does
  not see what follows.

## Amendment (2026-12-19): as built

- `explore` lists Read, ReadImage, Bash, Grep and Glob. `ReadSkill`
  comes with the skills of the child's features, as in API sessions.
- A child keeps the parent's features with `"api": false`.
- The progress in `_meta.rho.agent` also carries the child's cost. rho
  sends it as a tool call update that only has `_meta`
  (`AgentEvent::ToolMeta`) and does not store it in the transcript.
- A background child adds each step as a line of its task, so the task
  shows its last steps.
- A background child's end shows a notice in the parent and sends the
  answer as a message that starts a turn ("Background agent task N
  ended."). A cancelled one sends nothing.

## Amendment (2026-12-25): no cost limit

A child no longer stops at 1 USD, at the user's request: a stopped search is
already paid for and has no answer. The 600 s limit stays. `max_cost` of API users
(ADR 0089) is unchanged.
