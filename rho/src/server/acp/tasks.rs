//! The session's background tasks for the user: clients get the list in
//! `_meta.rho.tasks` on every change, fetch the last output lines with
//! `_rho/tasks` and stop a task with `_rho/task/cancel`.

use agent_client_protocol::v1::schema::SessionId;
use agent_client_protocol::{JsonRpcRequest, JsonRpcResponse};
use serde::{Deserialize, Serialize};

use crate::engine::extension::RunningTask;

/// The running tasks with their last output line.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/tasks", response = TasksResponse)]
pub(super) struct TasksRequest {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
pub(super) struct TasksResponse {
    pub tasks: Vec<RunningTask>,
}

/// Stops a task; the model learns of it with its next step. One that ended is fine.
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/task/cancel", response = CancelResponse)]
pub(super) struct CancelRequest {
    pub session_id: SessionId,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
pub(super) struct CancelResponse {}
