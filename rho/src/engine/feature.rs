//! Features: named bundles of sandbox access and tools that the user turns
//! on and off during a session (`/enable ssh git`, `/disable ssh`).
//!
//! A tool listed by any feature is hidden until one of its features is on.
//! Features come from `"features"` in the config (`config.d`) and from
//! extensions (`SessionSetup::features`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::extension::{
    CommandName, Context, Extension, SessionSetup, SlashCommand, ToolOutput,
};
use crate::engine::sandbox::{Access, Policy};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{ToolName, ToolSpec};

pub const REQUEST_FEATURE: ToolName = ToolName::from_static("RequestFeature");

crate::id_type! {
    /// A `Feature`'s id, e.g. `ssh`; what the user types after `/enable`.
    pub FeatureId
}

#[derive(Clone, Debug, PartialEq)]
pub struct Feature {
    pub id: FeatureId,
    pub description: String,
    /// On when a session starts.
    pub enabled: bool,
    pub read: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    /// Hidden from the model unless a feature listing them is on. A
    /// trailing `*` matches every tool name with that prefix.
    pub tools: Vec<ToolName>,
    /// Told to the model when the feature is turned on.
    pub instructions: Option<String>,
    /// MCP servers loaded while the feature is on, as in `mcps`.
    pub mcps: BTreeMap<String, Value>,
    /// Skill directories; their skills are told when the feature is turned
    /// on and usable while it is on.
    pub skills: Vec<PathBuf>,
}

/// The config key: features by id. Paths are absolute or start with `~/`.
///
/// ```json
/// { "features": {
///     "ssh": { "description": "SSH keys", "paths": { "~/.ssh": "read" } },
///     "work": { "mcps": { "jira": { "url": "https://..." } }, "skills": ["~/team/skills"] } } }
/// ```
pub const KEY: &str = "features";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFeature {
    #[serde(default)]
    description: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    paths: crate::engine::sandbox::Paths,
    #[serde(default)]
    tools: Vec<ToolName>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    mcps: BTreeMap<String, Value>,
    #[serde(default)]
    skills: Vec<PathBuf>,
}

/// The features in the merged `config`; none without the key.
pub fn load(config: &Value) -> Result<Vec<Feature>> {
    let raw: BTreeMap<FeatureId, RawFeature> = crate::config::section(config, KEY)?;
    let at = |id: &FeatureId| format!("{}: {KEY}: {id}", crate::config::DIR);
    raw.into_iter()
        .map(|(id, mut f)| {
            if id.as_str().is_empty() || id.as_str().contains(char::is_whitespace) {
                bail!("{}: invalid feature id", at(&id));
            }
            let (read, read_write) =
                crate::engine::sandbox::split(f.paths).with_context(|| at(&id))?;
            crate::engine::sandbox::expand(f.skills.iter_mut()).with_context(|| at(&id))?;
            Ok(Feature {
                id,
                description: f.description,
                enabled: f.enabled,
                read,
                read_write,
                tools: f.tools,
                instructions: f.instructions,
                mcps: f.mcps,
                skills: f.skills,
            })
        })
        .collect()
}

impl Feature {
    /// Whether `tools` lists `tool`, exactly or by a `prefix*` pattern.
    pub fn lists(&self, tool: &ToolName) -> bool {
        (self.tools.iter()).any(|t| crate::engine::profile::matches(t, tool))
    }

    pub(crate) fn allow(&self, policy: &mut Policy) {
        for p in &self.read {
            policy.allow(p, Access::Read);
        }
        for p in &self.read_write {
            policy.allow(p, Access::ReadWrite);
        }
    }

    /// One sentence for the model about the feature being turned on.
    pub(crate) fn turned_on(&self, sandboxed: bool) -> String {
        let mut text = format!("The {} feature is on", self.id);
        if !self.description.is_empty() {
            text += &format!(" ({})", self.description);
        }
        let list = |paths: &[PathBuf]| {
            let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
            paths.join(", ")
        };
        if sandboxed && !self.read.is_empty() {
            text += &format!("; the sandbox allows reading {}", list(&self.read));
        }
        if sandboxed && !self.read_write.is_empty() {
            text += &format!("; the sandbox allows writing {}", list(&self.read_write));
        }
        text + "."
    }

