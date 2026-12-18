# 94. Remove the `Discard` tool

- Status: Accepted
- Date: 2026-12-18
- Supersedes: [0071](0071-discard-tool-outputs.md)

## Context

`Discard` (ADR 0071) let the model drop old tool outputs from later
requests. A count over `sessions.db` on 2026-12-18 found 393 calls in 23
sessions:

- 179 used `now` and broke the prompt cache. The provider then writes
  everything after the first discarded output again at 1.25x the input
  price. For the median output (about 2 kB) that costs more than reading
  it from the cache at 0.1x for hundreds of requests.
- 214 waited for the cache to expire. By an estimate from reply times,
  151 of them applied a median of 23 minutes later, and 63 never applied
  before the next compaction.

The savings are small, and context room is already handled by compaction.
The tool costs a tool definition in every request, an `[output N, size]`
label on every tool result, and the model's calls and thinking about what
to discard.

## Decision

Remove the `Discards` extension, its tool and the labels. The hint in the
context size note (ADR 0061) says "compact" instead of "compact or
discard".

## Consequences

- The first request of each session after the update has a cold cache,
  because the labels are gone.
- Outputs discarded earlier come back into the requests. Their ids stay as
  an unused `discard.ids` entry in the session's stored extension state.
