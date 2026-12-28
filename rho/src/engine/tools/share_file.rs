//! `ShareFile`: a link to a file for the user. ACP clients get a
//! `resource_link` with the file's `file://` uri; the web client gets a
//! `/share/...` link that the daemon serves under the session's sandbox
//! (`web_link`, `acp_ws`).

use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::engine::extension::{Context, ToolOutput};
use crate::provider::{ToolName, ToolSpec};

use super::{Tool, ToolKind, input_schema, parse};

pub const SHARE_FILE: ToolName = ToolName::from_static("ShareFile");

/// The review tool of the agent crate (ADR 0076). Its call links the diff
/// file like a shared file, from the start.
pub const PRESENT_DIFF: ToolName = ToolName::from_static("PresentDiff");

/// Starts the web links, see `web_link`.
pub const SHARE_PREFIX: &str = "/share/";

#[derive(Deserialize, JsonSchema)]
struct ShareFileInput {
    /// a file, or a directory to share with all files below it
    path: String,
    /// only for a directory: the file the link opens, relative to it; default index.html
    open: Option<String>,
    /// what this call is for, at most 10 words; shown to the user as its title
    // Required for the model; calls without it (older sessions) still run.
    #[schemars(required, with = "String")]
    #[expect(dead_code, reason = "only for the schema, read by the frontend")]
    description: Option<String>,
}

pub struct ShareFile;

impl Tool for ShareFile {
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn titled(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: SHARE_FILE,
            description:
                "Share a file with the user as a link they can open, for example a report, a build artifact or a PDF. Relative paths are resolved against the working directory. Sandboxed like Read. If an HTML page needs other files (CSS, scripts, images), share their directory: the link opens `open`, and relative links to the other files work. Everyone with the link can read all files in the directory except hidden ones, so put only the needed files in a directory of their own instead of sharing a whole project. Shared pages can run scripts, but have no cookies or localStorage."
                    .into(),
            input_schema: input_schema::<ShareFileInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: ShareFileInput = parse(input)?;
        let path = shared_path(ctx.cwd(), &i.path);
        if path.is_dir() {
            let file = entry(&path, i.open.as_deref());
            ensure!(
                is_shared(&path, &file),
                "open must be a file in {}, not a hidden one",
                path.display()
            );
            open_shared(ctx, path.clone(), file.clone()).await?;
            return Ok(format!(
                "shared with the user: the files in {}, opening {}",
                path.display(),
                file.display()
            )
            .into());
        }
        ensure!(i.open.is_none(), "open needs a directory as path");
        let file = open(ctx, path.clone()).await?;
        let len = file.metadata()?.len();
        Ok(format!(
            "shared with the user: {} ({} KB)",
            path.display(),
            len.div_ceil(1024)
        )
        .into())
    }
}