    /// Markdown for the confirmation: the description, then a list per
    /// access kind and the tools.
    fn details(&self) -> String {
        let mut text = self.description.clone();
        let mut list = |title: &str, items: Vec<String>| {
            if !items.is_empty() {
                text += &format!("\n\n{title}:");
                for item in items {
                    text += &format!("\n- `{item}`");
                }
            }
        };
        let paths = |paths: &[PathBuf]| paths.iter().map(|p| p.display().to_string()).collect();
        list("Read", paths(&self.read));
        list("Read-write", paths(&self.read_write));
        list(
            "Tools",
            self.tools.iter().map(ToString::to_string).collect(),
        );
        text.trim_start().to_string()
    }

    /// One line for the system prompt's list.
    fn listed(&self) -> String {
        let mut line = format!("- {}", self.id);
        if !self.description.is_empty() {
            line += &format!(": {}", self.description);
        }
        let mut parts = vec![];
        let mut paths = |what: &str, paths: &[PathBuf]| {
            if !paths.is_empty() {
                let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
                parts.push(format!("{what} {}", paths.join(", ")));
            }
        };
        paths("read", &self.read);
        paths("read-write", &self.read_write);
        if !self.tools.is_empty() {
            let tools: Vec<_> = self.tools.iter().map(ToolName::as_str).collect();
            parts.push(format!("tools {}", tools.join(", ")));
        }
        if !parts.is_empty() {
            line += &format!(" ({})", parts.join("; "));
        }
        line
    }
}

/// Whether `tool` may be called with the `active` features on: either no
/// feature gates it, or an active one lists it.
pub(crate) fn unlocks(features: &[Feature], active: &[FeatureId], tool: &ToolName) -> bool {
    let mut gating = features.iter().filter(|f| f.lists(tool)).peekable();
    gating.peek().is_none() || gating.any(|f| active.contains(&f.id))
}

/// `/features`, `/enable <id>...` and `/disable <id>...` for the user; the
/// list of features in the system prompt and the `RequestFeature` tool for
/// the model. Register it after extensions that add features, so they are
/// listed.
pub struct FeatureCommands;

const FEATURES: CommandName = CommandName::from_static("features");
const ENABLE: CommandName = CommandName::from_static("enable");
const DISABLE: CommandName = CommandName::from_static("disable");

impl Extension for FeatureCommands {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.commands.push(SlashCommand {
            name: FEATURES,
            description: "List the features and whether they are on".into(),
            hint: None,
        });
        for (name, what) in [(ENABLE, "Turn on"), (DISABLE, "Turn off")] {
            session.commands.push(SlashCommand {
                name,
                description: format!("{what} features (sandbox access and tools)"),
                hint: Some("feature ...".into()),
            });
        }
        if session.features.is_empty() {
            return;
        }
        // Only the definitions: they do not change, so the prompt cache
        // holds. Which are on is told in the history.
        let lines: Vec<_> = session.features.iter().map(Feature::listed).collect();
        session.system += &format!(
            "\n\n<features>\nFeatures add sandbox access and tools. The user turns them on and off; \
             you are told when that happens. If the task needs one that is off, ask for it with \
             {REQUEST_FEATURE}.\n{}\n</features>",
            lines.join("\n")
        );
        session.tools.push(Arc::new(RequestFeature));
    }

    async fn command(&self, ctx: &Context, name: &CommandName, args: &str) -> Option<String> {
        if *name == FEATURES {
            return Some(list(ctx));
        }
        let on = if *name == ENABLE {
            true
        } else if *name == DISABLE {
            false
        } else {
            return None;
        };
        let ids: Vec<_> = args.split_whitespace().map(FeatureId::new).collect();
        if ids.is_empty() {
            return Some(list(ctx));
        }
        let mut lines = vec![];
        for id in &ids {
            lines.push(match ctx.set_feature(id, on) {
                Ok(true) => format!("{id} is {}.", if on { "on" } else { "off" }),
                Ok(false) => format!("{id} was already {}.", if on { "on" } else { "off" }),
                Err(e) => format!("{e:#}"),
            });
        }
        Some(lines.join("\n"))
    }
}

