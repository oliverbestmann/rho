# 91. Config editable from the CLI, reloaded on the next turn

- Status: Accepted
- Date: 2026-12-18
- Amends: ADR 0066

## Context

rho read `config.d` once at startup (ADR 0066). To turn on a feature for
a directory or allow another model, you edited a JSON file by hand and
restarted the daemon, which cut off running sessions. The files are
symlinks into a dotfiles repository, and a typo only showed at the next
start.

## Decision

**Reload.** `config::Live` keeps the merged config and the settings
sessions use (`features`, `sandbox`, `models`). Before each run and before
a new session, it compares the name, modification time and size of every
`config.d` file (through symlinks) with the last check. If one changed, it
loads and checks the whole config again. A broken config keeps the last
good one and is reported once in the daemon's log.

**Next turn.** A session remembers the generation of the settings it was
configured with. When a run starts with newer settings, before the
`before_prompt` hooks, it applies them:

- the sandbox from the new config, plus the rules granted during the
  session (the rules beyond the old starting policy);
- the models the rules allow; if the session's model is no longer
  allowed, it switches to the default model with a notice;
- profiles, features and the config's part of the system prompt, from a
  new extension hook `configure`; the current profile is kept if it still
  exists;
- the system prompt, built again with the prompt files. If it changed,
  the next request is uncached.

**`configure` hook.** `session_start` has effects that must happen once
(MCP connections, notices, commands), so it cannot run again. The config
parts move into `Extension::configure(&mut ConfigSetup)`, which runs after
`session_start` and again on a change: the preset lock (it reads its
preset again by name), the `<skills>` list and the feature instructions,
and the `<features>` list. `SessionSetup` loses `profiles` and `features`.
`ReadSkill` and `RequestFeature` are always registered, so skills and
features added later work. `/skill:` commands are fixed when a session
starts; the skill dirs are scanned again when their list changes.

**Restart only.** `api`, `remotes`, `metrics`, `tts` and `images` are read
at startup.

**`rho config`.** `show [PATH] [--origin]`, `set PATH VALUE`,
`remove PATH`, `edit [PATH]` and `check`. Paths are keys joined with dots,
keys with dots in double quotes. The CLI writes the files directly, also
through symlinks into a dotfiles repository (temporary file and rename at
the target, keeping its permissions; new files are only for their owner).

- `set` writes into the last file that sets the value, else the last one
  with the longest part of the path, else a new `50-<section>.json`.
- `remove` deletes the value from every file that has it.
- `edit` opens the merged value in `$VISUAL` or `$EDITOR` and turns the
  difference into `set` and `remove` changes, objects key by key.
- Before writing, the whole merged config is checked: every section
  parser, `check_moved`, and no unknown top-level keys. A change that a
  later file hides, or a file that changed since it was read, is refused.
- Files are written whole with `serde_json::to_string_pretty`. serde_json's
  `preserve_order` keeps the key order of the files.
- `show` masks the values of keys that name secrets, except `${VAR}`
  references.

## Consequences

- Config changes apply without a restart, except for the listed sections.
- `preserve_order` changes the key order of JSON that rho sends, which
  cost one uncached request per session after the update.
- Custom formatting in the JSON files is lost when the CLI writes them.
- Extensions that added profiles or features in `session_start` must do it
  in `configure`.
- Not covered: the web UI, and a new compaction model from the `models`
  rules for a running session (it stays as set up).
