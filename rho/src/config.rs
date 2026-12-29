//! `config.d` in the config dir (ADR 0066). Its `*.json` files are applied
//! in file name order as JSON merge patches (RFC 7396): objects merge,
//! other values replace, `null` deletes. The result has one key per
//! subsystem (`sandbox`, `features`, `models`, ...). Prompt files
//! (`*PREAMBLE_SYSTEM.md`, `*APPEND_SYSTEM.md`) are joined in name order.
//!
//! `Live` reloads the settings sessions use when a file changes; they
//! apply on each session's next turn (ADR 0091). `edit` changes the files
//! for `rho config`.

pub(crate) mod accounts;
pub(crate) mod command;
pub(crate) mod edit;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::engine::feature::Feature;

pub const DIR: &str = "config.d";

/// The top-level keys rho reads.
pub(crate) const KEYS: [&str; 10] = [
    "accounts", "api", "features", "images", "metrics", "models", "presets", "remotes", "sandbox",
    "tts",
];

/// Keys only read at startup: a change needs a restart of rho.
pub(crate) const RESTART: [&str; 6] = ["accounts", "api", "images", "metrics", "remotes", "tts"];

/// Files of the old layout, with where their content goes now.
const OLD: [(&str, &str); 6] = [
    ("sandbox.json", "\"sandbox\" in a config.d/*.json"),
    ("features.json", "\"features\" in a config.d/*.json"),
    ("models.json", "\"models\" in a config.d/*.json"),
    ("mcp.json", "\"mcps\" in a config.d/*.json"),
    ("PREAMBLE_SYSTEM.md", "config.d/00-rho.PREAMBLE_SYSTEM.md"),
    ("APPEND_SYSTEM.md", "config.d/APPEND_SYSTEM.md"),
];

/// Fails if a file of the old layout is still in `config_dir`, so its
/// content is not silently ignored.
pub fn check_old(config_dir: &Path) -> Result<()> {
    let old: Vec<String> = OLD
        .iter()
        .filter(|(name, _)| config_dir.join(name).symlink_metadata().is_ok())
        .map(|(name, to)| format!("- {name} -> {to}"))
        .collect();
    if !old.is_empty() {
        bail!(
            "these files in {} are no longer read; move them (new format: ADR 0066):\n{}",
            config_dir.display(),
            old.join("\n")
        );
    }
    Ok(())
}

/// Refuses keys whose content moved into features (ADR 0090), saying
/// where to move it.
pub fn check_moved(config: &Value) -> Result<()> {
    let mut moved = vec![];
    if config.get("mcps").is_some() {
        moved.push("- mcps: move the servers into the \"mcps\" of a feature".to_string());
    }
    let presets = config.get("presets").and_then(Value::as_object);
    for (name, preset) in presets.into_iter().flatten() {
        for key in ["mcps", "skills"] {
            if preset.get(key).is_some() {
                moved.push(format!(
                    "- presets.{name}.{key}: put them into a feature and list it in the \
                     preset's \"features\""
                ));
            }
        }
    }
    if !moved.is_empty() {
        bail!(
            "{DIR}: these keys are no longer read; MCP servers and skills belong to features (ADR 0090):\n{}",
            moved.join("\n")
        );
    }
    Ok(())
}

/// The merged `config.d/*.json`; `{}` without any.
pub fn load(config_dir: &Path) -> Result<Value> {
    let mut config = Value::Object(Map::new());
    for path in files(config_dir, ".json")? {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let patch: Value =
            serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        if !patch.is_object() {
            bail!("{}: not a JSON object", path.display());
        }
        merge(&mut config, patch);
    }
    Ok(config)
}

/// Applies `patch` to `base` as an RFC 7396 merge patch.
pub fn merge(base: &mut Value, patch: Value) {
    let Value::Object(patch) = patch else {
        *base = patch;
        return;
    };
    if !base.is_object() {
        *base = Value::Object(Map::new());
    }
    let base = base.as_object_mut().expect("an object");
    for (key, value) in patch {
        if value.is_null() {
            base.shift_remove(&key);
        } else {
            merge(base.entry(key).or_insert(Value::Null), value);
        }
    }
}

