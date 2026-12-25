//! Presets (ADR 0089): what a session of the API may do, from
//! `presets` in the config. A session started from a preset gets it in its
//! `Context::state` before the `session_start` hooks run; `Lock` then
//! locks the session to it. MCP servers and skills come from features
//! (ADR 0090). Sub agents (ADR 0095) are locked to a preset too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::engine::extension::{ConfigSetup, Context, Extension, SessionSetup, Settle, TurnEnd};
use crate::engine::feature::{Enabled, Feature, FeatureId};
use crate::engine::profile::{Profile, ProfileId};
use crate::provider::{ModelSpec, Thinking, ToolName};

pub(crate) const KEY: &str = "presets";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preset {
    /// The key in `presets`.
    #[serde(skip)]
    pub name: String,
    /// For the reader of the config.
    #[allow(dead_code)]
    #[serde(default)]
    pub description: String,
    pub model: Option<ModelSpec>,
    pub thinking: Option<Thinking>,
    /// The tools the model may call; a trailing `*` matches a prefix.
    #[serde(default)]
    pub tools: Vec<ToolName>,
    /// Features on besides those the config's rules turn on.
    #[serde(default)]
    pub features: Vec<FeatureId>,
    /// Features the session never has, also if a rule turns them on.
    #[serde(default)]
    pub without: Vec<FeatureId>,
    /// Appended to the system prompt.
    pub system: Option<String>,
    /// The default output (ADR 0089).
    pub output: Option<Value>,
    /// Like the `read-only` profile: no `Write` or `Edit`, and the sandbox
    /// only reads.
    #[serde(default)]
    pub read_only: bool,
    /// Locks a sub agent (ADR 0095), not a session of the API.
    #[serde(skip)]
    pub agent: bool,
}

/// The preset of sub agents unless the `Agent` call names another.
pub(crate) const EXPLORE: &str = "explore";

/// The presets rho has without a config; one in `presets` replaces it.
fn builtin(name: &str) -> Option<Preset> {
    let tools = [
        crate::engine::tools::READ,
        crate::engine::tools::READ_IMAGE,
        crate::engine::tools::READ_PDF,
        crate::engine::tools::BASH,
        ToolName::from_static("Grep"),
        ToolName::from_static("Glob"),
    ];
    (name == EXPLORE).then(|| Preset {
        name: name.into(),
        description: "read-only search for sub agents".into(),
        tools: tools.to_vec(),
        read_only: true,
        ..Preset::default()
    })
}

/// The presets in the merged `config`, by name.
pub(crate) fn load(config: &Value) -> Result<BTreeMap<String, Preset>> {
    let mut presets: BTreeMap<String, Preset> = crate::config::section(config, KEY)?;
    for (name, preset) in &mut presets {
        if name.is_empty() {
            bail!("{}: {KEY}: a preset needs a name", crate::config::DIR);
        }
        preset.name = name.clone();
    }
    Ok(presets)
}

/// The presets in `config.d`.
pub(crate) fn from_config() -> Result<BTreeMap<String, Preset>> {
    from_dir(&crate::config_dir())
}

/// The presets in `config.d` of the config dir `dir`.
pub(crate) fn from_dir(dir: &Path) -> Result<BTreeMap<String, Preset>> {
    load(&crate::config::load(dir)?)
}

/// Tools nobody can answer or approve in a session without a user.
const NEVER: [ToolName; 4] = [
    crate::features::ask_user::NAME,
    crate::engine::tools::REQUEST_ACCESS,
    crate::engine::feature::REQUEST_FEATURE,
    crate::features::plan::PRESENT,
];

const PROFILE: ProfileId = ProfileId::from_static("api");

/// The session's only profile: the preset's tools, `SubmitResult` while a
/// run wants JSON, and `ReadSkill` for the skills of its features.
fn profile(preset: &Preset) -> Profile {
    let mut tools = preset.tools.clone();
    tools.push(super::submit::NAME);
    tools.push(crate::features::skills::READ_SKILL);
    let mut profile = Profile {
        id: PROFILE,
        name: "API".into(),
        description: format!("the tools of preset {}", preset.name),
        hidden_tools: NEVER.to_vec(),
        allowed_tools: Some(tools),
        read_only: false,
        instructions: None,
    };
    if preset.read_only {
        let read_only = Profile::read_only();
        profile.hidden_tools.extend(read_only.hidden_tools);
        profile.read_only = true;
        profile.instructions = read_only.instructions;
    }
    profile
}

/// The preset of a session of the API, in its `Context::state`.
#[derive(Default)]
pub(crate) struct Active(Mutex<Option<Arc<Preset>>>);

impl Active {
    /// Gives the session `preset`; call it before the `session_start` hooks.
    pub fn set(ctx: &Context, preset: Arc<Preset>) {
        *ctx.state::<Active>().0.lock().unwrap() = Some(preset);
    }

    /// The session's preset, `None` if it is not a session of the API.
    pub fn of(ctx: &Context) -> Option<Arc<Preset>> {
        ctx.state::<Active>().0.lock().unwrap().clone()
    }
}

/// Preset `name` in the merged `config`, else a built-in one; an empty one
/// (no tools) if neither has it.
pub(crate) fn find(config: &Value, name: &str) -> Preset {
    let found = load(config)
        .ok()
        .and_then(|mut presets| presets.remove(name));
    found.or_else(|| builtin(name)).unwrap_or(Preset {
        name: name.into(),
        ..Preset::default()
    })
}

