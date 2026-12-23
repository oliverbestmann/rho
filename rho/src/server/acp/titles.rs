//! The titles the model set in a session, for the web client's list (ADR
//! 0098): `_rho/titles` lists them, `_rho/fork` makes a new session of the
//! conversation up to the end of the part under one of them.

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::{JsonRpcRequest, JsonRpcResponse};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::features::session_title::fork_title;
use crate::store::TitleStart;

use super::ConnId;
use super::hub::Hub;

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

pub(super) async fn titles(hub: &Hub, conn: ConnId, req: TitlesRequest) -> Result<TitlesResponse> {
    let (_, ctx, _) = hub
        .session(&req.session_id, conn)
        .context("unknown session")?;
    let titles = match ctx.store() {
        Some(store) => store.title_starts(ctx.session_id()).await?,
        None => vec![],
    };
    Ok(TitlesResponse { titles })
}

/// Reads the store only, so a running turn does not matter, except for the
/// last title: its part has no end yet.
pub(super) async fn fork(hub: &Hub, conn: ConnId, req: ForkRequest) -> Result<ForkResponse> {
    let (_, ctx, _) = hub
        .session(&req.session_id, conn)
        .context("unknown session")?;
    let store = ctx.store().context("sessions are not saved")?;
    let last = store.title_starts(ctx.session_id()).await?.pop();
    if last.is_some_and(|t| t.seq == req.seq) && hub.busy(&req.session_id) {
        bail!("a turn is running under this title, wait until it ends");
    }
    let to = fork_title(store, ctx.session_id(), req.seq).await?;
    Ok(ForkResponse {
        session_id: SessionId::new(to.to_string()),
    })
}
