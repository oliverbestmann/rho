//! MCP servers that `/mcp:add` saved for a directory or a project (ADR
//! 0081). Like the project tables, the `Mcp` extension writes these.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::params;
use serde_json::Value;

use crate::store::{Store, now_ms, path_str};

pub(crate) const MIGRATION: &str = r#"
-- MCP servers for the sessions in a directory (and below) or a project.
CREATE TABLE mcp_servers (
    kind TEXT NOT NULL CHECK (kind IN ('dir', 'project')),
    -- The directory or the project name.
    scope TEXT NOT NULL CHECK (scope <> ''),
    name TEXT NOT NULL CHECK (name <> ''),
    -- The server as in Claude's `mcpServers`.
    config TEXT NOT NULL CHECK (json_valid(config) AND json_type(config) = 'object'),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (kind, scope, name)
) STRICT;
"#;

/// Where a saved MCP server applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpScope {
    /// Sessions in this directory and below.
    Dir(PathBuf),
    /// Sessions in this project.
    Project(String),
}

impl McpScope {
    fn parts(&self) -> Result<(&'static str, &str)> {
        Ok(match self {
            McpScope::Dir(d) => ("dir", path_str(d)?),
            McpScope::Project(p) => ("project", p.as_str()),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpEntry {
    pub scope: McpScope,
    pub name: String,
    pub config: Value,
}

impl Store {
    /// The servers saved for `cwd` and its parents (farthest first), then
    /// those of `project`; the later of two with the same name wins.
    pub async fn mcp_servers(&self, cwd: &Path, project: Option<&str>) -> Result<Vec<McpEntry>> {
        let dirs: Vec<&str> = cwd.ancestors().map(path_str).collect::<Result<_>>()?;
        let dirs = serde_json::to_string(&dirs)?;
        let project = project.map(String::from);
        self.call(move |c| {
            let mut stmt = c.prepare(
                "SELECT kind, scope, name, config FROM mcp_servers
                 WHERE (kind = 'dir' AND scope IN (SELECT value FROM json_each(?1)))
                    OR (kind = 'project' AND scope = ?2)
                 ORDER BY kind = 'project', length(scope), name",
            )?;
            let rows = stmt.query_map(params![dirs, project], |r| {
                let scope: String = r.get(1)?;
                let config: String = r.get(3)?;
                Ok((r.get::<_, String>(0)?, scope, r.get(2)?, config))
            })?;
            let mut out = vec![];
            for row in rows {
                let (kind, scope, name, config) = row?;
                out.push(McpEntry {
                    scope: match kind.as_str() {
                        "dir" => McpScope::Dir(scope.into()),
                        _ => McpScope::Project(scope),
                    },
                    name,
                    config: serde_json::from_str(&config)?,
                });
            }
            Ok(out)
        })
        .await
    }

    /// Saves (or replaces) server `name` for `scope`.
    pub async fn set_mcp_server(&self, scope: &McpScope, name: &str, config: &Value) -> Result<()> {
        let (kind, scope) = scope.parts()?;
        let (scope, name, config) = (scope.to_string(), name.to_string(), config.to_string());
        self.call(move |c| {
            c.execute(
                "INSERT INTO mcp_servers (kind, scope, name, config, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO UPDATE SET config = excluded.config",
                params![kind, scope, name, config, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    /// Removes server `name` from `scope`; returns whether it was there.
    pub async fn remove_mcp_server(&self, scope: &McpScope, name: &str) -> Result<bool> {
        let (kind, scope) = scope.parts()?;
        let (scope, name) = (scope.to_string(), name.to_string());
        self.call(move |c| {
            let n = c.execute(
                "DELETE FROM mcp_servers WHERE kind = ?1 AND scope = ?2 AND name = ?3",
                params![kind, scope, name],
            )?;
            Ok(n > 0)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn servers_by_directory_and_project() {
        let store = Store::memory().unwrap();
        let dir = |d: &str| McpScope::Dir(d.into());
        let project = McpScope::Project("rho".into());
        store
            .set_mcp_server(&dir("/a/b"), "x", &json!({"n": 2}))
            .await
            .unwrap();
        store
            .set_mcp_server(&dir("/a"), "x", &json!({"n": 1}))
            .await
            .unwrap();
        store
            .set_mcp_server(&dir("/a/c"), "y", &json!({}))
            .await
            .unwrap();
        store
            .set_mcp_server(&project, "x", &json!({"n": 3}))
            .await
            .unwrap();

        let found = store
            .mcp_servers(Path::new("/a/b/d"), Some("rho"))
            .await
            .unwrap();
        let scopes: Vec<_> = found
            .iter()
            .map(|e| (e.scope.clone(), e.config["n"].clone()))
            .collect();
        assert_eq!(
            scopes,
            [
                (dir("/a"), json!(1)),
                (dir("/a/b"), json!(2)),
                (project.clone(), json!(3))
            ]
        );
        assert_eq!(
            store
                .mcp_servers(Path::new("/a"), None)
                .await
                .unwrap()
                .len(),
            1
        );

        store
            .set_mcp_server(&dir("/a"), "x", &json!({"n": 4}))
            .await
            .unwrap();
        let found = store.mcp_servers(Path::new("/a"), None).await.unwrap();
        assert_eq!(found[0].config, json!({"n": 4}));

        assert!(store.remove_mcp_server(&project, "x").await.unwrap());
        assert!(!store.remove_mcp_server(&project, "x").await.unwrap());
        assert!(
            store
                .mcp_servers(Path::new("/z"), Some("rho"))
                .await
                .unwrap()
                .is_empty()
        );
    }
}
