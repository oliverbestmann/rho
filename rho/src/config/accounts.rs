//! `"accounts"` in `config.d` (ADR 0106): named accounts (aliases) for the
//! built-in providers (`anthropic`, `github-copilot`).
//!
//! ```json
//! { "accounts": {
//!     "work": { "provider": "anthropic" },
//!     "private": { "provider": "anthropic" },
//!     "copilot-work": { "provider": "github-copilot" }
//! } }
//! ```
//!
//! The default `anthropic` and `github-copilot` accounts are ordinary entries
//! whose alias equals their provider name.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::anthropic;
use crate::copilot;
use crate::provider::ProviderName;

pub const KEY: &str = "accounts";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum ProviderKind {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "github-copilot")]
    GitHubCopilot,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub provider: ProviderKind,
}

const BUILTIN: [(ProviderName, ProviderKind); 2] = [
    (anthropic::NAME, ProviderKind::Anthropic),
    (copilot::KEY, ProviderKind::GitHubCopilot),
];

/// Configured accounts plus the default `anthropic` and `github-copilot`
/// entries.
pub fn with_builtin(config: &Value) -> Result<BTreeMap<ProviderName, Account>> {
    let raw: BTreeMap<String, Account> = super::section(config, KEY)?;
    let mut accounts = BTreeMap::new();
    for (name, account) in raw {
        if !valid_alias(&name) {
            bail!(
                "{}: {KEY}: invalid alias {name:?} (must be non-empty and contain no '/', parentheses or whitespace)",
                super::DIR
            );
        }
        if let Some((_, expected)) = BUILTIN.iter().find(|(b, _)| b.as_str() == name)
            && account.provider != *expected
        {
            bail!(
                "{}: {KEY}: built-in account {name:?} must use its own provider",
                super::DIR
            );
        }
        accounts.insert(ProviderName::new(name), account);
    }
    for (name, provider) in BUILTIN {
        accounts.entry(name).or_insert(Account { provider });
    }
    Ok(accounts)
}

/// Refuses remote names that collide with an account name.
pub fn check_remotes(
    accounts: &BTreeMap<ProviderName, Account>,
    remotes: &crate::openai_chat::Config,
) -> Result<()> {
    for name in remotes.keys() {
        if accounts.contains_key(&ProviderName::new(name.clone())) {
            bail!(
                "{}: remote {name:?} collides with an account of the same name",
                super::DIR
            );
        }
    }
    Ok(())
}

/// Valid alias: non-empty, no `/` (splits `provider/model`), no parentheses
/// (web `splitModel`), no whitespace.
fn valid_alias(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '(' | ')') || c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_and_valid_aliases() {
        let defaults = with_builtin(&json!({})).unwrap();
        assert_eq!(defaults.len(), 2);
        assert_eq!(defaults[&anthropic::NAME].provider, ProviderKind::Anthropic);
        assert_eq!(
            defaults[&copilot::KEY].provider,
            ProviderKind::GitHubCopilot
        );

        let config = json!({
            "accounts": {
                "work": { "provider": "anthropic" },
                "private": { "provider": "anthropic" },
                "copilot-work": { "provider": "github-copilot" },
                "anthropic": { "provider": "anthropic" }
            }
        });
        let accounts = with_builtin(&config).unwrap();
        assert_eq!(accounts.len(), 5);
        assert_eq!(
            accounts[&ProviderName::new("work")].provider,
            ProviderKind::Anthropic
        );
        assert_eq!(
            accounts[&ProviderName::new("copilot-work")].provider,
            ProviderKind::GitHubCopilot
        );
    }

    #[test]
    fn rejects_invalid_aliases_and_fields() {
        for bad in ["", "a/b", "a b", "a\tb", "work(1)", "work)"] {
            let err = with_builtin(&json!({ "accounts": { bad: { "provider": "anthropic" } } }))
                .unwrap_err()
                .to_string();
            assert!(err.contains("invalid alias"), "{bad:?}: {err}");
        }
        assert!(
            with_builtin(&json!({ "accounts": { "work": { "provider": "openai" } } })).is_err()
        );
        assert!(
            with_builtin(
                &json!({ "accounts": { "work": { "provider": "anthropic", "extra": 1 } } })
            )
            .is_err()
        );
        let err =
            with_builtin(&json!({ "accounts": { "anthropic": { "provider": "github-copilot" } } }))
                .unwrap_err()
                .to_string();
        assert!(err.contains("built-in account"), "{err}");
    }

    #[test]
    fn rejects_remote_collisions() {
        let accounts =
            with_builtin(&json!({ "accounts": { "work": { "provider": "anthropic" } } })).unwrap();
        let remotes: crate::openai_chat::Config =
            serde_json::from_value(json!({ "work": { "url": "http://h/v1" } })).unwrap();
        let err = check_remotes(&accounts, &remotes).unwrap_err().to_string();
        assert!(err.contains("collides with an account"), "{err}");

        let ok: crate::openai_chat::Config =
            serde_json::from_value(json!({ "home": { "url": "http://h/v1" } })).unwrap();
        check_remotes(&accounts, &ok).unwrap();
    }
}
