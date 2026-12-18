# Mobile redesign of the web client: work plan

This plan covers the redesign of the session view in `web/` that gives the
conversation more room on a phone. The design is in
[mockups/mobile-redesign.html](mockups/mobile-redesign.html) (numbers in
brackets refer to its notes), the decisions are in
[ADR 0093](adr/0093-mobile-conversation-layout.md). Delete this file when
every step is done.

Each step is one commit. Each step is checked in headless Chromium against
the mock backend at a phone size (412 × 915) in light and dark mode, and with
the web checks (prettier, tsc, `ng test`).

## Steps

1. **Mock backend for development.** An in-memory ACP agent in
   `web/src/app/dev/`, swapped in only by the `development` build
   configuration. Opening the app with `?mock` connects to it. It serves
   sessions that show every part of the design: a finished turn with steps
   and a diagram, a turn that runs on each prompt (thinking, tools, terminal
   output, answer), the queue, a plan approval, a question form and the
   session settings.
2. **Answer without a bubble (2).** Agent text runs full width; copy, comment
   and read aloud sit in a row under it. Double tap and double click no
   longer open comment mode.
3. **Grouped steps (1, 4).** The tool calls and thinking between two messages
   collapse into one row, "N steps · last step". Opened, they form one list
   with a timeline; a tap on a step shows its output in place.
4. **Live thinking (9, 10).** While a turn runs, its row shows the last five
   lines of the current thinking, or the last output lines of the running
   tool.
5. **Composer (6, 27, 28).** Attach image on the left instead of the menu.
   While a turn runs: stop, and a queue button once there is text, which
   hides attach. The queue list sits above the field.
6. **Settings sheet (24-26).** The summary under the title ("Opus 5.5 · high
   · write") opens a bottom sheet: models, thinking as a segmented button,
   profiles as tiles.
7. **Comment mode (11-14, 19).** Tap a block to comment; commented blocks are
   tinted, comments hang under them as bubbles, clearing a comment deletes
   it. Cancel and Send take the composer's place. Diagrams show drawn.
8. **Plan approval (19, 22).** The plan reads like an answer under a small
   header; Request changes and Approve take the composer's place.
9. **Questions (15-18).** Questions in the feed without a card: option tiles,
   a dashed "Own answer or a note" row, Decline and Submit in the composer's
   place.
10. **Keyboard open (5).** The title bar hides while the keyboard is open; a
    small title pill at the top closes the keyboard on tap.
11. **Full-screen diagrams (7).** A tap on a diagram opens it full screen
    with pinch zoom, drag, zoom buttons, copy source and rotate.
12. **Step durations and turn usage from rho.** rho sends how long each step
    took and the tokens and cost of each turn, shown in the timeline and
    under the answer.