fn list(ctx: &Context) -> String {
    let features = ctx.features();
    if features.is_empty() {
        return format!(
            "No features defined; add them to \"{KEY}\" in {}.",
            crate::config::DIR
        );
    }
    let active = ctx.active_features();
    let mut lines = vec![];
    for f in &features {
        let state = if active.contains(&f.id) { "on" } else { "off" };
        lines.push(format!("- `{}` ({state}) {}", f.id, f.description));
        for (what, paths) in [("read", &f.read), ("read-write", &f.read_write)] {
            for p in paths {
                lines.push(format!("  - {what} `{}`", p.display()));
            }
        }
    }
    lines.join("\n")
}

#[derive(Deserialize, JsonSchema)]
struct RequestFeatureInput {
    /// the feature's id
    feature: FeatureId,
    /// why it is needed, shown to the user
    reason: String,
}

/// Lets the model ask the user to turn on a feature.
pub struct RequestFeature;

impl Tool for RequestFeature {
    /// It only asks; the grant follows the answer.
    fn repeatable(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: REQUEST_FEATURE,
            description:
                "Ask the user to turn on a feature from <features> for the rest of the session."
                    .into(),
            input_schema: input_schema::<RequestFeatureInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: RequestFeatureInput = parse(input)?;
        let Some(feature) = ctx.features().into_iter().find(|f| f.id == i.feature) else {
            bail!("unknown feature {}", i.feature);
        };
        if ctx.active_features().contains(&feature.id) {
            return Ok(format!("The {} feature is already on.", feature.id).into());
        }
        let title = format!(
            "Turn on the {} feature?\n{}\n\n{}",
            feature.id,
            feature.details(),
            i.reason
        );
        if !ctx.confirm(None, &title).await {
            bail!("the user did not turn on the {} feature", feature.id);
        }
        ctx.set_feature(&feature.id, true)?;
        Ok(format!("The {} feature is on.", feature.id).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_validates_and_expands() {
        use serde_json::json;
        assert!(load(&json!({})).unwrap().is_empty());
        let features = load(&json!({KEY: {
            "ssh": {"paths": {"~/.ssh": "read", "/w": "readwrite"}, "tools": ["X"],
                "mcps": {"m": {"url": "u"}}, "skills": ["~/s"]}
        }}))
        .unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(features[0].id, FeatureId::new("ssh"));
        assert_eq!(features[0].read, [home.join(".ssh")]);
        assert_eq!(features[0].mcps["m"]["url"], "u");
        assert_eq!(features[0].skills, [home.join("s")]);
        assert_eq!(features[0].read_write, [PathBuf::from("/w")]);
        assert!(!features[0].enabled);

        for bad in [
            json!({"a b": {}}),
            json!({"a": {"paths": {"rel": "read"}}}),
            json!({"a": {"read": ["/x"]}}),
            json!({"a": {"nope": 1}}),
            json!({"a": {"skills": ["rel"]}}),
        ] {
            assert!(load(&json!({KEY: bad})).is_err(), "{bad}");
        }
    }

    fn feature(id: &str, tools: &[&str]) -> Feature {
        Feature {
            id: FeatureId::new(id),
            description: "desc".into(),
            enabled: false,
            read: vec!["/r".into()],
            read_write: vec![],
            tools: tools.iter().map(|t| ToolName::new(*t)).collect(),
            instructions: None,
            mcps: BTreeMap::new(),
            skills: vec![],
        }
    }

    /// Approves every confirmation.
    struct Yes;

    impl crate::engine::extension::Frontend for Yes {
        fn event(&self, _event: crate::engine::agent::AgentEvent<'_>) {}
        fn confirm<'a>(
            &'a self,
            _id: Option<&'a crate::provider::ToolCallId>,
            _title: &'a str,
        ) -> crate::engine::extension::BoxFuture<'a, bool> {
            Box::pin(async { true })
        }
    }

    fn ctx(frontend: Arc<dyn crate::engine::extension::Frontend>) -> Context {
        let id = crate::store::SessionId::new("s");
        let ctx = Context::new(id, "/tmp", frontend, Default::default());
        ctx.set_features(vec![feature("ssh", &["T"])]);
        ctx
    }

    #[tokio::test]
    async fn request_feature_needs_approval() {
        let ask = |id: &str| serde_json::json!({"feature": id, "reason": "push"});
        let denied = ctx(Arc::new(crate::engine::extension::NoFrontend));
        assert!(RequestFeature.run(ask("ssh"), &denied).await.is_err());
        assert!(denied.active_features().is_empty());

        let ctx = ctx(Arc::new(Yes));
        let err = RequestFeature.run(ask("nope"), &ctx).await.unwrap_err();
        assert!(err.to_string().contains("unknown feature nope"));
        RequestFeature.run(ask("ssh"), &ctx).await.unwrap();
        assert_eq!(ctx.active_features(), [FeatureId::new("ssh")]);
        assert_eq!(list(&ctx), "- `ssh` (on) desc\n  - read `/r`");
        let again = RequestFeature.run(ask("ssh"), &ctx).await.unwrap();
        assert!(again.output.contains("already on"));
    }

    #[tokio::test]
    async fn features_are_listed_in_the_prompt_with_the_tool() {
        let mut setup = SessionSetup {
            ctx: ctx(Arc::new(crate::engine::extension::NoFrontend)),
            tools: vec![],
            system: String::new(),
            commands: vec![],
            resumed: false,
            profiles: vec![],
            features: vec![],
        };
        FeatureCommands.session_start(&mut setup).await;
        assert!(setup.system.is_empty() && setup.tools.is_empty());
        assert_eq!(setup.commands.len(), 3);

        setup.features = vec![feature("ssh", &["T", "U"])];
        FeatureCommands.session_start(&mut setup).await;
        assert!(
            setup
                .system
                .contains("- ssh: desc (read /r; tools T, U)\n</features>"),
            "{}",
            setup.system
        );
        assert_eq!(setup.tools[0].spec().name, REQUEST_FEATURE);
    }

    #[test]
    fn details_list_paths_and_tools() {
        let mut f = feature("ssh", &["T"]);
        f.read_write = vec!["/w".into(), "/x".into()];
        assert_eq!(
            f.details(),
            "desc\n\nRead:\n- `/r`\n\nRead-write:\n- `/w`\n- `/x`\n\nTools:\n- `T`"
        );
        f.description.clear();
        assert!(f.details().starts_with("Read:"));
    }

    #[test]
    fn gated_tools_need_an_active_feature() {
        let f = |id: &str, tools: &[&str]| Feature {
            id: FeatureId::new(id),
            description: String::new(),
            enabled: false,
            read: vec![],
            read_write: vec![],
            tools: tools.iter().map(|t| ToolName::new(*t)).collect(),
            instructions: None,
            mcps: BTreeMap::new(),
            skills: vec![],
        };
        let features = [f("a", &["T"]), f("b", &["T", "U"]), f("m", &["mcp__x__*"])];
        let (t, u, free) = (ToolName::new("T"), ToolName::new("U"), ToolName::new("V"));
        let mcp = ToolName::new("mcp__x__get");
        assert!(!unlocks(&features, &[], &mcp));
        assert!(unlocks(&features, &[FeatureId::new("m")], &mcp));
        assert!(unlocks(&features, &[], &ToolName::new("mcp__y__get")));
        assert!(unlocks(&features, &[], &free));
        assert!(!unlocks(&features, &[], &t));
        assert!(unlocks(&features, &[FeatureId::new("a")], &t));
        assert!(!unlocks(&features, &[FeatureId::new("a")], &u));
        assert!(unlocks(&features, &[FeatureId::new("b")], &u));
    }
}
