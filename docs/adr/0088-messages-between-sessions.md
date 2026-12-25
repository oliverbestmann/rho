# 88. Messages between sessions

- Status: Accepted
- Date: 2026-12-14

## Context

Sessions in the daemon work side by side, for example one on a backend and
one on its web client. To hand over a question or a result, the user copied
text from one session into the other. The model had no way to reach
another session.

## Decision

The `SessionMessage` feature adds the tool `SendMessage {session, message,
start_turn = true, expect_reply}`. `expect_reply` is required.

- **Delivery** goes through the hub (`server/acp/message.rs`). `register`
  gives every hub session a weak handle to the agent and the hub. If the
  target is not loaded, the hub opens it without a client, like a session
  of the API, and unloads it after the idle timeout. Outside the daemon the
  tool fails.
- **What the target gets**: its user sees the note "Message from <source
  title>" with the text. Its model gets a system note `<message
  from="<source title>">text</message>`. With `expect_reply` the note adds
  the source's session id and asks for a reply with `SendMessage` and
  `expect_reply` false, so replies do not bounce back and forth. Without
  it the note says that no reply is expected and holds no session id.
- **Turns**: with `start_turn` the target runs a turn for the message now,
  or gets it with the next tool result if a turn runs. Without it, an idle
  target gets the note written into its history and saved at once, so it
  survives an unload or a restart; a busy one gets it with its next tool
  result.
- **Allowed targets**: sessions in the History scope (the same project root
  or project) and sessions the user mentioned as `@<id>` in a prompt of the
  source session. For any other target the user is asked. A session cannot
  message itself. API sessions get the tool only if their preset lists it.

## Consequences

- The `@<id>` mentions are kept in memory, so after a reload the user is
  asked again for a target outside the scope.
- A note-only message waits up to 5 seconds for the target's session lock.
  If a turn holds it longer, the message goes to the inbox and is lost if
  the session unloads before its next turn.
- The target cannot read the source's history; it only gets the message.

## Amendment 1 (2026-12-14): messages look like prompts

The target's user note has its own kind, `NoteType::Message`. ACP sends it
as a text note with `_meta.rho.class = "message"`, and the web client shows
it expanded, on the right like a prompt, on a neutral background with an
outline in the prompt colour. Messages delivered before this change keep
the collapsed card.

## Amendment (2026-12-25): the question shows the message

When the user is asked, the question has the text of the message.
