//! Changes `config.d` for `rho config` (ADR 0091): values by path, written
//! into the file that sets them. The whole merged config is checked before
//! anything is written. Files are written whole with two-space indents;
//! a symlinked file is replaced at its target.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value};

use super::{DIR, merge};

/// A dot-separated path into the config; a segment in double quotes may
/// contain dots: `features.ssh.paths."~/.ssh"`. Empty for the whole config.
pub fn parse_path(text: &str) -> Result<Vec<String>> {
    if text.is_empty() {
        return Ok(vec![]);
    }
    let (mut path, mut rest) = (vec![], text);
    loop {
        let segment = if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"').context("a quote is not closed")?;
            rest = &quoted[end + 1..];
            &quoted[..end]
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            let segment = &rest[..end];
            rest = &rest[end..];
            segment
        };
        if segment.is_empty() {
            bail!("{text:?}: empty key");
        }
        path.push(segment.to_string());
        match rest.strip_prefix('.') {
            Some(next) => rest = next,
            None if rest.is_empty() => return Ok(path),
            None => bail!("{text:?}: a dot must follow a quoted key"),
        }
    }
}

/// `path` as `parse_path` reads it.
pub fn format_path(path: &[String]) -> String {
    let segments: Vec<String> = path
        .iter()
        .map(|s| {
            if s.contains('.') {
                format!("\"{s}\"")
            } else {
                s.clone()
            }
        })
        .collect();
    segments.join(".")
}

/// The value at `path`.
pub fn get<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |v, key| v.as_object()?.get(key))
}

/// Sets the value at `path`, creating objects on the way.
fn put(value: &mut Value, path: &[String], new: Value) {
    let Some((last, parents)) = path.split_last() else {
        *value = new;
        return;
    };
    let mut at = value;
    for key in parents {
        let map = object(at);
        at = map.entry(key.clone()).or_insert(Value::Null);
    }
    object(at).insert(last.clone(), new);
}

/// `value` as an object; anything else is replaced by an empty one.
fn object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut().expect("an object")
}

/// Removes the key at `path`; returns whether it was there.
fn take(value: &mut Value, path: &[String]) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let parent = parents
        .iter()
        .try_fold(value, |v, key| v.as_object_mut()?.get_mut(key));
    (parent.and_then(Value::as_object_mut)).is_some_and(|m| m.shift_remove(last).is_some())
}

struct File {
    path: PathBuf,
    /// As read; `None` for a new file.
    text: Option<String>,
    value: Value,
    changed: bool,
}

/// The `config.d/*.json` files of a config dir, changed in memory until
/// `save`.
pub struct Files {
    config_dir: PathBuf,
    files: Vec<File>,
}

impl Files {
    pub fn load(config_dir: &Path) -> Result<Self> {
        let mut files = vec![];
        for path in super::files(config_dir, ".json")? {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            let value: Value = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", path.display()))?;
            if !value.is_object() {
                bail!("{}: not a JSON object", path.display());
            }
            files.push(File {
                path,
                text: Some(text),
                value,
                changed: false,
            });
        }
        Ok(Self {
            config_dir: config_dir.into(),
            files,
        })
    }

    /// The files merged in name order, as rho reads them.
    pub fn merged(&self) -> Value {
        let mut config = Value::Object(Map::new());
        for f in &self.files {
            merge(&mut config, f.value.clone());
        }
        config
    }

    /// The file the value at `path` comes from: the last one that sets it.
    pub fn origin(&self, path: &[String]) -> Option<&Path> {
        let set = |f: &&File| get(&f.value, path).is_some_and(|v| !v.is_null());
        self.files.iter().rfind(set).map(|f| f.path.as_path())
    }

