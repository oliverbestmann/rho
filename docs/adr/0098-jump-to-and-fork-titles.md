# 98. Jump to a title and fork the part under it

- Status: Accepted
- Date: 2026-12-23

## Context

ADR 0097 records where each title of a session starts. The user wants to go
back to an earlier task: read it, or continue it from where it ended. The
mockups are in `docs/mockups/mobile-redesign.html` (notes 57-67); options B
and C were chosen.

## Decision

- The part under a title goes from its start to the start of the next title.
- `_rho/titles {sessionId}` returns the titles with `seq`, start time, number
  of prompts, and the id of a `SetSessionTitle` call of the turn. With that id
  the web client finds the turn in its transcript. Only the previous and the
  current epoch are in there, so older titles have no place to jump to.
- The web client shows a line with the title above the prompt that led to it.
  While the user is scrolled up, a pill at the top names the title in view. A
  tap opens the list of all titles: a row jumps to its line, its button opens
  the part (since ADR 0099; before, it forked at once).
- `_rho/fork {sessionId, seq}` copies the session up to the last prompt or
  answer before the next title, and the client opens the copy. A compaction or
  `/clear` after it is left out (notes and tool results do not count): the fork gets the whole conversation of its
  epoch, not the summary, at the price of a fuller context. This also holds
  for the last title, and for `/fork` if nothing was said since a compaction.
  After a `/clear`, `/fork` still copies the empty conversation.
- The fork keeps the title. Usage and cost are summed from the recorded
  requests up to that prompt or answer. The user sees "Forked here", and the model gets
  a note that files are not reset.
- The part under the last title has no end while a turn runs, so rho refuses
  to fork it then. Other parts can be forked at any time.
- `sessions.forked_from` holds the original, also for `/fork`. `session/list`
  sends it as `_meta.rho.forkedFrom`, and the title bar links to it.

## Consequences

- The fork has the current model, profile, features and project, not those of
  the time.
- If a task was steered into a running turn, the line is above the steered
  message, but the part before it ends where that turn started.
- Plain ACP clients have only `/fork`.
