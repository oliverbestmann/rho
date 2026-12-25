//! `ReadPdf`: pages of a PDF as text or as images, converted by poppler's
//! command line tools in the session's sandbox (ADR 0103).

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::engine::extension::{Context, ToolOutput};
use crate::provider::{ImageSource, ToolName, ToolSpec};

use super::{MAX_OUTPUT, Tool, ToolKind, input_schema, parse, resolve, truncate};

pub const READ_PDF: ToolName = ToolName::from_static("ReadPdf");

/// Images stay in the context, so a call returns only a few.
const MAX_IMAGES: usize = 10;
/// Pages converted per process: enough to be fast, and few enough that text
/// stops soon after the output limit.
const CHUNK: usize = 20;
/// For one poppler process; damaged or huge pages can take minutes.
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum As {
    Overview,
    #[default]
    Text,
    Image,
}

#[derive(Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Resolution {
    Low,
    #[default]
    Medium,
    High,
}

impl Resolution {
    /// The page's long side in pixels, just within a multiple of the 28 px
    /// patches Claude counts as tokens.
    fn long_side(self) -> u32 {
        match self {
            Self::Low => 812,
            Self::Medium => 1204,
            Self::High => 2184,
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct ReadPdfInput {
    path: String,
    /// pages like `1-3,7` or `5-` (5 to the last); default all
    pages: Option<String>,
    /// `text` (default); `image` to see the pages, at most 10 per call; `overview` for only the counts of words, images and drawings per page
    #[serde(default)]
    r#as: As,
    /// for `image`, tokens per page: `low` about 700 (layout), `medium` about 1,500 (default, normal print), `high` about 4,800 (small print, dense charts)
    #[serde(default)]
    resolution: Resolution,
    /// what this call is for, at most 10 words; shown to the user as its title
    // Required for the model; calls without it still run.
    #[schemars(required, with = "String")]
    #[expect(dead_code, reason = "only for the schema, read by the frontend")]
    description: Option<String>,
}

pub struct ReadPdf;

impl Tool for ReadPdf {
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn titled(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: READ_PDF,
            description: "Read pages of a PDF file as text or as images. Start with text: it is cheaper, and each page's \
                heading counts its words, embedded images and drawings (lines, boxes, charts). Look at a page as image \
                if a figure matters, if the text looks garbled, or if it has an image but almost no words (a scan). \
                Table borders and backgrounds count as drawings too. Relative paths are resolved against the working \
                directory. Sandboxed like Read."
                .into(),
            input_schema: input_schema::<ReadPdfInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: ReadPdfInput = parse(input)?;
        let pdf = Pdf {
            ctx,
            path: resolve(ctx.cwd(), &i.path),
        };
        let total = pdf
            .page_count()
            .await
            .with_context(|| format!("reading {}", i.path))?;
        let pages = parse_pages(i.pages.as_deref().unwrap_or("1-"), total)?;
        let head = format!("{} ({total} pages)", i.path);
        match i.r#as {
            As::Image => pdf.images(head, &pages, i.resolution).await,
            As::Text => pdf.text(head, &pages, true).await,
            As::Overview => pdf.text(head, &pages, false).await,
        }
    }
}

/// The pages named by `spec`, like `1-3,7` or `5-`, sorted.
fn parse_pages(spec: &str, total: u32) -> Result<Vec<u32>> {
    let mut pages = BTreeSet::new();
    for part in spec.split(',').map(str::trim) {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let number = |s: &str| {
            s.trim()
                .parse::<u32>()
                .with_context(|| format!("invalid pages {part:?}, expected e.g. 1-3,7"))
        };
        let first = number(first)?;
        let last = if last.trim().is_empty() {
            total
        } else {
            number(last)?
        };
        if first == 0 || first > last || last > total {
            bail!("no pages {part:?}: the PDF has pages 1-{total}");
        }
        pages.extend(first..=last);
    }
    Ok(pages.into_iter().collect())
}

struct Pdf<'a> {
    ctx: &'a Context,
    /// Absolute, so poppler cannot take it for an option.
    path: PathBuf,
}

impl Pdf<'_> {
    async fn page_count(&self) -> Result<u32> {
        let info = self.output("pdfinfo", &["-enc", "UTF-8"], &[]).await?;
        String::from_utf8_lossy(&info)
            .lines()
            .find_map(|l| l.strip_prefix("Pages:")?.trim().parse().ok())
            .context("pdfinfo did not print the number of pages")
    }

