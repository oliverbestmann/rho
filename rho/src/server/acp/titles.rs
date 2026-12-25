//! The titles the model set in a session, for the web client's list (ADR
//! 0098): `_rho/titles` lists them, `_rho/fork` makes a new session of the
//! conversation up to the end of the part under one of them. `session/load`
//! of `<session id>~<seq>` replays what that fork would know, without making
//! it (ADR 0099).

use std::path::Path;
use std::sync::Arc;

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::{Client, JsonRpcRequest, JsonRpcResponse, v1::ConnectionTo};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::engine::agent::{Agent, AgentEvent};
use crate::features::session_title::{fork_title, part};
use crate::store::{self, Store, TitleStart};

use super::State;
use super::frontend::{AcpFrontend, Cursor, To};
use super::hub::Hub;
use super::load::record_history;

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/titles", response = TitlesResponse)]
pub(super) struct TitlesRequest {
    pub session_id: SessionId,
}

/// Oldest first.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
pub(super) struct TitlesResponse {
    pub titles: Vec<TitleStart>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/fork", response = ForkResponse)]
pub(super) struct ForkRequest {
    pub session_id: SessionId,
    /// `seq` of the title.
    pub seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
pub(super) struct ForkResponse {
    /// The new session.
    pub session_id: SessionId,
}

/// Reads the store only: `/cwd:change` closes the session for a moment, and
/// the web client asks when that turn starts.
pub(super) async fn titles(agent: &Agent, req: TitlesRequest) -> Result<TitlesResponse> {
    let cwd = std::env::current_dir()?;
    let Some(store) = agent.open_store(&cwd).await? else {
        return Ok(TitlesResponse { titles: vec![] });
    };
    let id = resolve(&store, store::SessionId::new(&*req.session_id.0)).await?;
    let titles = store.title_starts(&id).await?;
    Ok(TitlesResponse { titles })
}

/// Reads the store only, so a running turn does not matter, except for the
/// last title: its part has no end yet. The connection need not have opened
/// the session.
pub(super) async fn fork(agent: &Agent, hub: &Hub, req: ForkRequest) -> Result<ForkResponse> {
    let cwd = std::env::current_dir()?;
    let store = agent.open_store(&cwd).await?;
    let store = store.context("sessions are not saved")?;
    let id = resolve(&store, store::SessionId::new(&*req.session_id.0)).await?;
    let last = store.title_starts(&id).await?.pop();
    if last.is_some_and(|t| t.seq == req.seq) && hub.busy(&req.session_id) {
        bail!("a turn is running under this title, wait until it ends");
    }
    let to = fork_title(&store, &id, req.seq).await?;
    Ok(ForkResponse {
        session_id: SessionId::new(to.to_string()),
    })
}

/// The session `id` stands for: itself, or the one it joined (ADR 0065).
async fn resolve(store: &Store, id: store::SessionId) -> Result<store::SessionId> {
    let info = store.session(&id).await?;
    Ok(info.and_then(|s| s.alias_of).unwrap_or(id))
}

/// The session and `seq` of the title in `<session id>~<seq>`.
pub(super) fn parse(sid: &SessionId) -> Option<(store::SessionId, i64)> {
    let (id, seq) = sid.0.split_once('~')?;
    Some((store::SessionId::new(id), seq.parse().ok()?))
}

/// `session/load` of `sid`, which `parse` gave `id` and `seq` for: only a
/// transcript, no session runs behind it.
pub(super) async fn view(
    state: &State,
    cx: &ConnectionTo<Client>,
    sid: &SessionId,
    (id, seq): (store::SessionId, i64),
    cwd: &Path,
    since: Option<Cursor>,
) -> Result<Arc<AcpFrontend>> {
    let store = state.agent.open_store(cwd).await?;
    let store = store.context("sessions are not saved")?;
    let id = resolve(&store, id).await?;
    let titles = store.title_starts(&id).await?;
    let (title, end) = part(&titles, seq)?;
    let messages = store.messages_before(&id, end).await?;
    let messages: Vec<_> = messages.into_iter().map(|m| (m.epoch, m.message)).collect();
    let (diffs, outputs) = (store.diffs(&id).await?, store.outputs(&id).await?);
    let frontend = AcpFrontend::new(cwd);
    record_history(&frontend, &messages, &diffs, &outputs);
    frontend.attach_replayed(state.viewer(cx, sid, false), since);
    frontend.send(AgentEvent::Title(title), To::Only(state.conn));
    // shortcut: kept until the connection ends or closes it, for its
    // images; drop old ones if clients open many.
    let mut views = state.views.lock().unwrap();
    views.insert(sid.clone(), frontend.clone());
    Ok(frontend)
}
