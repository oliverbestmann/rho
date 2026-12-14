//! `rho user`: API users and their tokens (`docs/api.md`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};

use super::preset::{self, Preset};
use super::store::ApiUser;
use crate::engine::models::Pattern;
use crate::store::Store;

/// Tokens start with this, so secret scanners can find leaked ones.
pub(crate) const TOKEN_PREFIX: &str = "rho_";

#[derive(clap::Subcommand)]
pub enum UserCommand {
    /// Add a user and print their token
    Add {
        name: String,
        #[command(flatten)]
        settings: Settings,
    },
    /// Replace the given settings of a user
    Set {
        name: String,
        #[command(flatten)]
        settings: Settings,
    },
    /// Print a new token; the old one stops working
    Token { name: String },
    /// List the users
    List,
    /// Remove a user; their sessions stay
    Remove { name: String },
}

#[derive(clap::Args)]
pub struct Settings {
    /// Directory all sessions of the user work in (required for `add`)
    #[arg(long)]
    dir: Option<PathBuf>,
    /// A preset the user may start (repeat for more)
    #[arg(long = "preset", value_name = "PRESET")]
    presets: Vec<String>,
    /// A feature sessions may turn on (repeat for more)
    #[arg(long = "feature", value_name = "FEATURE")]
    features: Vec<String>,
    /// A model pattern requests may choose, like `anthropic/*` (repeat for more)
    #[arg(long = "allow-model", value_name = "PATTERN")]
    models: Vec<String>,
    /// Runs at the same time (default 2)
    #[arg(long)]
    max_runs: Option<u32>,
    /// Seconds before a run is cancelled (default 1800)
    #[arg(long)]
    run_timeout: Option<u32>,
    /// USD per run before it is cancelled (default none)
    #[arg(long)]
    max_cost: Option<f64>,
    /// Days before temporary directories are deleted (default 7)
    #[arg(long)]
    temp_days: Option<u32>,
}

impl Settings {
    /// Applies the given settings to `user`.
    fn apply(self, user: &mut ApiUser) -> Result<()> {
        if let Some(dir) = self.dir {
            if !dir.is_absolute() {
                bail!("--dir must be an absolute path");
            }
            if !dir.is_dir() {
                bail!("{} is not a directory", dir.display());
            }
            user.dir = dir;
        }
        for p in &self.models {
            Pattern::try_from(p.clone())?;
        }
        let lists = [
            (self.presets, &mut user.presets),
            (self.features, &mut user.features),
            (self.models, &mut user.models),
        ];
        for (given, list) in lists {
            if !given.is_empty() {
                *list = given;
            }
        }
        if self.max_runs == Some(0) || self.run_timeout == Some(0) {
            bail!("--max-runs and --run-timeout must be at least 1");
        }
        if self.max_cost.is_some_and(|c| c.is_nan() || c <= 0.0) {
            bail!("--max-cost must be above 0");
        }
        user.max_runs = self.max_runs.unwrap_or(user.max_runs);
        user.run_timeout = self.run_timeout.unwrap_or(user.run_timeout);
        user.max_cost = self.max_cost.or(user.max_cost);
        user.temp_days = self.temp_days.unwrap_or(user.temp_days);
        Ok(())
    }
}

/// Runs `rho user …` on `store` and returns what to print. Users get only
/// `presets` from the config.
pub(crate) async fn run(
    store: &Store,
    presets: &BTreeMap<String, Preset>,
    command: UserCommand,
) -> Result<String> {
    match command {
        UserCommand::Add { name, settings } => {
            if !valid_name(&name) {
                bail!("A user name has letters, digits, `.`, `_` and `-`, at most 64.");
            }
            let mut user = ApiUser::new(&name, PathBuf::new());
            if settings.dir.is_none() {
                bail!("--dir is required");
            }
            settings.apply(&mut user)?;
            check(&user, presets)?;
            let token = new_token()?;
            store.add_api_user(user, hash(&token)).await?;
            Ok(format!("Added {name}. Token (shown only now):\n{token}"))
        }
        UserCommand::Set { name, settings } => {
            let mut user = store
                .api_user(&name)
                .await?
                .with_context(|| format!("there is no user {name}"))?;
            settings.apply(&mut user)?;
            check(&user, presets)?;
            store.update_api_user(user).await?;
            Ok(format!("Updated {name}."))
        }
        UserCommand::Token { name } => {
            let token = new_token()?;
            store.set_api_token(&name, hash(&token)).await?;
            Ok(format!("New token for {name} (shown only now):\n{token}"))
        }
        UserCommand::List => {
            let users = store.api_users().await?;
            if users.is_empty() {
                return Ok("No users.".into());
            }
            let lines = users.iter().map(|u| {
                let used = u
                    .last_used_at
                    .map_or("never".into(), crate::server::acp::rfc3339);
                format!(
                    "{}  {}  presets: {}  last used: {used}",
                    u.name,
                    u.dir.display(),
                    if u.presets.is_empty() {
                        "none".into()
                    } else {
                        u.presets.join(", ")
                    }
                )
            });
            Ok(lines.collect::<Vec<_>>().join("\n"))
        }
        UserCommand::Remove { name } => {
            if !store.remove_api_user(&name).await? {
                bail!("there is no user {name}");
            }
            Ok(format!("Removed {name}. Their sessions stay."))
        }
    }
}

