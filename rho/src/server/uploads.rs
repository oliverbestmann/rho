//! Files the user attaches to a prompt (ADR 0101). `POST /upload/<name>`
//! stores one in a random directory of its own under `~/.cache/rho/uploads`,
//! and the client writes the path into the prompt. The session of a prompt
//! that names an upload may read it from then on, also after a resume, and
//! the model sees the images among them with the prompt.

use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use axum::body::Bytes;
use futures::Stream;
use tokio_util::io::StreamReader;

use crate::engine::extension::Context;
use crate::engine::tools::read_image_file;
use crate::provider::ImageSource;

pub(crate) fn dir() -> PathBuf {
    crate::features::index::cache_dir().join("uploads")
}

/// Stores `body` as `<root>/<random id>/<name>` and returns the path.
/// shortcut: uploads are never deleted, as sessions keep their paths; add a cleanup if the
/// cache grows too large.
pub(crate) async fn save(
    root: &Path,
    name: &str,
    body: impl Stream<Item = io::Result<Bytes>> + Unpin,
) -> Result<PathBuf> {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let dir = root.join(id);
    super::acp_ws::private_dir(&dir)?;
    let path = dir.join(file_name(name));
    let write = async {
        let mut file = tokio::fs::File::create_new(&path).await?;
        tokio::io::copy(&mut StreamReader::new(body), &mut file).await?;
        // Dropping a tokio file does not wait for its last write.
        tokio::io::AsyncWriteExt::flush(&mut file).await
    };
    if let Err(e) = write.await {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e).with_context(|| format!("saving {name}"));
    }
    Ok(path)
}

/// `name` without what could leave the directory, end the Markdown code
/// span the client puts the path in, or need quotes in a shell.
fn file_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            c if c.is_alphanumeric() || "._-".contains(c) => c,
            _ => '_',
        })
        .collect();
    match name.trim_matches('.') {
        "" => "file".into(),
        _ => name,
    }
}

/// Lets the session read the uploads that `text`, a prompt from the user,
/// names, and returns their directories.
pub(crate) fn grant_named(ctx: &Context, root: &Path, text: &str) -> Vec<PathBuf> {
    let mut named = vec![];
    for rest in text.split(&format!("{}/", root.display())).skip(1) {
        let id = rest.split('/').next().unwrap_or_default();
        // Only an id: the text must not lead out of `root`.
        let dir = root.join(id);
        if id.len() == 32
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && dir.is_dir()
            && !named.contains(&dir)
        {
            ctx.grant_read_saved(dir.clone());
            named.push(dir);
        }
    }
    named
}

/// The images among the uploads in `dirs`, scaled for the model. One it
/// cannot take is left out: the prompt still has its path.
pub(crate) async fn images(dirs: Vec<PathBuf>) -> Vec<ImageSource> {
    let read = move || dirs.iter().filter_map(|dir| image(dir).ok()).collect();
    // Scaling a photo takes a while.
    tokio::task::spawn_blocking(read).await.unwrap_or_default()
}

/// The image in an upload's directory, which has one file.
fn image(dir: &Path) -> Result<ImageSource> {
    let file = std::fs::read_dir(dir)?.next().context("no file")??;
    let (mut source, _) = read_image_file(&file.path())?;
    source.fit()?;
    Ok(source)
}

#[cfg(test)]
mod tests {
    use futures::stream;

    use super::*;
    use crate::engine::sandbox::Policy;
    use crate::engine::tools::test_ctx;

    #[tokio::test]
    async fn saves_below_a_random_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let body = || stream::iter([Ok("a".into()), Ok("b".into())]);
        let first = save(tmp.path(), "a b.pdf", body()).await.unwrap();
        let second = save(tmp.path(), "a b.pdf", body()).await.unwrap();
        assert_ne!(first, second);
        assert_eq!(first.file_name().unwrap(), "a_b.pdf");
        assert_eq!(std::fs::read(&first).unwrap(), b"ab");

        for name in ["..", "../../x", "", "`", "Übersicht 1.txt", ".env"] {
            let path = save(tmp.path(), name, body()).await.unwrap();
            let dir = path.parent().unwrap();
            assert_eq!(dir.parent(), Some(tmp.path()), "{name}");
        }
        assert_eq!(file_name("Übersicht 1.txt"), "Übersicht_1.txt");

        let before = std::fs::read_dir(tmp.path()).unwrap().count();
        let cut = stream::iter([Ok("a".into()), Err(io::Error::other("gone"))]);
        assert!(save(tmp.path(), "x", cut).await.is_err());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), before);
    }

    #[tokio::test]
    async fn grants_only_named_uploads() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let body = || stream::iter([Ok("a".into())]);
        let named = save(root, "a", body()).await.unwrap();
        save(root, "b", body()).await.unwrap();
        let ctx = test_ctx(root);
        ctx.set_sandbox(Some(Policy::default()));

        let root_text = root.display();
        let text = format!("look\n- `{}`\n- `{root_text}/../x`", named.display());
        let dir = named.parent().unwrap().to_path_buf();
        assert_eq!(grant_named(&ctx, root, &text), std::slice::from_ref(&dir));
        let twice = format!("{text}\n{text}");
        assert_eq!(grant_named(&ctx, root, &twice), [dir]);
        let rules = ctx.sandbox().unwrap().rules;
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].path, named.parent().unwrap());
    }

    #[tokio::test]
    async fn finds_the_images_among_uploads() {
        let tmp = tempfile::tempdir().unwrap();
        let mut png = vec![];
        image::RgbImage::new(3, 2)
            .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut dirs = vec![];
        // The type comes from the content; a cut image is left out.
        for body in [b"text".to_vec(), png[..20].to_vec(), png] {
            let body = stream::iter([Ok(body.into())]);
            let path = save(tmp.path(), "a.png", body).await.unwrap();
            dirs.push(path.parent().unwrap().to_path_buf());
        }
        dirs.push(tmp.path().join("missing"));
        let images = images(dirs).await;
        assert_eq!(images.len(), 1, "{images:?}");
    }
}
