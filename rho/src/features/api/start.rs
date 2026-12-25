//! Starting a session of the API from a preset (ADR 0089): the checks
//! against the user, the working directory and the setup.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::Failure;
use super::preset::{Active, Preset};
use super::store::ApiUser;
use crate::engine::agent::{Agent, Session};
use crate::engine::extension::Frontend;
use crate::engine::feature::FeatureId;
use crate::engine::models::Pattern;
use crate::provider::ModelSpec;
use crate::store::{SessionId, Store, now_ms};

/// The `workdir` for a new directory per session.
pub(crate) const TEMP: &str = "temp";
/// Where the new directories are, in the user's `dir`.
const TEMP_DIR: &str = ".rho-api";

/// What a request chooses for a new session.
#[derive(Debug, Default)]
pub(crate) struct Choice {
    pub preset: String,
    /// `None`: the user's `dir`; `TEMP`, or a path relative to it.
    pub workdir: Option<String>,
    /// Turned on besides the preset's, as the session's choices.
    pub features: Vec<FeatureId>,
    /// Instead of the preset's.
    pub model: Option<ModelSpec>,
}

/// A session that passed the checks, ready to start.
pub(crate) struct Prepared {
    pub id: SessionId,
    pub workdir: PathBuf,
    /// `workdir` is a new temporary directory.
    pub temp: bool,
    preset: Arc<Preset>,
    model: Option<ModelSpec>,
    features: Vec<FeatureId>,
}

/// Checks `choice` for a new session of `user` and creates its
/// directory. Deletes the user's old temporary directories first.
pub(crate) async fn prepare(
    agent: &Agent,
    store: &Store,
    user: &ApiUser,
    presets: &BTreeMap<String, Preset>,
    choice: &Choice,
) -> Result<Prepared, Failure> {
    let (preset, model) = check(agent, user, presets, choice)?;
    let dir = user.dir.canonicalize().map_err(|e| {
        anyhow::Error::from(e).context(format!("the user's dir {}", user.dir.display()))
    })?;
    let id = SessionId::generate();
    let (workdir, temp) = workdir(&dir, choice.workdir.as_deref(), &id)?;
    if let Some(m) = &model {
        let allow = agent.settings().models.policy(&workdir).allow;
        (agent.registry.restricted(allow).resolve(m))
            .map_err(|e| Failure::forbidden(format!("{e:#}")))?;
    }
    clean_temp(store, user, &dir).await;
    // shortcut: if the session start fails later, the empty directory stays
    // until `clean_temp`; remove it there if empty directories pile up.
    if temp {
        if dir.join(TEMP_DIR).is_symlink() {
            return Err(Failure::bad_request(format!("{TEMP_DIR} is a symlink")));
        }
        std::fs::create_dir_all(&workdir).map_err(anyhow::Error::from)?;
    }
    Ok(Prepared {
        id,
        workdir,
        temp,
        preset: Arc::new(preset),
        model,
        features: choice.features.clone(),
    })
}

impl Prepared {
    /// Starts the session, locked to the preset.
    pub(crate) async fn start(
        self,
        agent: &Agent,
        frontend: Arc<dyn Frontend>,
    ) -> anyhow::Result<Session> {
        let set = self.preset.clone();
        let mut session = agent
            .start_session_with(self.id, self.workdir, vec![], frontend, |ctx| {
                Active::set(ctx, set)
            })
            .await?;
        if let Some(m) = &self.model {
            agent.set_model(&mut session, m)?;
        }
        if let Some(t) = self.preset.thinking {
            session.thinking = t;
        }
        for f in &self.features {
            session.ctx.set_feature(f, true)?;
        }
        Ok(session)
    }
}

/// The preset and the model, if the user may have them and the request's
/// features.
fn check(
    agent: &Agent,
    user: &ApiUser,
    presets: &BTreeMap<String, Preset>,
    choice: &Choice,
) -> Result<(Preset, Option<ModelSpec>), Failure> {
    let name = &choice.preset;
    if !user.presets.contains(name) {
        return Err(Failure::forbidden(format!("preset {name} is not allowed")));
    }
    let preset = (presets.get(name).cloned())
        .ok_or_else(|| Failure::forbidden(format!("preset {name} is not in the config")))?;
    if let Some(f) = choice.features.iter().find(|f| preset.without.contains(f)) {
        return Err(Failure::forbidden(format!(
            "preset {name} is without feature {f}"
        )));
    }
    check_features(agent, user, &choice.features)?;
    let Some(model) = &choice.model else {
        return Ok((preset.clone(), preset.model));
    };
    let allowed = (user.models.iter())
        .filter_map(|p| Pattern::try_from(p.clone()).ok())
        .any(|p| p.matches(model));
    if !allowed && preset.model.as_ref() != Some(model) {
        return Err(Failure::forbidden(format!("model {model} is not allowed")));
    }
    Ok((preset, Some(model.clone())))
}

