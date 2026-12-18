//! `Skills`: [Agent Skills](https://agentskills.io) from the `skills` dirs
//! of features (ADR 0090), loaded once at startup (pi's model). The
//! built-in feature `agent-skills` has `skills` in rho's config dir and
//! `~/.agents/skills`.
//!
//! The system prompt lists each skill's name and description. The model
//! loads a skill with `ReadSkill`, which reads the skill's files without
//! sandbox access. `/skill:<name> args` grants read access to the skill dir
//! and starts a run with the skill's SKILL.md (unless it is already in the
//! context) and the args. See ADR 0036.
//!
//! The skill dirs are scanned again whenever a session is configured
//! (ADR 0091): `ReadSkill` and the lists follow the config from the next
//! turn on, the `/skill:` commands are those of the latest scan when the
//! session starts.
//!
//! The system prompt lists the skills of the features the config turns on
//! for the session's cwd. The skills of the other features are listed in
//! their feature's instructions, so the model learns of them when the
//! feature is turned on (ADR 0087). A skill works only while its feature
//! is on.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::engine::extension::{
    CommandName, ConfigSetup, Context, Extension, NoteType, SessionSetup, SlashCommand, ToolOutput,
};
use crate::engine::feature::{Feature, FeatureId};
use crate::engine::sandbox::Access;
use crate::engine::tools::{REQUEST_ACCESS, Tool, input_schema, parse, truncate};
use crate::provider::{Content, Request, ToolName, ToolSpec};
use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

const SKILL_FILE: &str = "SKILL.md";
const COMMAND_PREFIX: &str = "skill:";
/// Starts every SKILL.md the model gets, see `Skill::block`.
const MARKER: &str = "<skill name=\"";
pub(crate) const READ_SKILL: ToolName = ToolName::from_static("ReadSkill");

#[derive(Clone, Debug, PartialEq)]
struct Skill {
    name: String,
    description: String,
    /// Canonical.
    dir: PathBuf,
    /// `disable-model-invocation`: not listed in the system prompt, only
    /// usable with `/skill:<name>`.
    hidden: bool,
    /// The feature whose `skills` dir it is in; usable only while it is on.
    feature: FeatureId,
}

impl Skill {
    fn listed(&self) -> String {
        format!(
            "<skill><name>{}</name><description>{}</description></skill>",
            self.name,
            escape(&self.description)
        )
    }

    /// Why it cannot be used now: its feature is off.
    fn locked(&self, ctx: &Context) -> Option<String> {
        let f = &self.feature;
        (!ctx.active_features().contains(f)).then(|| {
            format!(
                "the skill {} needs the {f} feature, which is off",
                self.name
            )
        })
    }

    /// SKILL.md without its frontmatter, wrapped so `before_request` can
    /// tell it is in the context.
    fn block(&self) -> Result<String> {
        let text = std::fs::read_to_string(self.dir.join(SKILL_FILE))?;
        let body = split_frontmatter(&text).map_or(text.as_str(), |(_, body)| body);
        Ok(format!(
            "{MARKER}{}\" dir=\"{}\">\n{}\n</skill>",
            self.name,
            self.dir.display(),
            body.trim()
        ))
    }
}

#[derive(Deserialize)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "disable-model-invocation", default)]
    disable_model_invocation: bool,
}

/// In the session's `Context::state`.
#[derive(Default)]
struct SessionState {
    /// Skills whose SKILL.md was in the latest request.
    in_context: HashSet<String>,
    /// The skills of the session's features, from `configure`.
    skills: Arc<Vec<Skill>>,
}

/// The session's skills.
fn session_skills(ctx: &Context) -> Arc<Vec<Skill>> {
    ctx.state::<Mutex<SessionState>>()
        .lock()
        .unwrap()
        .skills
        .clone()
}

/// What a scan of the features' skill dirs found.
#[derive(Default)]
struct Scan {
    /// The skill dirs scanned, with their features.
    dirs: Vec<(FeatureId, PathBuf)>,
    skills: Vec<Skill>,
    problems: Vec<String>,
}

