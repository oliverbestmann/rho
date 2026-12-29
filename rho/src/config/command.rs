//! `rho config`: show and change `config.d` (ADR 0091).

use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use serde_json::Value;

use super::edit::{Change, Files, diff, format_path, get, leaves, mask, parse_path};

#[derive(Subcommand)]
pub enum ConfigCommand {
    /// Print the merged config, or the value at PATH; secrets are masked
    Show {
        /// Keys joined with dots, a key with dots in quotes:
        /// features.ssh.paths.'"~/.ssh"'
        path: Option<String>,
        /// Each value on its own line, with the file it comes from
        #[arg(long)]
        origin: bool,
    },
    /// Set the value at PATH (JSON; text that is no JSON is a string)
    Set { path: String, value: String },
    /// Remove the value at PATH from every file that sets it
    Remove { path: String },
    /// Edit the merged config, or the value at PATH, in $VISUAL or $EDITOR
    Edit { path: Option<String> },
    /// Check the config
    Check,
}

/// Runs `command` on the `config.d` of `config_dir`; returns what to print.
pub fn run(config_dir: &Path, command: ConfigCommand) -> Result<String> {
    let mut files = Files::load(config_dir)?;
    match command {
        ConfigCommand::Show { path, origin } => {
            let path = parse_path(path.as_deref().unwrap_or_default())?;
            // Before the path: a value alone has no key that names a secret.
            let mut merged = files.merged();
            mask(&mut merged);
            let value = get(&merged, &path)
                .with_context(|| format!("{} is not set", format_path(&path)))?;
            if !origin {
                return Ok(serde_json::to_string_pretty(value)?);
            }
            let mut found = vec![];
            leaves(value, &mut path.clone(), &mut found);
            let lines: Vec<String> = (found.iter())
                .map(|(path, value)| {
                    let file = files.origin(path).and_then(Path::file_name);
                    let file = file.map_or("-".into(), |f| f.to_string_lossy());
                    format!("{} = {value}  # {file}", format_path(path))
                })
                .collect();
            Ok(lines.join("\n"))
        }
        ConfigCommand::Set { path, value } => {
            let path = parse_path(&path)?;
            let value = serde_json::from_str(&value).unwrap_or(Value::String(value));
            let file = files.set(&path, value)?;
            files.save()?;
            Ok(format!(
                "Set {} in {}. {}",
                format_path(&path),
                file.display(),
                applies(&[&path])
            ))
        }
        ConfigCommand::Remove { path } => {
            let path = parse_path(&path)?;
            let changed = files.remove(&path)?;
            files.save()?;
            let changed: Vec<_> = changed.iter().map(|f| f.display().to_string()).collect();
            Ok(format!(
                "Removed {} from {}. {}",
                format_path(&path),
                changed.join(", "),
                applies(&[&path])
            ))
        }
        ConfigCommand::Edit { path } => {
            let path = parse_path(path.as_deref().unwrap_or_default())?;
            let merged = files.merged();
            let old = get(&merged, &path)
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            let new = edit(&old)?;
            let mut changes = vec![];
            diff(&old, &new, &mut path.clone(), &mut changes);
            if changes.is_empty() {
                return Ok("No changes.".into());
            }
            let mut lines = vec![];
            for change in &changes {
                lines.push(match change {
                    Change::Set(path, value) => {
                        let file = files.set(path, value.clone())?;
                        format!("Set {} in {}.", format_path(path), file.display())
                    }
                    Change::Remove(path) => {
                        let changed = files.remove(path)?;
                        let changed: Vec<_> =
                            changed.iter().map(|f| f.display().to_string()).collect();
                        format!("Removed {} from {}.", format_path(path), changed.join(", "))
                    }
                });
            }
            files.save()?;
            let paths: Vec<&Vec<String>> = (changes.iter())
                .map(|c| match c {
                    Change::Set(path, _) | Change::Remove(path) => path,
                })
                .collect();
            lines.push(applies(&paths));
            Ok(lines.join("\n"))
        }
        ConfigCommand::Check => {
            let merged = files.merged();
            super::check_keys(&merged)?;
            super::validate(&merged, config_dir)?;
            Ok(format!(
                "{} is valid.",
                config_dir.join(super::DIR).display()
            ))
        }
    }
}

/// When the changes at `paths` apply.
fn applies(paths: &[&Vec<String>]) -> String {
    let restart = |p: &&Vec<String>| {
        p.first()
            .is_none_or(|k| super::RESTART.contains(&k.as_str()))
    };
    if paths.iter().any(restart) {
        "It applies after a restart of rho.".into()
    } else {
        "Sessions use it from their next turn.".into()
    }
}

/// `value` after the user edited it in their editor.
fn edit(value: &Value) -> Result<Value> {
    let file = tempfile_path();
    std::fs::write(&file, serde_json::to_string_pretty(value)? + "\n")?;
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "vi".into());
    let status = std::process::Command::new("sh")
        .args(["-c", &format!("{editor} \"$1\""), "sh"])
        .arg(&file)
        .status();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    if !status.context("starting the editor")?.success() {
        bail!("the editor failed; nothing changed");
    }
    serde_json::from_str(&text?).context("the edited text is no JSON; nothing changed")
}

/// A new file in the temp dir, only for its owner: it holds secrets.
fn tempfile_path() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("rho-config-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_masked_when_shown_alone() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(crate::config::DIR);
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("10-a.json"), r#"{"api": {"token": "abc"}}"#).unwrap();
        for path in [None, Some("api"), Some("api.token")] {
            let path = path.map(String::from);
            let origin = false;
            let shown = run(dir.path(), ConfigCommand::Show { path, origin }).unwrap();
            assert!(shown.contains("***") && !shown.contains("abc"), "{shown}");
        }
    }

    #[test]
    fn accounts_config_requires_restart_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(crate::config::DIR)).unwrap();
        let out = run(
            dir.path(),
            ConfigCommand::Set {
                path: "accounts.work.provider".into(),
                value: "anthropic".into(),
            },
        )
        .unwrap();
        assert!(out.contains("restart"), "{out}");
        assert!(run(dir.path(), ConfigCommand::Check).is_ok());

        let bad = run(
            dir.path(),
            ConfigCommand::Set {
                path: "remotes.work.url".into(),
                value: "http://h/v1".into(),
            },
        );
        assert!(
            bad.unwrap_err()
                .to_string()
                .contains("collides with an account")
        );
    }
}
