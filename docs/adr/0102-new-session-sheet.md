# 102. New session: a sheet and a folder browser

- Status: Accepted
- Date: 2026-12-25
- Amends: the web client part of [ADR 0057](0057-new-sessions-from-the-web.md)

## Context

Every new session went through the `/new` page: a path field with
autocomplete per level. A session for a quick question needed a path too, and
on a phone, picking a folder meant typing.

## Decision

Option A of the mockups (`docs/mockups/mobile-redesign.html`, notes 68-75):

- "+" in the overview opens a bottom sheet. "Temporary session" starts at once
  in `/tmp`. Below are the last four used folders, where a tap starts a
  session, and a link to the folder browser.
- The recent folders come from the session list, without `/tmp`, hidden
  sessions, and folders the web may not start in. localStorage no longer keeps
  the last directory.
- `/new` is the folder browser. The open folder is in the URL
  (`?at=~/private`), so going back in the browser goes back a folder. Folders
  with sessions in them or below come first, by last use.
- The field filters the open folder by any part of the name. Text that starts
  with `~/` or `/` is a path, and a leading `.` shows hidden folders. The
  button at the bottom names the folder it starts in: the one with exactly the
  typed name, else the open one.
- The filter runs in the web client, so rho is asked once per level.
  `_rho/dirs` therefore sends up to 1000 entries instead of 50.
- Before `session/new`, the client asks `_rho/dirs` for the canonical path. A
  recent folder that no longer exists gives a clear error this way.

## Consequences

- "Temporary" is only the directory: the session stays in the list, rho
  deletes nothing, and all such sessions share `/tmp`.
- In a folder with more than 1000 subfolders, the rest can only be reached by
  typing the whole path.
- The option with everything on one page was rejected: it left room for only
  about five folders.
