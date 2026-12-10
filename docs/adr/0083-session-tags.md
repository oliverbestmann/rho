# 83. Session tags

- Status: Accepted
- Date: 2026-12-10

## Context

The web session overview lists every session by time. With many sessions
across projects and topics, finding the ones that belong together means
scrolling or searching by title.

## Decision

- A session has zero or more tags. Its own tags are a sorted JSON array
  under the `tags` key (`store::TAGS_KEY`) of `extension_state`, next to
  the project name. No migration was needed.
- `project:<name>` is a tag while the session belongs to a project (ADR
  0078). It is derived from the project, never stored, so it changes with
  `/project`. `store::tags` returns the own tags plus the project tag,
  sorted.
- `/tag:add <tags>`, `/tag:remove <tags>` and `/tags:list` are rho's own
  slash commands (`rho/src/engine/agent/commands.rs`), so only the user can tag. A
  tag has ASCII letters, digits, `.`, `_`, `-` and `:`, starts with a letter
  or digit, and has at most 64 characters. Both commands refuse `project:`
  tags, and `/tag:remove` refuses a tag the session does not have. A command
  with one bad tag changes nothing.
- `session/list` sends the tags in `_meta.rho.tags`, beside `running`.
- The web overview shows a row of tag chips above the list that scrolls
  sideways. Selected chips filter the list to sessions that have all of
  them. The selection is in the URL (`?tag=a&tag=b`), so it survives opening
  a session and going back. Each row shows its tags after the directory.

## Consequences

- Tags live in the session's database, so the filter only sees sessions
  that `session/list` returns.
- The model cannot tag a session, and the web client cannot edit tags
  except by sending the commands.
- The Ctrl-K quick switch does not match tags.

## Amendment: search field

The overview has a search field above the tag chips; it replaces the
toolbar's search button, and Ctrl-K stays. The search runs in the browser
over what `session/list` returns, not over message contents.

- A session shows when every word of the query is in its title, its cwd or
  one of its tags, ignoring case. Selected chips must match as well. The
  words are plain substrings, not the fuzzy match of Ctrl-K, which matches
  almost anything over this much text.
- The query also filters the chips: a chip shows when it contains one of the
  query words. Selected chips always show, so they can be cleared.
- The query is in the URL as `?q=`, beside `?tag=`.

## Amendment: tags in a table

A session's own tags moved from `extension_state` into their own table, so
tag queries (such as the planned API's `user:` and `api` tags) can use an
index instead of parsing every session's JSON.

- `session_tags (session_id, tag)` has one row per tag, with an index on
  `tag`, and its rows go away with the session. A migration copied the
  existing arrays with `json_each` and removed the `tags` key from
  `extension_state`; `store::TAGS_KEY` is gone.
- `/tag:add` and `/tag:remove` save the session first, because the rows need
  its row, then replace the session's rows. `/fork` copies them.
- `session/list` loads the tags of the listed sessions with one query
  (`Store::tags`). `store::tags(own, state)` still adds `project:<name>`.
