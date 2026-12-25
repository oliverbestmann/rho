//! Prompts queued in rho while a turn runs (ADR 0062), so they are sent
//! even when the client that queued them is gone, e.g. a phone with its
//! screen off. Zed keeps its own queue.

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::{JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};

/// Queues a prompt; it starts right away if the session is idle, also
/// before prompts that a stop holds.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/queue", response = QueueResponse)]
pub(super) struct QueueRequest {
    pub session_id: SessionId,
    pub text: String,
    /// Into the running turn instead, with the next tool results, e.g. a
    /// comment on an approved plan (ADR 0076). Starts a turn when idle.
    #[serde(default)]
    pub steer: bool,
    /// Runs next, before the others that wait and even if the turn is
    /// stopped, e.g. comments that go with "Request changes".
    #[serde(default)]
    pub first: bool,
}

/// Removes a queued prompt; one that started or is gone already is fine.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/unqueue", response = QueueResponse)]
pub(super) struct UnqueueRequest {
    pub session_id: SessionId,
    pub id: u64,
    /// Steers the removed prompt into the running turn, like `_rho/queue`
    /// with `steer`. Nothing happens if it started already.
    #[serde(default)]
    pub steer: bool,
    /// Stops the running turn and runs the prompt next instead of removing
    /// it. Nothing happens if it started already.
    #[serde(default)]
    pub now: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
pub(super) struct QueueResponse {}

/// A queued prompt; the clients get the queue in `_meta.rho.queue`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct Queued {
    pub id: u64,
    pub text: String,
    /// Starts even if the queue is held.
    #[serde(skip)]
    pub first: bool,
}
