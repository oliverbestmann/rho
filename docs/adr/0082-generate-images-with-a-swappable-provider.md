# 82. Generate images with a swappable provider

- Status: Accepted
- Date: 2026-11-30

## Context

The model could read and show images but not make them. Image APIs differ
between vendors, and each call costs money: with OpenAI's gpt-image models
(Standard tier, as of 2026-11) $5 per 1M text input tokens, $8 per 1M image
input tokens and $30 per 1M output tokens. A call can take up to 2 minutes.

## Decision

- The `ImageGen` extension in `agent/` adds a `GenerateImage` tool. The
  model passes a prompt, the output `path`, up to 4 input image paths, and
  optionally `size`, `quality`, `complexity` and `background`. The file
  extension of `path` sets the format: PNG, JPEG or WebP.
- Input images are read like `ReadImage` (`rho::tools::load_image`:
  sandboxed, 5 MB, type from the magic bytes).
- The tool exists only if `config.d` has an `images` section, because it
  costs money: `{"images": {"provider": "openai"}}`. A broken section or a
  missing key is shown to the user at session start.
- Providers implement the object-safe `ImageProvider` trait, and the
  config's `provider` tag picks one. OpenAI is the first: `model` (default
  `gpt-image-2.6-flare`), `url` (default `https://api.openai.com/v1`) and
  `key` (default `OPENAI_API_KEY`). Without input images it calls
  `/images/generations`, with them `/images/edits` with data URLs.
- `{"provider": "copilot"}` sends the same requests to the GitHub Copilot
  API (`/v1/images/...` on the account's host) with the `rho login
  github-copilot` token and the VS Code headers
  (`rho::copilot::Copilot::post`). Copilot serves only
  `gpt-image-2.5-flare` (as of 2026-11, from VS Code's source) and bills it
  in AI credits at 100 credits per dollar of the OpenAI token prices.
- The tool refuses in a read-only profile before it calls the API. It
  writes the file under the session's sandbox and creates missing parent
  directories. If the write fails, the tool still returns the image, since
  it is paid for.
- The result goes to the model and the user (`ToolOutput.images`), with the
  revised prompt, the token counts and an estimated cost, so the model can
  check the image and try again.

## Consequences

- The Copilot image endpoints are not documented. Generation follows VS
  Code's tests; the edits path is assumed to match OpenAI's.
- Every call is paid without a confirmation. The cost estimate uses fixed
  prices and ignores cached tokens; it is wrong for models with other
  prices.
- One image per call. No masks, streamed partial images, GIF or SVG output,
  or Batch tier.
- The model sees each generated image, which adds image tokens to the
  conversation.