    /// A line per page with what is on it, followed by its text if `text`.
    async fn text(&self, head: String, pages: &[u32], text: bool) -> Result<ToolOutput> {
        let mut out = head;
        // Runs of consecutive pages, as poppler takes only a first and a last.
        for run in pages.chunk_by(|a, b| a + 1 == *b) {
            for chunk in run.chunks(CHUNK) {
                let (texts, images, drawings) = tokio::join!(
                    self.texts(chunk),
                    self.image_sizes(chunk),
                    self.drawings(chunk)
                );
                let (texts, images) = (texts?, images?);
                for (n, page) in chunk.iter().enumerate() {
                    let words = texts.get(n).map_or("", |t| t.trim_end());
                    // The text is worth having without the number of drawings.
                    let drawn = drawings.as_ref().ok().map(|d| d[n]);
                    let facts = facts(*page, words, &images[n], drawn);
                    let entry = if text {
                        format!("\n\n--- {facts} ---\n{words}")
                    } else {
                        format!("\n{facts}")
                    };
                    if *page != pages[0] && out.len() + entry.len() > MAX_OUTPUT {
                        out += &format!("\n\n[output limit reached; continue with page {page}]");
                        return Ok(out.into());
                    }
                    // Only a first page over the limit on its own is cut.
                    out = truncate(out + &entry);
                }
            }
        }
        Ok(out.into())
    }

    async fn images(
        &self,
        head: String,
        pages: &[u32],
        resolution: Resolution,
    ) -> Result<ToolOutput> {
        if pages.len() > MAX_IMAGES {
            bail!(
                "{} pages are too many to return as images, at most {MAX_IMAGES} per call; choose them with `pages`",
                pages.len()
            );
        }
        let side = resolution.long_side().to_string();
        let mut images = vec![];
        for page in pages {
            // Without a file name for the image it goes to stdout.
            let jpeg = self
                .output("pdftoppm", &["-jpeg", "-scale-to", &side], &[*page])
                .await?;
            images.push(ImageSource::Base64 {
                media_type: "image/jpeg".into(),
                data: base64::engine::general_purpose::STANDARD
                    .encode(jpeg)
                    .into(),
            });
        }
        let numbers: Vec<_> = pages.iter().map(u32::to_string).collect();
        Ok(ToolOutput {
            output: format!(
                "{head}, as images in this order: page {}",
                numbers.join(", ")
            ),
            images,
            large_images: true,
            ..Default::default()
        })
    }

    async fn texts(&self, pages: &[u32]) -> Result<Vec<String>> {
        // -layout keeps the columns of tables apart.
        let args = ["-layout", "-enc", "UTF-8"];
        let out = self.output("pdftotext", &args, pages).await?;
        // Each page ends with a form feed.
        Ok(String::from_utf8_lossy(&out)
            .split('\x0c')
            .map(String::from)
            .collect())
    }

    /// Width and height of the images embedded in each page.
    async fn image_sizes(&self, pages: &[u32]) -> Result<Vec<Vec<(u32, u32)>>> {
        let list = self.output("pdfimages", &["-list"], pages).await?;
        let mut sizes = vec![vec![]; pages.len()];
        for line in String::from_utf8_lossy(&list).lines() {
            // Columns: page, number, type, width, height, ... Masks have rows too.
            let row: Vec<_> = line.split_whitespace().collect();
            if let [page, _, "image" | "stencil", width, height, ..] = row[..]
                && let (Ok(page), Ok(width), Ok(height)) =
                    (page.parse::<u32>(), width.parse(), height.parse())
                && let Some(sizes) = pages
                    .iter()
                    .position(|p| *p == page)
                    .and_then(|n| sizes.get_mut(n))
            {
                sizes.push((width, height));
            }
        }
        Ok(sizes)
    }