/// Refuses presets that are not in the config, and presets that turn on
/// features the user may not.
fn check(user: &ApiUser, presets: &BTreeMap<String, Preset>) -> Result<()> {
    for name in &user.presets {
        let p = (presets.get(name)).with_context(|| {
            format!(
                "preset {name} is not in \"{}\" in {}",
                preset::KEY,
                crate::config::DIR
            )
        })?;
        let allowed =
            |f: &&crate::engine::feature::FeatureId| user.features.iter().any(|u| u == f.as_str());
        if let Some(f) = p.features.iter().find(|f| !allowed(f)) {
            bail!("preset {name} turns on feature {f}; allow it with --feature {f}");
        }
    }
    Ok(())
}

fn valid_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// `rho_` and 32 random bytes in base64url.
pub(crate) fn new_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    Ok(format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// What the store keeps of a token: its SHA-256, base64url.
pub(crate) fn hash(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(dir: Option<&std::path::Path>) -> Settings {
        Settings {
            dir: dir.map(Into::into),
            presets: vec![],
            features: vec![],
            models: vec![],
            max_runs: None,
            run_timeout: None,
            max_cost: None,
            temp_days: None,
        }
    }

    #[tokio::test]
    async fn add_set_token_remove() {
        let store = Store::memory().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let config = serde_json::json!({"presets": {"a": {}, "b": {"features": ["git"]}}});
        let presets = preset::load(&config).unwrap();
        let add = |name: &str, dir| UserCommand::Add {
            name: name.into(),
            settings: settings(dir),
        };
        assert!(
            run(&store, &presets, add("crm", None)).await.is_err(),
            "needs --dir"
        );
        assert!(
            run(&store, &presets, add("-x", Some(dir.path())))
                .await
                .is_err()
        );
        let out = run(&store, &presets, add("crm", Some(dir.path())))
            .await
            .unwrap();
        let token = out.lines().last().unwrap();
        assert!(
            token.starts_with(TOKEN_PREFIX) && token.len() == 47,
            "{token}"
        );
        let user = store.api_user_by_token(hash(token)).await.unwrap().unwrap();
        assert_eq!((user.dir.as_path(), user.max_runs), (dir.path(), 2));

        let mut s = settings(None);
        s.models = vec!["no-slash".into()];
        let set = |settings| UserCommand::Set {
            name: "crm".into(),
            settings,
        };
        assert!(run(&store, &presets, set(s)).await.is_err(), "bad pattern");
        for (preset, features) in [
            ("missing", vec![]),
            ("b", vec![]),
            ("b", vec!["ssh".into()]),
        ] {
            let mut s = settings(None);
            (s.presets, s.features) = (vec![preset.into()], features);
            assert!(run(&store, &presets, set(s)).await.is_err(), "{preset}");
        }
        let mut s = settings(None);
        (s.presets, s.max_runs) = (vec!["a".into()], Some(3));
        run(&store, &presets, set(s)).await.unwrap();
        let user = store.api_user("crm").await.unwrap().unwrap();
        assert_eq!((user.presets, user.max_runs), (vec!["a".into()], 3));

        let out = run(&store, &presets, UserCommand::Token { name: "crm".into() })
            .await
            .unwrap();
        let new = out.lines().last().unwrap();
        assert!(
            store
                .api_user_by_token(hash(token))
                .await
                .unwrap()
                .is_none()
        );
        assert!(store.api_user_by_token(hash(new)).await.unwrap().is_some());
        let list = run(&store, &presets, UserCommand::List).await.unwrap();
        assert!(
            list.starts_with("crm  ") && list.contains("presets: a"),
            "{list}"
        );
        run(&store, &presets, UserCommand::Remove { name: "crm".into() })
            .await
            .unwrap();
        assert_eq!(
            run(&store, &presets, UserCommand::List).await.unwrap(),
            "No users."
        );
    }
}