    /// Sets the value at `path` in the last file that sets it, else in the
    /// last one with the longest part of the path, else in a new
    /// `50-<section>.json`. Returns that file.
    pub fn set(&mut self, path: &[String], value: Value) -> Result<PathBuf> {
        if path.is_empty() {
            bail!("give the path of a value");
        }
        if value.is_null() {
            bail!("null deletes in config.d; use `rho config remove`");
        }
        let longest = |f: &File| {
            (1..=path.len())
                .rev()
                .find(|&n| {
                    get(&f.value, &path[..n]).is_some_and(|v| n == path.len() || v.is_object())
                })
                .unwrap_or(0)
        };
        let best = (self.files.iter().enumerate())
            .map(|(i, f)| (longest(f), i))
            .max()
            .filter(|&(n, _)| n > 0);
        let i = match best {
            Some((_, i)) => i,
            None => self.file(&format!("50-{}.json", path[0])),
        };
        let file = &mut self.files[i];
        put(&mut file.value, path, value.clone());
        file.changed = true;
        let target = file.path.clone();
        // A later file can replace a parent of `path`.
        let merged = self.merged();
        let effective = get(&merged, path).is_some_and(|now| {
            let mut again = now.clone();
            merge(&mut again, value);
            again == *now
        });
        if !effective {
            bail!(
                "a file after {} replaces part of {}; change that one",
                target.display(),
                format_path(path)
            );
        }
        Ok(target)
    }

    /// Removes the value at `path` from every file that has it. Returns
    /// those files.
    pub fn remove(&mut self, path: &[String]) -> Result<Vec<PathBuf>> {
        let mut changed = vec![];
        for f in &mut self.files {
            if take(&mut f.value, path) {
                f.changed = true;
                changed.push(f.path.clone());
            }
        }
        if changed.is_empty() {
            bail!("{} is not set in {DIR}", format_path(path));
        }
        Ok(changed)
    }

    /// The index of the file `name`, added (empty) if there is none.
    fn file(&mut self, name: &str) -> usize {
        let path = self.config_dir.join(DIR).join(name);
        match self.files.binary_search_by(|f| f.path.cmp(&path)) {
            Ok(i) => i,
            Err(i) => {
                let value = Value::Object(Map::new());
                let file = File {
                    path,
                    text: None,
                    value,
                    changed: false,
                };
                self.files.insert(i, file);
                i
            }
        }
    }

    /// Checks the merged config, then writes the changed files. Fails if
    /// one of them changed on disk since `load`.
    pub fn save(&self) -> Result<()> {
        let merged = self.merged();
        super::check_keys(&merged)?;
        super::validate(&merged, &self.config_dir)?;
        let changed: Vec<&File> = self.files.iter().filter(|f| f.changed).collect();
        for f in &changed {
            let now = match std::fs::read_to_string(&f.path) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e).with_context(|| format!("reading {}", f.path.display())),
            };
            if now != f.text {
                bail!("{} changed meanwhile; try again", f.path.display());
            }
        }
        for f in changed {
            let text = serde_json::to_string_pretty(&f.value)? + "\n";
            write(&f.path, &text).with_context(|| format!("writing {}", f.path.display()))?;
        }
        Ok(())
    }
}

/// Replaces `path` (its target, if it is a symlink) with `text` through a
/// temporary file in the same dir. Keeps the permissions; a new file is
/// only for its owner, it may hold secrets.
fn write(path: &Path, text: &str) -> Result<()> {
    let target = match path.canonicalize() {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.into(),
        Err(e) => return Err(e.into()),
    };
    let name = target
        .file_name()
        .context("no file name")?
        .to_string_lossy();
    let temp = target.with_file_name(format!(".{name}.rho-tmp"));
    let mut file = std::fs::File::create(&temp)?;
    let permissions = match std::fs::metadata(&target) {
        Ok(meta) => meta.permissions(),
        Err(_) => std::os::unix::fs::PermissionsExt::from_mode(0o600),
    };
    file.set_permissions(permissions)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temp, &target)?;
    Ok(())
}

