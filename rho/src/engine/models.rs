//! `"models"` in the config (`config.d`): which models a session may use,
//! which one it starts with and which one compacts, by the session's cwd.
//! Rules are keyed by path.
//!
//! ```json
//! { "models": {
//!     "~/github": { "allow": ["github-copilot/*"],
//!       "default": "github-copilot/claude-sonnet-5.5",
//!       "compact": "github-copilot/claude-haiku-5.5" },
//!     "~/github/sandbox-repo": { "allow": ["*"] }
//! } }
//! ```
//!
//! Each key is inherited on its own: the longest rule path containing the
//! cwd that sets it wins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::provider::ModelSpec;

/// Config id of the model option for paths without a rule.
pub const MODEL_KEY: &str = "model";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(try_from = "BTreeMap<String, RawRule>")]
pub struct Config {
    rules: Vec<Rule>,
}

#[derive(Clone, Debug)]
struct Rule {
    path: PathBuf,
    /// `path` as written, for the model option's config id.
    written: String,
    allow: Option<Arc<[Pattern]>>,
    default: Option<ModelSpec>,
    compact: Option<ModelSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    allow: Option<Arc<[Pattern]>>,
    default: Option<ModelSpec>,
    compact: Option<ModelSpec>,
}

impl TryFrom<BTreeMap<String, RawRule>> for Config {
    type Error = anyhow::Error;

    fn try_from(raw: BTreeMap<String, RawRule>) -> Result<Self> {
        let mut rules = vec![];
        for (written, r) in raw {
            let mut path = PathBuf::from(&written);
            crate::engine::sandbox::expand(std::iter::once(&mut path))?;
            rules.push(Rule {
                path,
                written,
                allow: r.allow,
                default: r.default,
                compact: r.compact,
            });
        }
        Ok(Self { rules })
    }
}

/// A `provider/model` name where `*` matches anything, `/` included:
/// `*`, `anthropic/*`, `home/anthropic/*`, `*/claude-*`.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct Pattern {
    source: String,
    regex: regex::Regex,
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl TryFrom<String> for Pattern {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Self> {
        let named = s
            .split_once('/')
            .is_some_and(|(p, m)| !p.is_empty() && !m.is_empty());
        if s != "*" && !named {
            bail!("model pattern must be `*` or `provider/model`, got {s:?}");
        }
        let regex = format!("^{}$", regex::escape(&s).replace(r"\*", ".*"));
        Ok(Self {
            regex: regex::Regex::new(&regex)?,
            source: s,
        })
    }
}

impl Pattern {
    pub fn matches(&self, spec: &ModelSpec) -> bool {
        self.regex.is_match(&spec.to_string())
    }
}

/// What applies to one cwd.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    /// `None`: every model.
    pub allow: Option<Arc<[Pattern]>>,
    pub default: Option<ModelSpec>,
    pub compact: Option<ModelSpec>,
    /// Config id of the model option, so clients remember a pick per rule.
    pub key: String,
}

impl Policy {
    pub fn allows(&self, spec: &ModelSpec) -> bool {
        allows(self.allow.as_deref(), spec)
    }
}

pub(crate) fn allows(allow: Option<&[Pattern]>, spec: &ModelSpec) -> bool {
    allow.is_none_or(|a| a.iter().any(|p| p.matches(spec)))
}

impl Config {
    /// The config key.
    pub const KEY: &str = "models";

    pub fn policy(&self, cwd: &Path) -> Policy {
        // The longest path. `~/x` and its expansion are equal; then the later key.
        let first = |f: fn(&Rule) -> bool| {
            self.rules
                .iter()
                .enumerate()
                .filter(|(_, r)| f(r) && cwd.starts_with(&r.path))
                .max_by_key(|(i, r)| (r.path.components().count(), *i))
                .map(|(_, r)| r)
        };
        Policy {
            allow: first(|r| r.allow.is_some()).and_then(|r| r.allow.clone()),
            default: first(|r| r.default.is_some()).and_then(|r| r.default.clone()),
            compact: first(|r| r.compact.is_some()).and_then(|r| r.compact.clone()),
            key: first(|r| r.allow.is_some() || r.default.is_some())
                .map_or(MODEL_KEY.into(), |r| format!("{MODEL_KEY}:{}", r.written)),
        }
    }

