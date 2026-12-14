//! The tables of the API (`docs/api.md`). API users: one row per user with
//! their settings and the hash of their token. `rho user` writes them, the
//! daemon reads them on each request. Sessions of the API, and their runs.

use std::path::PathBuf;

use anyhow::{Result, bail};
use rusqlite::{ErrorCode, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use crate::store::{SessionId, Store, now_ms, path_str};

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

pub(crate) const RUNS_MIGRATION: &str = r#"
-- Sessions of the API. The user is kept as plain text, so a removed user's
-- sessions keep their tag. No foreign key: the row is written before the
-- session, so no session of the API is ever without it.
CREATE TABLE api_sessions (
    session_id TEXT NOT NULL PRIMARY KEY CHECK (session_id <> ''),
    user TEXT NOT NULL,
    preset TEXT NOT NULL,
    workdir TEXT NOT NULL,
    temp INTEGER NOT NULL CHECK (temp IN (0, 1))
) STRICT;
CREATE INDEX api_sessions_by_user ON api_sessions (user);

-- A prompt of the API and its result. Usage and cost are in `requests`.
CREATE TABLE api_runs (
    id TEXT NOT NULL PRIMARY KEY CHECK (id <> ''),
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    user TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'done', 'failed', 'cancelled')),
    output TEXT NOT NULL CHECK (json_valid(output)),
    result TEXT CHECK (result IS NULL OR json_valid(result)),
    text TEXT,
    error TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;
CREATE INDEX api_runs_by_session ON api_runs (session_id, created_at);
CREATE INDEX api_runs_active ON api_runs (user) WHERE status = 'running';
-- At most one active run per session: a second one is a conflict.
CREATE UNIQUE INDEX api_runs_one_active ON api_runs (session_id) WHERE status = 'running';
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

/// A session of the API.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ApiSession {
    pub id: SessionId,
    pub user: String,
    pub preset: String,
    pub workdir: PathBuf,
    /// `workdir` is a temporary directory.
    pub temp: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Running,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "running" => Status::Running,
            "done" => Status::Done,
            "failed" => Status::Failed,
            "cancelled" => Status::Cancelled,
            _ => bail!("unknown run status {s}"),
        })
    }
}

/// How `Store::start_api_run` went.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Started {
    Yes,
    SessionBusy,
    UserFull,
}

/// What a run left when it ended.
#[derive(Debug, Default)]
pub(crate) struct Finish {
    pub text: Option<String>,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub attempts: u32,
}

/// A run of the API, with the usage of the session's requests while it ran.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ApiRun {
    pub id: String,
    pub session_id: SessionId,
    pub user: String,
    pub status: Status,
    pub output: Value,
    pub result: Option<Value>,
    pub text: Option<String>,
    pub error: Option<String>,
    pub attempts: u32,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    /// Input, output, cache read and cache write tokens.
    pub tokens: [i64; 4],
    pub cost: f64,
}

/// Every request of the session from the run's start to its end (or now).
const RUN_COLUMNS: &str = "r.id, r.session_id, r.user, r.status, r.output, r.result, r.text,
    r.error, r.attempts, r.created_at, r.finished_at,
    coalesce(sum(q.input_tokens), 0), coalesce(sum(q.output_tokens), 0),
    coalesce(sum(q.cache_read_tokens), 0), coalesce(sum(q.cache_write_tokens), 0),
    coalesce(sum(q.cost), 0.0)
    FROM api_runs r LEFT JOIN requests q ON q.session_id = r.session_id
        AND q.created_at >= r.created_at AND q.created_at <= coalesce(r.finished_at, ?1)";

fn read_run(r: &Row) -> rusqlite::Result<Result<ApiRun>> {
    let (status, output, result): (String, String, Option<String>) =
        (r.get(3)?, r.get(4)?, r.get(5)?);
    let run = ApiRun {
        id: r.get(0)?,
        session_id: r.get(1)?,
        user: r.get(2)?,
        status: Status::Running,
        output: Value::Null,
        result: None,
        text: r.get(6)?,
        error: r.get(7)?,
        attempts: r.get(8)?,
        created_at: r.get(9)?,
        finished_at: r.get(10)?,
        tokens: [r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?],
        cost: r.get(15)?,
    };
    Ok((|| {
        Ok(ApiRun {
            status: Status::parse(&status)?,
            output: serde_json::from_str(&output)?,
            result: result.map(|r| serde_json::from_str(&r)).transpose()?,
            ..run
        })
    })())
}

