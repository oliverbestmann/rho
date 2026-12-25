# 62. Prompts queue in the daemon

- Status: Accepted
- Date: 2026-10-21

## Context

The web client queued messages typed during a turn in the browser and sent
the next one when a turn ended. A phone drops its WebSocket when the screen
turns off, so the queue stopped there and was lost when the page reloaded.
Zed queues on its own and can remove queued messages; it does not need help
from rho.

A slash command cannot add to a queue: while a turn runs, every
`session/prompt` waits for the session lock.

## Decision

- ACP extension methods: `_rho/queue {sessionId, text}` adds a prompt,
  `_rho/unqueue {sessionId, id}` removes one (an id that is gone is fine,
  it may just have started). Only connections that opened the session may
  use them, like `session/cancel`.
- `_rho/unqueue {..., steer: true}` removes a queued prompt and steers it
  into the running turn, like `_rho/queue {steer: true}` (ADR 0076): the
  model gets it with the next tool results, and viewers see it as a user
  message right away, as on reload. Both happen in one request, so a prompt that started meanwhile is
  not sent twice. The web client has a steer button on each queued message.
- The queue lives in the hub entry of the session (`rho/src/acp/hub.rs`).
  When a turn ends, the next queued prompt starts as a run without a client:
  it is echoed to every viewer as a user message, slash commands work, and
  errors show as a note. Its run is registered before the ended one is
  dropped, so the session stays busy in between. Queuing while idle starts
  the prompt at once.
- A stopped (`session/cancel`) or failed turn holds the queue until a turn
  ends normally, like the web client did, or the last connection drops
  (ADR 0063).
- Every change goes to all viewers as `_meta.rho.queue: [{id, text}]` in a
  `session_info_update`; a viewer that attaches gets it with the busy state.
- A session with a queue stays in memory without viewers. `session/close` by
  the last viewer clears the queue along with cancelling its runs.
- The web client sends to rho's queue while a turn runs and shows rho's
  queue; its own queue is gone.

## Consequences

- Queued messages survive disconnects, but not a daemon restart (in memory
  only). Saving them with the session would also need a way to restart the
  queue when nobody opens the session.
- Zed and other clients keep their own queues, which rho does not see.
- Queued prompts are text only. Files and images are paths in the text
  (ADR 0101).

## Amendment (2026-12-25)

- `/cwd:change`, `/cwd:add` and `/session:join` are refused in the queue:
  they answer the connection that sent them with another session, and a
  queued prompt has no such connection. They also never run at the same time
  as a prompt.
- The web client sends every prompt with `_rho/queue`. rho answers at once
  whether it took the text, so the draft, files, or comments go only then.
  Before, `session/prompt` answered at the end of the turn: a prompt sent over
  a dead connection stayed in the transcript as if sent and was lost. The
  client gets its own message back from rho like every other client. Only
  the three commands above still use `session/prompt`.
- A prompt queued while nothing runs starts at once, also before prompts that
  a stop holds. `_rho/queue {first: true}` puts a prompt before the others and
  starts it even if the turn is stopped; "Request changes" sends its comments
  this way before it answers the question.
- `_rho/unqueue {now: true}` stops the turn and runs the queued prompt next, in
  one request. The web client used to remove it, stop, wait and send it again,
  which could send it twice or lose it.
- The first block of a message has `_meta.rho.start`, so two messages in a
  row are not shown as one.
- When `/cwd:change` or `/session:join` moves a session, the other clients get
  `_meta.rho.reload` and load it again.
- Known limit: if the connection drops after rho took a prompt and before the
  answer arrives, the text stays in the composer although it was sent.
