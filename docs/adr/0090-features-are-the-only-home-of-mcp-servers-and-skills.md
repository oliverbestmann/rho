# 90. Features are the only home of MCP servers and skills

- Status: Accepted
- Date: 2026-12-17
- Amends: ADR 0033, 0036, 0081, 0087, 0089

## Context

MCP servers came from six places: the top-level `mcps` config,
`/mcp:add --dir` and `/mcp:add --project` (saved in `mcp_servers`),
features, API presets, the editor and `/mcp:add` for the session. Skills
came from the config dir, `~/.agents/skills`, features and the preset's
`skills` filter. To find out why a server or skill was in a session, you
had to check all of them. A feature was on or off for the session only:
`enabled` turned it on at the start, `/enable` and `/disable` changed it,
and the list of features that were on was saved. A feature could not be on
for one directory tree or for one project.

## Decision

Features are the only configured source of MCP servers and skills.

- **Config.** A feature's `enabled` is `true`, `false` or
  `{ "dirs": [...] }` (on for sessions whose cwd is one of the dirs or
  below; `~/` is expanded). Directory rules exist only in the config, never
  in the database. `"api": false` keeps a feature out of sessions of the
  API. MCP server names must be unique across features; a duplicate stops
  rho at startup.
- **Built-in feature.** `agent-skills` ("Skills shared with other
  agents") is on and has the skill dirs `<config_dir>/skills` and
  `~/.agents/skills`. A config feature with the same id replaces it.
- **Removed.** The top-level `mcps` key and the preset keys `mcps` and
  `skills`: rho refuses to start while they are in the config and says
  where to move them (`config::check_moved`). `/mcp:add --dir` and
  `--project`, and the `mcp_servers` table, which a migration drops
  without exporting it. `/mcp:add` for the session (saved in its
  `extension_state`) and the editor's servers stay.
- **Decision order.** For each feature: the session's choice (on or off),
  else the project's entry (on or off), else the config rule, else off.
  `Context::update_features` decides again when the features, a choice,
  the project or its entries change. The choices are in
  `extension_state["features"]`; sessions saved before have none, and
  their saved list of features that were on becomes "on" choices once.
  The `sessions.features` column stays the list that is on, so the model
  is told what changed since it last knew (`profile::note`).
- **Project entries.** Table `project_features (project, feature, on)`.
  They are read on resume, when joining a project, before every prompt
  (so a change in one session reaches the others at their next prompt),
  and by the feature commands.
- **Commands.** `/feature:on`, `/feature:off` and `/feature:reset`, each
  with `--project`, replace `/enable` and `/disable`. `/features` shows
  each feature's state and what decided it: `you`, `project <name>`,
  `dir <path>` or `default`, plus its paths, tools, MCP servers and skill
  dirs.
- **`RequestFeature`** offers "This session" and "Project <name>" (only
  the first without a project). `Frontend::choose` asks with several
  answers; ACP sends them as permission options, the extra ones as
  `allow_always`.
- **Skills.** The skills of features that the config's rule turns on for
  the session's cwd are listed in `<skills>`. The rule does not depend on
  the session's state, so the system prompt and its cache stay the same on
  a resume. Other features' skills go into their instructions, as in ADR
  0087. Every skill belongs to a feature and works only while it is on.
- **System prompt.** The `<features>` list names each feature's MCP
  servers and skill dirs.
- **API.** `Lock` runs before `Skills`. It keeps the features with
  `"api": true` that are not in the preset's new `without`, and turns on
  the preset's `features`. The rules apply as in other sessions. The
  preset's `tools` stays the allow-list; `ReadSkill` is always allowed.
  Features a request adds are checked against the user's allowed
  features and become the session's choices, so they survive a resume.
  `rho user` no longer checks the preset's own features.

## Consequences

- Configs with `mcps` or preset `mcps`/`skills` must be changed before rho
  starts again. Servers saved with `/mcp:add --dir` or `--project` are
  lost; they have to go into a feature.
- Feature MCP servers come before the first prompt, not at session start:
  the features are decided after the `session_start` hooks.
- A feature on by a rule but turned off has its skills in `<skills>`;
  `ReadSkill` refuses them and points to `RequestFeature`.
- API sessions now get the skills of `agent-skills` unless the preset
  lists it in `without`.
- The project entry of a session that set its own choice has no effect
  until `/feature:reset`.

Code: `rho/src/engine/feature.rs`, `Context::update_features` and
`Frontend::choose` in `rho/src/engine/extension.rs`,
`rho/src/store/features.rs`, `rho/src/features/mcp/mod.rs`,
`rho/src/features/skills.rs`, `rho/src/features/api/preset.rs`,
`rho/src/features/api/start.rs`, `rho/src/config.rs` (`check_moved`).
