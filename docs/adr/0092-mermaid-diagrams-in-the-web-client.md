# 92. Mermaid diagrams in the web client

- Status: Accepted
- Date: 2026-12-18

## Context

Agents often answer with diagrams as ```` ```mermaid ```` code blocks. The
web client showed them as code, which is hard to read, most of all on a
phone.

## Decision

The web client draws closed ```` ```mermaid ```` blocks with the `mermaid`
npm package (13.0.0, `latest` as of 2026-12-16). Version 13 draws without a
browser DOM, so the tests run it in jsdom.

- `HighlightCode` (`web/src/app/highlight.ts`), which already highlights
  code blocks in responses and tool cards, draws the diagrams too. It puts a
  `<div class="diagram">` with the SVG before the `<pre>` and hides the
  `<pre>`. Reading aloud removes the diagram and reads the code, as for
  other code blocks.
- mermaid loads with a dynamic `import()` on the first diagram, so the main
  bundle does not grow. Each diagram type is its own lazy chunk.
- A fence that is still streaming has no language class, so it stays code
  until it is closed (as with highlighting).
- SVGs are cached by colour scheme and source, so a streaming message that
  is rebuilt per chunk shows a finished diagram again at once.
- A diagram that mermaid cannot draw stays a code block.
- Colours come from the app's Material tokens (`--mat-sys-*`), so diagrams
  match the app in light and dark mode. mermaid's `base` theme derives its
  colours from a few variables (`primaryColor`, `background`, `lineColor`,
  ...) plus palettes (`cScale`, `git`) and `darkMode`. mermaid needs literal
  colours, so each token is resolved on a probe element when a diagram is
  drawn. Nodes take the container colours, lines and text the surface
  colours. When the `prefers-color-scheme` changes, the diagrams on the page
  are drawn again. mermaid's own `theme: 'auto'` was not used: its colours
  are mermaid's, not the app's.
- Diagrams sit on a `surface` panel, which is also mermaid's `background`,
  so edge labels match it.
- `securityLevel: 'strict'`. The SVG goes into the DOM directly, not through
  Angular's sanitizer, which would strip it.
- The SVG is shrunk to the bubble's width.

## Consequences

- Wide diagrams get small on a phone; there is no zoom or scrolling.
  mermaid's `availableWidth` option (layouts adapt to a width) is not used.
- Diagrams in plan cards and the comment mode stay code: those views do not
  use `HighlightCode`.
- A failed load of mermaid is not retried until the page reloads.
- Diagram types not checked in a browser (ER, state, gantt, journey, xychart
  and others) may use derived colours that fit the app less well.
- `flake.nix` has a new `npmDepsHash`.

## Amendment (2026-12-25): diagrams load nothing

mermaid runs with `securityLevel: 'stricter'`. With `strict`, an image from
the network in a diagram (`A@{ img: "https://..." }`) loaded as soon as the
diagram showed, and its URL could carry data of the session away. `stricter`
also drops the links of a diagram.
