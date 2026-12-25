//! Features: named bundles of sandbox access, tools, MCP servers and skills
//! (ADR 0090). They are the only home of MCP servers and skills.
//!
//! Whether a feature is on is decided, in this order, by the session's
//! choice (`/feature:on ssh`, `/feature:off ssh`), the project's entry
//! (`/feature:on --project ssh`), the config's `enabled` rule, else it is
//! off. `/feature:reset` removes a choice.
//!
//! A tool listed by any feature is hidden until one of its features is on.
//! Features come from `"features"` in the config (`config.d`), the built-in
//! `agent-skills`, and from extensions (`SessionSetup::features`).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::extension::{
    CommandName, ConfigSetup, Context, Extension, SessionSetup, SlashCommand, ToolOutput,
};
use crate::engine::sandbox::{Access, Policy};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{ToolName, ToolSpec};

pub const REQUEST_FEATURE: ToolName = ToolName::from_static("RequestFeature");

crate::id_type! {
    /// A `Feature`'s id, e.g. `ssh`; what the user types after `/feature:on`.
    pub FeatureId
}

#[derive(Clone, Debug, PartialEq)]
pub struct Feature {
    pub id: FeatureId,
    pub description: String,
    /// The config's rule: on when nothing else decides.
    pub enabled: Enabled,
    /// `false`: never on in sessions of the API.
    pub api: bool,
    pub read: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
    /// Hidden from the model unless a feature listing them is on. A
    /// trailing `*` matches every tool name with that prefix.
    pub tools: Vec<ToolName>,
    /// Told to the model when the feature is turned on.
    pub instructions: Option<String>,
    /// MCP servers loaded while the feature is on, as in Claude's
    /// `mcpServers`. Names are unique across features.
    pub mcps: BTreeMap<String, Value>,
    /// Skill directories, usable while the feature is on.
    pub skills: Vec<PathBuf>,
}

impl Default for Feature {
    fn default() -> Self {
        Self {
            id: FeatureId::new(""),
            description: String::new(),
            enabled: Enabled::Off,
            api: true,
            read: vec![],
            read_write: vec![],
            tools: vec![],
            instructions: None,
            mcps: BTreeMap::new(),
            skills: vec![],
        }
    }
}

/// The config's `enabled`: `true`, `false` or `{ "dirs": [...] }`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Enabled {
    #[default]
    Off,
    On,
    /// In sessions whose cwd is one of these directories or below.
    Dirs(Vec<PathBuf>),
}

impl Enabled {
    /// Why the rule turns the feature on in `cwd`; `None` if it does not.
    pub fn on_in(&self, cwd: &Path) -> Option<Reason> {
        match self {
            Enabled::Off => None,
            Enabled::On => Some(Reason::Default),
            Enabled::Dirs(dirs) => (dirs.iter())
                .find(|d| cwd.starts_with(d))
                .map(|d| Reason::Dir(d.clone())),
        }
    }
}

/// What decided whether a feature is on.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// The session's choice.
    Session,
    /// The entry of this project.
    Project(String),
    /// The config's `dirs` rule matched this directory.
    Dir(PathBuf),
    /// `enabled: true`, or nothing turned it on.
    Default,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Session => write!(f, "you"),
            Reason::Project(p) => write!(f, "project {p}"),
            Reason::Dir(d) => write!(f, "dir {}", d.display()),
            Reason::Default => write!(f, "default"),
        }
    }
}

/// Whether `f` is on and why: the session's `choice`, else the `project`
/// entry (project name, on), else the rule for `cwd`, else off.
pub(crate) fn decide(
    f: &Feature,
    choice: Option<bool>,
    project: Option<(&str, bool)>,
    cwd: &Path,
) -> (bool, Reason) {
    if let Some(on) = choice {
        return (on, Reason::Session);
    }
    if let Some((name, on)) = project {
        return (on, Reason::Project(name.into()));
    }
    match f.enabled.on_in(cwd) {
        Some(reason) => (true, reason),
        None => (false, Reason::Default),
    }
}

/// The key of the session's choices in `Context::stored`: on or off by id.
pub(crate) const CHOICES: &str = "features";

