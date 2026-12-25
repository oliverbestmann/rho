# 93. Mobile conversation layout

- Status: Accepted
- Date: 2026-12-18

## Context

On a phone, the session view left little room for the conversation. Each
tool call was a 44 px card with a 16 px gap, so a turn with 14 steps took
840 px. Answers sat in a tinted bubble with a column of buttons, which left
348 of 412 px for the text. Questions, plan approvals and comment mode were
bordered cards with their buttons at the end, often off screen.

The design was worked out as static mockups, kept in
`docs/mockups/mobile-redesign.html`, and agreed on step by step.

## Decision

- **Steps are grouped.** The tool calls and thinking between two messages
  show as one group with a header row: stacked icons, "N steps" and, while
  closed, the last step's title. A group starts open, showing its steps but
  not their output; a tap on the header closes it to the 40 px row. The
  list and each output slide open and closed (`animate.enter` and
  `animate.leave`), except with reduced motion. The group's width
  follows in step with `Element.animate`, from the old to the new pixel
  width; a CSS transition to `fit-content` started from the open
  summary's width and jumped. Taps show no blue tap highlight. The
  steps form one list with a timeline line and each step's
  duration; a tap on a step shows its output in place, in the same dark
  panel as the live tail, with no band on the row and no second box around
  code. ShowImage and
  ShareFile stay outside the group, since they are there to be seen.
  ShareFile stays an open card. A finished ShowImage call has no card:
  each image hugs its width with a thin outline and rounded corners, and
  the call's title stands under it as a small grey caption with an image
  icon (mockup option B; option A had no caption, option C put the title
  on the image). A tap opens the image in the full-screen diagram viewer,
  titled with the caption and without the source buttons. The image sends
  the same `diagram` event as a diagram, with an SVG around the image that
  it builds with DOM calls, so the viewer's `innerHTML` gets only escaped
  attributes. A running or failed call keeps the card.
- **Answers have no bubble.** Agent text runs the full width. Copy, comment
  and read aloud sit in a row under the answer, with the turn's tokens and
  cost on the right. Responses under 400 characters or of a single
  paragraph (no blank line) get no buttons, only the usage if they end a
  turn. Comment mode opens only from that button; double tap and double
  click were dropped.
- **Live thinking.** While a turn runs and the model thinks, its steps row
  shows the current thinking in a small panel that grows with the text up
  to ten lines; after that the older lines fade out at the top. The panel
  stays under the last row for the whole turn (mockup note 48, chosen over
  notes 49 and 50): when a tool starts, it keeps the last thought, dimmed
  and labelled "Last thought", and the next thought replaces it. It does
  not shrink during the turn, so the feed only moves when a row is added.
  A running tool opens no panel of its own; a tap on the step shows its
  output. The panel slides closed when the answer starts. A pulsing dot
  replaces the "Working…" line. The closed row shows the running
  step's title and its seconds so far ("Thinking · 9 s"), counted each
  second in the browser.
- **Settings in a sheet.** The line under the title shows the project
  with a folder icon (else the last part of the directory), then the model
  ("rho · Opus 5.5"). The project gives way first, so the model always
  shows whole; thinking level and profile only show in the sheet. The user
  wanted the project visible and chose this over a line of its own above
  the title (76 px title bar) and over the project in place of the model.
  The line opens a bottom sheet with the models, thinking as a segmented
  button and the profiles as tiles. The panel under the title is gone.
  The short model list holds the current model and the last ones picked in
  this browser (kept in localStorage); "All N models" opens the full list
  in place, without a search. A tap on the scrim closes the sheet, and so
  does dragging its top (handle, title and folder) down by a quarter of its
  height or a flick; a shorter drag springs back. The drag moves the sheet
  with the CSS `translate` property, which Material's `transform`
  animations leave alone, so the close animation goes on from there.