/// The skill dirs of `features`, with their features.
fn skill_dirs(features: &[Feature]) -> Vec<(FeatureId, PathBuf)> {
    (features.iter())
        .flat_map(|f| f.skills.iter().map(|d| (f.id.clone(), d.clone())))
        .collect()
}

impl Scan {
    /// The skills of `features`; of two with the same name the first wins.
    fn new(features: &[Feature]) -> Self {
        let (mut skills, mut problems, mut seen) = (vec![], vec![], HashSet::new());
        let dirs = skill_dirs(features);
        for (feature, root) in &dirs {
            scan(root, feature, &mut skills, &mut problems, &mut seen);
        }
        Self {
            dirs,
            skills,
            problems,
        }
    }

    #[cfg(test)]
    fn skill(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name)
    }
}

pub struct Skills {
    /// Where the features of new sessions come from; `None` in tests.
    config_dir: Option<PathBuf>,
    /// The latest scan; new sessions get their commands from it.
    latest: Mutex<Arc<Scan>>,
}

impl Skills {
    pub fn from_config() -> Self {
        let dir = crate::config_dir();
        Self {
            config_dir: Some(dir.clone()),
            // A broken config stops rho at startup, see `cli`.
            ..Self::load(&features(&dir).unwrap_or_default())
        }
    }

    fn load(features: &[Feature]) -> Self {
        Self {
            config_dir: None,
            latest: Mutex::new(Arc::new(Scan::new(features))),
        }
    }

    fn latest(&self) -> Arc<Scan> {
        self.latest.lock().unwrap().clone()
    }

    /// The skills of `features`: the latest scan if it has the same dirs,
    /// else a new one.
    fn scan(&self, features: &[Feature]) -> Arc<Scan> {
        let mut latest = self.latest.lock().unwrap();
        if latest.dirs != skill_dirs(features) {
            *latest = Arc::new(Scan::new(features));
        }
        latest.clone()
    }

    /// What `/skill:<name> args` sends to the model.
    fn message(ctx: &Context, skill: &Skill, args: &str) -> Result<String> {
        let in_context = ctx
            .state::<Mutex<SessionState>>()
            .lock()
            .unwrap()
            .in_context
            .contains(&skill.name);
        let mut msg = format!(
            "The user invoked the skill {}. Its files are in {}; you may read them and run its scripts with Bash.",
            skill.name,
            skill.dir.display()
        );
        if in_context {
            msg += "\n\nIts SKILL.md is already in your context.";
        } else {
            msg += &format!("\n\n{}", skill.block()?);
        }
        if !args.is_empty() {
            msg += &format!("\n\nUser request: {args}");
        }
        Ok(msg)
    }
}

/// The features in the config of `config_dir`.
fn features(config_dir: &Path) -> Result<Vec<Feature>> {
    crate::config::load(config_dir)
        .and_then(|c| crate::engine::feature::with_builtin(&c, config_dir))
}

/// Adds the skills under `dir`: a dir with SKILL.md is a skill, others are
/// searched. `seen` holds canonical dirs, against symlink loops.
fn scan(
    dir: &Path,
    feature: &FeatureId,
    skills: &mut Vec<Skill>,
    problems: &mut Vec<String>,
    seen: &mut HashSet<PathBuf>,
) {
    let Ok(canonical) = dir.canonicalize() else {
        return;
    };
    if !seen.insert(canonical) {
        return;
    }
    let file = dir.join(SKILL_FILE);
    if file.is_file() {
        match load_skill(&file, feature) {
            Ok(s) if skills.iter().any(|o| o.name == s.name) => problems.push(format!(
                "{}: a skill named {} was loaded already",
                file.display(),
                s.name
            )),
            Ok(s) => skills.push(s),
            Err(e) => problems.push(format!("{}: {e:#}", file.display())),
        }
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !name.starts_with('.') && name != "node_modules" && path.is_dir() {
            scan(&path, feature, skills, problems, seen);
        }
    }
}

