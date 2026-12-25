//! Sub agents (ADR 0095): the `Agent` tool starts a read-only child
//! session for a task and returns its answer.

pub(crate) mod store;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use futures::future::{AbortHandle, Abortable};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::engine::agent::AgentEvent;
use crate::engine::extension::{Context, Decision, Extension, SessionSetup, ToolCall, ToolOutput};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::features::api::preset::{Active, EXPLORE, Preset, find};
use crate::features::api::submit;
use crate::features::background_task;
use crate::provider::{NoteType, ToolCallId, ToolName, ToolSpec};
use crate::store::SessionId;
use store::AgentSession;

pub(crate) const NAME: ToolName = ToolName::from_static("Agent");

/// shortcut: a fixed limit per run; make it a config key if runs hit it.
const TIMEOUT: Duration = Duration::from_secs(600);

pub struct SubAgents;

/// The tool calls of a sub agent's running run, in its `Context::state`.
#[derive(Default)]
struct Steps(AtomicU32);

/// Where a sub agent's running run reports its progress, in the child's
/// `Context::state`.
#[derive(Default)]
struct Report(Mutex<Option<Reporter>>);

struct Reporter {
    sink: Sink,
    /// The latest steps, oldest first.
    recent: VecDeque<Value>,
}

enum Sink {
    /// The parent's running `Agent` call.
    Call { parent: Context, call: ToolCallId },
    /// The parent's task list, for a run in the background.
    Task(background_task::Tail),
}

/// Steps the parent's card shows.
const RECENT: usize = 3;

impl Report {
    /// Reports the run of `child` to `sink` until the run ends.
    fn begin(child: &Context, sink: Sink) {
        let recent = VecDeque::new();
        *child.state::<Report>().0.lock().unwrap() = Some(Reporter { sink, recent });
        Report::send(child, None);
    }

    /// Shows the child's progress on the parent's call as
    /// `_meta.rho.agent`, or a step as a line of its task.
    fn send(child: &Context, step: Option<&ToolCall>) {
        let state = child.state::<Report>();
        let mut report = state.0.lock().unwrap();
        let Some(r) = report.as_mut() else {
            return;
        };
        if let Some(call) = step {
            if r.recent.len() == RECENT {
                r.recent.pop_front();
            }
            r.recent
                .push_back(json!({"tool": call.name, "title": title(call)}));
        }
        let (parent, call) = match &r.sink {
            Sink::Call { parent, call } => (parent, call),
            Sink::Task(tail) => {
                if let Some(step) = step {
                    background_task::push(tail, format!("{} {}", step.name, title(step)));
                }
                return;
            }
        };
        let meta = json!({"rho": {"agent": {
            "session": child.session_id(),
            "steps": child.state::<Steps>().0.load(Ordering::Relaxed),
            "recent": r.recent,
            "cost": child.session_info().cost,
        }}});
        parent.emit(AgentEvent::ToolMeta {
            id: call,
            meta: &meta,
        });
    }
}

/// A short title for a step: its description, else its main argument.
fn title(call: &ToolCall) -> String {
    let arg = ["description", "path", "pattern", "command", "query", "url"]
        .iter()
        .find_map(|k| call.input.get(k).and_then(Value::as_str))
        .unwrap_or_default();
    let line = arg.lines().next().unwrap_or_default();
    match line.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.into(),
    }
}

impl Extension for SubAgents {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.tools.push(Arc::new(AgentTool));
    }

    async fn tool_call(&self, ctx: &Context, call: &mut ToolCall) -> Decision {
        if Active::of(ctx).is_some_and(|p| p.agent) {
            ctx.state::<Steps>().0.fetch_add(1, Ordering::Relaxed);
            Report::send(ctx, Some(call));
        }
        Decision::Allow
    }
}

#[derive(Deserialize, JsonSchema)]
struct Input {
    /// What the agent does, 3-6 words. Titles the call and the agent's
    /// session.
    description: String,
    /// The complete brief. The agent sees nothing of this conversation.
    prompt: String,
    /// A JSON schema with "type": "object". The agent then answers with
    /// JSON that matches it.
    schema: Option<Value>,
    /// Return at once and get the answer as a message when the agent ends,
    /// to work on meanwhile.
    #[serde(default)]
    background: bool,
}

struct AgentTool;

