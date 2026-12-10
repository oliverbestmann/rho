//! What the HTTP API for other applications (`crate::features::api`) needs
//! from the hub: its sessions open here like a client's, so the web client
//! can watch them, and its runs are turns of them.

use std::path::Path;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{ContentBlock, ContentChunk, SessionId, SessionUpdate};
use futures::future::Abortable;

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

    /// Opens the stored session `info` for a run of the API, unless it is
    /// open already, and returns its context.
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
    /// or `None` if the turn was aborted (`abort`).
    pub(crate) async fn api_turn(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        sid: &str,
        prompt: String,
    ) -> Option<anyhow::Result<String>> {
        let sid = SessionId::new(sid);
        let Some((session, frontend, run, registration)) = self.start_run(&sid, None) else {
            return Some(Err(anyhow::anyhow!("the session is not open")));
        };
        frontend.set_api_run(true);
        let block = ContentBlock::from(prompt.as_str());
        frontend.echo(
            SessionUpdate::UserMessageChunk(ContentChunk::new(block)),
            None,
        );
        let mut session = session.lock().await;
        let before = session.history.len();
        // Not `turn`: a prompt of the API runs no slash commands.
        let outcome = Abortable::new(
            agent.run(&mut session, vec![Content::text(prompt)]),
            registration,
        )
        .await;
        let result = match outcome {
            Ok(Ok(stop)) => Some(Ok((stop, last_text(&session.history, before)))),
            Ok(Err(e)) => Some(Err(e)),
            Err(_aborted) => {
                interrupted(&mut session).await;
                None
            }
        };
        drop(session);
        frontend.set_api_run(false);
        let normally = matches!(result, Some(Ok((provider::StopReason::EndTurn, _))));
        next_queued(agent, self, &sid, Some(normally), Some(run));
        result.map(|r| r.map(|(_, text)| text))
    }

    /// Aborts the runs of the session `sid`, like `session/cancel`.
    /// shortcut: a run that has not reached `api_turn` yet goes on; check
    /// a cancelled flag there if clients cancel that early.
    pub(crate) fn abort(&self, sid: &str) {
        self.abort_if(&SessionId::new(sid), |_| true);
    }
}

/// The text of the last answer with text since `history[before]`, or of
/// any if a compaction shortened the history.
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