fn load_skill(file: &Path, feature: &FeatureId) -> Result<Skill> {
    let text = std::fs::read_to_string(file)?;
    let (front, _) = split_frontmatter(&text).context("no frontmatter")?;
    let fm: Frontmatter = serde_norway::from_str(front).context("invalid frontmatter")?;
    let description = fm
        .description
        .filter(|d| !d.trim().is_empty())
        .context("no description")?;
    let dir = file.parent().context("no parent dir")?.canonicalize()?;
    let name = match fm.name {
        Some(n) => n,
        None => dir.file_name().unwrap_or_default().to_string_lossy().into(),
    };
    // It becomes part of `/skill:<name>` and the `<skill name="..">` marker.
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("invalid name {name:?}, use letters, digits, - and _");
    }
    Ok(Skill {
        name,
        description: description.trim().into(),
        dir,
        hidden: fm.disable_model_invocation,
        feature: feature.clone(),
    })
}

/// `---\n<frontmatter>\n---\n<body>` -> `(frontmatter, body)`.
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    let after = &rest[end + 4..];
    let body = after.split_once('\n').map_or("", |(_, body)| body);
    Some((&rest[..end], body))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Extension for Skills {
    async fn session_start(&self, session: &mut SessionSetup) {
        // The features as the config has them now, so new skill dirs get
        // their commands.
        let features = self.config_dir.as_deref().map(features);
        let latest = match features {
            Some(Ok(features)) => self.scan(&features),
            // Broken: `Live` reports it and keeps the last good config.
            _ => self.latest(),
        };
        for p in &latest.problems {
            session.ctx.notify(NoteType::Info, "Skills", p, true);
        }
        for s in &latest.skills {
            session.commands.push(SlashCommand {
                name: CommandName::new(format!("{COMMAND_PREFIX}{}", s.name)),
                description: s.description.lines().next().unwrap_or_default().into(),
                hint: Some("optional request".into()),
            });
        }
        // Also without skills: the config can add some later.
        session.tools.push(Arc::new(ReadSkill));
    }

    async fn configure(&self, setup: &mut ConfigSetup) {
        let scan = self.scan(&setup.features);
        // Only the session's features: `Lock` drops some from API sessions.
        let skills: Arc<Vec<Skill>> = Arc::new(
            (scan.skills.iter())
                .filter(|s| setup.features.iter().any(|f| f.id == s.feature))
                .cloned()
                .collect(),
        );
        let state = setup.ctx.state::<Mutex<SessionState>>();
        state.lock().unwrap().skills = skills.clone();
        if skills.is_empty() {
            return;
        }
        let listed = |feature: &FeatureId| -> Vec<String> {
            (skills.iter())
                .filter(|s| !s.hidden && s.feature == *feature)
                .map(Skill::listed)
                .collect()
        };
        // The config's rules for the cwd change only with the config, so
        // neither does the system prompt on a resume.
        let cwd = setup.ctx.cwd().to_path_buf();
        let (general, told): (Vec<_>, Vec<_>) =
            (setup.features.iter_mut()).partition(|f| f.enabled.on_in(&cwd).is_some());
        let general: Vec<_> = general.iter().flat_map(|f| listed(&f.id)).collect();
        if !general.is_empty() {
            setup.system += &format!(
                "\n\n<skills>\nSkills give instructions for specific tasks. \
                When a task matches a skill's description, load it with ReadSkill before you start.\n\
                <available_skills>\n{}\n</available_skills>\n</skills>",
                general.join("\n")
            );
        }
        // Told when the feature is turned on, so the system prompt stays the same.
        for f in told {
            let own = listed(&f.id);
            if own.is_empty() {
                continue;
            }
            let text = format!(
                "Skills of the {} feature; when a task matches one, load it with ReadSkill \
                 before you start:\n<available_skills>\n{}\n</available_skills>",
                f.id,
                own.join("\n")
            );
            f.instructions = Some(match f.instructions.take() {
                Some(i) => format!("{i}\n\n{text}"),
                None => text,
            });
        }
    }

    async fn before_request(&self, ctx: &Context, request: &mut Request) {
        if session_skills(ctx).is_empty() {
            return;
        }
        // After a compaction the request holds only the new epoch, so this
        // forgets skills that were summarized away.
        let mut found = HashSet::new();
        for content in request.messages.iter().flat_map(|m| &m.content) {
            let text = match content {
                Content::Text { text } => text,
                Content::ToolResult { content, .. } => content,
                _ => continue,
            };
            for (i, _) in text.match_indices(MARKER) {
                let rest = &text[i + MARKER.len()..];
                if let Some((name, _)) = rest.split_once('"') {
                    found.insert(name.to_string());
                }
            }
        }
        ctx.state::<Mutex<SessionState>>()
            .lock()
            .unwrap()
            .in_context = found;
    }

    async fn command(&self, ctx: &Context, name: &CommandName, args: &str) -> Option<String> {
        let name = name.as_str().strip_prefix(COMMAND_PREFIX)?;
        let skills = session_skills(ctx);
        let skill = skills.iter().find(|s| s.name == name)?;
        if let Some(why) = skill.locked(ctx) {
            return Some(format!(
                "Cannot load it: {why}. Turn it on with /feature:on {}.",
                skill.feature
            ));
        }
        let msg = match Self::message(ctx, skill, args) {
            Ok(msg) => msg,
            Err(e) => return Some(format!("Could not read the skill {}: {e:#}", skill.name)),
        };
        ctx.grant(&skill.dir, Access::Read);
        ctx.send(msg, true);
        Some(format!("Skill {} loaded.", skill.name))
    }
}

