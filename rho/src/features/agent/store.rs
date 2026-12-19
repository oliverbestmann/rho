//! Sub agent sessions (ADR 0095): which session started each one and the
//! preset it is locked to.

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use crate::store::{SessionId, Store};

pub(crate) const MIGRATION: &str = r#"
-- Sessions an `Agent` call started (ADR 0095). No foreign keys: the row is
-- written before the session, so no child is ever without it.
CREATE TABLE agent_sessions (
    session_id TEXT NOT NULL PRIMARY KEY CHECK (session_id <> ''),
    parent TEXT NOT NULL CHECK (parent <> ''),
    preset TEXT NOT NULL
) STRICT;
CREATE INDEX agent_sessions_by_parent ON agent_sessions (parent);
"#;

/// A sub agent session's row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AgentSession {
    pub parent: SessionId,
    pub preset: String,
}

impl Store {
    pub(crate) async fn add_agent_session(&self, id: &SessionId, s: AgentSession) -> Result<()> {
        let id = id.clone();
        self.call(move |c| {
            c.execute(
                "INSERT INTO agent_sessions (session_id, parent, preset) VALUES (?1, ?2, ?3)",
                params![id, s.parent, s.preset],
            )?;
            Ok(())
        })
        .await
    }

    /// `None` if `id` is not a sub agent session.
    pub(crate) async fn agent_session(&self, id: &SessionId) -> Result<Option<AgentSession>> {
        let id = id.clone();
        self.call(move |c| {
            let row = c.query_row(
                "SELECT parent, preset FROM agent_sessions WHERE session_id = ?1",
                [&id],
                |r| {
                    Ok(AgentSession {
                        parent: r.get(0)?,
                        preset: r.get(1)?,
                    })
                },
            );
            Ok(row.optional()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rows_and_derived_tags() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("sessions.db")).unwrap();
        let (child, parent) = (SessionId::new("child"), SessionId::new("parent"));
        assert_eq!(store.agent_session(&child).await.unwrap(), None);
        let row = AgentSession {
            parent: parent.clone(),
            preset: "explore".into(),
        };
        store.add_agent_session(&child, row.clone()).await.unwrap();
        assert_eq!(store.agent_session(&child).await.unwrap(), Some(row));
        let tags = store.tags(&[child.clone(), parent]).await.unwrap();
        assert_eq!(tags[&child], ["agent", "parent:parent"]);
        assert_eq!(tags.len(), 1, "the parent has no tags");
    }
}
