//! The `SendMessage` tool: a session sends a message to another one (ADR
//! 0088). The target's user sees it as a note, its model gets it as a
//! system note, now with a turn or with its next prompt. The hub delivers
//! it (`crate::server::acp::deliver`), so it works only in the daemon.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::extension::{Context, Extension, PromptSetup, SessionSetup, ToolOutput};
use crate::engine::profile::Profile;
use crate::engine::tools::{Tool, input_schema, parse};
use crate::features::history::Scope;
use crate::provider::{Content, ToolName, ToolSpec};
use crate::server::acp::{Message, deliver, fenced};
use crate::store::SessionId;

pub(crate) const NAME: ToolName = ToolName::from_static("SendMessage");

pub struct SessionMessage;

/// Session ids the user wrote as `@<id>` in this session's prompts: the
/// model may message them without asking.
/// shortcut: in memory, forgotten when the session unloads; store them if
/// the questions after a reload annoy.
#[derive(Default)]
struct Mentions(Mutex<HashSet<String>>);

impl Extension for SessionMessage {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.tools.push(Arc::new(SendMessage));
    }

    async fn before_prompt(&self, ctx: &Context, prompt: &mut PromptSetup) {
        let state = ctx.state::<Mentions>();
        let mut known = state.0.lock().unwrap();
        for c in &prompt.content {
            if let Content::Text { text } = c {
                known.extend(mentions(text).map(String::from));
            }
        }
    }
}

/// The session ids in `@<uuid>` mentions of `text`.
fn mentions(text: &str) -> impl Iterator<Item = &str> {
    let is_uuid = |s: &str| {
        s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
    };
    text.split('@')
        .skip(1)
        .filter_map(|s| s.get(..36))
        .filter(move |s| is_uuid(s))
}

#[derive(Deserialize, JsonSchema)]
struct Input {
    /// The target session's id, e.g. from an `@<id>` mention or the History
    /// tool.
    session: String,
    message: String,
    /// The target starts a turn for the message now. If false, its model
    /// reads it with the next prompt.
    #[serde(default = "start_turn")]
    start_turn: bool,
    /// You want an answer: the target learns this session's id to reply to.
    expect_reply: bool,
}

fn start_turn() -> bool {
    true
}

struct SendMessage;

impl Tool for SendMessage {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME,
            description: "Send a message to another session. Its user sees it, its model gets it \
                as a note. Sessions in this directory or project, and sessions the user mentioned \
                as @<id>, need no approval; for others the user is asked."
                .into(),
            input_schema: input_schema::<Input>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: Input = parse(input)?;
        if i.message.trim().is_empty() {
            bail!("message is empty");
        }
        let store = ctx.store().context("sessions are not saved")?;
        let id = SessionId::new(i.session.trim().trim_start_matches('@'));
        let mut info = store.session(&id).await?.context("no such session")?;
        // A session that joined another one (ADR 0065) stands for it.
        if let Some(joined) = info.alias_of.clone() {
            info = store.session(&joined).await?.context("no such session")?;
        }
        if &info.id == ctx.session_id() {
            bail!("this is the session itself");
        }
        let to = info.title.clone().unwrap_or_else(|| short(&info.id));
        let mentioned = ctx
            .state::<Mentions>()
            .0
            .lock()
            .unwrap()
            .contains(id.as_str());
        // A read-only session must not get its changes made by another one.
        let escapes = ctx.profile().read_only && info.profile != Profile::READ_ONLY;
        if escapes || !mentioned && !Scope::of(ctx).contains(&info) {
            let question = format!(
                "Send a message to session \"{to}\"?\n{}",
                fenced("", &i.message)
            );
            if !ctx.confirm(None, &question).await {
                bail!("the user did not allow messages to session \"{to}\"");
            }
        }
        let from = ctx.title().unwrap_or_else(|| short(ctx.session_id()));
        let reply = i.expect_reply.then_some(ctx.session_id());
        let msg = Message {
            title: format!("Message from {from}"),
            note: note(&from, reply, &i.message),
            text: i.message,
            start_turn: i.start_turn,
        };
        deliver(ctx, &info, msg).await?;
        let when = if i.start_turn {
            "it starts a turn"
        } else {
            "it reads it with its next prompt"
        };
        Ok(format!("Message delivered to session \"{to}\", {when}.").into())
    }
}

fn short(id: &SessionId) -> String {
    id.as_str().chars().take(8).collect()
}