/// `features` exist for the API, and `user` may turn them on.
pub(crate) fn check_features(
    agent: &Agent,
    user: &ApiUser,
    features: &[FeatureId],
) -> Result<(), Failure> {
    for f in features {
        if !user.features.iter().any(|u| u == f.as_str()) {
            return Err(Failure::forbidden(format!("feature {f} is not allowed")));
        }
        if !(agent.settings().features.iter()).any(|a| a.id == *f && a.api) {
            return Err(Failure::bad_request(format!("there is no feature {f}")));
        }
    }
    Ok(())
}

/// The session's directory in the user's canonical `dir`, and whether it
/// is a new temporary one (not created yet).
fn workdir(dir: &Path, workdir: Option<&str>, id: &SessionId) -> Result<(PathBuf, bool), Failure> {
    let path = match workdir {
        None => return Ok((dir.into(), false)),
        Some(TEMP) => return Ok((dir.join(TEMP_DIR).join(id.as_str()), true)),
        Some(p) => p,
    };
    if path.is_empty() || path.starts_with(['~', '/']) {
        return Err(Failure::bad_request(
            "workdir must be \"temp\" or a path relative to the user's directory",
        ));
    }
    // Canonical first, so `..` and symlinks cannot lead out.
    let full = dir.join(path).canonicalize();
    match full {
        Ok(full) if full.starts_with(dir) && full.is_dir() => Ok((full, false)),
        _ => Err(Failure::bad_request(format!(
            "workdir {path} is not a directory in the user's directory"
        ))),
    }
}

