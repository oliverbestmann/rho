# 103. Read PDFs with poppler: text or page images

- Status: Accepted
- Date: 2026-12-25

## Context

`Read` fails on a PDF because it is not UTF-8, and users can upload PDFs (ADR
0101). Anthropic and OpenAI accept PDFs directly, but Anthropic then counts text
and an image for every page, the file goes along with every request, and a switch
to a provider without PDF support could break the session.

## Decision

- The built-in tool `ReadPdf` converts pages locally. `as` is `text` (default),
  `image` or `overview`; `pages` is a list like `1-3,7` or `5-`.
- It is its own tool, as `Read` and `ReadImage` would otherwise get options
  that only make sense for PDFs.
- It runs poppler's command line tools in the session's sandbox. This is a new
  runtime dependency (about 160 MB with its closure, GPL, used only as separate
  processes). The Nix package compiles in its store path (`RHO_POPPLER`), so the
  Docker image contains it too; other builds look in `PATH`.
- Every page gets a line of facts: `Page 3: 40 words, 1 image (935x1210), 12
  drawings`. A yes/no "has images" would be wrong too often: `pdfimages` misses
  charts drawn as vectors, and the number of drawn paths (counted in the SVG of
  `pdftocairo`) includes table borders and backgrounds. The model decides.
- If the drawings cannot be counted, the text is still returned.
- `resolution` has names, as the model does not know the page size. They set the
  long side: 812, 1204 or 2184 px, for a US Letter page about 700, 1,500 or 4,800
  tokens on Claude.
- `high` is above the 1568 px that rho scales images to. Claude 4.7 and later
  keep up to 2576 px. `ToolOutput::large_images` allows that for one result, so
  screenshots do not get more expensive. Images in a loaded history are only
  scaled down above 2576 px, else a resume would change them and miss the prompt cache.
- Text stops at 50 KB and names the page to continue with. A call returns at
  most 10 page images, and a poppler process may take 60 s.

## Consequences

- Scans have no text; the model has to look at them as images.
- PDFs that need a password fail with poppler's error.
- `pdftotext -layout` keeps table columns apart, but prints the columns of a
  two-column page side by side.

Code: `rho/src/engine/tools/read_pdf.rs`, `ImageSource::fit_to` in
`crates/provider/src/lib.rs`, `ToolOutput::fit_images` in
`rho/src/engine/extension.rs`.