    /// The number of drawn paths on each page: charts and figures, but also
    /// table borders, which poppler has no other way to tell.
    async fn drawings(&self, pages: &[u32]) -> Result<Vec<usize>> {
        let mut cmd = self.command("pdftocairo", &["-svg"], pages)?;
        cmd.arg("-").stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take().context("pdftocairo has no output")?;
        let count = async {
            // Read line by line: embedded images make this large.
            let mut lines = BufReader::new(stdout).split(b'\n');
            let (mut counts, mut page) = (vec![0; pages.len()], 0_usize);
            while let Some(line) = lines.next_segment().await? {
                // Only with several pages; glyphs and clips have no fill.
                if line.starts_with(b"<page>") {
                    page += 1;
                } else if line.starts_with(b"<path fill")
                    && let Some(count) = counts.get_mut(page.saturating_sub(1))
                {
                    *count += 1;
                }
            }
            if !child.wait().await?.success() {
                bail!("pdftocairo failed");
            }
            Ok(counts)
        };
        tokio::time::timeout(TIMEOUT, count).await?
    }

    /// Runs a poppler tool on `pages` (consecutive; empty for tools that
    /// take none) and returns its output.
    async fn output(&self, tool: &str, args: &[&str], pages: &[u32]) -> Result<Vec<u8>> {
        let mut cmd = self.command(tool, args, pages)?;
        if tool == "pdftotext" {
            cmd.arg("-");
        }
        let out = tokio::time::timeout(TIMEOUT, cmd.output())
            .await
            .with_context(|| format!("{tool} timed out after {TIMEOUT:?}"))?
            .with_context(|| format!("running {tool} (from poppler-utils)"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!(
                "{tool} failed ({}): {}",
                out.status,
                truncate(stderr.trim().into())
            );
        }
        Ok(out.stdout)
    }

    fn command(&self, tool: &str, args: &[&str], pages: &[u32]) -> Result<tokio::process::Command> {
        // The package names its poppler at build time; else it is in PATH.
        let program = Path::new(option_env!("RHO_POPPLER").unwrap_or("")).join(tool);
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args);
        if let [first, ..] = pages {
            let last = pages.last().unwrap_or(first);
            cmd.args(["-f", &first.to_string(), "-l", &last.to_string()]);
        }
        cmd.arg::<&OsStr>(self.path.as_ref())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        self.ctx
            .sandbox_command(&mut cmd)
            .context("setting up the sandbox")?;
        Ok(cmd)
    }
}