/// Parses every section of the merged `config`, so a broken value fails
/// here instead of at the next start. The default model is not checked
/// against the `models` rules: it can come from the command line.
pub fn validate(config: &Value, config_dir: &Path) -> Result<()> {
    check_moved(config)?;
    let accounts = accounts::with_builtin(config)?;
    let remotes = section::<crate::openai_chat::Config>(config, crate::openai_chat::KEY)?;
    accounts::check_remotes(&accounts, &remotes)?;
    section::<crate::engine::sandbox::Config>(config, "sandbox")?;
    crate::engine::feature::with_builtin(config, config_dir)?;
    section::<crate::engine::models::Config>(config, crate::engine::models::Config::KEY)?;
    section::<crate::server::api::Config>(config, crate::server::api::Config::KEY)?;
    section::<Option<crate::server::tts::Config>>(config, crate::server::tts::KEY)?;
    section::<Option<crate::metrics::Config>>(config, crate::metrics::KEY)?;
    crate::features::image_gen::check(config)?;
    crate::features::api::preset::load(config)?;
    Ok(())
}

/// Refuses top-level keys rho does not read, so a typo is not ignored.
pub fn check_keys(config: &Value) -> Result<()> {
    let unknown: Vec<&str> = (config.as_object().into_iter().flatten())
        .map(|(key, _)| key.as_str())
        .filter(|key| !KEYS.contains(key))
        .collect();
    if !unknown.is_empty() {
        bail!(
            "{DIR}: unknown keys {}; rho reads {}",
            unknown.join(", "),
            KEYS.join(", ")
        );
    }
    Ok(())
}

/// What sessions take from the config; it applies on their next turn.
pub struct Settings {
    /// Counts the loads; a session set up with an older one reconfigures.
    pub generation: u64,
    /// The merged config; `None` for an agent without a config dir.
    pub config: Option<Arc<Value>>,
    pub features: Vec<Feature>,
    pub sandbox: crate::engine::sandbox::Config,
    pub models: crate::engine::models::Config,
}

impl Settings {
    fn load(config_dir: &Path, generation: u64) -> Result<Self> {
        let config = load(config_dir)?;
        validate(&config, config_dir)?;
        Ok(Self {
            generation,
            features: crate::engine::feature::with_builtin(&config, config_dir)?,
            sandbox: section(&config, "sandbox")?,
            models: section(&config, crate::engine::models::Config::KEY)?,
            config: Some(Arc::new(config)),
        })
    }
}

/// Name, modification time and size of a `config.d` file.
type Stamp = (std::ffi::OsString, Option<SystemTime>, u64);

/// The settings of `config.d`, loaded again when its files change.
pub struct Live {
    config_dir: PathBuf,
    state: Mutex<(Vec<Stamp>, Arc<Settings>)>,
}

impl Live {
    pub fn load(config_dir: PathBuf) -> Result<Self> {
        // Before reading, so a change while loading counts as a change.
        let stamps = stamps(&config_dir);
        let settings = Settings::load(&config_dir, 1)?;
        Ok(Self {
            config_dir,
            state: Mutex::new((stamps, Arc::new(settings))),
        })
    }

    /// The current settings. If a file changed since the last call, they
    /// are loaded again; a broken config keeps the old ones and is
    /// reported once.
    pub fn get(&self) -> Arc<Settings> {
        let mut state = self.state.lock().unwrap();
        let stamps = stamps(&self.config_dir);
        if stamps != state.0 {
            state.0 = stamps;
            match Settings::load(&self.config_dir, state.1.generation + 1) {
                Ok(settings) => state.1 = Arc::new(settings),
                Err(e) => eprintln!("rho: config not reloaded, keeping the last one: {e:#}"),
            }
        }
        state.1.clone()
    }
}

/// The files in `config.d`, through symlinks; empty if it cannot be read.
fn stamps(config_dir: &Path) -> Vec<Stamp> {
    let Ok(entries) = std::fs::read_dir(config_dir.join(DIR)) else {
        return vec![];
    };
    let mut stamps: Vec<Stamp> = entries
        .flatten()
        .map(|e| {
            let meta = std::fs::metadata(e.path()).ok();
            let modified = meta.as_ref().and_then(|m| m.modified().ok());
            (e.file_name(), modified, meta.map_or(0, |m| m.len()))
        })
        .collect();
    stamps.sort();
    stamps
}

/// `config[key]`, or the default if it is missing.
pub fn section<T: DeserializeOwned + Default>(config: &Value, key: &str) -> Result<T> {
    let Some(value) = config.get(key) else {
        return Ok(T::default());
    };
    T::deserialize(value).with_context(|| format!("{DIR}: {key}"))
}

