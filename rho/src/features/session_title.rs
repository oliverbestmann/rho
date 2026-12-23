//! Lets the model name the session with the `SetSessionTitle` tool: once at
//! the start and again when a new task does not fit the title. Compaction
//! tells the model the current title (see `crate::engine::compact`). Where
//! the turn of each new title starts is stored (ADR 0097).

use std::sync::Arc;

use crate::engine::agent::TURN_START;
use crate::engine::extension::{Context, Extension, PromptSetup, SessionSetup, ToolOutput};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{Content, NoteType, ToolName, ToolSpec};
use crate::store::{SessionId, Store, TitleStart};
use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

const NAME: ToolName = ToolName::from_static("SetSessionTitle");
const SYSTEM: &str = "\n\n<session-title>\nYou must call the SetSessionTitle tool to set an initial title as soon as possible. \
    When a user message starts a new task, check the session title before your first tool call. \
    If it does not describe the new task, call SetSessionTitle in the same batch.\n</session-title>";
const REMINDER: &str = "<system-reminder>\nThe session has no title yet. Call the SetSessionTitle tool to set one.\n</system-reminder>";

pub struct SessionTitle;

impl Extension for SessionTitle {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.system += SYSTEM;
        session.tools.push(Arc::new(SetSessionTitle));
    }

    /// After the first turn, every input reminds the model until it sets a
    /// title. The title `/clear` sets counts as none.
    async fn before_prompt(&self, ctx: &Context, prompt: &mut PromptSetup) {
        if ctx.session_info().requests > 0
            && ctx
                .title()
                .is_none_or(|t| t == crate::features::clear::TITLE)
        {
            prompt.content.push(Content::system_note(REMINDER));
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct Input {
    /// Concise 3-7 word title, no quotes or markdown.
    title: String,
}

struct SetSessionTitle;

impl Tool for SetSessionTitle {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME,
            description: "Set the title of this session, shown to the user in the session list."
                .into(),
            input_schema: input_schema::<Input>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let input: Input = parse(input)?;
        let title = clean_title(&input.title);
        if title.is_empty() {
            bail!("title is empty");
        }
        let changed = ctx.title().as_ref() != Some(&title);
        if changed
            && let Some(store) = ctx.store()
            && let Some(seq) = ctx.stored(TURN_START)
            && let Err(e) = store.add_title_start(ctx.session_id(), seq, &title).await
        {
            eprintln!("rho: start of title {title:?} not saved: {e:#}");
        }
        // Last: clients ask for the titles when they get it.
        ctx.set_title(&title);
        Ok(format!("Title set to: {title}").into())
    }
}

/// The title that starts at `seq`, and the `seq` its part ends before. Also
/// the last title gets one, so a compaction at the end is left out.
pub(crate) fn part(titles: &[TitleStart], seq: i64) -> Result<(&str, i64)> {
    let i = titles.iter().position(|t| t.seq == seq);
    let i = i.context("unknown title")?;
    let end = titles.get(i + 1).map_or(i64::MAX, |next| next.seq);
    Ok((&titles[i].title, end))
}

/// Forks session `id` at the end of the part under the title that starts at
/// `seq` (ADR 0098). Returns the new session, which keeps that title.
pub(crate) async fn fork_title(store: &Store, id: &SessionId, seq: i64) -> Result<SessionId> {
    let titles = store.title_starts(id).await?;
    let (title, before) = part(&titles, seq)?;
    let to = SessionId::generate();
    let notes = vec![
        Content::UserNote {
            kind: NoteType::Info,
            title: "Forked here".into(),
            text: "Files are as they are now.".into(),
            is_error: false,
        },
        Content::system_note(format!(
            "This session is a fork: it has another session's conversation up to the end of the task \"{title}\". What that session did later is missing here, but its file changes are not undone, so read files again before you rely on their earlier content."
        )),
    ];
    store.fork(id, &to, title, notes, Some(before)).await?;
    Ok(to)
}

/// First line, without a `Title:` label, wrapping quotes/markdown or extra spaces, max 80 chars.
fn clean_title(reply: &str) -> String {
    let line = reply.trim().lines().next().unwrap_or_default();
    let line = match line.get(..6) {
        Some(label) if label.eq_ignore_ascii_case("title:") => &line[6..],
        _ => line,
    };
    let wrap = |c: char| "\"'`*_".contains(c);
    let line = line.trim().trim_matches(wrap);
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    words
        .chars()
        .take(80)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::agent::Agent;
    use crate::engine::extension::NoFrontend;
    use crate::provider::{Event, ModelSpec, Provider, Request, StopReason};
    use futures::stream::{self, BoxStream, StreamExt};
    use serde_json::json;

    struct Echo;

    impl Provider for Echo {
        fn stream(&self, _: Request, _: &dyn Fn(&mut Value)) -> BoxStream<'static, Result<Event>> {
            let events = [
                Event::TextDelta("ok".into()),
                Event::Done(StopReason::EndTurn),
            ];
            stream::iter(events.map(Ok)).boxed()
        }
    }

    #[tokio::test]
    async fn reminds_after_the_first_turn_until_titled() {
        let mut agent = Agent::new(Arc::new(Echo), ModelSpec::new("test", "m"));
        agent.extensions.push(Arc::new(SessionTitle));
        let mut s = agent
            .start_session(SessionId::new("s"), "/tmp", vec![], Arc::new(NoFrontend))
            .await
            .unwrap();
        let reminded = |s: &crate::engine::agent::Session| {
            // The last user message with text: a turn report note follows it.
            let last_prompt = s.history.iter().rev().find(|m| {
                m.role == crate::provider::Role::User
                    && m.content.iter().any(|c| matches!(c, Content::Text { .. }))
            });
            last_prompt
                .unwrap()
                .content
                .contains(&Content::system_note(REMINDER))
        };
        agent.run(&mut s, vec![Content::text("hi")]).await.unwrap();
        assert!(!reminded(&s));
        agent
            .run(&mut s, vec![Content::text("more")])
            .await
            .unwrap();
        assert!(reminded(&s));
        s.ctx.set_title(crate::features::clear::TITLE);
        agent
            .run(&mut s, vec![Content::text("cleared")])
            .await
            .unwrap();
        assert!(reminded(&s));
        s.ctx.set_title("Greeting");
        agent
            .run(&mut s, vec![Content::text("again")])
            .await
            .unwrap();
        assert!(!reminded(&s));
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Fix the build"), "Fix the build");
        assert_eq!(
            clean_title("  Title: \"Fix  the build\"\nmore"),
            "Fix the build"
        );
        assert_eq!(clean_title("**Fix the build**"), "Fix the build");
        assert_eq!(clean_title(&"a".repeat(100)).len(), 80);
        assert_eq!(clean_title(""), "");
    }

    #[tokio::test]
    async fn sets_the_title() {
        let ctx = Context::new(
            SessionId::new("s"),
            "/tmp",
            Arc::new(NoFrontend),
            Default::default(),
        );
        let out = SetSessionTitle
            .run(json!({"title": " **Fix the build** "}), &ctx)
            .await
            .unwrap();
        assert_eq!(out.output, "Title set to: Fix the build");
        assert_eq!(ctx.title().as_deref(), Some("Fix the build"));
        assert!(
            SetSessionTitle
                .run(json!({"title": "  "}), &ctx)
                .await
                .is_err()
        );
    }

    /// Answers with the responses, the last one first.
    struct Scripted(std::sync::Mutex<Vec<Vec<Event>>>);

    impl Provider for Scripted {
        fn stream(&self, _: Request, _: &dyn Fn(&mut Value)) -> BoxStream<'static, Result<Event>> {
            let events = self.0.lock().unwrap().pop().expect("unexpected request");
            stream::iter(events.into_iter().map(Ok)).boxed()
        }
    }

    /// A response that calls `SetSessionTitle` with each of `titles`.
    fn retitle(titles: &[&str]) -> Vec<Event> {
        let mut events: Vec<_> = titles
            .iter()
            .map(|title| {
                Event::Block(Content::ToolUse {
                    id: crate::provider::ToolCallId::new(format!("title-{title}")),
                    name: NAME,
                    input: json!({"title": title}),
                })
            })
            .collect();
        events.push(Event::Done(StopReason::ToolUse));
        events
    }

    #[tokio::test]
    async fn title_starts_are_the_first_blocks_of_their_turns() {
        let dir = tempfile::tempdir().unwrap();
        let (db, cwd) = (dir.path().join("sessions.db"), dir.path().to_path_buf());
        let done = || {
            vec![
                Event::TextDelta("Done.".into()),
                Event::Done(StopReason::EndTurn),
            ]
        };
        let mut responses = vec![
            retitle(&["One"]),
            done(),
            // The title fits: no new start.
            retitle(&["One"]),
            done(),
            // The summary of `/compact`.
            vec![
                Event::TextDelta("summary".into()),
                Event::Done(StopReason::EndTurn),
            ],
            retitle(&["Two", "Three"]),
            done(),
            vec![
                Event::TextDelta("SUMMARY 2".into()),
                Event::Done(StopReason::EndTurn),
            ],
        ];
        responses.reverse();
        let mut agent = Agent::new(
            Arc::new(Scripted(responses.into())),
            ModelSpec::new("test", "m"),
        );
        agent.extensions.push(Arc::new(SessionTitle));
        agent.sessions_db = Some(Arc::new(move |_| db.clone()));
        let mut session = agent
            .start_session(SessionId::new("s"), &cwd, vec![], Arc::new(NoFrontend))
            .await
            .unwrap();
        for prompt in ["first", "same task"] {
            agent
                .run(&mut session, vec![Content::text(prompt)])
                .await
                .unwrap();
        }
        agent
            .slash_command(&mut session, "compact", "")
            .await
            .unwrap()
            .unwrap();
        agent
            .run(&mut session, vec![Content::text("new task")])
            .await
            .unwrap();
        agent
            .slash_command(&mut session, "fork", "")
            .await
            .unwrap()
            .unwrap();

        let store = session.ctx.store().unwrap().clone();
        let id = SessionId::new("s");
        let starts = store.title_starts(&id).await.unwrap();
        let titles: Vec<_> = starts.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, ["One", "Three"]);
        let calls: Vec<_> = starts
            .iter()
            .map(|t| t.call.as_ref().unwrap().as_str())
            .collect();
        assert_eq!(calls, ["title-One", "title-Two"]);
        assert_eq!((starts[0].prompts, starts[1].prompts), (2, 1));
        // Each start is the block of the prompt, in its own epoch.
        for (start, epoch, prompt) in [(&starts[0], 0, "first"), (&starts[1], 1, "new task")] {
            let from = store.messages_from(&id, start.seq).await.unwrap();
            assert_eq!(
                (from[0].epoch, &from[0].message.content[0]),
                (epoch, &Content::text(prompt))
            );
        }

        let page = store.list(None, None, 10).await.unwrap();
        let fork = page.sessions.iter().find(|s| s.id != id).unwrap();
        assert_eq!(store.title_starts(&fork.id).await.unwrap(), starts);

        // The backfill finds the same starts in the stored calls.
        store
            .call(|c| {
                c.execute("DELETE FROM session_titles", [])?;
                Ok(c.execute_batch(crate::store::migrations::TITLE_STARTS_BACKFILL)?)
            })
            .await
            .unwrap();
        assert_eq!(store.title_starts(&id).await.unwrap(), starts);
        assert_eq!(store.title_starts(&fork.id).await.unwrap(), starts);

        // A fork of the first title ends with its last answer, before the
        // compaction, and goes on from there.
        let one = fork_title(&store, &id, starts[0].seq).await.unwrap();
        let info = store.session(&one).await.unwrap().unwrap();
        assert_eq!(
            (info.title.as_deref(), info.forked_from, info.epoch),
            (Some("One"), Some(id.clone()), 0)
        );
        assert_eq!(store.title_starts(&one).await.unwrap(), starts[..1]);
        let forked = store.messages(&one).await.unwrap();
        let text = format!("{forked:?}");
        assert!(
            text.contains("same task") && text.contains("Forked here"),
            "{text}"
        );
        assert!(
            !text.contains("summary") && !text.contains("new task"),
            "{text}"
        );
        // The last title: all of it.
        let last = fork_title(&store, &id, starts[1].seq).await.unwrap();
        assert_eq!(store.title_starts(&last).await.unwrap(), starts);
        assert!(fork_title(&store, &id, -1).await.is_err());

        // After a compaction, both forks end before it.
        agent
            .slash_command(&mut session, "compact", "")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(store.session(&id).await.unwrap().unwrap().epoch, 2);
        let last = fork_title(&store, &id, starts[1].seq).await.unwrap();
        let known = store.list(None, None, 10).await.unwrap().sessions;
        agent
            .slash_command(&mut session, "fork", "")
            .await
            .unwrap()
            .unwrap();
        let page = store.list(None, None, 10).await.unwrap();
        let is_new = |s: &&crate::store::SessionInfo| known.iter().all(|k| k.id != s.id);
        let fork = page.sessions.iter().find(is_new).unwrap();
        for to in [&last, &fork.id] {
            let loaded = store.load(to).await.unwrap().unwrap();
            let text = format!("{:?}", loaded.history);
            assert_eq!(loaded.info.epoch, 1);
            assert!(
                text.contains("new task") && !text.contains("SUMMARY 2"),
                "{text}"
            );
        }

        // A prompt after it counts, also without an answer; a note does not.
        store
            .call(|c| {
                Ok(c.execute_batch(
                    r#"INSERT INTO items (session_id, seq, epoch, role, block, text, created_at)
                       SELECT 's', MAX(seq) + 1, 2, 'user',
                           '{"type":"text","text":"unanswered"}', 'unanswered', MAX(created_at)
                       FROM items WHERE session_id = 's'"#,
                )?)
            })
            .await
            .unwrap();
        let last = fork_title(&store, &id, starts[1].seq).await.unwrap();
        let loaded = store.load(&last).await.unwrap().unwrap();
        let text = format!("{:?}", loaded.history);
        assert_eq!(loaded.info.epoch, 2);
        assert!(
            text.contains("SUMMARY 2") && text.contains("unanswered"),
            "{text}"
        );
    }
}
