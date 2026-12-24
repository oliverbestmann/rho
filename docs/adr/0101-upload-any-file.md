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
- The web client uploads a file, images too, as soon as it is attached. With the message it
  sends the paths as text, under "Uploaded files:". This works for queued and
  steered prompts too, which are text only.
- A prompt from the user that names an upload gives its session read access to
  that upload's directory. The path is stored with the session
  (`Context::grant_read_saved`), so it is granted again after a resume, a
  fork, a compaction and a restart.
- rho adds the PNG, JPEG, GIF and WebP images among the named uploads to the
  prompt, scaled like all images (ADR 0019), so the model sees them directly.
  It also has the path, to edit the image or to look at it again after a
  compaction; for that, `ReadImage` takes files of up to 20 MB, as photos are
  often over the API's 5 MB. An image that cannot be read or is still too
  large after scaling does not fail the prompt: the model has its path. A
  slash command gets only the text.
- rho sends these images to every viewer, the sender of the prompt too, as
  user message chunks after the text.
- A steered message is stored as user text, not as a system note, so a replay
  shows it with its images.
- Messages show only the name of an upload.

An upload over the WebSocket was rejected: the file would be one base64
message in memory and would hold up all other messages. Telling the model
with a system note was rejected too: the note could not be tied to the message
the file belongs to, and it would be lost if rho restarts before the next
prompt.

At first the web client sent images inside the prompt and uploaded only other
files. That was two code paths, images could not be queued, and the model had
no path for them. Clients like Zed still send images inside the prompt.

## Consequences

- Nothing deletes uploads, as sessions keep their paths. If the cache is
  cleared, the model gets a "not found" error for them.
- rho sets no size limit. A reverse proxy in front may have one.
- An uploaded image is stored twice: the file, and the scaled image in the
  session.
- A new prompt that quotes the path of an earlier image sends the image again.
- A file attached but not sent stays in the cache, and no session can read it.
- Other ACP clients can use the endpoint too: the grant depends only on the
  path in the prompt.