- **Composer.** Attach files is the left button. While a turn runs, stop
  shows; once there is text, a queue button joins it and attach hides, so
  the field keeps its width. Attached files sit in one row above the field
  that scrolls sideways, so many of them leave room for the conversation.
  Queued messages sit in a list above the field; each
  keeps its three actions (steer into the turn, stop and send now, remove).
  The footer has the page's surface colour with a line on top, and the field
  the container colour.
- **Actions take the composer's place.** In comment mode, during a plan
  approval and while questions wait, their buttons (Cancel and Send,
  Request changes and Approve, Decline and Submit) replace the composer, so
  they are in reach of the thumb while the content scrolls. A component
  hands its buttons to the session footer as a template (`FooterActions`);
  the newest claim shows. Only one answer is in comment mode at a time:
  opening it on another answer closes the first, keeping its drafts.
- **Comments as bubbles.** Answers and plans use one comment mode: a hint
  line, no markers, a tap selects a block, a commented block is tinted and
  its comment hangs under it as a bubble. The selected block shows the
  field as a bubble; a tap outside, Escape or Ctrl+Enter closes it, and
  there are no Delete or Done buttons. Clearing the field deletes a
  comment. Drafts stay when the mode closes, as before. Diagrams show drawn
  in comment mode and plans.
- **Plans read like answers.** A plan for approval has no card: a small
  header ("Plan · waiting for your approval") stands above it, and its
  headings are 18 px. In the footer, Request changes rejects the plan, with
  the comments if there are any; Approve sends the comments along, as
  before.
- **Questions in the feed.** All questions stay open at once, in the
  conversation, without a card: options are tiles, the own answer is a
  dashed row that opens a field. rho's choice field `q<i>` and its text
  field `q<i>_text` form one question; the first paragraph of the choice's
  description is its label, and a "(Recommended)" suffix becomes a small
  label. Numbered chips in the header show which questions are answered and
  scroll to them. Submit stays disabled, showing "k of n", until every
  question has a pick or own text. Fields of other forms (text, number,
  yes/no) keep the Material form fields below the questions.
- **Keyboard.** While the keyboard is open, the title bar hides; a small
  pill with the title stays at the top; a tap on it closes the keyboard.
  The client has no direct signal for the keyboard: it counts it as open
  when a text field has focus, the pointer is coarse (a touch screen) and
  the window is less than 75% of the screen's height, which works because
  the viewport resizes with the keyboard (`interactive-widget`).
- **Full-screen diagrams.** A button on each drawn diagram, or a tap on a
  diagram in an answer outside comment mode, opens it full screen in a
  Material dialog. It starts fitted and zooms with two fingers, the mouse
  wheel or buttons; a drag moves it. Rotate turns it a quarter, so a wide
  flowchart gets the phone's height without turning the phone. The source
  can be shown and copied. Comment closes the view and opens the comment on
  the diagram's block, in answers and plans. The button sends a `diagram`
  DOM event, because the diagrams are drawn outside Angular. Tables and code
  blocks do not open full screen.
- **Times and usage from rho.** Before a live tool call, the end of a
  call, and the first chunk of a text or thinking block, rho sends a
  `session_info_update` with `_meta.rho.at` (ms since the Unix epoch) that
  dates the next update. These marks go into the transcript, so a reload
  keeps the times. A step lasts until its call ends or, for thinking, until
  the next step or message starts; the opened group shows the total. A
  finished step that took under 2 s shows no time, so the slow ones stand
  out among many quick reads and searches. History
  rebuilt from the store has no times, and its steps show none. The turn's
  `Turn: …` notice carries `_meta.rho.turn` next to `notice: true` (`requests`, `prompt` with the
  cached tokens, `output`, `cost`); the client shows it under the turn's
  answer ("12.4k tokens · $0.21") instead of as a step, or as a step when
  the turn has no answer.
