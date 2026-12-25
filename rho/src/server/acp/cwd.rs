//! `/cwd:change <dir>` and `/cwd:add <dir>` (ADR 0079): the user moves a
//! session to another directory or gives it one more. Slash commands, not
//! tools, so the model cannot call them.

use std::path::PathBuf;
use std::sync::Arc;

use agent_client_protocol::v1::schema::{
    ConfigOptionUpdate, PromptResponse, SessionId, SessionInfoUpdate, SessionUpdate, StopReason,
};
use agent_client_protocol::{Client, Error, v1::ConnectionTo, v1::Responder};
use anyhow::{Context as _, bail};

use crate::engine::agent::{Agent, push_user};
use crate::engine::extension::ClientMcpServers;
use crate::provider::{Content, NoteType};

use super::State;
use super::dirs;
use super::frontend::{Cursor, To};
use super::load::{Opened, Replay, open_stored, ready};
use super::update::{meta, reload_update};

pub(super) const CHANGE: &str = "cwd:change";
pub(super) const ADD: &str = "cwd:add";

/// Runs `/cwd:change` or `/cwd:add` (`name`) in `sid` and answers its prompt.
pub(super) async fn run(
    agent: &Arc<Agent>,
    state: &Arc<State>,
    cx: &ConnectionTo<Client>,
    sid: SessionId,
    name: &str,
    arg: String,
    responder: Responder<PromptResponse>,
) -> Result<(), Error> {
    let done = || PromptResponse::new(StopReason::EndTurn);
    if name == ADD {
        return match add(agent, state, &sid, &arg).await {
            Ok(()) => responder.respond(done()),
            Err(e) => responder.respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
        };
    }
    let (opened, old, new) = match change(agent, state, cx, &sid, &arg).await {
        Ok(changed) => changed,
        Err(e) => {
            return responder.respond_with_error(Error::invalid_params().data(format!("{e:#}")));
        }
    };
    let Opened {
        frontend,
        options,
        commands,
        resume,
        ..
    } = opened;
    responder.respond(done())?;
    // The client still shows the directory and options from before.
    let cwd = meta(serde_json::json!({ "rho": { "cwd": new } }));
    let info = SessionUpdate::SessionInfoUpdate(SessionInfoUpdate::new().meta(cwd));
    frontend.send_update(info, To::Only(state.conn));
    let update = SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options));
    frontend.send_update(update, To::Only(state.conn));
    ready(agent, state, cx, &sid, &frontend, commands, resume)?;
    if let Some((session, ..)) = state.hub.session(&sid, state.conn) {
        let mut session = session.lock().await;
        let (old, new) = (old.display(), new.display());
        session.ctx.notify(
            NoteType::Info,
            "Working directory changed",
            &format!("{old} → {new}"),
            false,
        );
        let note = format!(
            "The user changed the working directory from {old} to {new} and removed the \
             additional directories. Relative paths now start at {new}."
        );
        push_user(&mut session.history, vec![Content::system_note(note)]);
        session.save().await;
    }
    Ok(())
}

/// The directory `arg` names for a session in `cwd`; for the web client
/// only under `$HOME` or `/tmp`, like its new sessions.
fn dir(state: &State, cwd: &std::path::Path, arg: &str) -> anyhow::Result<PathBuf> {
    let roots = state.web_limits.then(dirs::roots);
    dirs::dir_in(cwd, arg, roots.as_deref())
}

/// The open session `sid`, if nothing runs or waits in its queue.
fn idle_session(state: &State, sid: &SessionId) -> anyhow::Result<super::SharedSession> {
    let (session, ..) = state
        .hub
        .session(sid, state.conn)
        .context("unknown session")?;
    if !state.hub.idle(sid) {
        bail!(super::NOT_IDLE);
    }
    Ok(session)
}

/// Adds `arg` to the additional directories of the open session.
async fn add(agent: &Agent, state: &State, sid: &SessionId, arg: &str) -> anyhow::Result<()> {
    let session = idle_session(state, sid)?;
    let mut session = session.lock().await;
    let dir = dir(state, &session.roots()[0], arg)?;
    if session.roots().contains(&dir) {
        bail!("{} is in the session already", dir.display());
    }
    let dirs = [&session.roots()[1..], &[dir]].concat();
    agent.set_additional_dirs(&mut session, dirs);
    session.save().await;
    Ok(())
}

/// Moves the session `sid` stands for to `arg` in the store, ends it and
/// opens it there for the connection with a full replay. Other connections
/// that look at it lose it and are told to load it again. Returns the old and
/// new cwd too.
async fn change(
    agent: &Arc<Agent>,
    state: &Arc<State>,
    cx: &ConnectionTo<Client>,
    sid: &SessionId,
    arg: &str,
) -> anyhow::Result<(Opened, PathBuf, PathBuf)> {
    let session = idle_session(state, sid)?;
    let (old, new, target, client_mcps) = {
        let mut session = session.lock().await;
        let old = session.roots()[0].clone();
        let new = dir(state, &old, arg)?;
        if new == old {
            bail!("the session is in {} already", new.display());
        }
        session.save().await;
        let store = session.ctx.store().context("sessions are not saved")?;
        // Nobody loads it from the store before the move is saved.
        let _opening = state.hub.opening.lock().await;
        // A prompt may have come while this waited.
        let (target, entry) = state.hub.remove_idle(sid).context(super::NOT_IDLE)?;
        if let Err(e) = store.set_cwd(session.ctx.session_id(), &new).await {
            state.hub.restore(target, entry);
            return Err(e);
        }
        let others = To::Except(state.conn);
        entry.frontend.send_update(reload_update(), others);
        drop(entry);
        let client_mcps = session
            .ctx
            .state::<ClientMcpServers>()
            .0
            .lock()
            .unwrap()
            .clone();
        (old, new, target, client_mcps)
    };
    // The last reference: the session ends here.
    drop(session);
    // A client that keeps a cursor (the web client) starts over.
    let replay = Replay::Since(Some(Cursor::default()));
    let opened = open_stored(agent, state, cx, &target, sid, new.clone(), vec![], replay).await?;
    // The client sent its MCP servers with load or new, not again now.
    *opened.ctx.state::<ClientMcpServers>().0.lock().unwrap() = client_mcps;
    Ok((opened, old, new))
}
