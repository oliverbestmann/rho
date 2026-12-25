# 104. Compact large histories in two halves

- Status: Accepted, amends 0015
- Date: 2026-12-25

## Context

A compaction sends the whole history plus instructions in one request. When the
context is almost full, that request does not fit into the model's context
window any more. The session is then stuck: it can neither go on nor be
compacted.

## Decision

- Above 95% of the context window, the history is summarized in two requests.
  The first gets the first half. The second gets that summary in place of the
  first half, then the second half, and writes the summary that stays. So there
  is still one summary in the usual format, not two joined ones.
- For the session's model, the use is the last request's prompt and output
  tokens. For the cheaper compaction model it is the length of the text at four
  characters per token, against that model's own window.
- The recorded use can be too low, for example after a large tool result. If the
  provider rejects the single request as too large, rho repeats it in two halves.
  Provider errors are plain text, so rho looks for the known wordings
  (`too_large`). Any other error ends the compaction.
- The cut is before the assistant message closest to the middle by size. Tool
  calls stay with their results that way, which the providers require. An image
  counts as 6000 characters, not as its base64 data.
- Focus and verbatim notes go into both requests. The "Compacted" notice says
  "in two halves" and shows the usage of both.

## Consequences

- If a half is still too large, the compaction fails with the provider's error
  and the history stays as it is. There are never more than two parts.
- The second request does not read the history from the prompt cache, as its
  messages start with the summary. It pays the full price for its half.
- If the second request fails, the first one is still counted and paid.

Code: `summarize_halves`, `middle` and `too_large` in `rho/src/engine/compact.rs`.
