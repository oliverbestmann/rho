# Architecture Decision Records

Decisions behind rho, derived from the code and its history. Format: Michael
Nygard's (Context, Decision, Consequences), plus pointers into the code.

New decisions get the next number. Rather than rewriting an accepted ADR,
add a new one and mark the old one `Superseded by NNNN`.

| # | Decision | Status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-library-and-binary-split.md) | A library crate plus a binary that picks the extensions | Superseded by 0084 |
| [0003](0003-acp-native-no-tui.md) | ACP-native, no TUI; frontends behind a `Frontend` trait | Accepted |
| [0004](0004-pi-as-reference-design.md) | pi is the reference design | Accepted |
| [0005](0005-anthropic-wire-format-as-core-model.md) | Provider-neutral types in the Anthropic wire format | Accepted, amended by 0048 |
| [0006](0006-subscription-oauth-and-request-shaping.md) | Claude subscription OAuth with Claude Code request shaping | Accepted |
| [0007](0007-keep-the-prompt-cache-prefix-stable.md) | Keep the request prefix stable for the prompt cache | Accepted |
| [0008](0008-adaptive-thinking-only.md) | Adaptive thinking only | Accepted |
| [0009](0009-extension-hooks-with-native-async-traits.md) | Extension hooks as native `async fn` traits with object-safe twins | Accepted, amended by 0051, 0053 |
| [0010](0010-context-inbox-steering-and-cooperative-stop.md) | `Context`: message inbox, steering and cooperative stop | Accepted |
| [0011](0011-history-stays-valid-under-cancellation.md) | History stays valid when a run is cancelled or fails | Accepted, amended by 0060 |
| [0012](0012-landlock-sandbox.md) | Deny-by-default Landlock sandbox per session | Accepted |
| [0013](0013-user-approval-fails-closed.md) | Escalations need user approval and fail closed without a UI | Accepted, amended by 0047 |
| [0014](0014-sqlite-session-store.md) | Sessions in SQLite | Accepted, amended by 0041, 0060 |
| [0015](0015-compaction-epochs-and-cache-aware-model.md) | Compaction keeps old messages and picks the model by cache state | Accepted, amended by 0040, 0104 |
| [0016](0016-profiles-via-history-notes.md) | Profiles restrict tools and sandbox, told to the model in the history | Accepted |
| [0017](0017-plan-mode-as-extension.md) | Plan mode is an extension with user approval | Superseded by 0047 |
| [0018](0018-exact-edit-tool.md) | `Edit` does exact replacements, no fuzzy matching | Accepted, amended by 0041 |
| [0019](0019-validate-images-before-history.md) | Validate images before they enter the history | Accepted |
| [0020](0020-web-view-as-extension.md) | Web view as a hook-only extension; loopback or password | Superseded by 0037 |
| [0021](0021-background-tasks.md) | Background tasks in process groups, reported with `trigger_turn` | Accepted |
| [0022](0022-bounded-autonomous-loops.md) | Bound the agent's autonomous loops | Accepted |
| [0023](0023-layered-system-prompt.md) | System prompt assembled from layered files, fixed per session | Accepted, amended by 0025, 0026, 0027, 0029 |
| [0024](0024-go-check-in-the-sandbox.md) | GoCheck runs in the sandbox | Accepted, amended (off by default) |
| [0025](0025-prompt-after-session-start-tool-rules.md) | System prompt built after `session_start`; tools bring their rules | Accepted, amended (Edit instead of scripts, GoDoc removed) |
| [0026](0026-prompt-files-created-empty.md) | `SYSTEM.md` and `APPEND_SYSTEM.md` created empty on startup | Accepted, amended by 0027 |
| [0027](0027-preamble-system-md.md) | `PREAMBLE_SYSTEM.md` replaces only the preamble | Accepted, amended by 0028 |
| [0028](0028-preamble-written-to-disk.md) | `PREAMBLE_SYSTEM.md` created with the built-in preamble | Accepted |
| [0029](0029-project-context-needs-consent.md) | Project context files are read only with the user's consent | Accepted |
| [0030](0030-local-memory-store.md) | Memories stored locally with embeddings in SQLite | Accepted |
| [0031](0031-mcp-over-http.md) | MCP servers over Streamable HTTP, from mcp.json | Accepted, amended by 0052, 0081 |
| [0032](0032-project-history-search.md) | Project history search | Accepted, amended by 0049 |
| [0033](0033-features.md) | Features: switchable bundles of sandbox access and tools | Accepted, amended by 0081, 0090 |
| [0034](0034-secret-redaction.md) | Secrets are masked in two stages with the gitleaks rules | Accepted |
| [0035](0035-redact-command.md) | `/redact` masks a phrase in every store | Accepted, amended by 0053, 0060 |
| [0036](0036-skills.md) | Skills as an extension | Accepted, amended by 0052, 0090 |
| [0037](0037-acp-over-websocket.md) | ACP over WebSocket with a bearer token | Accepted, amended by 0038, 0039 |
| [0038](0038-daemon.md) | One rho daemon, editors connect through `rho acp --daemon` | Accepted, amended by 0039, 0060 |
| [0039](0039-shared-sessions.md) | Open sessions are shared by the connections of one process | Accepted, amended by 0042, 0052, 0060 |
| [0040](0040-models-by-path.md) | Allowed, default and compaction models by path | Accepted, amended by 0049 |
| [0041](0041-edit-diffs-kept-for-replay.md) | Edit diffs are stored for 7 days and replayed | Accepted, amended by 0060 |
| [0042](0042-busy-state-in-rho-meta.md) | Clients learn that a turn runs from `_meta.rho.running` | Accepted |
| [0043](0043-web-client.md) | A web client in `web/`, for the phone | Accepted |
| [0044](0044-tool-call-descriptions.md) | The model titles its tool calls with a `description` argument | Accepted, amended by 0050 |
| [0045](0045-glob-and-grep.md) | `Glob` and `Grep` split like Claude Code's | Accepted |
| [0046](0046-model-sets-session-title.md) | The model sets the session title with `SetSessionTitle` | Accepted |
| [0047](0047-present-plan-with-feedback.md) | `PresentPlan` replaces `ExitPlanMode` and takes feedback | Accepted, amended by 0054 and 0085 |
| [0048](0048-github-copilot-provider.md) | GitHub Copilot as a second provider | Accepted |
| [0049](0049-helpers-use-the-compaction-model.md) | Extension helpers use the session's compaction model | Accepted |
| [0050](0050-tools-describe-their-cards.md) | Tools say how their calls are shown | Accepted |
| [0051](0051-per-session-extension-state.md) | Per-session extension state in the `Context` | Accepted |
| [0052](0052-hold-notices-until-the-session-is-known.md) | Hold a starting session's notices until the client knows it | Accepted, amended by 0060 |
| [0053](0053-commands-in-the-agent-and-a-redact-hook.md) | Slash commands run in the agent; extensions redact through a hook | Accepted |
| [0054](0054-plan-approval-as-permission-request.md) | Plan approval is a permission request on the tool call again | Accepted |
| [0055](0055-streamed-bash-output.md) | Bash output streams into Zed's terminal card | Accepted, amended by 0060 |
| [0056](0056-semantic-search-via-zg.md) | Semantic code search via the zg CLI | Withdrawn |
| [0057](0057-new-sessions-from-the-web.md) | New sessions from the web client, under ~ or /tmp | Accepted |
| [0058](0058-extension-state-saved-with-the-session.md) | Extension state saved with the session | Accepted |
| [0059](0059-notes-in-the-history.md) | System and user notes in the history | Accepted |
| [0060](0060-history-saved-per-block.md) | History saved per block; viewers replay the transcript; runs go on after a restart | Accepted |
| [0061](0061-compact-tool.md) | The model can compact with a Compact tool | Accepted |
| [0062](0062-server-side-prompt-queue.md) | Prompts queue in the daemon | Accepted |
| [0063](0063-idle-sessions-unload-after-30-minutes.md) | Idle sessions unload after 30 minutes | Accepted |
| [0064](0064-reconnects-replay-from-a-cursor.md) | Reconnects replay from a cursor | Accepted |
| [0065](0065-sessions-join-others-through-aliases.md) | Sessions join others through aliases | Accepted |
| [0066](0066-config-from-config-d-merged.md) | Config from config.d, merged | Accepted, amended by 0081, 0091 |
| [0067](0067-built-in-tools-are-extensions.md) | Built-in tools are extensions | Accepted |
| [0068](0068-openai-compatible-api-on-the-daemon.md) | OpenAI-compatible API on the daemon | Accepted |
| [0069](0069-images-shown-only-to-the-user.md) | Images shown only to the user | Accepted |
| [0070](0070-tool-images-load-on-demand.md) | Tool images load on demand | Accepted |
| [0071](0071-discard-tool-outputs.md) | The model can discard old tool outputs | Superseded by 0094 |
| [0072](0072-remote-rho-ollama-api-thinking-store.md) | Remote rho as provider, Ollama API, thinking store | Accepted |
| [0073](0073-share-file-links.md) | ShareFile links | Accepted |
| [0074](0074-transcripts-kept-in-indexeddb.md) | Transcripts kept in IndexedDB, saved transcripts in rho | Accepted |
| [0075](0075-request-log-for-stats.md) | Request log for stats | Accepted |
| [0076](0076-review-comments-on-plans-and-diffs.md) | Review comments on plans and diffs | Accepted |
| [0077](0077-web-search-via-duckduckgo-html.md) | Web search via DuckDuckGo's HTML page | Accepted |
| [0078](0078-projects-with-a-shared-text-and-work-log.md) | Projects with a shared text and a work log | Accepted |
| [0079](0079-change-and-add-session-directories.md) | Commands to change and add session directories | Accepted |
| [0080](0080-system-bars-of-the-installed-web-app.md) | System bars of the installed web app | Accepted |
| [0081](0081-mcp-servers-per-session-project-or-directory.md) | MCP servers per session, project or directory, over HTTP and stdio | Accepted, amended by 0090 |
| [0082](0082-generate-images-with-a-swappable-provider.md) | Generate images with a swappable provider | Accepted |
| [0083](0083-session-tags.md) | Session tags | Accepted |
| [0084](0084-one-application-crate.md) | One application crate | Accepted, amended (plan documents removed) |
| [0085](0085-remove-plan-mode.md) | Remove plan mode, keep `PresentPlan` | Accepted, amended (read-only profile) |
| [0086](0086-request-metrics-to-influxdb.md) | Request metrics to InfluxDB 2 | Accepted |
| [0087](0087-mcp-servers-and-skills-from-features.md) | MCP servers and skills from features | Accepted, amended by 0090 |
| [0088](0088-messages-between-sessions.md) | Messages between sessions | Accepted, amended (messages look like prompts) |
| [0089](0089-api-sessions-for-other-applications.md) | API sessions for other applications | Accepted, amended (preset tag, hidden in the overview, quick switch, @ suggestions and switcher; features, 0090) |
| [0090](0090-features-are-the-only-home-of-mcp-servers-and-skills.md) | Features are the only home of MCP servers and skills | Accepted |
| [0091](0091-config-editable-from-the-cli-and-reloaded-per-turn.md) | Config editable from the CLI, reloaded on the next turn | Accepted |
| [0092](0092-mermaid-diagrams-in-the-web-client.md) | Mermaid diagrams in the web client | Accepted |
| [0093](0093-mobile-conversation-layout.md) | Mobile conversation layout | Accepted, amended by 0095 |
| [0094](0094-remove-the-discard-tool.md) | Remove the `Discard` tool | Accepted |
| [0095](0095-sub-agents.md) | Sub agents | Accepted |
| [0096](0096-unread-sessions.md) | Unread sessions | Accepted |
| [0097](0097-record-where-titles-start.md) | Record where each title starts | Accepted |
| [0098](0098-jump-to-and-fork-titles.md) | Jump to a title and fork the part under it | Accepted |
| [0099](0099-earlier-tasks-in-the-overview.md) | Earlier tasks in the session overview | Accepted |
| [0100](0100-faster-debug-builds.md) | Faster debug builds: mold and line tables | Accepted |
| [0101](0101-upload-any-file.md) | Upload any file to a session | Accepted |
| [0102](0102-new-session-sheet.md) | New session: a sheet and a folder browser | Accepted |
| [0103](0103-read-pdfs-with-poppler.md) | Read PDFs with poppler: text or page images | Accepted |
| [0104](0104-compact-large-histories-in-two-halves.md) | Compact large histories in two halves | Accepted, amends 0015 |
| [0105](0105-incomplete-answers-and-retries.md) | Blocked, cut off and broken answers; retries | Accepted |
| [0106](0106-multiple-provider-accounts.md) | Multiple provider accounts with aliases | Accepted |