/// What the target's model gets. Only with `reply_to` it learns the
/// sender's id.
fn note(from: &str, reply_to: Option<&SessionId>, text: &str) -> String {
    let from = from.replace('"', "'");
    let reply = match reply_to {
        Some(sid) => format!(
            "The sender expects a reply: send it with {NAME} to session {sid}, expect_reply false."
        ),
        None => "No reply expected.".into(),
    };
    format!("<message from=\"{from}\">\n{text}\n</message>\n{reply}")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::future::AbortHandle;
    use futures::stream::{self, BoxStream, StreamExt};
    use serde_json::json;

    use super::*;
    use crate::engine::agent::Agent;
    use crate::provider::{Event, ModelSpec, Provider, Request, StopReason};
    use crate::server::acp::Hub;

    /// Answers "ok" and keeps each request's messages.
    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Provider for Recorder {
        fn stream(
            &self,
            req: Request,
            _: &dyn Fn(&mut Value),
        ) -> BoxStream<'static, Result<Event>> {
            self.0.lock().unwrap().push(format!("{:?}", req.messages));
            let events = [
                Event::TextDelta("ok".into()),
                Event::Done(StopReason::EndTurn),
            ];
            stream::iter(events.map(Ok)).boxed()
        }
    }

    #[tokio::test]
    async fn delivers_with_and_without_a_turn() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let db = dir.join("sessions.db");
        let requests = Arc::new(Mutex::new(vec![]));
        let mut agent = Agent::new(
            Arc::new(Recorder(requests.clone())),
            ModelSpec::new("test", "m"),
        );
        let path = db.clone();
        agent.sessions_db = Some(Arc::new(move |_| path.clone()));
        agent.extensions = vec![Arc::new(SessionMessage)];
        let agent = Arc::new(agent);
        let hub = Arc::new(Hub::default());
        let mut ctxs = vec![];
        for title in ["Alpha", "Beta"] {
            let start = |f| agent.start_session(SessionId::generate(), &dir, vec![], f);
            let ctx = hub.start_api_session(&agent, &dir, start).await.unwrap();
            ctx.set_title(title);
            // A turn stores the session.
            let sid = ctx.session_id().as_str();
            let (_, cancel) = AbortHandle::new_pair();
            let (begin, end) = (|| Ok(()), || ());
            let turn = hub.api_turn(&agent, sid, "hi".into(), cancel, begin, end);
            turn.await.unwrap().unwrap();
            ctxs.push(ctx);
        }
        let (a, b) = (&ctxs[0], &ctxs[1]);
        let send = |input: Value| SendMessage.run(input, a);

        let to_b = b.session_id().as_str();
        let out = send(json!({"session": to_b, "message": "note only",
            "start_turn": false, "expect_reply": false}))
        .await
        .unwrap();
        assert!(out.output.contains("\"Beta\""), "{}", out.output);
        let store = a.store().unwrap();
        let history = format!("{:?}", store.history(b.session_id()).await.unwrap());
        assert!(history.contains("Message from Alpha"), "{history}");
        assert!(history.contains("<message from=") && history.contains("note only"));
        assert!(!history.contains(a.session_id().as_str()), "no reply id");
        assert_eq!(requests.lock().unwrap().len(), 2, "no turn");

        send(json!({"session": to_b, "message": "ping", "expect_reply": true}))
            .await
            .unwrap();
        for _ in 0..100 {
            if requests.lock().unwrap().len() > 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let last = requests.lock().unwrap().last().cloned().unwrap();
        assert!(last.contains("ping") && last.contains(a.session_id().as_str()));

        // Asks, and nobody answers.
        a.set_profile(&Profile::READ_ONLY).unwrap();
        let message = json!({"session": to_b, "message": "x", "expect_reply": false});
        let asking = tokio::time::timeout(Duration::from_millis(200), send(message));
        assert!(asking.await.is_err());

        let own = json!({"session": a.session_id().as_str(), "message": "x",
            "expect_reply": false});
        assert!(send(own).await.is_err());
    }

    #[test]
    fn finds_mentions() {
        let id = "019b1c2e-7a3f-7c41-9d2e-5f6a7b8c9d0e";
        let text = format!("ask @{id}, not @someone or @{}", &id[..20]);
        assert_eq!(mentions(&text).collect::<Vec<_>>(), [id]);
        assert_eq!(mentions(&format!("@{id}.")).count(), 1);
    }

    #[test]
    fn reply_id_only_when_expected() {
        let sid = SessionId::new("abc");
        assert!(note("A \"b\"", Some(&sid), "hi").contains("session abc"));
        let plain = note("A \"b\"", None, "hi");
        assert!(!plain.contains("abc") && plain.starts_with("<message from=\"A 'b'\">"));
    }
}
