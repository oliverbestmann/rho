# 73. ShareFile links

- Status: Accepted
- Date: 2026-11-06

## Context

The model makes files the user wants to open: reports, PDFs, build
artifacts. In Zed a link to the local path opens them. The web client runs
in a browser, maybe on another machine, so it needs a link the daemon
serves. A link cannot carry the `Authorization` header, and the token must
not go into URLs.

## Decision

- `ShareFile {path}` opens the file under the session's sandbox and tells
  the model "shared with the user: path (size)". Nothing new is stored: the
  ACP frontend builds the link from the call's `path` (`Shown::Link`), also
  on replay, and adds it as a `resource_link` with a `file://` uri once the
  call succeeded.
- Viewers on the TCP listener (the web client) get the uri rewritten per
  viewer to `/share/<session>/<mac>/<path>`. The mac is HMAC-SHA256 of the
  session id and path, keyed with a hash of the listener's token, cut to
  128 bits. Links stay valid across restarts while the token does.
- `GET /share/...` checks the mac, then opens the file with the open
  session's sandbox (`Context::run_sandboxed`), so grants, features and
  read-only profiles apply at download time. The session must be open in
  the daemon; the web client has it open while it shows the link.
- Responses carry `Content-Security-Policy: sandbox` and `nosniff`: a
  shared HTML file must not run scripts on the web client's origin, where
  the token is stored.

## Consequences

- A link works for anyone who has it, until the token changes, as long as
  the session is open and its sandbox allows the file.
- Following a link after the session was unloaded gives a 404 until it is
  opened again.
- The CSP sandbox can keep some browsers' PDF viewers from rendering.

Code: `rho/src/tools/share_file.rs`, `web_links` in
`rho/src/acp/frontend.rs`, `shared_file` in `rho/src/acp_ws.rs`.

## Amendment (2026-12-28): directories and scripts

An HTML page often needs CSS, scripts and data next to it. Sharing the page
alone broke those links, and the CSP blocked every script.

- `path` can be a directory, `open` names the file the link opens (default
  `index.html`). The mac then signs the directory's path with a `/` at the
  end, and is valid for all files below it. The link looks the same, so
  relative links work and nothing is stored. `verify` tries the parent
  directories of the requested path.
- Hidden files and folders below the directory are refused, and so are
  symlinks that lead out of it or to a hidden file.
- Shared files are served with `sandbox allow-scripts`. The browser gives the
  page an opaque origin, so its scripts cannot read the web client's token.
  They have no `localStorage` or cookies either. `Access-Control-Allow-Origin:
  *` lets the page load modules and fonts and use `fetch`; the mac guards the
  files, not the origin.
- Scripts may use the network, as many reports load a chart library from
  another host. A page can thus send the files shared with it elsewhere. The
  tool description tells the model to share a directory of its own with only
  the needed files.
- File patterns instead of a directory were rejected: the link would have to
  carry them, and a page breaks without a clear error if a pattern misses a
  file.
- A link to a folder below the directory (`guide/`) does not open its
  `index.html`.
