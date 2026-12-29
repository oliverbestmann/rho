//! What the daemon serves: ACP on stdio and WebSocket, the model APIs and
//! uploads.

pub mod acp;
pub mod acp_ws;
pub(crate) mod api;
pub(crate) mod uploads;
