pub mod cli;
pub(crate) mod config;
pub mod engine;
pub mod features;
pub(crate) mod metrics;
pub mod server;
pub mod store;

use std::path::PathBuf;

pub use cli::{Options, run};
pub use engine::tools::builtin;
pub use rho_provider as provider;
pub use rho_provider::{anthropic, auth, copilot, id, id_type, openai_chat};

/// `$XDG_CONFIG_HOME/rho`, else `~/.config/rho`.
pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
        .join("rho")
}