/// What is on a page, e.g. `Page 3: 40 words, 1 image (935x1210), 12 drawings`.
fn facts(page: u32, text: &str, images: &[(u32, u32)], drawings: Option<usize>) -> String {
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut out = format!(
        "Page {page}: {}, {}",
        count(text.split_whitespace().count(), "word"),
        count(images.len(), "image")
    );
    if let Some((w, h)) = images
        .iter()
        .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
    {
        let largest = if images.len() > 1 { "largest " } else { "" };
        out += &format!(" ({largest}{w}x{h})");
    }
    out += &match drawings {
        Some(n) => format!(", {}", count(n, "drawing")),
        None => ", drawings not counted".into(),
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::sandbox::Access;
    use crate::engine::tools::test_ctx;
    use serde_json::json;

    /// A PDF with a page per content stream. `/I` is a 1x1 image.
    fn pdf(pages: &[&str]) -> Vec<u8> {
        let kids: String = (0..pages.len())
            .map(|n| format!("{} 0 R ", 5 + 2 * n))
            .collect();
        let mut objects = vec![
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            format!("<</Type/Pages/Kids[{kids}]/Count {}>>", pages.len()),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
            "<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceGray/BitsPerComponent 8/Length 1>>stream\nA\nendstream".into(),
        ];
        for (n, content) in pages.iter().enumerate() {
            objects.push(format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents {} 0 R/Resources<</Font<</F 3 0 R>>/XObject<</I 4 0 R>>>>>>",
                6 + 2 * n
            ));
            objects.push(format!(
                "<</Length {}>>stream\n{content}\nendstream",
                content.len()
            ));
        }
        let (mut out, mut offsets) = ("%PDF-1.4\n".to_string(), String::new());
        for (n, object) in objects.iter().enumerate() {
            offsets += &format!("{:010} 00000 n \n", out.len());
            out += &format!("{} 0 obj\n{object}\nendobj\n", n + 1);
        }
        let (xref, size) = (out.len(), objects.len() + 1);
        out += &format!(
            "xref\n0 {size}\n0000000000 65535 f \n{offsets}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n"
        );
        out.into_bytes()
    }

    const TEXT: &str = "BT /F 12 Tf 72 700 Td (Hello PDF world) Tj ET";
    const CHART: &str = "10 10 50 50 re f 100 100 m 200 200 l S";
    const PHOTO: &str = "q 100 0 0 100 72 500 cm /I Do Q";

    async fn run(ctx: &Context, input: Value) -> Result<ToolOutput> {
        ReadPdf.run(input, ctx).await
    }

    #[test]
    fn page_ranges() {
        assert_eq!(parse_pages("7, 1-3,2", 9).unwrap(), [1, 2, 3, 7]);
        assert_eq!(parse_pages("8-", 9).unwrap(), [8, 9]);
        for bad in ["", "0", "3-2", "9-10", "x", "-3", "1,,2", "4294967295-"] {
            assert!(parse_pages(bad, 9).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn text_and_overview_tell_what_is_on_each_page() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.pdf"), pdf(&[TEXT, CHART, PHOTO])).unwrap();
        let ctx = test_ctx(dir.path());
        let out = run(&ctx, json!({"path": "a.pdf", "as": "overview"})).await;
        assert_eq!(
            out.unwrap().output,
            "a.pdf (3 pages)\n\
             Page 1: 3 words, 0 images, 0 drawings\n\
             Page 2: 0 words, 0 images, 2 drawings\n\
             Page 3: 0 words, 1 image (1x1), 0 drawings"
        );
        // Not consecutive, so poppler runs twice.
        let out = run(&ctx, json!({"path": "a.pdf", "pages": "1,3"})).await;
        let out = out.unwrap().output;
        assert!(
            out.contains("--- Page 1: 3 words, 0 images, 0 drawings ---"),
            "{out}"
        );
        assert!(out.contains("Hello PDF world"), "{out}");
        assert!(!out.contains("Page 2") && out.contains("Page 3"), "{out}");
    }

    #[tokio::test]
    async fn long_text_says_where_to_continue() {
        let dir = tempfile::tempdir().unwrap();
        let line = format!("({}) Tj 0 -14 Td ", "word ".repeat(20));
        let page = format!("BT /F 9 Tf 20 780 Td {} ET", line.repeat(50));
        std::fs::write(dir.path().join("a.pdf"), pdf(&[page.as_str(); 30])).unwrap();
        let ctx = test_ctx(dir.path());
        let out = run(&ctx, json!({"path": "a.pdf"})).await.unwrap().output;
        assert!(out.len() < MAX_OUTPUT + 100);
        let next = out.rsplit_once("continue with page ").unwrap().1;
        let next: u32 = next.trim_end_matches(']').parse().unwrap();
        assert!(out.contains(&format!("Page {}:", next - 1)));
        assert!(!out.contains(&format!("Page {next}:")));
    }

    #[tokio::test]
    async fn pages_as_images() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.pdf"), pdf(&[TEXT; 11])).unwrap();
        let ctx = test_ctx(dir.path());
        for (resolution, height) in [("low", 812), ("medium", 1204), ("high", 2184)] {
            let input =
                json!({"path": "a.pdf", "as": "image", "pages": "2,4", "resolution": resolution});
            let mut out = run(&ctx, input).await.unwrap();
            assert_eq!(
                out.output,
                "a.pdf (11 pages), as images in this order: page 2, 4"
            );
            assert_eq!(out.images.len(), 2);
            out.fit_images().unwrap();
            let ImageSource::Base64 { data, .. } = &out.images[0];
            let jpeg = base64::engine::general_purpose::STANDARD
                .decode(&**data)
                .unwrap();
            let size = image::load_from_memory(&jpeg).unwrap();
            assert_eq!(size.height(), height, "{resolution}");
        }
        let err = run(&ctx, json!({"path": "a.pdf", "as": "image"})).await;
        assert!(err.unwrap_err().to_string().contains("at most 10"));
    }

    #[tokio::test]
    async fn is_sandboxed_and_reports_bad_files() {
        let (cwd, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = other.path().join("a.pdf");
        std::fs::write(&file, pdf(&[TEXT])).unwrap();
        std::fs::write(cwd.path().join("b.pdf"), "text").unwrap();
        let ctx = test_ctx(cwd.path());
        let err = format!("{:#}", run(&ctx, json!({"path": file})).await.unwrap_err());
        assert!(err.contains("Permission denied"), "{err}");
        ctx.grant(other.path(), Access::Read);
        run(&ctx, json!({"path": file})).await.unwrap();
        let err = run(&ctx, json!({"path": "b.pdf"})).await.unwrap_err();
        assert!(format!("{err:#}").contains("reading b.pdf: pdfinfo failed"));
    }
}
