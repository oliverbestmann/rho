# 76. Review comments on plans and diffs

- Status: Accepted
- Date: 2026-11-08

## Context

The user wants to comment on parts of a presented plan, and to review a
diff (for example a pull request before it is pushed) with line comments,
like on GitHub. Both have to work on a phone. ACP has no way to send
comments with a permission answer.

## Decision

- Comments go back as the user's next prompt. The web client answers the
  pending permission request with its reject option and sends one markdown
  message that quotes each commented block or line with its comment. It
  queues the message first, to run next (ADR 0062), so a lost connection
  loses neither.
- Approve with comments: the client first sends them with
  `_rho/queue {steer: true}`, then approves. The daemon shows them as a
  user message (a "Comment" note at first) and puts them into the
  session's inbox (`Context::send`),
  so the model gets them with the approved call's result, before it starts
  on the work.
- Plans: the web client renders the plan of a `PresentPlan` call block by
  block (paragraphs, headings, list items). Each item of a nested list is a
  block of its own, indented by its depth; its parent item keeps only its own
  text. Tapping a block opens a comment box under it.
- Diffs: the new tool `PresentDiff {path}` (agent crate, `review.rs`) takes
  a file with a unified diff, so a large diff does not pass through the
  model. Its `tool_call` hook checks that the sandbox can read the file,
  then asks "Approve" / "Request changes" on the call, as `PresentPlan`
  does (ADR 0054). Requesting changes blocks the call and stops the run.
- The ACP frontend links the diff file on the call from its start
  (`Shown::Review`), also when the call fails, the same way as ShareFile
  links (ADR 0073). The web client fetches it through the signed `/share/`
  link and shows it on its own page, `session/:id/review/:callId`, with
  syntax highlighting and line comments.
- Responses (2026-12-10): an agent bubble's comment button shows its text
  block by block, like a plan. "Send comments" sends them as one prompt
  ("Comments on your response:" with each block quoted), queued in rho
  while a turn runs. Drafts are keyed by session and a hash of the text,
  because entries have no stable id; a finished response does not change.

## Consequences

- Zed shows the link to the diff file and the two answers, without
  comments.
- The review page needs the session open in the daemon and the diff file
  to still exist. Old reviews may no longer load.
- The web client keeps comment drafts in localStorage per tool call, and
  per response text. Two identical responses in a session share drafts.
- Answers to a form are kept the same way until they are sent, per session
  and by the questions, as a form gets a new id after a reconnect.

Code: `agent/src/review.rs`, `rho/src/acp/update.rs`,
`web/src/app/review/`, `web/src/app/session/plan-comments.ts`,
`web/src/app/session/agent-message.ts`.

## Amendment (2026-12-25): the review page offline, and answers from the card

- While the connection is down, the review page keeps its files, "Viewed" marks
  and scroll position. Its buttons come back when the session is loaded again.
- While comments are written on the review page, the card in the session offers
  only "Open review (n comments)". An answer from the card would leave them out.
- A file with more than 2,000 changed and context lines starts closed. Above
  5,000 lines it shows without syntax colours.
- Combined diffs of merges (`diff --cc`) are shown. A line's old number is the
  one in the first parent that has it.