impl Store {
    pub(crate) async fn add_api_session(&self, s: ApiSession) -> Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO api_sessions (session_id, user, preset, workdir, temp)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![s.id, s.user, s.preset, path_str(&s.workdir)?, s.temp],
            )?;
            Ok(())
        })
        .await
    }

    /// `None` if `id` is not a session of the API.
    pub(crate) async fn api_session(&self, id: &SessionId) -> Result<Option<ApiSession>> {
        let id = id.clone();
        self.call(move |c| {
            let row = c.query_row(
                "SELECT user, preset, workdir, temp FROM api_sessions WHERE session_id = ?1",
                [&id],
                |r| {
                    Ok(ApiSession {
                        id: id.clone(),
                        user: r.get(0)?,
                        preset: r.get(1)?,
                        workdir: PathBuf::from(r.get::<_, String>(2)?),
                        temp: r.get(3)?,
                    })
                },
            );
            Ok(row.optional()?)
        })
        .await
    }

    /// Adds run `id` of `user` in `session` as running, unless the session
    /// has an active run or the user has `max_runs`.
    pub(crate) async fn start_api_run(
        &self,
        id: &str,
        session: &SessionId,
        user: &str,
        max_runs: u32,
        output: &Value,
    ) -> Result<Started> {
        let (id, session, user) = (id.to_string(), session.clone(), user.to_string());
        let output = serde_json::to_string(output)?;
        self.call(move |c| {
            let inserted = c.execute(
                "INSERT INTO api_runs (id, session_id, user, status, output, created_at)
                 SELECT ?1, ?2, ?3, 'running', ?4, ?5
                 WHERE (SELECT count(*) FROM api_runs WHERE user = ?3 AND status = 'running') < ?6",
                params![id, session, user, output, now_ms(), max_runs],
            );
            match inserted {
                Ok(0) => Ok(Started::UserFull),
                Ok(_) => Ok(Started::Yes),
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.code == ErrorCode::ConstraintViolation =>
                {
                    Ok(Started::SessionBusy)
                }
                Err(e) => Err(e.into()),
            }
        })
        .await
    }

    /// The number of running runs of `user`.
    pub(crate) async fn active_api_runs(&self, user: &str) -> Result<u32> {
        let user = user.to_string();
        self.call(move |c| {
            let sql = "SELECT count(*) FROM api_runs WHERE user = ?1 AND status = 'running'";
            Ok(c.query_row(sql, [user], |r| r.get(0))?)
        })
        .await
    }

    /// Ends the running run `id`; `false` if it is not running (any more).
    pub(crate) async fn finish_api_run(
        &self,
        id: &str,
        status: Status,
        end: Finish,
    ) -> Result<bool> {
        let id = id.to_string();
        let result = end.result.map(|r| r.to_string());
        self.call(move |c| {
            let n = c.execute(
                "UPDATE api_runs SET status = ?2, text = ?3, error = ?4, finished_at = ?5,
                    result = ?6, attempts = ?7
                 WHERE id = ?1 AND status = 'running'",
                params![
                    id,
                    status.as_str(),
                    end.text,
                    end.error,
                    now_ms(),
                    result,
                    end.attempts
                ],
            )?;
            Ok(n > 0)
        })
        .await
    }

    pub(crate) async fn api_run(&self, id: &str) -> Result<Option<ApiRun>> {
        let id = id.to_string();
        self.call(move |c| {
            let sql = format!("SELECT {RUN_COLUMNS} WHERE r.id = ?2 GROUP BY r.id");
            let run = c.query_row(&sql, params![now_ms(), id], read_run);
            run.optional()?.transpose()
        })
        .await
    }

    /// The runs of `session`, newest first.
    pub(crate) async fn api_runs(&self, session: &SessionId) -> Result<Vec<ApiRun>> {
        let session = session.clone();
        self.call(move |c| {
            let sql = format!(
                "SELECT {RUN_COLUMNS} WHERE r.session_id = ?2 GROUP BY r.id
                 ORDER BY r.created_at DESC, r.rowid DESC"
            );
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map(params![now_ms(), session], read_run)?;
            rows.map(|r| r?).collect()
        })
        .await
    }

    /// Marks the runs a restart cut off as failed; returns how many.
    pub(crate) async fn fail_running_api_runs(&self) -> Result<usize> {
        self.call(|c| {
            let n = c.execute(
                "UPDATE api_runs SET status = 'failed', error = 'interrupted by a restart',
                     finished_at = ?1
                 WHERE status = 'running'",
                [now_ms()],
            )?;
            Ok(n)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_round_trip() {
        let store = Store::memory().unwrap();
        let id = SessionId::new("s1");
        store
            .call(|c| {
                c.execute_batch(
                    "INSERT INTO sessions (id, cwd, model, thinking, created_at, updated_at)
                     VALUES ('s1', '/w', 'anthropic/claude-x', 'off', 0, 0)",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let session = ApiSession {
            id: id.clone(),
            user: "crm".into(),
            preset: "t".into(),
            workdir: "/w".into(),
            temp: false,
        };
        store.add_api_session(session.clone()).await.unwrap();
        assert_eq!(store.api_session(&id).await.unwrap(), Some(session));

        let text = serde_json::json!({"type": "text"});
        let started = store.start_api_run("r1", &id, "crm", 2, &text).await;
        assert_eq!(started.unwrap(), Started::Yes);
        assert!(
            store
                .start_api_run("r2", &id, "crm", 2, &text)
                .await
                .unwrap()
                == Started::SessionBusy,
            "one active run per session"
        );
        assert_eq!(store.active_api_runs("crm").await.unwrap(), 1);
        let other = SessionId::new("s2");
        assert!(
            store
                .start_api_run("r3", &other, "crm", 1, &text)
                .await
                .unwrap()
                == Started::UserFull,
            "max_runs"
        );
        // A request of the run counts, one before it does not.
        store
            .call(|c| {
                c.execute_batch(&format!(
                    "INSERT INTO requests (created_at, session_id, provider, model, input_tokens,
                         output_tokens, cache_read_tokens, cache_write_tokens, cost)
                     VALUES ({}, 's1', 'p', 'm', 10, 2, 3, 4, 0.5),
                            (0, 's1', 'p', 'm', 99, 99, 99, 99, 9.0)",
                    now_ms()
                ))?;
                Ok(())
            })
            .await
            .unwrap();
        let run = store.api_run("r1").await.unwrap().unwrap();
        assert_eq!(
            (run.status, run.tokens, run.cost),
            (Status::Running, [10, 2, 3, 4], 0.5)
        );

        let done = Some("ok".to_string());
        let end = Finish {
            text: done.clone(),
            result: Some(serde_json::json!({"a": 1})),
            attempts: 2,
            ..Finish::default()
        };
        assert!(store.finish_api_run("r1", Status::Done, end).await.unwrap());
        let failed = Finish::default();
        assert!(
            !store
                .finish_api_run("r1", Status::Failed, failed)
                .await
                .unwrap()
        );
        let started = store.start_api_run("r2", &id, "crm", 2, &text).await;
        assert_eq!(started.unwrap(), Started::Yes);
        assert_eq!(store.fail_running_api_runs().await.unwrap(), 1);
        let runs = store.api_runs(&id).await.unwrap();
        let summary: Vec<_> = runs.iter().map(|r| (r.id.as_str(), r.status)).collect();
        assert_eq!(summary, [("r2", Status::Failed), ("r1", Status::Done)]);
        assert_eq!(runs[0].error.as_deref(), Some("interrupted by a restart"));
        assert_eq!((runs[1].text.clone(), runs[1].output.clone()), (done, text));
        assert_eq!(
            (runs[1].result.clone(), runs[1].attempts),
            (Some(serde_json::json!({"a": 1})), 2)
        );
    }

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
