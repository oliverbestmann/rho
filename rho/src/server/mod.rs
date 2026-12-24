//! What the daemon serves: ACP on stdio and WebSocket, the model APIs,
//! uploads and text to speech.

pub mod acp;
pub mod acp_ws;
pub(crate) mod api;
pub(crate) mod tts;
pub(crate) mod uploads;
