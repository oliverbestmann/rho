//! Feature entries of projects (ADR 0090): on or off for every session of
//! the project that made no choice of its own.

use std::collections::BTreeMap;

use anyhow::Result;
use rusqlite::params;

use super::Store;
use crate::engine::feature::FeatureId;

pub(super) const MIGRATION: &str = r#"
-- A project's features (ADR 0090). No foreign key, like `sessions.project`.
CREATE TABLE project_features (
    project TEXT NOT NULL CHECK (project <> ''),
    feature TEXT NOT NULL CHECK (feature <> ''),
    "on" INTEGER NOT NULL CHECK ("on" IN (0, 1)),
    PRIMARY KEY (project, feature)
) STRICT, WITHOUT ROWID;

-- MCP servers now live only in features (ADR 0090).
DROP TABLE mcp_servers;
"#;

impl Store {
    /// The entries of `project`: on or off by feature.
    pub async fn project_features(&self, project: &str) -> Result<BTreeMap<FeatureId, bool>> {
        let project = project.to_string();
        self.call(move |c| {
            let mut stmt =
                c.prepare(r#"SELECT feature, "on" FROM project_features WHERE project = ?1"#)?;
            Ok(stmt
                .query_map([project], |r| {
                    Ok((FeatureId::new(r.get::<_, String>(0)?), r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    /// Sets the entry of `feature` in `project`; `None` removes it.
    pub async fn set_project_feature(
        &self,
        project: &str,
        feature: &FeatureId,
        on: Option<bool>,
    ) -> Result<()> {
        let (project, feature) = (project.to_string(), feature.to_string());
        self.call(move |c| {
            match on {
                Some(on) => c.execute(
                    r#"INSERT INTO project_features (project, feature, "on") VALUES (?1, ?2, ?3)
                       ON CONFLICT DO UPDATE SET "on" = excluded."on""#,
                    params![project, feature, on],
                )?,
                None => c.execute(
                    "DELETE FROM project_features WHERE project = ?1 AND feature = ?2",
                    params![project, feature],
                )?,
            };
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn entries_per_project() {
        let store = Store::memory().unwrap();
        let ssh = FeatureId::new("ssh");
        store
            .set_project_feature("p", &ssh, Some(true))
            .await
            .unwrap();
        store
            .set_project_feature("p", &ssh, Some(false))
            .await
            .unwrap();
        store
            .set_project_feature("q", &ssh, Some(true))
            .await
            .unwrap();
        let p = store.project_features("p").await.unwrap();
        assert_eq!(p, BTreeMap::from([(ssh.clone(), false)]));
        store.set_project_feature("p", &ssh, None).await.unwrap();
        assert!(store.project_features("p").await.unwrap().is_empty());
        assert_eq!(store.project_features("q").await.unwrap().len(), 1);
    }
}