/// Masks the values of keys that name secrets (`token`, `api_key`,
/// `Authorization`, ...), except references to environment variables.
pub fn mask(value: &mut Value) {
    const SECRET: [&str; 5] = ["key", "token", "secret", "password", "authorization"];
    let Value::Object(map) = value else {
        if let Value::Array(items) = value {
            items.iter_mut().for_each(mask);
        }
        return;
    };
    for (key, v) in map {
        let key = key.to_lowercase();
        match v {
            Value::String(s) if SECRET.iter().any(|w| key.contains(w)) && !s.starts_with("${") => {
                *s = "***".into();
            }
            _ => mask(v),
        }
    }
}

/// Each value that is not an object, with its path.
pub fn leaves(value: &Value, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Value)>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, v) in map {
                path.push(key.clone());
                leaves(v, path, out);
                path.pop();
            }
        }
        _ => out.push((path.clone(), value.clone())),
    }
}

/// A change from `old` to `new` at a path.
#[derive(Debug, PartialEq)]
pub enum Change {
    Set(Vec<String>, Value),
    Remove(Vec<String>),
}

/// The changes that turn `old` into `new`: objects key by key, other
/// values whole.
pub fn diff(old: &Value, new: &Value, path: &mut Vec<String>, out: &mut Vec<Change>) {
    match (old, new) {
        _ if old == new => {}
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in new {
                path.push(key.clone());
                diff(old.get(key).unwrap_or(&Value::Null), value, path, out);
                path.pop();
            }
            for key in old.keys().filter(|k| !new.contains_key(*k)) {
                path.push(key.clone());
                out.push(Change::Remove(path.clone()));
                path.pop();
            }
        }
        (_, Value::Null) => out.push(Change::Remove(path.clone())),
        _ => out.push(Change::Set(path.clone(), new.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(text: &str) -> Vec<String> {
        parse_path(text).unwrap()
    }

    #[test]
    fn paths_split_at_dots_outside_quotes() {
        assert_eq!(p(""), Vec::<String>::new());
        assert_eq!(
            p("features.ssh.paths.\"~/.ssh\""),
            ["features", "ssh", "paths", "~/.ssh"]
        );
        assert_eq!(p("\"a.b\".c"), ["a.b", "c"]);
        for bad in ["a..b", "a.", "\"a", "\"a\"b", ".a"] {
            assert!(parse_path(bad).is_err(), "{bad}");
        }
        let path = p("features.ssh.paths.\"~/.ssh\"");
        assert_eq!(p(&format_path(&path)), path);
    }

    fn dir(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join(DIR);
        std::fs::create_dir(&d).unwrap();
        for (name, text) in files {
            std::fs::write(d.join(name), text).unwrap();
        }
        dir
    }

    fn read(dir: &tempfile::TempDir, name: &str) -> Value {
        let text = std::fs::read_to_string(dir.path().join(DIR).join(name)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn set_writes_into_the_file_that_sets_the_value() {
        let dir = dir(&[
            (
                "10-a.json",
                r#"{"features": {"x": {"enabled": true}}, "api": {"token": "k"}}"#,
            ),
            (
                "20-b.json",
                r#"{"features": {"x": {"description": "X"}, "y": {}}}"#,
            ),
        ]);
        let mut files = Files::load(dir.path()).unwrap();
        assert!(
            files
                .origin(&p("api.token"))
                .unwrap()
                .ends_with("10-a.json")
        );
        assert!(
            files
                .origin(&p("features.x.description"))
                .unwrap()
                .ends_with("20-b.json")
        );
        // Set there: the file that sets it.
        let at = files.set(&p("features.x.enabled"), json!(false)).unwrap();
        assert!(at.ends_with("10-a.json"));
        // Not set anywhere: the last file with the longest part of the path.
        let at = files.set(&p("features.x.tools"), json!(["T"])).unwrap();
        assert!(at.ends_with("20-b.json"));
        // A new section: a new file.
        let at = files
            .set(&p("models.\"~/w\".allow"), json!(["a/*"]))
            .unwrap();
        assert!(at.ends_with("50-models.json"));
        files.save().unwrap();
        assert_eq!(
            read(&dir, "10-a.json"),
            json!({"features": {"x": {"enabled": false}}, "api": {"token": "k"}})
        );
        assert_eq!(
            read(&dir, "20-b.json"),
            json!({"features": {"x": {"description": "X", "tools": ["T"]}, "y": {}}})
        );
        assert_eq!(
            read(&dir, "50-models.json"),
            json!({"models": {"~/w": {"allow": ["a/*"]}}})
        );
        let text = std::fs::read_to_string(dir.path().join(DIR).join("10-a.json")).unwrap();
        assert!(
            text.starts_with("{\n  \"features\"") && text.ends_with("}\n"),
            "{text}"
        );
    }

    #[test]
    fn invalid_or_shadowed_changes_are_refused() {
        let dir = dir(&[
            ("10-a.json", r#"{"features": {"x": {"enabled": true}}}"#),
            ("20-b.json", r#"{"features": {"x": null}}"#),
        ]);
        let mut files = Files::load(dir.path()).unwrap();
        let e = files
            .set(&p("features.x.enabled"), json!(false))
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("replaces part of features.x.enabled"),
            "{e}"
        );

        let mut files = Files::load(dir.path()).unwrap();
        files
            .set(&p("features.y.enabled"), json!("sometimes"))
            .unwrap();
        assert!(files.save().is_err(), "the features section does not parse");
        files = Files::load(dir.path()).unwrap();
        files.set(&p("featurs.y"), json!(1)).unwrap();
        let e = files.save().unwrap_err().to_string();
        assert!(e.contains("unknown keys featurs"), "{e}");
        assert!(!dir.path().join(DIR).join("50-featurs.json").exists());
    }

    #[test]
    fn remove_deletes_from_every_file() {
        let dir = dir(&[
            (
                "10-a.json",
                r#"{"sandbox": {"disabled": true}, "api": {"token": "k"}}"#,
            ),
            ("20-b.json", r#"{"sandbox": {"disabled": false}}"#),
        ]);
        let mut files = Files::load(dir.path()).unwrap();
        assert_eq!(files.remove(&p("sandbox.disabled")).unwrap().len(), 2);
        assert!(files.remove(&p("sandbox.nothing")).is_err());
        // Changed on disk meanwhile.
        std::fs::write(dir.path().join(DIR).join("20-b.json"), "{}").unwrap();
        assert!(
            files
                .save()
                .unwrap_err()
                .to_string()
                .contains("changed meanwhile")
        );
        let mut files = Files::load(dir.path()).unwrap();
        files.remove(&p("sandbox")).unwrap();
        files.save().unwrap();
        assert_eq!(read(&dir, "10-a.json"), json!({"api": {"token": "k"}}));
    }

    #[test]
    fn writes_through_symlinks() {
        let dir = dir(&[]);
        let target = dir.path().join("real.json");
        std::fs::write(&target, r#"{"api": {"token": "a"}}"#).unwrap();
        let link = dir.path().join(DIR).join("10-a.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut files = Files::load(dir.path()).unwrap();
        files.set(&p("api.token"), json!("b")).unwrap();
        files.save().unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(read(&dir, "10-a.json"), json!({"api": {"token": "b"}}));
    }

    #[test]
    fn diff_and_mask() {
        let old = json!({"a": {"b": 1, "c": [1]}, "d": 1});
        let new = json!({"a": {"b": 2, "c": [1], "e": {"f": 1}}});
        let mut out = vec![];
        diff(&old, &new, &mut vec![], &mut out);
        assert_eq!(
            out,
            [
                Change::Set(p("a.b"), json!(2)),
                Change::Set(p("a.e"), json!({"f": 1})),
                Change::Remove(p("d")),
            ]
        );
        let mut v = json!({"x": {"key": "k"}, "h": [{"Authorization": "Bearer x"}],
            "env": {"API_TOKEN": "${TOKEN}"}, "n": {"token": 1}});
        mask(&mut v);
        assert_eq!(
            v,
            json!({"x": {"key": "***"}, "h": [{"Authorization": "***"}],
                "env": {"API_TOKEN": "${TOKEN}"}, "n": {"token": 1}})
        );
    }
}
