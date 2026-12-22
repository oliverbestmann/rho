//! Which sessions had a turn end that the user has not seen (ADR 0096).
//! `session/list` sends it as `_meta.rho.unread`. A web client stays attached
//! to every session it opened, so it reports with `_rho/seen` which one is
//! on a visible page.

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::{JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};

use crate::engine::agent::Session;
use crate::engine::extension::Context;

use super::frontend::AcpFrontend;

/// The user sees the session, which is idle.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/seen", response = SeenResponse)]
pub(super) struct SeenRequest {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
pub(super) struct SeenResponse {}

/// A turn ended. Run before the clients hear of it (`Run::drop`), so a
/// `_rho/seen` they answer with comes after it.
pub(super) async fn turn_ended(session: &Session, frontend: &AcpFrontend) {
    if !frontend.watched() {
        set_unread(&session.ctx, true).await;
    }
}

pub(super) async fn set_unread(ctx: &Context, unread: bool) {
    let Some(store) = ctx.store() else { return };
    if let Err(e) = store.set_unread(ctx.session_id(), unread).await {
        eprintln!("rho acp: unread state not saved: {e:#}");
    }
}
