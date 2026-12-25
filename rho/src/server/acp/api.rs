//! What the HTTP API for other applications (`crate::features::api`) needs
//! from the hub: its sessions open here like a client's, so the web client
//! can watch them, and its runs are turns of them.

use std::path::Path;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{ContentBlock, ContentChunk, SessionId, SessionUpdate};
use futures::future::{AbortRegistration, Abortable};

use crate::engine::agent::{Agent, Session};
use crate::engine::extension::{Context, Frontend};
use crate::provider::{self, Content, Role};
use crate::store;

use super::config::config_options;
use super::frontend::AcpFrontend;
use super::load::record_stored;
use super::{Hub, commands, interrupted, next_queued, register};

impl Hub {
    /// Opens a new session of the API that `start` starts in `cwd`, and
    /// returns its context.
    pub(crate) async fn start_api_session<F>(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        cwd: &Path,
        start: impl FnOnce(Arc<dyn Frontend>) -> F,
    ) -> anyhow::Result<Context>
    where
        F: Future<Output = anyhow::Result<Session>>,
    {
        let frontend = AcpFrontend::new(cwd);
        let session = start(frontend.clone()).await?;
        let sid = SessionId::new(session.ctx.session_id().as_str());
        let ctx = session.ctx.clone();
        frontend.remember(config_options(&session));
        let commands = commands(agent, &session);
        register(agent, self, &sid, session, frontend, commands);
        Ok(ctx)
    }

    /// Opens the stored session `info` for a run of the API or a message
    /// (`message::deliver`), unless it is open already, and returns its
    /// context.
    pub(crate) async fn open_api_session(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        info: &store::SessionInfo,
    ) -> anyhow::Result<Context> {
        let sid = SessionId::new(info.id.as_str());
        let _opening = self.opening.lock().await;
        if let Some((_, ctx, _, _)) = self.open(&sid) {
            return Ok(ctx);
        }
        let frontend = AcpFrontend::new(&info.cwd);
        let session = agent
            .resume_session(
                &info.id,
                &info.cwd,
                info.additional_dirs.clone(),
                frontend.clone(),
            )
            .await?;
        // For clients that open it later.
        record_stored(&frontend, &session).await?;
        frontend.remember(config_options(&session));
        let (ctx, commands) = (session.ctx.clone(), commands(agent, &session));
        register(agent, self, &sid, session, frontend, commands);
        Ok(ctx)
    }

    /// Runs `prompt` as a turn of the open session `sid`, marked as a run of
    /// the API (`AcpFrontend::set_api_run`). Returns the model's last text,
    /// or `None` if `cancel` or a client (`session/cancel`) aborted it, also
    /// while it waited for a user's turn. `begin` and `end` run around the
    /// turn, not during that wait.
    pub(crate) async fn api_turn(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        sid: &str,
        prompt: String,
        cancel: AbortRegistration,
        begin: impl FnOnce() -> anyhow::Result<()>,
        end: impl FnOnce(),
    ) -> Option<anyhow::Result<String>> {
        let sid = SessionId::new(sid);
        let Some((session, frontend, run, registration)) = self.start_run(&sid, None) else {
            return Some(Err(anyhow::anyhow!("the session is not open")));
        };
        // Out here, so they outlive an aborted turn.
        let (mut held, mut marked) = (None, None);
        let turn = async {
            let session = held.insert(session.lock().await);
            marked = Some(ApiRun::mark(&frontend));
            begin()?;
            let block = ContentBlock::from(prompt.as_str());
            frontend.echo(
                SessionUpdate::UserMessageChunk(ContentChunk::new(block)),
                None,
            );
            let before = session.history.len();
            // Not `turn`: a prompt of the API runs no slash commands.
            let stop = agent.run(session, vec![Content::text(prompt)]).await?;
            anyhow::Ok((stop, last_text(&session.history, before)))
        };
        let outcome = Abortable::new(Abortable::new(turn, registration), cancel).await;
        let result = outcome.ok().and_then(Result::ok);
        if let Some(session) = &mut held {
            if result.is_none() {
                interrupted(session).await;
            }
            end();
        }
        drop(held);
        drop(marked);
        let normally = matches!(result, Some(Ok((provider::StopReason::EndTurn, _))));
        next_queued(agent, self, &sid, Some(normally), Some(run));
        result.map(|r| r.map(|(_, text)| text))
    }
}

/// Marks a run of the API on the frontend until dropped, also when the
/// turn panics, so clients can prompt again.
struct ApiRun<'a>(&'a AcpFrontend);

impl<'a> ApiRun<'a> {
    fn mark(frontend: &'a AcpFrontend) -> Self {
        frontend.set_api_run(true);
        Self(frontend)
    }
}

impl Drop for ApiRun<'_> {
    fn drop(&mut self) {
        self.0.set_api_run(false);
    }
}

/// The text of the last answer with text since `history[before]`, or of
/// any if a compaction shortened the history.
/// shortcut: after a compaction during the run the text can be from before
/// the run; count the run's answers if clients need it exact.
fn last_text(history: &[provider::Message], before: usize) -> String {
    fn texts(m: &provider::Message) -> Vec<&str> {
        let texts = m.content.iter().filter_map(|c| match c {
            Content::Text { text } => Some(text.as_str()),
            _ => None,
        });
        texts.collect()
    }
    let added = history.get(before..).unwrap_or(history);
    added
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .map(texts)
        .find(|t| !t.is_empty())
        .map(|t| t.join("\n\n"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_text_of_the_run() {
        let msg = |role, content: Vec<Content>| provider::Message { role, content };
        let history = vec![
            msg(Role::Assistant, vec![Content::text("old")]),
            msg(Role::User, vec![Content::text("q")]),
            msg(
                Role::Assistant,
                vec![Content::text("a"), Content::text("b")],
            ),
            msg(Role::User, vec![Content::text("tool result")]),
            msg(Role::Assistant, vec![]),
        ];
        assert_eq!(last_text(&history, 1), "a\n\nb");
        assert_eq!(last_text(&history, 3), "");
        assert_eq!(last_text(&history, 9), "a\n\nb", "after a compaction");
    }
}
