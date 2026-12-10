//! The agent loop and what it needs: sessions, extension hooks, tools,
//! profiles, features, the sandbox and compaction.

pub mod agent;
pub mod compact;
pub mod extension;
pub mod feature;
pub(crate) mod form;
pub mod models;
pub(crate) mod profile;
pub(crate) mod prompt;
pub mod sandbox;
pub mod tools;
