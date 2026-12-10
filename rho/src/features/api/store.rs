//! API users (`docs/api.md`): one row per user with their settings and the
//! hash of their token. `rho user` writes them, the daemon reads them on
//! each request.

use std::path::PathBuf;

use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use crate::store::{Store, now_ms, path_str};

pub(crate) const MIGRATION: &str = r#"
-- Users of the HTTP API for other applications (`docs/api.md`).
CREATE TABLE api_users (
    name TEXT NOT NULL PRIMARY KEY CHECK (name <> ''),
    -- SHA-256 of the token, base64url.
    token_hash TEXT NOT NULL UNIQUE,
    dir TEXT NOT NULL CHECK (dir <> ''),
    presets TEXT NOT NULL DEFAULT '[]' CHECK (json_type(presets) = 'array'),
    features TEXT NOT NULL DEFAULT '[]' CHECK (json_type(features) = 'array'),
    models TEXT NOT NULL DEFAULT '[]' CHECK (json_type(models) = 'array'),
    max_runs INTEGER NOT NULL DEFAULT 2 CHECK (max_runs >= 1),
    run_timeout INTEGER NOT NULL DEFAULT 1800 CHECK (run_timeout >= 1),
    max_cost REAL CHECK (max_cost > 0),
    temp_days INTEGER NOT NULL DEFAULT 7 CHECK (temp_days >= 0),
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
) STRICT;
"#;

/// An API user and their settings.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct ApiUser {
    pub name: String,
    /// The directory all sessions of the user work in.
    pub dir: PathBuf,
    pub presets: Vec<String>,
    /// The most features a session may turn on.
    pub features: Vec<String>,
    /// Model patterns a request may choose; empty: the preset's model only.
    pub models: Vec<String>,
    /// Runs at the same time.
    pub max_runs: u32,
    /// Seconds before a run is cancelled.
    pub run_timeout: u32,
    /// USD per run before it is cancelled.
    pub max_cost: Option<f64>,
    /// Days before temporary directories are deleted.
    pub temp_days: u32,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

impl ApiUser {
    /// A user with the default settings.
    pub fn new(name: &str, dir: PathBuf) -> Self {
        Self {
            name: name.into(),
            dir,
            presets: vec![],
            features: vec![],
            models: vec![],
            max_runs: 2,
            run_timeout: 1800,
            max_cost: None,
            temp_days: 7,
            created_at: now_ms(),
            last_used_at: None,
        }
    }
}

const COLUMNS: &str = "name, dir, presets, features, models, max_runs, run_timeout, max_cost, \
    temp_days, created_at, last_used_at";

fn read_user(r: &Row) -> rusqlite::Result<Result<ApiUser>> {
    let lists: [String; 3] = [r.get("presets")?, r.get("features")?, r.get("models")?];
    let user = ApiUser {
        name: r.get("name")?,
        dir: PathBuf::from(r.get::<_, String>("dir")?),
        presets: vec![],
        features: vec![],
        models: vec![],
        max_runs: r.get("max_runs")?,
        run_timeout: r.get("run_timeout")?,
        max_cost: r.get("max_cost")?,
        temp_days: r.get("temp_days")?,
        created_at: r.get("created_at")?,
        last_used_at: r.get("last_used_at")?,
    };
    Ok((|| {
        let [presets, features, models] = lists;
        Ok(ApiUser {
            presets: serde_json::from_str(&presets)?,
            features: serde_json::from_str(&features)?,
            models: serde_json::from_str(&models)?,
            ..user
        })
    })())
}

