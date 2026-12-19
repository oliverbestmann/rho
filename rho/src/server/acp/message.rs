//! Messages between sessions (`crate::features::session_message`, ADR
//! 0088): the hub opens the target if it is not loaded and hands it the
//! message.

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use agent_client_protocol::v1::schema::SessionId;
use anyhow::bail;

use crate::engine::agent::{Agent, push_user};
use crate::engine::extension::Context;
use crate::provider::{Content, NoteType};
use crate::store;

use super::Hub;

/// The daemon's agent and hub, for a session's messages to others. Set by
/// `register`; empty outside the daemon (`rho` one-shot runs).
#[derive(Default)]
pub(crate) struct Messenger(OnceLock<(Weak<Agent>, Weak<Hub>)>);

impl Messenger {
    pub(super) fn set(ctx: &Context, agent: &Arc<Agent>, hub: &Arc<Hub>) {
        let handle = (Arc::downgrade(agent), Arc::downgrade(hub));
        let _ = ctx.state::<Messenger>().0.set(handle);
    }
}

/// The daemon's agent and hub for the session of `ctx`, `None` outside
/// the daemon.
pub(crate) fn daemon(ctx: &Context) -> Option<(Arc<Agent>, Arc<Hub>)> {
    let messenger = ctx.state::<Messenger>();
    let (agent, hub) = messenger.0.get()?;
    Some((agent.upgrade()?, hub.upgrade()?))
}

/// A message for another session.
pub(crate) struct Message {
    /// The title of the note the target's user sees, with `text`.
    pub(crate) title: String,
    pub(crate) text: String,
    /// What the target's model gets.
    pub(crate) note: String,
    /// The target runs a turn for it now, else it waits for the next one.
    pub(crate) start_turn: bool,
}

/// Delivers `msg` from the session of `from` to the stored session
/// `target`, which opens without a client if it is not loaded.
pub(crate) async fn deliver(
    from: &Context,
    target: &store::SessionInfo,
    msg: Message,
) -> anyhow::Result<()> {
    let Some((agent, hub)) = daemon(from) else {
        bail!("messages to other sessions work only in the daemon");
    };
    let ctx = hub.open_api_session(&agent, target).await?;
    ctx.notify(NoteType::Message, &msg.title, &msg.text, false);
    let sid = SessionId::new(target.id.as_str());
    // A running turn gets it with its next tool result; an idle one with a
    // triggered run (`watch_inbox`).
    if msg.start_turn || hub.busy(&sid) {
        ctx.send(msg.note, msg.start_turn);
        return Ok(());
    }
    // Saved now: the inbox is lost if the session unloads before its next
    // turn.
    let Some((session, ..)) = hub.open(&sid) else {
        bail!("the session closed");
    };
    // A save holds it for a moment, a turn that just started for long.
    match tokio::time::timeout(Duration::from_secs(5), session.lock()).await {
        Ok(mut session) => {
            push_user(&mut session.history, vec![Content::system_note(msg.note)]);
            session.save().await;
        }
        Err(_) => ctx.send(msg.note, false),
    }
    Ok(())
}
