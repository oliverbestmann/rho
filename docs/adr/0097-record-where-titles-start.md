# 97. Record where each title starts

- Status: Accepted
- Date: 2026-12-23

## Context

One session often covers several tasks. The model sets a new title when a
task does not fit the old one (ADR 0046), and the old title is lost. Later the
user should be able to continue an earlier task: pick its title and fork the
session from right before the turn that set it.

`items.seq` grows over the whole session, and compaction and `/clear` keep the
old items, so a `seq` is a lasting position in a session.

## Decision

- Table `session_titles (session_id, seq, title)` has a row for each title the
  model set with `SetSessionTitle`, if it differs from the current one. `seq`
  is that of the first block of the turn. If a turn sets several titles, the
  last one counts.
- `Agent::run_prompt` keeps the `seq` of the turn's first block in the
  session's stored values (`rho.turn_start`). A turn that goes on after a
  restart has no new input and keeps its start.
- Epoch and time are not in the table: the item with that `seq` has them.
- `/fork` copies the rows, as the copied items keep their `seq`. `/redact`
  masks their titles.
- A migration adds the rows for titles set from 2026-12-21 on. It takes the
  title from the stored result of each `SetSessionTitle` call. The start is the
  last prompt before the call, or the first system note after the last turn
  report if the turn had no prompt.
- Titles set by others are not recorded: `/clear`, `/fork`, the API, sub agents
  and `SendMessage`. No turn of the model led to them.

## Consequences

- Nothing reads the table yet. A fork from a title needs to copy the items
  with a smaller `seq` and take the epoch of the item at `seq`.
- A new task steered into a running turn gets the start of that turn, not the
  position of the steering message.
- Titles set before 2026-12-21 have no row.
- If the row cannot be saved, the title is still set and the daemon logs it.