impl Store {
    /// Adds `user` with the token that hashes to `token_hash`.
    pub(crate) async fn add_api_user(&self, user: ApiUser, token_hash: String) -> Result<()> {
        self.call(move |c| {
            let exists: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM api_users WHERE name = ?1)",
                [&user.name],
                |r| r.get(0),
            )?;
            if exists {
                bail!("there is already a user {}", user.name);
            }
            c.execute(
                &format!(
                    "INSERT INTO api_users (token_hash, {COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
                ),
                params![
                    token_hash,
                    user.name,
                    path_str(&user.dir)?,
                    serde_json::to_string(&user.presets)?,
                    serde_json::to_string(&user.features)?,
                    serde_json::to_string(&user.models)?,
                    user.max_runs,
                    user.run_timeout,
                    user.max_cost,
                    user.temp_days,
                    user.created_at,
                    user.last_used_at,
                ],
            )?;
            Ok(())
        })
        .await
    }

    /// Saves the settings of an existing user.
    pub(crate) async fn update_api_user(&self, user: ApiUser) -> Result<()> {
        self.call(move |c| {
            let n = c.execute(
                "UPDATE api_users SET dir = ?2, presets = ?3, features = ?4, models = ?5,
                     max_runs = ?6, run_timeout = ?7, max_cost = ?8, temp_days = ?9
                 WHERE name = ?1",
                params![
                    user.name,
                    path_str(&user.dir)?,
                    serde_json::to_string(&user.presets)?,
                    serde_json::to_string(&user.features)?,
                    serde_json::to_string(&user.models)?,
                    user.max_runs,
                    user.run_timeout,
                    user.max_cost,
                    user.temp_days,
                ],
            )?;
            if n == 0 {
                bail!("there is no user {}", user.name);
            }
            Ok(())
        })
        .await
    }

    /// Replaces the user's token hash; the old token stops working.
    pub(crate) async fn set_api_token(&self, name: &str, token_hash: String) -> Result<()> {
        let name = name.to_string();
        self.call(move |c| {
            let n = c.execute(
                "UPDATE api_users SET token_hash = ?2 WHERE name = ?1",
                params![name, token_hash],
            )?;
            if n == 0 {
                bail!("there is no user {name}");
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn api_users(&self) -> Result<Vec<ApiUser>> {
        self.call(|c| {
            let mut stmt = c.prepare(&format!("SELECT {COLUMNS} FROM api_users ORDER BY name"))?;
            let rows = stmt.query_map([], read_user)?;
            rows.map(|r| r?).collect()
        })
        .await
    }

    pub(crate) async fn api_user(&self, name: &str) -> Result<Option<ApiUser>> {
        let name = name.to_string();
        self.call(move |c| {
            let sql = format!("SELECT {COLUMNS} FROM api_users WHERE name = ?1");
            c.query_row(&sql, [name], read_user).optional()?.transpose()
        })
        .await
    }

    /// The user whose token hashes to `token_hash`, marked as used now.
    pub(crate) async fn api_user_by_token(&self, token_hash: String) -> Result<Option<ApiUser>> {
        self.call(move |c| {
            let sql = format!(
                "UPDATE api_users SET last_used_at = ?2 WHERE token_hash = ?1 RETURNING {COLUMNS}"
            );
            c.query_row(&sql, params![token_hash, now_ms()], read_user)
                .optional()?
                .transpose()
        })
        .await
    }

    /// Whether there was such a user.
    pub(crate) async fn remove_api_user(&self, name: &str) -> Result<bool> {
        let name = name.to_string();
        self.call(move |c| Ok(c.execute("DELETE FROM api_users WHERE name = ?1", [name])? > 0))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn users_round_trip() {
        let store = Store::memory().unwrap();
        let mut user = ApiUser::new("crm", "/srv/crm".into());
        user.presets = vec!["summarize".into()];
        user.max_cost = Some(0.5);
        store.add_api_user(user.clone(), "h1".into()).await.unwrap();
        assert!(store.add_api_user(user.clone(), "h2".into()).await.is_err());
        assert_eq!(store.api_user("crm").await.unwrap(), Some(user.clone()));

        user.models = vec!["anthropic/*".into()];
        store.update_api_user(user.clone()).await.unwrap();
        assert_eq!(store.api_users().await.unwrap(), [user.clone()]);

        assert_eq!(store.api_user_by_token("h2".into()).await.unwrap(), None);
        let used = store.api_user_by_token("h1".into()).await.unwrap().unwrap();
        assert!(used.last_used_at.is_some());
        store.set_api_token("crm", "h3".into()).await.unwrap();
        assert_eq!(store.api_user_by_token("h1".into()).await.unwrap(), None);
        assert!(
            store
                .api_user_by_token("h3".into())
                .await
                .unwrap()
                .is_some()
        );

        assert!(store.remove_api_user("crm").await.unwrap());
        assert!(!store.remove_api_user("crm").await.unwrap());
        assert!(store.set_api_token("crm", "h4".into()).await.is_err());
    }
}
