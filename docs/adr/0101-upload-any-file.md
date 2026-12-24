# 101. Upload any file to a session

- Status: Accepted
- Date: 2026-12-24

## Context

The web client could attach only images, which go to the model inside the
prompt. Other files, like a PDF or a log on the phone, had no way into a
session. Sandboxed tools read only granted paths, and grants are lost when a
session is unloaded.

## Decision

- `POST /upload/<name>` with the ACP token streams its body to
  `~/.cache/rho/uploads/<32 random hex digits>/<name>` and answers with the
  path. The upload needs no session, so files can be attached to an earlier
  task (ADR 0099) before its fork exists. Characters in the name other than
  letters, digits, `.`, `_` and `-` become `_`.
- The web client uploads a file as soon as it is attached. With the message it
  sends the paths as text, under "Uploaded files:". This works for queued and
  steered prompts too, which are text only.
- A prompt from the user that names an upload gives its session read access to
  that upload's directory. The path is stored with the session
  (`Context::grant_read_saved`), so it is granted again after a resume, a
  fork, a compaction and a restart.
- PNG, JPEG, GIF and WebP images still go to the model inside the prompt.
  Other image types, like SVG and HEIC, are uploaded.
- Messages show only the name of an upload.

An upload over the WebSocket was rejected: the file would be one base64
message in memory and would hold up all other messages. Telling the model
with a system note was rejected too: the note could not be tied to the message
the file belongs to, and it would be lost if rho restarts before the next
prompt.

## Consequences

- Nothing deletes uploads, as sessions keep their paths. If the cache is
  cleared, the model gets a "not found" error for them.
- rho sets no size limit. A reverse proxy in front may have one.
- A file attached but not sent stays in the cache, and no session can read it.
- Other ACP clients can use the endpoint too: the grant depends only on the
  path in the prompt.
