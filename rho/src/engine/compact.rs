//! Replaces a session's history with a summary (pi's compaction prompts).
//!
//! If the prompt cache is probably still warm, the session model summarizes
//! from the cached prefix (same system, tools, thinking and history), so the
//! history costs cache-read prices. Otherwise everything would be re-read at
//! full price anyway, so a cheaper model gets the conversation as text
//! without tool outputs.
//!
//! A history too large for one request is summarized in two halves (ADR 0104).

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use futures::StreamExt;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::agent::{Agent, AgentEvent, Session, count, push_user};
use crate::engine::extension::{Context, ToolOutput};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{
    Content, Event, Message, ModelSpec, NoteType, Request, Role, StopReason, Thinking, ToolName,
    ToolSpec, Usage,
};

pub const COMPACT: ToolName = ToolName::from_static("Compact");

#[derive(Deserialize, JsonSchema)]
struct CompactInput {
    /// what the summary should keep in detail, optional
    #[serde(default)]
    focus: String,
    /// text appended unchanged to the summary, optional. Use it to make sure important information (exact paths, commands, values, open questions) stays as is instead of being summarized
    #[serde(default)]
    verbatim: String,
}

/// Lets the model compact the history like `/compact`. The agent loop does
/// it once the response's tool calls are done.
pub struct Compact;

impl Tool for Compact {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: COMPACT,
            description: "Replace the conversation so far with a summary, to free up context. Use it only if you are certain you do not need the earlier content anymore, or if the user asked you to compact. Does nothing while less than 10% of the context is used. A separate summarizer writes the summary; text in `verbatim` is appended to it unchanged, so use it to ensure important information stays as is.".into(),
            input_schema: input_schema::<CompactInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: CompactInput = parse(input)?;
        let info = ctx.session_info();
        if info.context_used() * 10 < info.context_window {
            let percent = 100 * info.context_used() / info.context_window;
            return Ok(format!("Not compacted: only {percent}% of the context is used.").into());
        }
        ctx.request_compact(i.focus, i.verbatim);
        Ok("The conversation will be compacted after this response's tool calls.".into())
    }
}

const TOKEN_STEP: u64 = 100_000;
const BYTES_STEP: u64 = 1_000_000;
const BYTES_NOTE: u64 = 10 * BYTES_STEP;

/// A note for the model on how large the session is, with a hint to compact:
/// the context from 200k tokens, the history from 10 MB.
/// `window` is the model's context window, if known.
/// `noted` holds the 100k token and 1 MB steps of the last call; without
/// `force` there is only a note if one of them grew since.
pub(crate) fn size_note(
    tokens: u64,
    window: Option<u64>,
    bytes: u64,
    noted: &mut (u64, u64),
    force: bool,
) -> Option<String> {
    let steps = (tokens / TOKEN_STEP, bytes / BYTES_STEP);
    let grew = steps.0 > noted.0 || steps.1 > noted.1;
    *noted = steps;
    if !force && !grew {
        return None;
    }
    const LEAN: &str = "Long sessions are expensive, so keep context lean: compact whenever you no longer need the earlier details verbatim, for example after finishing a sub-task or once results are written to a file. Don't wait for the context to fill up. Put anything that must stay exact into the Compact tool's `verbatim` field.";
    let mut note = vec![];
    if tokens >= 2 * TOKEN_STEP {
        note.push(match window {
            Some(w) => format!("Context is at {}k of {}k tokens.", tokens / 1000, w / 1000),
            None => format!("Context is at {}k tokens.", tokens / 1000),
        });
    }
    if bytes >= BYTES_NOTE {
        note.push(format!("The session history is {} MB.", bytes / 1_000_000));
    }
    if !note.is_empty() {
        note.push(LEAN.into());
    }
    (!note.is_empty()).then(|| note.join(" "))
}

/// Anthropic's default cache lifetime, refreshed on every hit.
pub const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// Treat the cache as expired a bit early: the clock starts at request start
/// on our side, the request may take a while to arrive.
const CACHE_MARGIN: Duration = Duration::from_secs(30);

