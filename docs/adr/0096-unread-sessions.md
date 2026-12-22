# 96. Unread sessions

- Status: Accepted
- Date: 2026-12-22

## Context

A turn often ends while the user is in another session, or has the phone in
the pocket. The session list did not show which sessions have something new.

The daemon cannot tell who is watching: the web client stays attached to every
session it opened on a connection, also from another page or a hidden tab.

## Decision

- `sessions.unread` is set when a turn ends, a queued one or one without a
  prompt (a background task's end, a message) included, before the clients
  hear that the turn ended.
- The web client sends `_rho/seen {sessionId}` while an idle session is open
  on a visible page: when it opens, when its turn ends, and when the page
  becomes visible again. That clears the flag for all devices.
- Clients on the Unix socket and stdio (Zed) do not know `_rho/seen`. A turn
  that ends while one of them has the session open does not make it unread.
- `session/list` sends `_meta.rho.unread: true`. The web list shows an own
  icon and a bold title, unless the session runs or waits for an answer. The
  list reloads when a turn ends in a session that the page has opened before.
- Runs of the API and sub agents do not make their session unread: their
  caller reads the result. A fork starts as read.

## Consequences

- A visible page counts as watching, also when nobody looks at the screen or
  another window has the focus.
- A turn cut off by a daemon restart does not make its session unread.
- An open list does not notice turns in sessions this page never opened until
  it is refreshed.