#[derive(Deserialize, JsonSchema)]
struct Input {
    /// The skill's name, as in <available_skills>
    name: String,
    /// A file of the skill, relative to its dir. Default: SKILL.md
    path: Option<String>,
}

/// Reads the skills of the session's features.
struct ReadSkill;

impl Tool for ReadSkill {
    fn kind(&self) -> crate::engine::tools::ToolKind {
        crate::engine::tools::ToolKind::Read
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: READ_SKILL,
            description: "Read a skill's SKILL.md, or another file of the skill (path relative \
                to the skill dir). Needs no sandbox access."
                .into(),
            input_schema: input_schema::<Input>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: Input = parse(input)?;
        let skills = session_skills(ctx);
        let skill = skills
            .iter()
            .find(|s| s.name == i.name)
            .filter(|s| !s.hidden)
            .with_context(|| format!("unknown skill {:?}", i.name))?;
        if let Some(why) = skill.locked(ctx) {
            bail!("{why}; ask for it with RequestFeature");
        }
        let path = i.path.unwrap_or_else(|| SKILL_FILE.into());
        let file = skill
            .dir
            .join(&path)
            .canonicalize()
            .with_context(|| format!("{path} not found"))?;
        if !file.starts_with(&skill.dir) {
            bail!("{path} is not in the skill dir");
        }
        if file != skill.dir.join(SKILL_FILE) {
            let text = std::fs::read(&file).with_context(|| format!("reading {path}"))?;
            let text = String::from_utf8(text).with_context(|| format!("{path} is not text"))?;
            return Ok(truncate(text).into());
        }
        let mut out = format!(
            "{}\n\nRead the skill's other files with ReadSkill (path relative to the skill dir).",
            skill.block()?
        );
        if ctx.tool_available(&REQUEST_ACCESS) {
            out += &format!(
                " To run its scripts with Bash, ask for read access to {} with RequestAccess.",
                skill.dir.display()
            );
        }
        Ok(truncate(out).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::extension::NoFrontend;
    use crate::provider::{Message, Role, Thinking};
    use crate::store::SessionId;
    use serde_json::json;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// With the `general` feature on.
    fn ctx(dir: &Path) -> Context {
        let ctx = Context::new(
            SessionId::new("s"),
            dir,
            Arc::new(NoFrontend),
            Default::default(),
        );
        ctx.set_features(vec![general(vec![])]);
        ctx
    }

    /// Runs `configure` for `ctx` with `features`, then sets them.
    async fn configure(skills: &Skills, ctx: &Context, features: Vec<Feature>) -> ConfigSetup {
        let mut setup = ConfigSetup {
            ctx: ctx.clone(),
            config: None,
            profiles: vec![],
            features,
            system: String::new(),
        };
        skills.configure(&mut setup).await;
        ctx.set_features(setup.features.clone());
        setup
    }

    fn session(ctx: &Context) -> SessionSetup {
        SessionSetup {
            ctx: ctx.clone(),
            tools: vec![],
            system: String::new(),
            commands: vec![],
            resumed: false,
        }
    }

    /// `root` with gh-stack (nested, block description, a reference), a
    /// hidden one named by its dir, a broken one and a duplicate; and the
    /// feature with their dirs.
    fn fixture(root: &Path) -> (Skills, Vec<Feature>) {
        let a = root.join("a");
        write(
            &a.join("group/gh-stack/SKILL.md"),
            "---\nname: gh-stack\ndescription: |\n    Manages stacked PRs.\n    Use for stacks.\nmetadata:\n    author: github\n---\n# gh-stack\n\nRead references/x.md.\n",
        );
        write(&a.join("group/gh-stack/references/x.md"), "reference");
        write(
            &a.join("hidden/SKILL.md"),
            "---\ndescription: Hidden one\ndisable-model-invocation: true\n---\nbody",
        );
        write(&a.join("broken/SKILL.md"), "---\nname: broken\n---\nbody");
        write(
            &root.join("b/gh-stack/SKILL.md"),
            "---\nname: gh-stack\ndescription: other\n---\n",
        );
        let features = vec![general(vec![a, root.join("b"), root.join("missing")])];
        (Skills::load(&features), features)
    }

    /// On by the config, like `agent-skills`.
    fn general(skills: Vec<PathBuf>) -> Feature {
        Feature {
            id: FeatureId::new("general"),
            enabled: crate::engine::feature::Enabled::On,
            skills,
            ..Feature::default()
        }
    }

    fn work(root: &Path) -> Feature {
        Feature {
            id: FeatureId::new("work"),
            instructions: Some("Use Jira.".into()),
            skills: vec![root.join("team")],
            ..Feature::default()
        }
    }

    #[tokio::test]
    async fn feature_skills_are_told_and_usable_while_it_is_on() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &dir.path().join("general/a/SKILL.md"),
            "---\ndescription: General\n---\n",
        );
        write(
            &dir.path().join("team/t/SKILL.md"),
            "---\ndescription: Team\n---\nbody",
        );
        let features = vec![general(vec![dir.path().join("general")]), work(dir.path())];
        // A new skill dir in the config: found from the next configure on.
        let skills = Skills::load(&[]);
        let ctx = ctx(dir.path());
        let setup = configure(&skills, &ctx, features).await;
        assert!(setup.system.contains("<name>a</name>") && !setup.system.contains("Team"));
        assert_eq!(setup.features[0].instructions, None);
        let told = setup.features[1].instructions.as_deref().unwrap();
        assert!(
            told.starts_with("Use Jira.\n\nSkills of the work feature")
                && told.contains("<skill><name>t</name><description>Team</description></skill>"),
            "{told}"
        );

        let read = async || ReadSkill.run(json!({"name": "t"}), &ctx).await;
        let err = read().await.unwrap_err().to_string();
        assert!(err.contains("needs the work feature"), "{err}");
        let name = CommandName::new("skill:t");
        let reply = skills.command(&ctx, &name, "").await.unwrap();
        assert!(reply.ends_with("/feature:on work."), "{reply}");

        ctx.set_feature(&FeatureId::new("work"), true).unwrap();
        assert!(read().await.unwrap().output.contains("body"));
        let reply = skills.command(&ctx, &name, "").await.unwrap();
        assert_eq!(reply, "Skill t loaded.");
    }

