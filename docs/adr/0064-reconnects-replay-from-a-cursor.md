# 64. Reconnects replay from a cursor

- Status: Accepted
- Date: 2026-10-26
- Amends: ADR 0060

## Context

The web client loses its socket often, e.g. when a phone sleeps. On every
reconnect it loaded each open session again, and rho replayed the whole
transcript (two epochs, with images and tool output). The client already
had nearly all of it.

## Decision

- Every update the transcript keeps is sent with `_meta.rho.cursor` on its
  `session/update` notification: `{transcript, entry, len}`. `transcript`
  is a random id per `AcpFrontend`, so it changes after a restart or an
  idle unload (ADR 0063). `entry` counts entries from the start, including
  those that a compaction dropped. `len` is how many bytes of a merged text,
  thinking or terminal output entry were sent. It is 0 for other updates.
- The sender of a prompt does not get its echo. It gets an empty
  `session_info_update` with the cursor, so a reload does not send it the
  prompt again.
- `session/load` takes the last cursor as `_meta.rho.since`. If rho still
  has that position, it sends the rest of that entry and the entries after
  it. If not, or if `since` cannot be read, it sends a `session_info_update`
  with `_meta.rho.reset` and then the whole transcript.
- When a viewer gets ready, it always gets the busy state and the queue,
  also when the session is idle and the queue is empty. A client that loads
  again may still show the old values.
- The web client keeps the state of each session it had open when the
  connection drops, as long as the server stays the same. On the next visit
  it loads with `since` and clears its entries on `reset`.

## Consequences

- A reconnect sends only what the client missed. After a restart, an
  unload or a compaction that dropped the cursor's entry, it sends
  everything, as before.
- Each recorded notification carries about 60 bytes more.
- A page reload still loads everything: the cursor lives only in memory.
  (Changed by ADR 0074: the web client keeps it in IndexedDB.)
- `session/resume` and other clients (Zed) are unchanged; they do not send
  `since`.

Code: `rho/src/acp/frontend.rs` (`Cursor`, `Transcript::updates`,
`attach_replayed`, `echo`), `rho/src/acp/load.rs` (`Replay`),
`web/src/app/acp.ts`, `web/src/app/session/session-state.ts`.

## Amendment (2026-12-25): dead connections and refused tokens

- A phone that slept can hold a connection that is dead without knowing it.
  When the page is shown, the network comes back, or the user sends something,
  the web client sends a small request. Without an answer in 5 s it closes
  the connection and connects again.
- Browsers do not say why a WebSocket failed. After a failed attempt the
  client requests the page with its token; rho answers 401 if the token is
  wrong. The client then shows its connect page and stops trying.
- The web client gets its own prompts back like every other client, as it
  sends them through the queue (ADR 0062). Only prompts sent with
  `session/prompt` still get the empty update.