const SYSTEM: &str = "You are a context summarization assistant. Your task is to read a conversation between a user and an AI assistant, then produce a structured summary following the exact format specified.

Do NOT continue the conversation. Do NOT respond to any questions in the conversation. ONLY output the structured summary.";

const INSTRUCTIONS: &str = "The messages above are a conversation to summarize. Create a structured context checkpoint summary that another LLM will use to continue the work. Do not call any tools.

Use this EXACT format:

## Goal
[What is the user trying to accomplish? Can be multiple items if the session covers different tasks.]

## Constraints & Preferences
- [Any constraints, preferences, or requirements mentioned by user]
- [Or \"(none)\" if none were mentioned]

## Progress
### Done
- [x] [Completed tasks/changes]

### In Progress
- [ ] [Current work]

### Blocked
- [Issues preventing progress, if any]

## Key Decisions
- **[Decision]**: [Brief rationale]

## Next Steps
1. [Ordered list of what should happen next]

## Critical Context
- [Any data, examples, or references needed to continue]
- [Or \"(none)\" if not applicable]

Keep each section concise. Preserve exact file paths, function names, and error messages.";

const FIRST_HALF: &str = "\n\nThe conversation is too large for one request, so the messages above are only its first half. The second half follows in another request that gets your summary in place of these messages.";

const SECOND_HALF: &str = "\n\nThe conversation is too large for one request, so the first message above holds the summary of its first half, and the messages after it are the second half. Write one summary of the whole conversation: carry over everything from the first summary that still matters. Where they disagree, the later messages win.";

/// The first message after a compaction: `SUMMARY_START`, the summary, `SUMMARY_END`.
pub(crate) const SUMMARY_START: &str = "The conversation history before this point was compacted into the following summary:\n\n<summary>\n";
pub(crate) const SUMMARY_END: &str = "\n</summary>";

/// The summary in a compacted history's first text block.
pub(crate) fn summary_of(text: &str) -> Option<&str> {
    text.strip_prefix(SUMMARY_START)?.strip_suffix(SUMMARY_END)
}

/// Tool call arguments (e.g. whole files for Write) are cut to this many chars.
const MAX_ARGS: usize = 2000;
const MAX_SUMMARY_TOKENS: u32 = 16_000;
/// Fuller than this, the history does not fit with the instructions and the
/// summary, so it is summarized in two halves.
const MAX_PERCENT: u64 = 95;
/// An image counts as this many characters: it costs about 1500 tokens,
/// whatever the length of its base64 data.
const IMAGE_CHARS: usize = 6000;

impl Agent {
    /// Summarizes the history and replaces it with the summary. `focus` is
    /// optional extra instruction from the user (`/compact <focus>`).
    /// A running card shows it until it is done.
    pub async fn compact(&self, session: &mut Session, focus: &str) -> Result<()> {
        self.compact_with(session, focus, "").await
    }

    /// Like `compact`; `verbatim` is appended unchanged to the summary, so
    /// the summarizer is told to leave its content out.
    pub async fn compact_with(
        &self,
        session: &mut Session,
        focus: &str,
        verbatim: &str,
    ) -> Result<()> {
        if session.history.is_empty() {
            bail!("nothing to compact");
        }
        let mut card = Card {
            ctx: session.ctx.clone(),
            id: format!("compact-{}", crate::store::SessionId::generate()),
            done: false,
        };
        session.ctx.emit(AgentEvent::Progress {
            id: &card.id,
            title: "Compacting…",
        });
        let result = self
            .replace_with_summary(session, focus, verbatim.trim(), &card.id)
            .await;
        if let Err(e) = &result {
            let text = format!("{e:#}");
            let card = Some(card.id.as_str());
            session
                .ctx
                .notify_card(card, NoteType::Info, "Compaction failed", &text, true);
        }
        card.done = true;
        result
    }

    async fn replace_with_summary(
        &self,
        session: &mut Session,
        focus: &str,
        verbatim: &str,
        card: &str,
    ) -> Result<()> {
        crate::engine::agent::close_open_calls(
            &mut session.history,
            crate::engine::agent::CANCELLED,
        );
        // Earlier notices (e.g. the last turn report) belong to the old epoch.
        session.push_notes();
        session.try_save().await.context("saving the history")?;
        let mut instructions = INSTRUCTIONS.to_string();
        if !focus.trim().is_empty() {
            instructions += &format!("\n\nAdditional focus: {}", focus.trim());
        }
        if !verbatim.is_empty() {
            instructions += &format!(
                "\n\nThe following notes will be appended verbatim after your summary. Do not repeat their content in the summary:\n<notes>\n{verbatim}\n</notes>"
            );
        }

        let warm = session
            .last_request
            .is_some_and(|t| t.elapsed() + CACHE_MARGIN < CACHE_TTL);
        let cheap = session.compact_model.clone().filter(|_| !warm);
        let cheap = cheap.as_ref();
        let (used, window) = match cheap {
            Some(cheap) => (
                // About four characters per token.
                serialize(&session.history).len() as u64 / 4,
                session
                    .ctx
                    .registry()
                    .resolve(cheap)?
                    .context_window(cheap.id()),
            ),
            None => (
                session.last_usage.prompt() + session.last_usage.output,
                session.provider.context_window(session.model.id()),
            ),
        };
        let middle = middle(&session.history, |m| match cheap {
            Some(_) => serialize(std::slice::from_ref(m)).len(),
            None => chars(m),
        });
        let ((summary, usage), halves) = match middle {
            Some(at) if used * 100 > window * MAX_PERCENT => (
                self.summarize_halves(session, cheap, at, &instructions)
                    .await?,
                ", in two halves",
            ),
            _ => {
                let messages = summary_request(cheap, &session.history, &instructions);
                match (self.summarize(session, cheap, messages).await, middle) {
                    // The recorded usage can be too low, e.g. after a large
                    // tool result.
                    (Err(e), Some(at)) if too_large(&e) => (
                        self.summarize_halves(session, cheap, at, &instructions)
                            .await?,
                        ", in two halves",
                    ),
                    (result, _) => (result?, ""),
                }
            }
        };
        let state = if warm { "cache warm" } else { "cache expired" };
        let label = format!("{}, {state}{halves}", cheap.unwrap_or(&session.model));

        let mut summary = summary;
        if !verbatim.is_empty() {
            summary += &format!("\n\n## Notes\n{verbatim}");
        }
        // The call that set it is gone with the history.
        if let Some(title) = session.ctx.title() {
            summary += &format!("\n\nThe current title of the session is: {title}");
        }
        new_epoch(session, vec![summary_message(&summary)]);
        // Saved with the summary, in the new epoch.
        session.ctx.notify_card(
            Some(card),
            NoteType::Info,
            &format!("Compacted ({label})"),
            &format!(
                "input {} + cache read {} + cache write {} | output {}\n\n{summary}",
                count(usage.input),
                count(usage.cache_read),
                count(usage.cache_write),
                count(usage.output),
            ),
            false,
        );
        session.save().await;
        for ext in &self.extensions {
            ext.compacted(&session.ctx, Some(&summary)).await;
        }
        Ok(())
    }

    /// Summarizes the history before `at`, then that summary with the rest.
    async fn summarize_halves(
        &self,
        session: &mut Session,
        cheap: Option<&ModelSpec>,
        at: usize,
        instructions: &str,
    ) -> Result<(String, Usage)> {
        let first = summary_request(
            cheap,
            &session.history[..at],
            &format!("{instructions}{FIRST_HALF}"),
        );
        let (summary, mut usage) = self.summarize(session, cheap, first).await?;
        let mut rest = vec![summary_message(&summary)];
        rest.extend_from_slice(&session.history[at..]);
        let second = summary_request(cheap, &rest, &format!("{instructions}{SECOND_HALF}"));
        let (summary, second_usage) = self.summarize(session, cheap, second).await?;
        usage += second_usage;
        Ok((summary, usage))
    }

    /// One summary request with the messages from `summary_request`.
    async fn summarize(
        &self,
        session: &mut Session,
        cheap: Option<&ModelSpec>,
        messages: Vec<Message>,
    ) -> Result<(String, Usage)> {
        let (provider, spec, request) = match cheap {
            Some(cheap) => {
                let request = Request {
                    model: cheap.id().clone(),
                    system: SYSTEM.into(),
                    messages,
                    tools: vec![],
                    max_tokens: MAX_SUMMARY_TOKENS,
                    thinking: Thinking::Off,
                };
                let provider = session.ctx.registry().resolve(cheap)?;
                (provider, cheap.clone(), request)
            }
            None => {
                // Must match the last run's request prefix to read the cache.
                let mut request = Request {
                    model: session.model.id().clone(),
                    system: session.run_system.clone(),
                    messages,
                    tools: session.tool_specs(),
                    max_tokens: self.max_tokens,
                    thinking: session.thinking,
                };
                // The run's requests went through these too.
                for ext in &self.extensions {
                    ext.before_request(&session.ctx, &mut request).await;
                }
                (session.provider.clone(), session.model.clone(), request)
            }
        };

        let model = request.model.clone();
        let mut stream = session.ctx.stream(&*provider, &spec, request);
        let mut summary = String::new();
        let mut usage = Usage::default();
        let mut stop = StopReason::EndTurn;
        let mut refusal = String::new();
        while let Some(event) = stream.next().await {
            match event? {
                Event::TextDelta(t) => summary.push_str(&t),
                Event::Usage(u) => usage = u,
                Event::Refusal(reason) => refusal = reason,
                Event::Done(reason) => stop = reason,
                _ => {}
            }
        }
        drop(stream);
        // Counted like any request, also when no summary comes back.
        session.usage += usage;
        session.requests += 1;
        session.epoch_requests += 1;
        session.cost += provider
            .model_info(&model)
            .and_then(|m| m.cost(&usage))
            .unwrap_or(0.0);
        session.publish_info();
        session.emit_usage();
        match stop {
            StopReason::EndTurn => {}
            StopReason::MaxTokens => bail!("summary hit the token limit"),
            StopReason::Refusal => bail!("the provider blocked the summary: {refusal}"),
            StopReason::ToolUse | StopReason::Stopped => {
                bail!("the model called a tool instead of writing a summary")
            }
        }
        if summary.trim().is_empty() {
            bail!("model returned no summary");
        }
        Ok((summary.trim().to_string(), usage))
    }
}

fn summary_message(summary: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![Content::text(format!(
            "{SUMMARY_START}{summary}{SUMMARY_END}"
        ))],
    }
}

/// The messages that ask for a summary of `history`: as text for the cheap
/// model, as they are for the session's model.
fn summary_request(
    cheap: Option<&ModelSpec>,
    history: &[Message],
    instructions: &str,
) -> Vec<Message> {
    let mut messages = vec![];
    let instructions = match cheap {
        Some(_) => format!(
            "<conversation>\n{}\n</conversation>\n\n{instructions}",
            serialize(history)
        ),
        None => {
            messages = crate::provider::for_model(history);
            instructions.to_string()
        }
    };
    push_user(&mut messages, vec![Content::text(instructions)]);
    messages
}

/// The index that cuts the history into halves of about the same `size`.
/// The second half starts with an assistant message, so tool calls stay
/// with their results. None if there is no such place.
fn middle(history: &[Message], size: impl Fn(&Message) -> usize) -> Option<usize> {
    let sizes: Vec<usize> = history.iter().map(size).collect();
    let total: usize = sizes.iter().sum();
    let mut before = 0;
    let mut cuts = vec![];
    for (i, message) in history.iter().enumerate() {
        if i > 0 && message.role == Role::Assistant {
            cuts.push((total.abs_diff(2 * before), i));
        }
        before += sizes[i];
    }
    cuts.into_iter().min().map(|(_, i)| i)
}

/// The approximate size of a message for the model, in characters.
fn chars(message: &Message) -> usize {
    let size = |block: &Content| match block {
        Content::Image { .. } => IMAGE_CHARS,
        Content::ToolResult {
            content, images, ..
        } => content.len() + images.len() * IMAGE_CHARS,
        Content::UserNote { .. } => 0,
        block => serde_json::to_string(block).map_or(0, |json| json.len()),
    };
    message.content.iter().map(size).sum()
}

/// Whether the provider rejected the request for its size. Errors are plain
/// text, so this looks for the wording of the known providers.
fn too_large(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_lowercase();
    [
        // Anthropic
        "prompt is too long",
        "exceed context limit",
        "request_too_large",
        // OpenAI and compatible servers
        "context_length_exceeded",
        "context window",
        "maximum context length",
        // Copilot
        "prompt token count",
        // Proxies
        "413 payload too large",
    ]
    .iter()
    .any(|known| text.contains(known))
}

impl Agent {
    /// Drops the history (`Context::request_clear`): a new epoch starts with
    /// no messages, the old ones stay in the store.
    pub(crate) async fn clear(&self, session: &mut Session) {
        crate::engine::agent::close_open_calls(
            &mut session.history,
            crate::engine::agent::CANCELLED,
        );
        // Earlier notices belong to the old epoch.
        session.push_notes();
        if let Err(e) = session.try_save().await {
            let text = format!("saving the history: {e:#}");
            (session.ctx).notify(NoteType::Info, "History not cleared", &text, true);
            return;
        }
        new_epoch(session, vec![]);
        session.save().await;
        for ext in &self.extensions {
            ext.compacted(&session.ctx, None).await;
        }
    }
}

/// Replaces the history with `history`, the start of a new epoch. The
/// caller saves it with `Session::save`.
fn new_epoch(session: &mut Session, history: Vec<Message>) {
    session.start_epoch(history);
    session.ctx.compacted();
    // The new prefix is not cached yet.
    session.last_request = None;
    // The context in use is unknown until the next request, not the old one.
    session.last_usage = Usage::default();
    session.epoch_requests = 0;
    session.publish_info();
    session.emit_usage();
    // The profile and feature notes went with the history: tell the model again.
    session.seen = None;
}

/// The running compaction card; marked as stopped if the compaction is
/// cancelled (its future dropped) before it is `done`.
struct Card {
    ctx: Context,
    id: String,
    done: bool,
}

impl Drop for Card {
    fn drop(&mut self) {
        if !self.done {
            self.ctx.emit(AgentEvent::Notice {
                kind: NoteType::Info,
                title: "Compaction stopped",
                text: "",
                is_error: true,
                card: Some(&self.id),
            });
        }
    }
}

/// The history as plain text, so the model does not continue it. Tool
/// outputs are left out; tool calls stay so the summary knows what was done.
fn serialize(history: &[Message]) -> String {
    let mut parts = vec![];
    for msg in history {
        for block in &msg.content {
            match (msg.role, block) {
                (Role::User, Content::Text { text }) => parts.push(format!("[User]: {text}")),
                (_, Content::SystemNote { text }) => parts.push(format!("[System]: {text}")),
                (Role::User, Content::Image { .. }) => parts.push("[User]: [image]".into()),
                (Role::Assistant, Content::Text { text }) => {
                    parts.push(format!("[Assistant]: {text}"))
                }
                (_, Content::Thinking { thinking, .. }) => {
                    parts.push(format!("[Assistant thinking]: {thinking}"))
                }
                (_, Content::ToolUse { name, input, .. }) => {
                    let mut args = input.to_string();
                    if args.len() > MAX_ARGS {
                        let cut = args.floor_char_boundary(MAX_ARGS);
                        args = format!("{}... [{} more chars]", &args[..cut], args.len() - cut);
                    }
                    parts.push(format!("[Assistant tool call]: {name}({args})"))
                }
                _ => {}
            }
        }
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ToolCallId;
    use crate::provider::ToolName;
    use serde_json::json;

    #[test]
    fn size_note_from_200k_tokens_or_10_mb_and_on_each_step() {
        let mut noted = (0, 0);
        assert_eq!(size_note(199_000, None, 0, &mut noted, true), None);
        let note = size_note(250_000, None, 0, &mut noted, false).unwrap();
        assert!(
            note.starts_with("Context is at 250k tokens. Long sessions"),
            "{note}"
        );
        assert!(note.contains("Compact tool"), "{note}");
        let note = size_note(250_000, Some(1_000_000), 0, &mut noted, true).unwrap();
        assert!(
            note.starts_with("Context is at 250k of 1000k tokens."),
            "{note}"
        );
        // Same step: only forced (run start).
        assert_eq!(size_note(290_000, None, 0, &mut noted, false), None);
        assert!(size_note(290_000, None, 0, &mut noted, true).is_some());
        assert!(size_note(300_000, None, 0, &mut noted, false).is_some());
        // The history alone.
        let note = size_note(0, None, 11_000_000, &mut (0, 0), false).unwrap();
        assert!(
            note.starts_with("The session history is 11 MB. Long"),
            "{note}"
        );
        assert!(
            size_note(300_000, None, 12_000_000, &mut noted, false)
                .unwrap()
                .contains("12 MB")
        );
        // Every MB from 10 MB on.
        assert_eq!(
            size_note(300_000, None, 12_500_000, &mut noted, false),
            None
        );
        assert!(
            size_note(300_000, None, 13_000_000, &mut noted, false)
                .unwrap()
                .contains("13 MB")
        );
        // After a compaction the steps start low again.
        assert_eq!(size_note(0, None, 0, &mut noted, false), None);
        assert!(size_note(210_000, None, 0, &mut noted, false).is_some());
    }

    #[test]
    fn serialize_drops_tool_outputs_and_cuts_args() {
        let history = vec![
            Message {
                role: Role::User,
                content: vec![Content::text("fix it")],
            },
            Message {
                role: Role::Assistant,
                content: vec![
                    Content::text("looking"),
                    Content::ToolUse {
                        id: ToolCallId::new("1"),
                        name: ToolName::new("Write"),
                        input: json!({"content": "x".repeat(5000)}),
                    },
                ],
            },
            Message {
                role: Role::User,
                content: vec![Content::ToolResult {
                    tool_use_id: ToolCallId::new("1"),
                    content: "SECRET OUTPUT".into(),
                    is_error: false,
                    images: vec![],
                    shown: vec![],
                }],
            },
        ];
        let text = serialize(&history);
        assert!(text.starts_with("[User]: fix it\n\n[Assistant]: looking\n\n[Assistant tool call]: Write({\"content\":\"xxx"), "{text}");
        assert!(text.contains("more chars]"), "{text}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.len() < 2200, "{}", text.len());
    }

    #[test]
    fn middle_keeps_tool_calls_with_their_results_and_counts_images_flat() {
        let message = |role, content| Message {
            role,
            content: vec![content],
        };
        let call = |id| {
            let content = Content::ToolUse {
                id: ToolCallId::new(id),
                name: ToolName::new("Read"),
                input: json!({}),
            };
            message(Role::Assistant, content)
        };
        let result = |id, len, images| {
            let content = Content::ToolResult {
                tool_use_id: ToolCallId::new(id),
                content: "x".repeat(len),
                is_error: false,
                images,
                shown: vec![],
            };
            message(Role::User, content)
        };
        let image = crate::provider::ImageSource::Base64 {
            media_type: "image/png".into(),
            data: "A".repeat(1_000_000).into(),
        };
        let history = vec![
            message(Role::User, Content::text("look")),
            call("1"),
            result("1", 10, vec![image]),
            call("2"),
            result("2", 10_000, vec![]),
            call("3"),
            result("3", 14_000, vec![]),
        ];
        // By the image's data the cut would be before the second call.
        assert_eq!(middle(&history, chars), Some(5));
        assert_eq!(middle(&history[..1], chars), None);
    }
}