    #[test]
    fn loads_skills() {
        let dir = tempfile::tempdir().unwrap();
        let skills = fixture(dir.path()).0.latest();
        let names: Vec<_> = skills.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["gh-stack", "hidden"]);
        let gh = skills.skill("gh-stack").unwrap();
        assert_eq!(gh.description, "Manages stacked PRs.\nUse for stacks.");
        assert!(!gh.hidden && skills.skill("hidden").unwrap().hidden);
        assert_eq!(skills.problems.len(), 2, "{:?}", skills.problems);
        assert!(skills.problems[0].contains("no description"));
        assert!(skills.problems[1].contains("loaded already"));
    }

    #[tokio::test]
    async fn adds_prompt_tool_and_commands() {
        let dir = tempfile::tempdir().unwrap();
        let (skills, features) = fixture(dir.path());
        let ctx = ctx(dir.path());
        let mut setup = session(&ctx);
        skills.session_start(&mut setup).await;
        let system = configure(&skills, &ctx, features).await.system;
        assert!(system.contains("<name>gh-stack</name>"));
        assert!(!system.contains("hidden"));
        assert_eq!(setup.tools[0].spec().name.as_str(), "ReadSkill");
        let commands: Vec<_> = setup.commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(commands, ["skill:gh-stack", "skill:hidden"]);
    }

    #[tokio::test]
    async fn reads_skill_files() {
        let dir = tempfile::tempdir().unwrap();
        let (skills, features) = fixture(dir.path());
        write(&dir.path().join("secret.md"), "secret");
        std::os::unix::fs::symlink(
            dir.path().join("secret.md"),
            dir.path().join("a/group/gh-stack/link.md"),
        )
        .unwrap();
        let ctx = ctx(dir.path());
        configure(&skills, &ctx, features).await;
        let run = async |input| ReadSkill.run(input, &ctx).await;

        let out = run(json!({"name": "gh-stack"})).await.unwrap().output;
        assert!(out.starts_with("<skill name=\"gh-stack\" dir=\""), "{out}");
        assert!(out.contains("\n# gh-stack\n") && !out.contains("metadata"));
        assert!(out.contains("RequestAccess"));
        let out = run(json!({"name": "gh-stack", "path": "references/x.md"}));
        assert_eq!(out.await.unwrap().output, "reference");
        for path in ["../../hidden/SKILL.md", "link.md"] {
            let err = run(json!({"name": "gh-stack", "path": path})).await;
            assert!(
                err.unwrap_err()
                    .to_string()
                    .contains("not in the skill dir")
            );
        }
        assert!(run(json!({"name": "nope"})).await.is_err());
        assert!(run(json!({"name": "hidden"})).await.is_err());
    }

    #[tokio::test]
    async fn command_grants_and_sends_the_skill_once_per_context() {
        let (dir, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (skills, features) = fixture(dir.path());
        let ctx = ctx(cwd.path());
        configure(&skills, &ctx, features).await;
        let latest = skills.latest();
        let gh = latest.skill("gh-stack").unwrap();
        let file = gh.dir.join(SKILL_FILE);
        let read = async || {
            let file = file.clone();
            ctx.run_sandboxed(move || std::fs::read(file).is_ok())
                .await
                .unwrap()
        };
        assert!(!read().await);

        let name = CommandName::new("skill:gh-stack");
        let reply = skills.command(&ctx, &name, "go").await;
        assert_eq!(reply.unwrap(), "Skill gh-stack loaded.");
        assert!(ctx.has_triggered());
        assert!(read().await);

        let sent = Skills::message(&ctx, gh, "split it").unwrap();
        assert!(sent.contains("<skill name=\"gh-stack\""), "{sent}");
        assert!(sent.ends_with("User request: split it"), "{sent}");

        // The model saw it: the next invocation leaves it out.
        let mut request = Request {
            model: crate::provider::ModelId::new("m"),
            system: String::new(),
            messages: vec![Message {
                role: Role::User,
                content: vec![Content::text(sent)],
            }],
            tools: vec![],
            max_tokens: 1,
            thinking: Thinking::Off,
        };
        skills.before_request(&ctx, &mut request).await;
        let sent = Skills::message(&ctx, gh, "").unwrap();
        assert!(sent.contains("already in your context") && !sent.contains(MARKER));

        let other = CommandName::new("memory");
        assert!(skills.command(&ctx, &other, "").await.is_none());
    }
}
