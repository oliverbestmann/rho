# 105. Blocked, cut off and broken answers; retries

- Status: Accepted
- Date: 2026-12-25

## Context

rho took every end of an answer as a normal one. An answer stopped by the
provider's safety filter or by the token limit looked complete, a connection
that closed early lost the rest without an error, and a busy server failed
the turn at once.

## Decision

- An answer needs the provider's end event. A stream that ends without it
  is an error.
- `StopReason::Refusal` (a safety filter): the partial answer and its tool
  calls are dropped, the turn ends with ACP's `refusal`, and a notice gives
  the reason. The prompt stays in the history, although it can block the
  next answers too: the user may want to switch the model and go on, or
  fork from an earlier title.
- `StopReason::MaxTokens`: the answer is kept with a notice. A tool call it
  ended in is left out. Anthropic rejects a message that ends with thinking,
  so those blocks are left out of the request.
- `provider::http::send` repeats a request up to 4 times after 1, 2, 4 and
  8 seconds, or as `retry-after` asks, on connection errors and the statuses
  408, 409, 429 and 5xx, unless `x-should-retry` says otherwise. A
  `retry-after` above 60 seconds is a used up limit, so the error comes at
  once.
- Once the answer has started, nothing is repeated: the user has seen
  parts of it, and the next request would bill it again.
- Timeouts: 20 seconds to connect, 10 minutes between two reads.
- `StatusError` carries the status of a rejected request. The API for models
  (ADR 0068) passes 400, 413 and 429 on; the others become 502, since a 401
  or 403 is about rho's own login. A stream starts with the first event of
  the answer, so that errors before it can still set the status.

## Consequences

- A turn can wait up to 4 minutes for a busy server. Only the daemon's log
  shows the retries.
- A connection that breaks during an answer still fails the turn.
- Refusals and the token limit were tested with scripted answers, not with
  a real model.