/// The config key: features by id. Paths are absolute or start with `~/`.
///
/// ```json
/// { "features": {
///     "ssh": { "description": "SSH keys", "paths": { "~/.ssh": "read" } },
///     "work": { "enabled": { "dirs": ["~/work"] }, "api": false,
///               "mcps": { "jira": { "url": "https://..." } }, "skills": ["~/team/skills"] } } }
/// ```
pub const KEY: &str = "features";

/// The built-in feature with the skills shared with other agents; a config
/// feature with this id replaces it.
pub const AGENT_SKILLS: &str = "agent-skills";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFeature {
    #[serde(default)]
    description: String,
    #[serde(default)]
    enabled: RawEnabled,
    #[serde(default = "yes")]
    api: bool,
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

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawEnabled {
    Bool(bool),
    Dirs(RawDirs),
}

impl Default for RawEnabled {
    fn default() -> Self {
        RawEnabled::Bool(false)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDirs {
    dirs: Vec<PathBuf>,
}

/// The features in the merged `config`; none without the key.
pub fn load(config: &Value) -> Result<Vec<Feature>> {
    let raw: BTreeMap<FeatureId, RawFeature> = crate::config::section(config, KEY)?;
    let at = |id: &FeatureId| format!("{}: {KEY}: {id}", crate::config::DIR);
    let features = raw
        .into_iter()
        .map(|(id, mut f)| {
            if id.as_str().is_empty() || id.as_str().contains(char::is_whitespace) {
                bail!("{}: invalid feature id", at(&id));
            }
            let (read, read_write) =
                crate::engine::sandbox::split(f.paths).with_context(|| at(&id))?;
            crate::engine::sandbox::expand(f.skills.iter_mut()).with_context(|| at(&id))?;
            let enabled = match f.enabled {
                RawEnabled::Bool(true) => Enabled::On,
                RawEnabled::Bool(false) => Enabled::Off,
                RawEnabled::Dirs(mut d) => {
                    crate::engine::sandbox::expand(d.dirs.iter_mut()).with_context(|| at(&id))?;
                    Enabled::Dirs(d.dirs)
                }
            };
            Ok(Feature {
                id,
                description: f.description,
                enabled,
                api: f.api,
                read,
                read_write,
                tools: f.tools,
                instructions: f.instructions,
                mcps: f.mcps,
                skills: f.skills,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut servers: BTreeMap<&str, &FeatureId> = BTreeMap::new();
    for f in &features {
        for name in f.mcps.keys() {
            if let Some(other) = servers.insert(name, &f.id) {
                bail!(
                    "{}: MCP server {name} is also in feature {other}; names must be unique",
                    at(&f.id)
                );
            }
        }
    }
    Ok(features)
}

/// `load`, plus the built-in `agent-skills` first unless the config has a
/// feature with that id: on, with the skills in `<config_dir>/skills` and
/// `~/.agents/skills`.
pub fn with_builtin(config: &Value, config_dir: &Path) -> Result<Vec<Feature>> {
    let mut features = load(config)?;
    if !features.iter().any(|f| f.id.as_str() == AGENT_SKILLS) {
        let mut skills = vec![config_dir.join("skills")];
        if let Some(home) = std::env::var_os("HOME") {
            skills.push(PathBuf::from(home).join(".agents/skills"));
        }
        let builtin = Feature {
            id: FeatureId::new(AGENT_SKILLS),
            description: "Skills shared with other agents".into(),
            enabled: Enabled::On,
            skills,
            ..Feature::default()
        };
        features.insert(0, builtin);
    }
    Ok(features)
}

/// Loads the entries of the session's project into `ctx`, or clears them
/// without a project. A failing store leaves them as they were.
pub(crate) async fn load_project_features(ctx: &Context) {
    let entries = match (ctx.project(), ctx.store()) {
        (Some(project), Some(store)) => match store.project_features(&project).await {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("rho: features of project {project}: {e:#}");
                return;
            }
        },
        _ => BTreeMap::new(),
    };
    ctx.set_project_features(entries);
}

/// Restores a resumed session's choices. Sessions saved before ADR 0090
/// have none: the features that were on (`was_on`) count as turned on.
pub(crate) async fn restore(ctx: &Context, was_on: &[FeatureId]) {
    if ctx.stored::<Value>(CHOICES).is_none() {
        ctx.set_stored(CHOICES, serde_json::Map::new());
        for f in was_on {
            let _ = ctx.set_feature(f, true);
        }
    }
    load_project_features(ctx).await;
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
    pub(crate) fn turned_on(&self, sandboxed: bool, read_only: bool) -> String {
        let mut text = format!("The {} feature is on", self.id);
        if !self.description.is_empty() {
            text += &format!(" ({})", self.description);
        }
        if sandboxed && !self.read.is_empty() {
            text += &format!("; the sandbox allows reading {}", paths(&self.read));
        }
        if sandboxed && !self.read_write.is_empty() {
            let access = if read_only {
                "reading (writing outside the read-only profile)"
            } else {
                "writing"
            };
            text += &format!("; the sandbox allows {access} {}", paths(&self.read_write));
        }
        text + "."
    }

    /// Markdown for the confirmation: the description, then a list per
    /// access kind, the tools, MCP servers and skill directories.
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
        let each = |paths: &[PathBuf]| paths.iter().map(|p| p.display().to_string()).collect();
        list("Read", each(&self.read));
        list("Read-write", each(&self.read_write));
        list(
            "Tools",
            self.tools.iter().map(ToString::to_string).collect(),
        );
        list("MCP servers", self.mcps.keys().cloned().collect());
        list("Skills", each(&self.skills));
        text.trim_start().to_string()
    }

    /// The parts after the description: access, tools, MCP servers, skills.
    fn parts(&self) -> Vec<String> {
        let mut parts = vec![];
        for (what, list) in [
            ("read", &self.read),
            ("read-write", &self.read_write),
            ("skills in", &self.skills),
        ] {
            if !list.is_empty() {
                parts.push(format!("{what} {}", paths(list)));
            }
        }
        if !self.tools.is_empty() {
            let tools: Vec<_> = self.tools.iter().map(ToolName::as_str).collect();
            parts.push(format!("tools {}", tools.join(", ")));
        }
        if !self.mcps.is_empty() {
            let names: Vec<_> = self.mcps.keys().map(String::as_str).collect();
            parts.push(format!("MCP servers {}", names.join(", ")));
        }
        parts
    }

    /// One line for the system prompt's list.
    fn listed(&self) -> String {
        let mut line = format!("- {}", self.id);
        if !self.description.is_empty() {
            line += &format!(": {}", self.description);
        }
        let parts = self.parts();
        if !parts.is_empty() {
            line += &format!(" ({})", parts.join("; "));
        }
        line
    }
}

fn paths(paths: &[PathBuf]) -> String {
    let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
    paths.join(", ")
}

/// Whether `tool` may be called with the `active` features on: either no
/// feature gates it, or an active one lists it.
pub(crate) fn unlocks(features: &[Feature], active: &[FeatureId], tool: &ToolName) -> bool {
    let mut gating = features.iter().filter(|f| f.lists(tool)).peekable();
    gating.peek().is_none() || gating.any(|f| active.contains(&f.id))
}

/// `/features`, `/feature:on`, `/feature:off` and `/feature:reset` for the
/// user; the list of features in the system prompt and the
/// `RequestFeature` tool for the model. Register it after extensions that
/// add features, so they are listed.
pub struct FeatureCommands;

const FEATURES: CommandName = CommandName::from_static("features");
const ON: CommandName = CommandName::from_static("feature:on");
const OFF: CommandName = CommandName::from_static("feature:off");
const RESET: CommandName = CommandName::from_static("feature:reset");

impl Extension for FeatureCommands {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.commands.push(SlashCommand {
            name: FEATURES,
            description: "List the features, whether they are on and why".into(),
            hint: None,
        });
        for (name, what) in [
            (ON, "Turn on features"),
            (OFF, "Turn off features"),
            (RESET, "Let the project and config decide again on features"),
        ] {
            session.commands.push(SlashCommand {
                name,
                description: format!("{what}, for this session or with --project for the project"),
                hint: Some("[--project] feature ...".into()),
            });
        }
        // Also without features: the config can add some later.
        session.tools.push(Arc::new(RequestFeature));
    }

    async fn configure(&self, setup: &mut ConfigSetup) {
        if setup.features.is_empty() {
            return;
        }
        // Only the definitions: they change only with the config, so the
        // prompt cache holds. Which are on is told in the history.
        let lines: Vec<_> = setup.features.iter().map(Feature::listed).collect();
        setup.system += &format!(
            "\n\n<features>\nFeatures add sandbox access, tools, MCP servers and skills. The user \
             turns them on and off; you are told when that happens. If the task needs one that is \
             off, ask for it with {REQUEST_FEATURE}.\n{}\n</features>",
            lines.join("\n")
        );
    }

    async fn command(&self, ctx: &Context, name: &CommandName, args: &str) -> Option<String> {
        let choice = if *name == FEATURES {
            load_project_features(ctx).await;
            return Some(list(ctx));
        } else if *name == ON {
            Some(true)
        } else if *name == OFF {
            Some(false)
        } else if *name == RESET {
            None
        } else {
            return None;
        };
        Some(
            change(ctx, choice, args)
                .await
                .unwrap_or_else(|e| format!("{e:#}")),
        )
    }
}

/// `/feature:on|off|reset [--project] id...`: sets or removes the choice of
/// the session or the project, then tells each feature's state.
async fn change(ctx: &Context, choice: Option<bool>, args: &str) -> Result<String> {
    let mut project = false;
    let mut ids = vec![];
    for word in args.split_whitespace() {
        match word {
            "--project" => project = true,
            id => ids.push(FeatureId::new(id)),
        }
    }
    if ids.is_empty() {
        return Ok(list(ctx));
    }
    let features = ctx.features();
    if let Some(id) = ids.iter().find(|id| !features.iter().any(|f| f.id == **id)) {
        bail!("unknown feature {id}");
    }
    if project {
        let name =
            (ctx.project()).context("This session is in no project; join one with /project.")?;
        let store = ctx.store().context("This session is not saved.")?;
        for id in &ids {
            store.set_project_feature(&name, id, choice).await?;
        }
        load_project_features(ctx).await;
    } else {
        for id in &ids {
            ctx.choose_feature(id, choice)?;
        }
    }
    let lines: Vec<_> = (ids.iter())
        .filter_map(|id| {
            let (on, reason) = ctx.feature_state(id)?;
            Some(format!(
                "{id} is {} ({reason}).",
                if on { "on" } else { "off" }
            ))
        })
        .collect();
    Ok(lines.join("\n"))
}

fn list(ctx: &Context) -> String {
    let features = ctx.features();
    if features.is_empty() {
        return format!(
            "No features defined; add them to \"{KEY}\" in {}.",
            crate::config::DIR
        );
    }
    let mut lines = vec![];
    for f in &features {
        let Some((on, reason)) = ctx.feature_state(&f.id) else {
            continue;
        };
        let state = if on { "on" } else { "off" };
        let mut line = format!("- `{}` {state} ({reason})", f.id);
        if !f.description.is_empty() {
            line += &format!(": {}", f.description);
        }
        lines.push(line);
        lines.extend(f.parts().into_iter().map(|p| format!("  - {p}")));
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

/// Lets the model ask the user to turn on a feature, for the session or
/// its project.
pub struct RequestFeature;

impl Tool for RequestFeature {
    /// It only asks; the grant follows the answer.
    fn repeatable(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: REQUEST_FEATURE,
            description: "Ask the user to turn on a feature from <features>.".into(),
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
        let project = ctx.project().filter(|_| ctx.store().is_some());
        let mut answers = vec!["This session".to_string()];
        answers.extend(project.iter().map(|p| format!("Project {p}")));
        let answers: Vec<_> = answers.iter().map(String::as_str).collect();
        match (ctx.choose(None, &title, &answers, "Reject").await, &project) {
            (None, _) => bail!("the user did not turn on the {} feature", feature.id),
            (Some(0), _) | (Some(_), None) => {
                ctx.set_feature(&feature.id, true)?;
            }
            (Some(_), Some(p)) => {
                let store = ctx.store().context("the session is not saved")?;
                store
                    .set_project_feature(p, &feature.id, Some(true))
                    .await?;
                // The project decides from now on, also over an earlier "off".
                ctx.choose_feature(&feature.id, None)?;
                load_project_features(ctx).await;
            }
        }
        Ok(format!("The {} feature is on.", feature.id).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn load_validates_and_expands() {
        assert!(load(&json!({})).unwrap().is_empty());
        let features = load(&json!({KEY: {
            "ssh": {"paths": {"~/.ssh": "read", "/w": "readwrite"}, "tools": ["X"],
                "mcps": {"m": {"url": "u"}}, "skills": ["~/s"]},
            "web": {"enabled": {"dirs": ["~/w"]}, "api": false},
            "on": {"enabled": true},
        }}))
        .unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let [on, ssh, web] = &features[..] else {
            panic!("{features:?}");
        };
        assert_eq!(ssh.id, FeatureId::new("ssh"));
        assert_eq!(ssh.read, [home.join(".ssh")]);
        assert_eq!(ssh.mcps["m"]["url"], "u");
        assert_eq!(ssh.skills, [home.join("s")]);
        assert_eq!(ssh.read_write, [PathBuf::from("/w")]);
        assert_eq!((&ssh.enabled, ssh.api), (&Enabled::Off, true));
        assert_eq!(on.enabled, Enabled::On);
        assert_eq!(web.enabled, Enabled::Dirs(vec![home.join("w")]));
        assert!(!web.api);

        for bad in [
            json!({"a b": {}}),
            json!({"a": {"paths": {"rel": "read"}}}),
            json!({"a": {"read": ["/x"]}}),
            json!({"a": {"nope": 1}}),
            json!({"a": {"skills": ["rel"]}}),
            json!({"a": {"enabled": {"dirs": ["rel"]}}}),
            json!({"a": {"enabled": {"dir": ["/x"]}}}),
            json!({"a": {"mcps": {"m": {}}}, "b": {"mcps": {"m": {}}}}),
        ] {
            assert!(load(&json!({KEY: bad})).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_builtin_feature_can_be_replaced() {
        let features = with_builtin(&json!({}), Path::new("/c")).unwrap();
        assert_eq!(features[0].id.as_str(), AGENT_SKILLS);
        assert_eq!(features[0].skills[0], PathBuf::from("/c/skills"));
        assert_eq!(features[0].enabled, Enabled::On);
        let own = json!({KEY: {AGENT_SKILLS: {"skills": ["/s"]}}});
        let features = with_builtin(&own, Path::new("/c")).unwrap();
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].skills, [PathBuf::from("/s")]);
    }

    #[test]
    fn the_session_wins_over_the_project_over_the_rule() {
        let f = Feature {
            enabled: Enabled::Dirs(vec!["/w".into()]),
            ..Feature::default()
        };
        let cwd = Path::new("/w/rho");
        assert_eq!(
            decide(&f, None, None, cwd),
            (true, Reason::Dir("/w".into()))
        );
        assert!(!decide(&f, None, None, Path::new("/wx")).0);
        let p = Reason::Project("p".into());
        assert_eq!(decide(&f, None, Some(("p", false)), cwd), (false, p));
        let session = decide(&f, Some(true), Some(("p", false)), Path::new("/x"));
        assert_eq!(session, (true, Reason::Session));
        assert_eq!(Reason::Dir("/w".into()).to_string(), "dir /w");
    }

    fn feature(id: &str, tools: &[&str]) -> Feature {
        Feature {
            id: FeatureId::new(id),
            description: "desc".into(),
            read: vec!["/r".into()],
            tools: tools.iter().map(|t| ToolName::new(*t)).collect(),
            ..Feature::default()
        }
    }

    /// Picks the last answer of every question.
    struct Last;

    impl crate::engine::extension::Frontend for Last {
        fn event(&self, _event: crate::engine::agent::AgentEvent<'_>) {}
        fn choose<'a>(
            &'a self,
            _id: Option<&'a crate::provider::ToolCallId>,
            _title: &'a str,
            allow: &'a [&'a str],
            _reject: &'a str,
        ) -> crate::engine::extension::BoxFuture<'a, Option<usize>> {
            Box::pin(async move { Some(allow.len() - 1) })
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
        let ask = |id: &str| json!({"feature": id, "reason": "push"});
        let denied = ctx(Arc::new(crate::engine::extension::NoFrontend));
        assert!(RequestFeature.run(ask("ssh"), &denied).await.is_err());
        assert!(denied.active_features().is_empty());

        let ctx = ctx(Arc::new(Last));
        let err = RequestFeature.run(ask("nope"), &ctx).await.unwrap_err();
        assert!(err.to_string().contains("unknown feature nope"));
        RequestFeature.run(ask("ssh"), &ctx).await.unwrap();
        assert_eq!(ctx.active_features(), [FeatureId::new("ssh")]);
        assert_eq!(
            list(&ctx),
            "- `ssh` on (you): desc\n  - read /r\n  - tools T"
        );
        let again = RequestFeature.run(ask("ssh"), &ctx).await.unwrap();
        assert!(again.output.contains("already on"));
    }

    #[tokio::test]
    async fn request_feature_can_turn_it_on_for_the_project() {
        let ctx = ctx(Arc::new(Last));
        ctx.set_store(crate::store::Store::memory().unwrap());
        ctx.set_project(Some("p".into()));
        let ask = json!({"feature": "ssh", "reason": "push"});
        RequestFeature.run(ask, &ctx).await.unwrap();
        let on = Some((true, Reason::Project("p".into())));
        assert_eq!(ctx.feature_state(&FeatureId::new("ssh")), on);
    }

    #[tokio::test]
    async fn commands_set_and_reset_choices() {
        let ctx = ctx(Arc::new(crate::engine::extension::NoFrontend));
        let run = async |name: CommandName, args: &str| {
            FeatureCommands.command(&ctx, &name, args).await.unwrap()
        };
        assert_eq!(run(ON, "ssh").await, "ssh is on (you).");
        assert_eq!(run(RESET, "ssh").await, "ssh is off (default).");
        assert_eq!(run(OFF, "nope").await, "unknown feature nope");
        let err = run(ON, "--project ssh").await;
        assert!(err.contains("join one with /project"), "{err}");

        ctx.set_store(crate::store::Store::memory().unwrap());
        ctx.set_project(Some("p".into()));
        assert_eq!(run(ON, "--project ssh").await, "ssh is on (project p).");
        assert_eq!(run(OFF, "ssh").await, "ssh is off (you).");
        assert_eq!(run(RESET, "ssh").await, "ssh is on (project p).");
        assert!(
            run(FEATURES, "")
                .await
                .starts_with("- `ssh` on (project p)")
        );
        assert_eq!(ctx.active_features(), [FeatureId::new("ssh")]);
    }

    #[tokio::test]
    async fn features_are_listed_in_the_prompt_with_the_tool() {
        let ctx = ctx(Arc::new(crate::engine::extension::NoFrontend));
        let mut setup = SessionSetup {
            ctx: ctx.clone(),
            tools: vec![],
            system: String::new(),
            commands: vec![],
            resumed: false,
        };
        FeatureCommands.session_start(&mut setup).await;
        assert!(setup.system.is_empty());
        assert_eq!(setup.tools[0].spec().name, REQUEST_FEATURE);
        assert_eq!(setup.commands.len(), 4);

        let mut config = ConfigSetup {
            ctx,
            config: None,
            profiles: vec![],
            features: vec![],
            system: String::new(),
        };
        FeatureCommands.configure(&mut config).await;
        assert!(config.system.is_empty());
        let mut f = feature("ssh", &["T", "U"]);
        f.mcps.insert("jira".into(), json!({}));
        config.features = vec![f];
        FeatureCommands.configure(&mut config).await;
        assert!(
            config
                .system
                .contains("- ssh: desc (read /r; tools T, U; MCP servers jira)\n</features>"),
            "{}",
            config.system
        );
    }

    #[test]
    fn details_list_paths_and_tools() {
        let mut f = feature("ssh", &["T"]);
        f.read_write = vec!["/w".into(), "/x".into()];
        f.skills = vec!["/s".into()];
        assert_eq!(
            f.details(),
            "desc\n\nRead:\n- `/r`\n\nRead-write:\n- `/w`\n- `/x`\n\nTools:\n- `T`\n\nSkills:\n- `/s`"
        );
        f.description.clear();
        assert!(f.details().starts_with("Read:"));
    }

    #[test]
    fn gated_tools_need_an_active_feature() {
        let f = |id: &str, tools: &[&str]| Feature {
            id: FeatureId::new(id),
            tools: tools.iter().map(|t| ToolName::new(*t)).collect(),
            ..Feature::default()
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