impl Tool for AgentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME,
            description: "Start a read-only sub agent in its own session and get its \
                answer. Use it for tasks that read many files but need a short answer, \
                like finding every caller of a function or how a feature works. For one \
                or two Grep or Read calls, call those tools yourself. The agent sees \
                nothing of this conversation: write a self-contained brief with the \
                goal, where to look, and what the answer must contain. Ask for file:line \
                references and for what it did not check. Verify its claims before you \
                edit code based on them."
                .into(),
            input_schema: input_schema::<Input>(),
        }
    }

    fn titled(&self) -> bool {
        true
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let input: Input = parse(input)?;
        let schema = match input.schema {
            Some(schema) => submit::schema(&json!({"type": "json", "schema": schema}))
                .map_err(anyhow::Error::msg)?,
            None => None,
        };
        let child = start(ctx, &input.description).await?;
        if input.background {
            return Ok(background(
                ctx,
                child,
                input.description,
                input.prompt,
                schema,
            ));
        }
        if let Some(call) = ctx.tool_call_id() {
            let parent = ctx.clone();
            Report::begin(&child, Sink::Call { parent, call });
        }
        run(&child, input.prompt, schema).await
    }
}

/// Starts the sub agent's session for the session of `ctx`: in the same
/// directories, with its sandbox and features, locked to the `explore`
/// preset.
async fn start(ctx: &Context, title: &str) -> Result<Context> {
    let Some((agent, hub)) = crate::server::acp::daemon(ctx) else {
        bail!("sub agents work only in the daemon");
    };
    let store = ctx.store().context("sessions are not saved")?;
    let parent = (store.session(ctx.session_id()).await?).context("the session is not saved")?;
    let dir = agent.config_dir.clone().unwrap_or_else(crate::config_dir);
    let preset = Arc::new(Preset {
        agent: true,
        ..find(&crate::config::load(&dir)?, EXPLORE)
    });
    let id = SessionId::generate();
    // Before the session, so it is never without its lock (`preset::Restore`).
    let row = AgentSession {
        parent: ctx.session_id().clone(),
        preset: EXPLORE.into(),
    };
    store.add_agent_session(&id, row).await?;
    let info = ctx.session_info();
    let model = preset.model.clone().or(info.model);
    let thinking = preset.thinking.unwrap_or(info.thinking);
    let start = |frontend| async {
        let mut session = agent
            .start_session_with(id, &parent.cwd, parent.additional_dirs, frontend, |c| {
                Active::set(c, preset)
            })
            .await?;
        if let Some(m) = model.as_ref().filter(|m| **m != session.model) {
            agent.set_model(&mut session, m)?;
        }
        session.thinking = thinking;
        Ok(session)
    };
    let child = hub.start_api_session(&agent, &parent.cwd, start).await?;
    child.set_sandbox(ctx.sandbox());
    // Like the parent, also those that are off in it but on by default. The
    // child has only the features its preset allows.
    let active = ctx.active_features();
    for f in child.features() {
        child.set_feature(&f.id, active.contains(&f.id))?;
    }
    child.set_title(title);
    Ok(child)
}

/// Runs the sub agent `child` in the background as a task of `parent`,
/// which gets the answer as a message.
fn background(
    parent: &Context,
    child: Context,
    title: String,
    prompt: String,
    schema: Option<Value>,
) -> ToolOutput {
    let (stop, registration) = AbortHandle::new_pair();
    let sid = child.session_id().to_string();
    let (id, tail) = background_task::add_agent(parent, &title, &sid, stop);
    Report::begin(&child, Sink::Task(tail));
    let started = format!(
        "Agent session {sid} (background task {id}): started. Its answer arrives as a \
         message when it ends. Do other work or end your turn; do not wait for it."
    );
    let parent = parent.clone();
    // Unloading the parent would cancel the run, see `BackgroundTasks`.
    let alive = parent.keep_alive();
    let task = id.clone();
    tokio::spawn(async move {
        let _alive = alive;
        let out = Abortable::new(run(&child, prompt, schema), registration).await;
        // Cancelled: stay silent.
        if !background_task::finish(&parent, &task) {
            return;
        }
        let out = match out {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => ToolOutput {
                output: format!("Agent session {sid}:\nThe agent failed: {e:#}"),
                is_error: true,
                ..ToolOutput::default()
            },
            Err(_) => return,
        };
        let state = if out.is_error { "failed" } else { "ended" };
        parent.notify(
            NoteType::Info,
            &format!("agent task {task} {state}: {title}"),
            "",
            out.is_error,
        );
        parent.send(
            format!("Background agent task {task} {state}.\n{}", out.output),
            true,
        );
    });
    started.into()
}