/// Gives a resumed session of the API or sub agent its preset, read again
/// from the config in `config_dir`. Runs before the hooks that read
/// `Active`, so also a session a client opens stays locked. If the preset
/// is gone, or the store fails, the session gets an empty one: no tools.
pub(crate) struct Restore {
    pub config_dir: PathBuf,
}

impl Extension for Restore {
    async fn session_start(&self, session: &mut SessionSetup) {
        let Some(store) = session.ctx.store().filter(|_| session.resumed) else {
            return;
        };
        let id = session.ctx.session_id();
        let row = match store.api_session(id).await {
            Ok(Some(s)) => Ok(Some((s.preset, false))),
            Ok(None) => (store.agent_session(id).await).map(|s| s.map(|s| (s.preset, true))),
            Err(e) => Err(e),
        };
        let preset = match row {
            Ok(None) => return,
            Ok(Some((name, agent))) => {
                let found = match crate::config::load(&self.config_dir) {
                    Ok(config) => find(&config, &name),
                    Err(e) => {
                        eprintln!("rho: presets: {e:#}");
                        find(&Value::Null, &name)
                    }
                };
                Preset { agent, ..found }
            }
            Err(e) => {
                eprintln!("rho: session of the API or sub agent not read: {e:#}");
                Preset::default()
            }
        };
        Active::set(&session.ctx, Arc::new(preset));
    }
}

const UNATTENDED: &str = "\n\n<unattended>\nAnother application started this session \
    through rho's API, and nobody watches it. Nobody can answer questions or approve \
    actions: requests for approval are denied. Finish the task with what you have, and \
    say in your answer what you could not do.\n</unattended>";

const AGENT: &str = "\n\n<sub-agent>\nAnother agent started this session with the \
    brief in the first message, and your last answer goes back to it. Nobody can answer \
    questions or approve actions. Keep the answer short and concrete: cite files as \
    path:line, quote only what matters, and say what you did not check.\n</sub-agent>";

/// Locks a session of the API to its preset: one profile, the features
/// the rules turn on plus the preset's `features`, without its `without`
/// and those with `"api": false`, a note that it runs unattended, and the
/// preset's system text. A sub agent keeps `"api": false` features but
/// loses those with MCP servers the preset does not list. The preset is
/// read again when the config changes.
///
/// Stops a run that costs more than `max_cost`, and reminds a run that
/// wants JSON to call `SubmitResult`.
pub(crate) struct Lock;

impl Extension for Lock {
    async fn configure(&self, setup: &mut ConfigSetup) {
        let Some(mut preset) = Active::of(&setup.ctx) else {
            return;
        };
        if let Some(config) = &setup.config {
            let agent = preset.agent;
            preset = Arc::new(Preset {
                agent,
                ..find(config, &preset.name)
            });
            Active::set(&setup.ctx, preset.clone());
        }
        setup.profiles = vec![profile(&preset)];
        let listed = |f: &Feature| preset.features.contains(&f.id);
        setup.features.retain(|f| {
            let fits = match preset.agent {
                true => f.mcps.is_empty() || listed(f),
                false => f.api,
            };
            fits && !preset.without.contains(&f.id)
        });
        for f in &mut setup.features {
            if preset.features.contains(&f.id) {
                f.enabled = Enabled::On;
            }
        }
        setup.system += if preset.agent { AGENT } else { UNATTENDED };
        if let Some(system) = &preset.system {
            setup.system += &format!("\n\n{}", system.trim());
        }
    }

    async fn turn_end(&self, ctx: &Context, _: &TurnEnd<'_>) {
        super::runs::Budget::check(ctx);
    }

    async fn before_settle(&self, ctx: &Context, _: &Settle<'_>) -> Option<String> {
        super::submit::remind(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_presets_and_their_profile() {
        let config = serde_json::json!({"presets": {"t": {
            "thinking": "low",
            "tools": ["Read", "mcp__jira__*"],
        }, "ro": {"tools": ["Read", "Write"], "read_only": true}}});
        let presets = load(&config).unwrap();
        let t = &presets["t"];
        assert_eq!((t.name.as_str(), t.thinking), ("t", Some(Thinking::Low)));
        let p = profile(t);
        for (tool, shown) in [
            ("Read", true),
            ("mcp__jira__get", true),
            ("ReadSkill", true),
            ("SubmitResult", true),
            ("Bash", false),
            ("AskUserQuestion", false),
        ] {
            assert_eq!(p.shows(&ToolName::new(tool)), shown, "{tool}");
        }
        assert!(!p.read_only);
        let ro = profile(&presets["ro"]);
        assert!(ro.read_only && ro.instructions.is_some());
        assert!(ro.shows(&ToolName::new("Read")) && !ro.shows(&ToolName::new("Write")));
        let explore = find(&Value::Null, EXPLORE);
        assert!(explore.read_only && explore.tools.contains(&ToolName::new("Grep")));
        let own = serde_json::json!({"presets": {"explore": {"tools": ["Read"]}}});
        assert_eq!(find(&own, EXPLORE).tools, [ToolName::new("Read")]);
        assert!(find(&Value::Null, "gone").tools.is_empty());
        let bad = serde_json::json!({"presets": {"t": {"tool": []}}});
        assert!(load(&bad).is_err(), "unknown fields are refused");
    }
}