/// `path` against `cwd`, with `.` and `..` resolved by name: a browser
/// would resolve them in the link, which then no longer matches its
/// signature.
pub fn shared_path(cwd: &Path, path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in cwd.join(path).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Opens the regular file at `path` under the session's sandbox. The open
/// file can be read outside of it.
pub async fn open(ctx: &Context, path: PathBuf) -> Result<std::fs::File> {
    let shown = path.display().to_string();
    let file = ctx
        .run_sandboxed(move || super::open_regular(&path))
        .await?
        .with_context(|| format!("opening {shown}"))?;
    Ok(file)
}

/// The file the link to the shared directory `dir` opens.
pub fn entry(dir: &Path, open: Option<&str>) -> PathBuf {
    shared_path(dir, open.unwrap_or("index.html"))
}

/// `path` is below the shared directory `dir`, and no part below it is
/// hidden or `..`.
fn is_shared(dir: &Path, path: &Path) -> bool {
    path.strip_prefix(dir).is_ok_and(|rest| {
        rest.components()
            .all(|c| !c.as_os_str().as_encoded_bytes().starts_with(b"."))
    })
}

/// Like `open`, for a `path` that `verify` found to be shared as `root`. In a
/// shared directory, symlinks must not lead out of it or to hidden files.
pub async fn open_shared(ctx: &Context, root: PathBuf, path: PathBuf) -> Result<std::fs::File> {
    if root == path {
        return open(ctx, path).await;
    }
    let shown = path.display().to_string();
    ctx.run_sandboxed(move || {
        let real = path.canonicalize()?;
        if !is_shared(&root.canonicalize()?, &real) {
            return Err(std::io::Error::other("leads out of the shared files"));
        }
        super::open_regular(&real)
    })
    .await?
    .with_context(|| format!("opening {shown}"))
}

/// The `file://` uri of `path`.
pub(crate) fn file_uri(path: &Path) -> String {
    format!("file://{}", encode(path))
}

/// `path` with everything but unreserved characters and `/` percent-encoded.
fn encode(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The browser link for a `file_uri` in session `sid`: `/share/<sid>/<mac>/<path>`.
/// The mac stands in for the token, which a link cannot carry. With the uri of
/// a shared directory it is valid for all files below it.
pub(crate) fn web_link(
    key: &[u8; 32],
    sid: &str,
    file_uri: &str,
    dir_uri: Option<&str>,
) -> Option<String> {
    let encoded = file_uri.strip_prefix("file://")?;
    let mac = match dir_uri {
        Some(dir) => sign(key, sid, &format!("{}/", dir.strip_prefix("file://")?)),
        None => sign(key, sid, encoded),
    };
    Some(format!("{SHARE_PREFIX}{sid}/{mac}{encoded}"))
}

/// What `mac` from a `web_link` for `sid` shares: the (decoded) absolute `path`
/// itself or a directory above it. None if it does not share `path`.
pub fn verify(key: &[u8; 32], sid: &str, mac: &str, path: &Path) -> Option<PathBuf> {
    // Anyone can ask, so limit the work: each parent directory costs a mac.
    if path.as_os_str().len() > libc::PATH_MAX as usize {
        return None;
    }
    // Comparing digests, so the time taken says nothing about the mac.
    let mac = Sha256::digest(mac);
    let signed = |encoded: &str| Sha256::digest(sign(key, sid, encoded)) == mac;
    if signed(&encode(path)) {
        return Some(path.into());
    }
    let dir = path
        .ancestors()
        .skip(1)
        .find(|dir| signed(&format!("{}/", encode(dir))))?;
    is_shared(dir, path).then(|| dir.into())
}

/// The key for share links, from the token that guards the listener.
pub fn share_key(token: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"rho share links\0")
        .chain_update(token)
        .finalize()
        .into()
}

/// HMAC-SHA256 of `sid`, NUL, `encoded`, cut to 128 bits, base64url.
fn sign(key: &[u8; 32], sid: &str, encoded: &str) -> String {
    use base64::Engine;
    let (mut inner, mut outer) = ([0x36u8; 64], [0x5cu8; 64]);
    for (i, k) in key.iter().enumerate() {
        inner[i] ^= k;
        outer[i] ^= k;
    }
    let inner = Sha256::new()
        .chain_update(inner)
        .chain_update(sid)
        .chain_update([0])
        .chain_update(encoded)
        .finalize();
    let mac = Sha256::new()
        .chain_update(outer)
        .chain_update(inner)
        .finalize();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&mac[..16])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tools::test_ctx;
    use serde_json::json;

    #[test]
    fn links_are_signed_per_session_and_path() {
        let key = share_key("token");
        let path = shared_path(Path::new("/w/sub"), "../a b/./ü.txt");
        assert_eq!(path, Path::new("/w/a b/ü.txt"));
        let uri = file_uri(&path);
        assert_eq!(uri, "file:///w/a%20b/%C3%BC.txt");

        let link = web_link(&key, "s1", &uri, None).unwrap();
        let rest = link.strip_prefix("/share/s1/").unwrap();
        let (mac, encoded) = rest.split_once('/').unwrap();
        assert_eq!(encoded, "w/a%20b/%C3%BC.txt");
        assert_eq!(verify(&key, "s1", mac, &path), Some(path.clone()));
        assert_eq!(verify(&key, "s2", mac, &path), None);
        assert_eq!(verify(&key, "s1", mac, Path::new("/w/other")), None);
        assert_eq!(verify(&share_key("other"), "s1", mac, &path), None);
        assert_eq!(verify(&key, "s1", mac, &path.join("below")), None);
    }

    #[test]
    fn directory_links_are_valid_for_the_files_below() {
        let key = share_key("token");
        let dir = Path::new("/w/a b");
        let file = file_uri(&entry(dir, None));
        let link = web_link(&key, "s1", &file, Some(&file_uri(dir))).unwrap();
        let rest = link.strip_prefix("/share/s1/").unwrap();
        let (mac, encoded) = rest.split_once('/').unwrap();
        assert_eq!(encoded, "w/a%20b/index.html");
        let shared = |path: &str| verify(&key, "s1", mac, Path::new(path)).is_some();
        assert!(shared("/w/a b/index.html"));
        assert!(shared("/w/a b/js/app.js"));
        for path in [
            "/w/a b",
            "/w/a bc/index.html",
            "/w/other",
            "/w/a b/../other",
            "/w/a b/.env",
            "/w/a b/.git/config",
        ] {
            assert!(!shared(path), "{path}");
        }
    }

    #[tokio::test]
    async fn shares_a_directory_without_ways_out() {
        let cwd = tempfile::tempdir().unwrap();
        let out = cwd.path().join("out");
        std::fs::create_dir(&out).unwrap();
        for file in ["secret", "out/index.html", "out/a.js", "out/.env"] {
            std::fs::write(cwd.path().join(file), "x").unwrap();
        }
        for (target, link) in [("../secret", "s"), (".env", "e"), ("a.js", "b.js")] {
            std::os::unix::fs::symlink(target, out.join(link)).unwrap();
        }
        let ctx = test_ctx(cwd.path());

        for open in [json!(null), json!("a.js"), json!("./b.js")] {
            let input = json!({"path": "out", "open": open});
            ShareFile.run(input, &ctx).await.unwrap();
        }
        for open in [".", "../secret", "s", ".env", "e", "missing"] {
            let input = json!({"path": "out", "open": open});
            assert!(ShareFile.run(input, &ctx).await.is_err(), "{open}");
        }
        let file = json!({"path": "secret", "open": "x"});
        assert!(ShareFile.run(file, &ctx).await.is_err());
    }

    #[tokio::test]
    async fn shares_only_files_the_sandbox_allows() {
        let cwd = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::write(cwd.path().join("r.txt"), "hi").unwrap();
        std::fs::write(other.path().join("s.txt"), "no").unwrap();
        let ctx = test_ctx(cwd.path());

        let out = ShareFile.run(json!({"path": "r.txt"}), &ctx).await.unwrap();
        assert!(out.output.ends_with("r.txt (1 KB)"), "{}", out.output);
        let outside = json!({"path": other.path().join("s.txt")});
        assert!(ShareFile.run(outside, &ctx).await.is_err());
        assert!(ShareFile.run(json!({"path": "."}), &ctx).await.is_err());
    }
}