/// Runs `prompt` as a turn of the sub agent `child` and formats the
/// answer. The turn runs in its own task, so it ends cleanly when the
/// parent's turn is cancelled.
async fn run(child: &Context, prompt: String, schema: Option<Value>) -> Result<ToolOutput> {
    let Some((agent, hub)) = crate::server::acp::daemon(child) else {
        bail!("sub agents work only in the daemon");
    };
    submit::begin(child, schema)?;
    child.state::<Steps>().0.store(0, Ordering::Relaxed);
    let cost = child.session_info().cost;
    let (abort, registration) = AbortHandle::new_pair();
    let _abort = AbortOnDrop(abort.clone());
    let ctx = child.clone();
    let mut task = tokio::spawn(async move {
        let sid = ctx.session_id().as_str();
        let (begin, end) = (|| Ok(()), || ());
        let text = (hub.api_turn(&agent, sid, prompt, registration, begin, end)).await;
        ctx.state::<Report>().0.lock().unwrap().take();
        (text, submit::end(&ctx))
    });
    let (text, job, stop) = match tokio::time::timeout(TIMEOUT, &mut task).await {
        Ok(joined) => {
            let (text, job) = joined?;
            (text, job, None)
        }
        Err(_) => {
            abort.abort();
            let (_, job) = task.await?;
            let stop = format!("ran out of time after {} s", TIMEOUT.as_secs());
            (None, job, Some(stop))
        }
    };
    let steps = child.state::<Steps>().0.load(Ordering::Relaxed);
    let cost = child.session_info().cost - cost;
    let plural = if steps == 1 { "" } else { "s" };
    let head = format!(
        "Agent session {} ({steps} step{plural}, {cost:.2} USD):",
        child.session_id()
    );
    let (body, failed) = answer(text.transpose()?, job, stop);
    Ok(ToolOutput {
        output: format!("{head}\n{body}"),
        is_error: failed,
        ..ToolOutput::default()
    })
}