- **Session events.** rho marks its Info notices and progress cards ("Session
  idle", "Compacted", "Context over 50%", an MCP server that did not start)
  with `_meta.rho.notice: true`. Between messages the client shows a notice
  as a thin centred line between two hairlines: an icon, the title and its
  text on one line, the whole text after a tap. A failed notice uses the
  error colour. A notice that arrives after a step joins that step group, so
  the group is not cut in two, and shows its own icon instead of the
  wrench. The client picks the icon from the title, because rho's
  `ctx.notify` callers only send a title and text; unknown titles get
  `info`. A notice right after a turn that ended without an answer joins
  that turn's group.
- **Interrupted turns.** Notices that end a turn early also carry
  `_meta.rho.ends`: "Interrupted by the user" (the stop button), "Run
  stopped" (an extension stopped the run) and "rho stopped during this
  turn". They always show as a line after the group, so they are visible
  while the group is closed. rho knows it stopped during a turn from a
  stored session value `rho.running`: `Agent::run` sets it before the turn
  and clears it after, and the stop button's path clears it too. The turn's
  first save writes it with the prompt. A load that still finds it adds the
  notice; its text says whether the open tool call runs again or was ended.
  While such a line is the last item and nothing runs, a Continue button
  under it sends "Continue." as a prompt. A turn that rho stopped before
  its first save gets no notice; its prompt was not saved either.
- **Background tasks.** While `BackgroundTask` commands run, a small tab
  sits on the composer's top line ("2 background tasks", no spinner: the text is enough).
  It stays visible while typing. A tap opens a box between the tab and the
  composer, like the queue box, with each task's title (the call's
  description, else the command), its last output line, its running time
  and a stop button; a second tap closes it. It pushes the feed up instead
  of covering it. The keyboard opening closes it, because with the queue
  box the feed would keep about 200 px; a tap opens it again. rho sends the list as
  `_meta.rho.tasks` on every change and on load, outside the transcript,
  like the queue: tasks end when rho stops, so saved transcripts keep no
  stale list. The last output lines change too often to push, so the open
  box asks `_rho/tasks` every 2 seconds. `_rho/task/cancel` stops a task; the
  model learns of it with its next step. The user chose the tab over a
  title bar icon with a count and a "2 tasks" note in the summary line
  (mockup options A and B). A popup menu at the tab was not nice; the user
  chose the box over a temporary card at the end of the feed (options E
  and D).
- **Body text stays at 16 px.** 14 px may become an option later.
- **Mock backend.** The `development` build swaps in an in-memory ACP agent
  (`web/src/app/dev/`) that `?mock` connects to, so the views can be
  checked in a browser without a daemon. Production builds do not contain
  it.

## Consequences

- rho sends a time mark before each live step, so transcripts grow by one
  small update per step. Clients that do not read `_meta.rho` get a
  `session_info_update` without fields for each step.
- The design is mobile-first; on a desktop the same layout is centred at
  900 px as before.

## Amendment (2026-12-19): sub agents

ADR 0095 adds sub agents. A running `Agent` step shows the child's last
three steps under its row, with an Open link to the child session
(mockup note 52, option B). A finished one shows the answer as markdown,
then its steps, cost and the Open link. The web reads the session id,
steps and cost from the first line of the result, so the footer also
works after a reload. Background agents are rows in the background tasks
box that link to their session. The child session names its parent above
the title ("Agent of ...") and shows the brief as a message from the
parent.

## Amendment (2026-12-25): Back closes the sheet

The browser's Back (on Android the back gesture) closes an open sheet or
full screen view and stays on the page. Material closes them on Back by
itself, but the router leaves the page for the same event. So they open
with `closeOnNavigation: false`, and the guard `closeFirst` closes them
and refuses that navigation. If the page is the first entry of the
history, Back still leaves the app.

## Amendment (2026-12-25): keyboard and screen readers

A plan's paragraphs are tab stops, and Enter comments on one. The lines of
a diff are not, as there can be thousands: the file's code is one tab
stop, arrow keys move between its lines, and Enter comments. A hidden
status line says "Question waiting" or "Approval waiting". Small buttons
keep their size, but take taps around them. The icon font is served by
rho like the text fonts (`scripts/fonts.sh`), so the page loads nothing
from Google and its content security policy names no other host.