    /// Fails if a rule path would start sessions on a model it does not
    /// allow. `model` and `compact` are the fallbacks; `None` if given
    /// explicitly (`-m`, `RHO_COMPACT_MODEL`), those are checked per session.
    /// The policy only changes at rule paths, so checking those covers all.
    pub fn check(&self, model: Option<&ModelSpec>, compact: Option<&ModelSpec>) -> Result<()> {
        for rule in &self.rules {
            let p = self.policy(&rule.path);
            let start = model.map(|m| p.default.as_ref().unwrap_or(m));
            let cheap = compact.map(|c| p.compact.as_ref().unwrap_or(c));
            for (what, spec) in [("default", start), ("compaction", cheap)] {
                if let Some(spec) = spec.filter(|s| !p.allows(s)) {
                    bail!(
                        "{}: {}: the {what} model {spec} is not allowed in {}",
                        crate::config::DIR,
                        Self::KEY,
                        rule.written
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: &str) -> Config {
        serde_json::from_str(json).unwrap()
    }

    fn spec(s: &str) -> ModelSpec {
        s.parse().unwrap()
    }

    const RULES: &str = r#"{
        "/w": { "allow": ["cop/*"], "default": "cop/big", "compact": "cop/small" },
        "/w/free": { "allow": ["*"] },
        "/w/opus": { "default": "cop/opus" },
        "/w/free/x": { "compact": "any/m" }
    }"#;

    #[test]
    fn keys_inherit_separately() {
        let c = config(RULES);
        let p = c.policy(Path::new("/w/repo"));
        assert_eq!(p.default, Some(spec("cop/big")));
        assert_eq!(p.compact, Some(spec("cop/small")));
        assert!(p.allows(&spec("cop/x")) && !p.allows(&spec("other/x")));
        assert_eq!(p.key, "model:/w");

        let p = c.policy(Path::new("/w/free/x/y"));
        assert!(p.allows(&spec("other/x")));
        assert_eq!(p.default, Some(spec("cop/big")));
        assert_eq!(p.compact, Some(spec("any/m")));
        // `compact` alone does not split the remembered pick.
        assert_eq!(p.key, "model:/w/free");

        let p = c.policy(Path::new("/w/opus"));
        assert_eq!(p.default, Some(spec("cop/opus")));
        assert!(!p.allows(&spec("other/x")));
    }

    #[test]
    fn matches_whole_components() {
        let c = config(RULES);
        let p = c.policy(Path::new("/wx"));
        assert_eq!(
            p,
            Policy {
                allow: None,
                default: None,
                compact: None,
                key: MODEL_KEY.into()
            }
        );
        assert_eq!(c.policy(Path::new("/w")).key, "model:/w");
    }

    #[test]
    fn home_paths_expand() {
        let c = config(r#"{ "~/w": { "default": "a/1" } }"#);
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let p = c.policy(&home.join("w/x"));
        assert_eq!(p.default, Some(spec("a/1")));
        assert_eq!(p.key, "model:~/w");
    }

    #[test]
    fn patterns() {
        let p = |s: &str| Pattern::try_from(s.to_string());
        assert!(p("*").unwrap().matches(&spec("a/m")));
        assert!(p("a/*").unwrap().matches(&spec("a/m")));
        assert!(!p("a/*").unwrap().matches(&spec("ab/m")));
        assert!(p("h/a/*").unwrap().matches(&spec("h/a/m")));
        assert!(!p("h/a/*").unwrap().matches(&spec("h/b/m")));
        assert!(p("*/claude-*").unwrap().matches(&spec("h/a/claude-x")));
        // Only `*` is special.
        assert!(p("a/m-1.5").unwrap().matches(&spec("a/m-1.5")));
        assert!(!p("a/m-1.5").unwrap().matches(&spec("a/m-1x5")));
        assert!(p("a/").is_err() && p("/m").is_err());
        assert!(!p("a/*").unwrap().matches(&spec("b/m")));
        assert!(p("a/m").unwrap().matches(&spec("a/m")));
        assert!(!p("a/m").unwrap().matches(&spec("a/n")));
        assert!(p("nope").is_err());
        let parse = serde_json::from_str::<Config>;
        assert!(parse(r#"{"/w": {"allow": ["x"]}}"#).is_err());
        assert!(parse(r#"{"w": {}}"#).is_err());
        assert!(parse(r#"{"/w": {"nope": 1}}"#).is_err());
    }

    #[test]
    fn check_finds_forbidden_starts() {
        let c = config(RULES);
        assert!(c.check(Some(&spec("x/y")), Some(&spec("x/z"))).is_ok());
        let c = config(r#"{ "/w": { "allow": ["cop/*"] } }"#);
        let err = c.check(Some(&spec("x/y")), None).unwrap_err().to_string();
        assert!(
            err.contains("default model x/y is not allowed in /w"),
            "{err}"
        );
        assert!(c.check(None, Some(&spec("x/z"))).is_err());
        // Explicit models are checked per session.
        assert!(c.check(None, None).is_ok());
        // A forbidden inherited default shows at the deeper rule.
        let c = config(r#"{ "/w": { "default": "a/1" }, "/w/x": { "allow": ["b/*"] } }"#);
        assert!(c.check(Some(&spec("b/1")), None).is_err());
    }
}