/// The answer of a run and whether it failed, from its last text, its
/// JSON job and why it stopped early.
fn answer(text: Option<String>, job: Option<submit::Job>, stop: Option<String>) -> (String, bool) {
    let Some(text) = text else {
        let why = stop.unwrap_or_else(|| "the user cancelled it".into());
        return (format!("The agent stopped: {why}."), true);
    };
    if let Some(job) = job {
        return match job.result {
            Some(result) => (result.to_string(), false),
            None => {
                let error = (stop.or(job.error)).unwrap_or_else(|| "no result submitted".into());
                (format!("No valid result: {error}\n\n{text}"), true)
            }
        };
    }
    match stop {
        Some(why) => (format!("The agent stopped: {why}.\n\n{text}"), true),
        None => (text, false),
    }
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use futures::stream::{self, BoxStream, StreamExt};

    use super::*;
    use crate::engine::agent::Agent;
    use crate::engine::extension::{DynExtension, NoFrontend};
    use crate::features::api::preset::{Lock, Restore};
    use crate::provider::{Content, Event, ModelSpec, Provider, Request, StopReason, ToolCallId};
    use crate::server::acp::Hub;

    /// Answers "found it", never in a session that says "@hang@", and
    /// submits `{"n": 1}` first in one that says "@json@".
    struct Child;

    impl Provider for Child {
        fn stream(
            &self,
            req: Request,
            _: &dyn Fn(&mut Value),
        ) -> BoxStream<'static, Result<Event>> {
            let all = format!("{:?}", req.messages);
            if all.contains("@hang@") {
                return stream::pending().boxed();
            }
            let (event, stop) = if all.contains("@json@") && !all.contains("Result accepted") {
                let id = ToolCallId::new("c1");
                let input = json!({"n": 1});
                let call = Content::ToolUse {
                    id,
                    name: submit::NAME,
                    input,
                };
                (Event::Block(call), StopReason::ToolUse)
            } else {
                (Event::TextDelta("found it".into()), StopReason::EndTurn)
            };
            stream::iter([event, Event::Done(stop)].map(Ok)).boxed()
        }
    }

    /// Records the `ToolMeta` of each event.
    #[derive(Default)]
    struct Metas(Mutex<Vec<Value>>);

    impl crate::engine::extension::Frontend for Metas {
        fn event(&self, event: AgentEvent<'_>) {
            if let AgentEvent::ToolMeta { meta, .. } = event {
                self.0.lock().unwrap().push(meta.clone());
            }
        }
    }

    /// Waits until the stored history of `id` contains `text`.
    async fn wait_for(store: &crate::store::Store, id: &SessionId, text: &str) {
        let mut history = String::new();
        for _ in 0..100 {
            history = format!("{:?}", store.history(id).await.unwrap());
            if history.contains(text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{text:?} not in {history}");
    }

    #[tokio::test]
    async fn runs_a_locked_child() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let db = dir.join("sessions.db");
        let mut agent = Agent::new(Arc::new(Child), ModelSpec::new("test", "m"));
        let path = db.clone();
        agent.sessions_db = Some(Arc::new(move |_| path.clone()));
        agent.config_dir = Some(dir.clone());
        let restore: Arc<dyn DynExtension> = Arc::new(Restore {
            config_dir: dir.clone(),
        });
        let own: Vec<Arc<dyn DynExtension>> = vec![Arc::new(SubAgents), Arc::new(Lock)];
        agent.extensions = [vec![restore], crate::builtin(), own].concat();
        let agent = Arc::new(agent);
        let hub = Arc::new(Hub::default());
        let metas = Arc::new(Metas::default());
        // Sees the parent's events instead of the hub's frontend.
        let open = |_| agent.start_session(SessionId::generate(), &dir, vec![], metas.clone());
        let parent = hub.start_api_session(&agent, &dir, open).await.unwrap();
        for f in parent.active_features() {
            parent.set_feature(&f, false).unwrap();
        }
        parent.set_tool_call(Some(ToolCallId::new("p1")));
        let store = parent.store().unwrap().clone();
        let call = |input: Value| AgentTool.run(input, &parent);

        let out = call(json!({"description": "Find x", "prompt": "find x"}))
            .await
            .unwrap();
        let (head, body) = out.output.split_once('\n').unwrap();
        assert_eq!((body, out.is_error), ("found it", false));
        assert!(head.ends_with(" (0 steps, 0.00 USD):"), "{head}");
        let id = head.strip_prefix("Agent session ").unwrap();
        let id = SessionId::new(id.split(' ').next().unwrap());
        let info = store.session(&id).await.unwrap().unwrap();
        assert_eq!(info.title.as_deref(), Some("Find x"));
        let tags = store.tags(std::slice::from_ref(&id)).await.unwrap();
        let parent_tag = format!("parent:{}", parent.session_id());
        assert!(tags[&id].contains(&"agent".into()) && tags[&id].contains(&parent_tag));

        let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
        let out = call(json!({"description": "J", "prompt": "@json@", "schema": schema}))
            .await
            .unwrap();
        let last = metas.0.lock().unwrap().last().cloned().unwrap();
        let progress = &last["rho"]["agent"];
        assert_eq!(progress["steps"], 1, "{last}");
        assert_eq!(progress["recent"][0]["tool"], "SubmitResult", "{last}");
        assert!(
            out.output.ends_with(" (1 step, 0.00 USD):\n{\"n\":1}"),
            "{}",
            out.output
        );
        let bad = json!({"description": "J", "prompt": "x", "schema": {"type": "string"}});
        assert!(call(bad).await.is_err());

        // A cancelled parent turn interrupts the child.
        let child = start(&parent, "Hang").await.unwrap();
        let profile = child.profile();
        assert!(profile.read_only && profile.shows(&crate::engine::tools::READ));
        for hidden in ["Write", "Edit", "Agent", "AskUserQuestion"] {
            assert!(!profile.shows(&ToolName::new(hidden)), "{hidden}");
        }
        // Off in the parent, though the config turns it on.
        assert!(child.active_features().is_empty());
        let turn = run(&child, "@hang@".into(), None);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), turn)
                .await
                .is_err()
        );
        wait_for(&store, child.session_id(), "Interrupted by the user").await;

        // In the background the answer comes as a message, also to an idle
        // parent, and the task list shows the run until then.
        let bg = |prompt| json!({"description": "B", "prompt": prompt, "background": true});
        let out = call(bg("find y")).await.unwrap();
        assert!(
            out.output.contains("(background task 1): started"),
            "{}",
            out.output
        );
        wait_for(
            &store,
            parent.session_id(),
            "Background agent task 1 ended.",
        )
        .await;
        assert!(background_task::running(&parent, false).is_empty());
        let out = call(bg("@hang@")).await.unwrap();
        let tasks = background_task::running(&parent, false);
        let sid = SessionId::new(tasks[0].session.as_deref().unwrap());
        assert!(out.output.starts_with(&format!("Agent session {sid} ")));
        // Lets the turn start; a cancel before leaves the session empty.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(background_task::cancel(
            &parent,
            &background_task::TaskId::new("2")
        ));
        wait_for(&store, &sid, "Interrupted by the user").await;

        // A resumed child stays locked.
        let resumed = (agent.resume_session(&id, &dir, vec![], Arc::new(NoFrontend)))
            .await
            .unwrap();
        assert!(Active::of(&resumed.ctx).is_some_and(|p| p.agent));
        let profile = resumed.ctx.profile();
        assert!(
            profile.read_only
                && !profile.shows(&NAME)
                && profile.shows(&crate::engine::tools::READ)
        );
    }
}
