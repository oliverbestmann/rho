# 85. Remove plan mode, keep `PresentPlan`

- Status: Accepted
- Date: 2026-12-11
- Amends: [0047](0047-present-plan-with-feedback.md)

## Context

The read-only `plan` profile and the `EnterPlanMode` tool (ADRs 0017 and
0047) are not used. They still cost something in every session: one more
tool in every request, a profile selector in the clients, and a model that
may switch to plan mode on its own. `PresentPlan` and the web plan comments
(ADR 0076) are used, in the `write` profile.

## Decision

Remove the `plan` profile and `EnterPlanMode`. `PresentPlan` stays, with
its approval on the tool call (ADR 0054), in `features/plan.rs` as the
`Plans` extension. An approved plan no longer switches profiles.

Profiles stay: API sessions use their own `api` profile, and extensions
can still add profiles. With one profile, ACP clients get no profile
selector.

## Consequences

- A stored session in the `plan` profile loads in `write` and shows the
  "Profile unavailable" notice once.
- `ToolKind::SwitchMode` is now used only by `PresentPlan`, which keeps
  its icon in the web client.