/// Deletes the temporary directories whose sessions were last updated
/// more than `temp_days` ago, but never within `run_timeout`, so a running
/// session keeps its directory. The agents can write here and this runs
/// outside their sandbox, so it does not follow a symlink in place of
/// `TEMP_DIR`, and deletes only empty directories if no session had them.
async fn clean_temp(store: &Store, user: &ApiUser, dir: &Path) {
    let days = Duration::from_secs(u64::from(user.temp_days) * 86_400);
    let keep = days.max(Duration::from_secs(user.run_timeout.into()));
    let cutoff = now_ms() - keep.as_millis() as i64;
    let temp = dir.join(TEMP_DIR);
    if !(tokio::fs::symlink_metadata(&temp).await).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(mut entries) = tokio::fs::read_dir(&temp).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let id = SessionId::new(entry.file_name().to_string_lossy());
        let updated = match store.session(&id).await {
            Ok(Some(info)) => info.updated_at,
            // Never saved: the directory's own age.
            Ok(None) => entry
                .metadata()
                .await
                .and_then(|m| m.modified())
                .map_or(i64::MAX, |t| {
                    t.duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis() as i64)
                }),
            Err(_) => continue,
        };
        if updated >= cutoff {
            continue;
        }
        let deleted = match store.api_session(&id).await {
            Ok(Some(s)) if s.temp => tokio::fs::remove_dir_all(entry.path()).await,
            Ok(None) => tokio::fs::remove_dir(entry.path()).await,
            _ => continue,
        };
        if let Err(e) = deleted {
            eprintln!("rho: deleting {}: {e}", entry.path().display());
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use futures::stream::{self, BoxStream};

    use super::*;
    use crate::engine::extension::NoFrontend;
    use crate::engine::feature::{Enabled, Feature, Reason};
    use crate::provider::{Event, Provider, Request, StopReason, ToolName};

    struct Echo;

    impl Provider for Echo {
        fn stream(
            &self,
            _: Request,
            _: &dyn Fn(&mut serde_json::Value),
        ) -> BoxStream<'static, anyhow::Result<Event>> {
            let events = [Event::Done(StopReason::EndTurn)];
            stream::iter(events.map(Ok)).boxed()
        }
    }

    fn feature(id: &str, enabled: Enabled, api: bool) -> Feature {
        Feature {
            id: FeatureId::new(id),
            enabled,
            api,
            ..Feature::default()
        }
    }

    #[tokio::test]
    async fn starts_a_locked_session_from_a_preset() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        let db = dir.join("sessions.db");
        let mut agent = Agent::new(Arc::new(Echo), ModelSpec::new("test", "m"));
        let path = db.clone();
        agent.sessions_db = Some(Arc::new(move |_| path.clone()));
        agent.extensions = crate::builtin();
        let more: [Arc<dyn crate::engine::extension::DynExtension>; 2] = [
            Arc::new(crate::features::plan::Plans),
            Arc::new(super::super::preset::Lock),
        ];
        agent.extensions.extend(more);
        agent.features = vec![
            feature("git", Enabled::Off, true),
            feature("ssh", Enabled::Off, true),
            feature("rule", Enabled::On, true),
            feature("local", Enabled::On, false),
            feature("skip", Enabled::On, true),
        ];
        let store = Store::open(&db).unwrap();
        let presets = preset_config();
        let mut user = ApiUser::new("crm", dir.clone());
        user.presets = vec!["t".into()];
        user.features = vec!["git".into()];
        let start = |c: Choice| {
            let (agent, store, user, presets) = (&agent, &store, &user, &presets);
            async move {
                let prepared = prepare(agent, store, user, presets, &c).await?;
                Ok::<_, Failure>(prepared.start(agent, Arc::new(NoFrontend)).await?)
            }
        };
        let choice = |preset: &str, workdir: Option<&str>| Choice {
            preset: preset.into(),
            workdir: workdir.map(Into::into),
            ..Choice::default()
        };

        let status = |r: Result<Session, Failure>| r.err().map(|f| f.0.as_u16());
        assert_eq!(status(start(choice("other", None)).await), Some(403));
        let mut c = choice("t", None);
        c.features = vec![FeatureId::new("ssh")];
        assert_eq!(status(start(c).await), Some(403), "ssh is not the user's");
        c = choice("t", None);
        c.model = Some(ModelSpec::new("x", "y"));
        assert_eq!(status(start(c).await), Some(403), "no models allowed");
        for bad in ["/etc", "~", "..", "missing", ""] {
            assert_eq!(
                status(start(choice("t", Some(bad))).await),
                Some(400),
                "{bad}"
            );
        }

        let session = start(choice("t", Some("sub"))).await.unwrap();
        assert_eq!(session.ctx.cwd(), dir.join("sub"));
        let on = ["git", "rule"].map(FeatureId::new);
        assert_eq!(
            session.ctx.active_features(),
            on,
            "rules, preset, not without"
        );
        assert_eq!(session.ctx.features().len(), 3, "local and skip are gone");
        assert_eq!(session.ctx.profiles().len(), 1, "no other profile");
        assert_eq!(session.thinking, crate::provider::Thinking::Low);
        assert!(session.system.ends_with("Be brief."), "{}", session.system);
        for (tool, shown) in [("Read", true), ("Bash", false), ("PresentPlan", false)] {
            assert_eq!(session.ctx.tool_available(&ToolName::new(tool)), shown);
        }

        c = choice("t", None);
        c.features = vec![FeatureId::new("skip")];
        assert_eq!(
            status(start(c).await),
            Some(403),
            "the preset is without it"
        );
        c = choice("t", None);
        c.features = vec![FeatureId::new("git")];
        let git = start(c)
            .await
            .unwrap()
            .ctx
            .feature_state(&FeatureId::new("git"));
        assert_eq!(
            git,
            Some((true, Reason::Session)),
            "a request turns it on as a choice"
        );

        let session = start(choice("t", Some(TEMP))).await.unwrap();
        let temp = dir.join(TEMP_DIR).join(session.ctx.session_id().as_str());
        assert!(session.ctx.cwd() == temp && temp.is_dir());
        // An old directory without a session goes, the new one stays.
        let old = dir.join(TEMP_DIR).join("old");
        let make_old = |old: &Path| {
            std::fs::create_dir(old).unwrap();
            let file = std::fs::File::open(old).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        };
        make_old(&old);
        start(choice("t", None)).await.unwrap();
        assert!(!old.exists() && temp.exists());

        // A symlink in place of the directory is not followed.
        let elsewhere = home.path().join("elsewhere");
        std::fs::rename(dir.join(TEMP_DIR), &elsewhere).unwrap();
        make_old(&elsewhere.join("old"));
        std::os::unix::fs::symlink(&elsewhere, dir.join(TEMP_DIR)).unwrap();
        start(choice("t", None)).await.unwrap();
        assert!(elsewhere.join("old").exists());
        assert_eq!(status(start(choice("t", Some(TEMP))).await), Some(400));
    }

    fn preset_config() -> BTreeMap<String, Preset> {
        super::super::preset::load(&serde_json::json!({"presets": {"t": {
            "thinking": "low",
            "tools": ["Read"],
            "features": ["git"],
            "without": ["skip"],
            "system": "Be brief.",
        }}}))
        .unwrap()
    }
}
