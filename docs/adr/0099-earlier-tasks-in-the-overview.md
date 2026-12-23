# 99. Earlier tasks in the session overview

- Status: Accepted
- Date: 2026-12-23

## Context

A session gets a new title when a new task starts (ADR 0097). The overview
shows only the last title, so earlier tasks cannot be found there. They can be
forked (ADR 0098), but only from inside the session, and each fork makes a new
session even if the user only wants to read.

## Decision

- `session/list` sends the titles before the last one as
  `_meta.rho.earlier: [{seq, title, endedAt}]`. The web client lists them as
  own rows in the overview and in Ctrl-K, sorted by when their last answer
  came.
- A row has the id `<session id>~<seq>`. Session ids are UUIDs, so `~` cannot
  be part of one, and the web client's routes and drafts work with it.
- `session/load` of such an id replays what a fork of the title would know:
  the epoch of its last prompt or answer, and the one before. No agent session
  runs behind it, and nothing is stored.
- With the first message, the web client forks the title with `_rho/fork`,
  sends the message to the fork, and goes there. `_rho/fork` no longer needs
  the session to be open.
- The fork takes the row's place. rho derives that from `forked_from` and
  creation times: a title is left out if a session was forked from it after
  its part ended. The titles a fork copied are left out too, except the one it
  goes on with.
- The fork button in the title pill opens this view and does not fork at once.

## Consequences

- The original session stays as it is, and reading an earlier task leaves no
  unused fork.
- Titles are known only since 2026-12-21. After a `/clear`, the last task
  shows up once the next title is set.
- The model, the profile and slash commands can be chosen only after the
  first message, when there is a session.
- The first message can be expensive: the fork has the whole conversation of
  its epoch, and the provider's cache is likely gone.
- The fork stands for the task also if it later gets another title: the task
  is then an earlier one of the fork.
- Plain ACP clients ignore `earlier`.