/// The non-empty `config.d` files whose names end in `suffix`, trimmed and
/// joined in name order. Unreadable files are skipped.
pub fn text(config_dir: &Path, suffix: &str) -> Option<String> {
    let parts: Vec<String> = files(config_dir, suffix)
        .ok()?
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// Files in `config.d` whose names end in `suffix`, by name. Hidden files
/// (editor swap files) are skipped.
pub(crate) fn files(config_dir: &Path, suffix: &str) -> Result<Vec<PathBuf>> {
    let dir = config_dir.join(DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut files = vec![];
    for entry in entries {
        let name = entry
            .with_context(|| format!("reading {}", dir.display()))?
            .file_name();
        if let Some(name) = name.to_str()
            && name.ends_with(suffix)
            && !name.starts_with('.')
        {
            files.push(dir.join(name));
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_follows_rfc_7396() {
        let mut base = json!({"a": {"b": 1, "c": [1, 2]}, "d": 1, "e": "x"});
        merge(
            &mut base,
            json!({"a": {"c": [3], "n": {"x": null, "y": 1}}, "d": null, "e": {"f": 1}}),
        );
        assert_eq!(
            base,
            json!({"a": {"b": 1, "c": [3], "n": {"y": 1}}, "e": {"f": 1}})
        );
    }

    #[test]
    fn moved_keys_are_refused() {
        assert!(check_moved(&json!({"features": {}, "presets": {"p": {}}})).is_ok());
        let e = check_moved(&json!({"mcps": {}, "presets": {"p": {"skills": []}}}));
        let e = e.unwrap_err().to_string();
        assert!(
            e.contains("- mcps:") && e.contains("- presets.p.skills:"),
            "{e}"
        );
    }

    #[test]
    fn load_merges_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), json!({}));
        let d = dir.path().join(DIR);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("50-b.json"), r#"{"x": {"a": 2, "c": null}}"#).unwrap();
        std::fs::write(d.join("10-a.json"), r#"{"x": {"a": 1, "b": 1, "c": 1}}"#).unwrap();
        std::fs::write(d.join("notes.txt"), "not json").unwrap();
        std::fs::write(d.join(".swap.json"), "not json").unwrap();
        let config = load(dir.path()).unwrap();
        assert_eq!(config, json!({"x": {"a": 2, "b": 1}}));

        #[derive(serde::Deserialize, Default, Debug, PartialEq)]
        #[serde(deny_unknown_fields)]
        struct X {
            a: u32,
            b: u32,
        }
        assert_eq!(section::<X>(&config, "x").unwrap(), X { a: 2, b: 1 });
        assert_eq!(section::<X>(&config, "none").unwrap(), X::default());

        std::fs::write(d.join("60-c.json"), r#"{"x": {"z": 1}}"#).unwrap();
        let err = section::<X>(&load(dir.path()).unwrap(), "x").unwrap_err();
        assert!(
            format!("{err:#}").starts_with("config.d: x: unknown field"),
            "{err:#}"
        );

        std::fs::write(d.join("70-bad.json"), "[1]").unwrap();
        let err = load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("70-bad.json"), "{err}");
    }

    #[test]
    fn live_reloads_changed_files_and_keeps_the_last_good_config() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join(DIR);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("10-a.json"), r#"{"features": {}}"#).unwrap();
        let live = Live::load(dir.path().into()).unwrap();
        let first = live.get();
        assert_eq!(first.generation, 1);
        assert!(
            Arc::ptr_eq(&first, &live.get()),
            "unchanged: not loaded again"
        );

        std::fs::write(d.join("10-a.json"), r#"{"features": {"x": {}}}"#).unwrap();
        let second = live.get();
        assert_eq!(second.generation, 2);
        assert!(second.features.iter().any(|f| f.id.as_str() == "x"));

        std::fs::write(d.join("20-b.json"), r#"{"sandbox": {"paths": 1}}"#).unwrap();
        assert!(
            Arc::ptr_eq(&second, &live.get()),
            "broken: the last good one"
        );
        std::fs::remove_file(d.join("20-b.json")).unwrap();
        assert_eq!(live.get().generation, 3);
    }

    #[test]
    fn text_joins_non_empty_files_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(text(dir.path(), "APPEND_SYSTEM.md"), None);
        let d = dir.path().join(DIR);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("APPEND_SYSTEM.md"), "late\n").unwrap();
        std::fs::write(d.join("10-go.APPEND_SYSTEM.md"), "\n# Go\n").unwrap();
        std::fs::write(d.join("20-empty.APPEND_SYSTEM.md"), " \n").unwrap();
        std::fs::write(d.join("x.PREAMBLE_SYSTEM.md"), "other").unwrap();
        assert_eq!(
            text(dir.path(), "APPEND_SYSTEM.md").unwrap(),
            "# Go\n\nlate"
        );
    }

    #[test]
    fn old_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        check_old(dir.path()).unwrap();
        std::fs::write(dir.path().join("mcp.json"), "{}").unwrap();
        let err = check_old(dir.path()).unwrap_err().to_string();
        assert!(err.contains("- mcp.json -> \"mcps\""), "{err}");
    }
}
