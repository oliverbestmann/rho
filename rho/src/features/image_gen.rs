//! `GenerateImage`: makes an image from a prompt, or from up to four input
//! images, with a paid image API, and saves it (ADR 0082). Off unless the
//! config has an `images` section:
//! `{ "images": { "provider": "openai", "model": "gpt-image-2.6-flare" } }`.
//! The OpenAI key comes from `key` or `OPENAI_API_KEY`. `"provider":
//! "copilot"` uses the GitHub Copilot login instead (`gpt-image-2.5-flare`).

use std::sync::Arc;
use std::time::Duration;

use crate::engine::extension::{BoxFuture, Context, Extension, SessionSetup, ToolOutput};
use crate::engine::tools::{Tool, ToolKind, input_schema, load_image, parse};
use crate::provider::{ImageSource, NoteType, ProviderName, ToolName, ToolSpec};
use anyhow::{Context as _, Result, bail};
use base64::Engine;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEY: &str = "images";
const MAX_INPUTS: usize = 4;

#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "provider", rename_all = "lowercase")]
enum Config {
    Openai(OpenAiConfig),
    Copilot(CopilotConfig),
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct CopilotConfig {
    /// Copilot serves only this one as of 2026-11.
    #[serde(default = "copilot_model")]
    model: String,
    /// Account alias in `accounts` (default `github-copilot`).
    #[serde(default = "copilot_account")]
    account: ProviderName,
}

fn copilot_model() -> String {
    "gpt-image-2.5-flare".into()
}

fn copilot_account() -> ProviderName {
    crate::copilot::KEY
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct OpenAiConfig {
    key: Option<String>,
    #[serde(default = "default_model")]
    model: String,
    #[serde(default = "default_url")]
    url: String,
}

fn default_model() -> String {
    "gpt-image-2.6-flare".into()
}

fn default_url() -> String {
    "https://api.openai.com/v1".into()
}

/// What a provider gets: the tool input, checked, with the images loaded.
pub struct ImageRequest {
    pub prompt: String,
    pub inputs: Vec<ImageSource>,
    pub size: Option<String>,
    pub quality: Option<Quality>,
    pub complexity: Option<Complexity>,
    pub background: Option<Background>,
    pub format: Format,
}

pub struct Generated {
    /// The encoded image, in the requested format.
    pub bytes: Vec<u8>,
    /// For the model: revised prompt, tokens, cost.
    pub note: String,
}

/// An image API. Object-safe, so the config can pick one at runtime.
pub trait ImageProvider: Send + Sync {
    fn generate<'a>(&'a self, req: &'a ImageRequest) -> BoxFuture<'a, Result<Generated>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Complexity {
    Low,
    Medium,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    Auto,
    Opaque,
    Transparent,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    fn from_path(path: &str) -> Result<Self> {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        Ok(match ext.as_deref() {
            Some("png") => Self::Png,
            Some("jpg" | "jpeg") => Self::Jpeg,
            Some("webp") => Self::Webp,
            _ => bail!("{path}: the file name must end in .png, .jpg, .jpeg or .webp"),
        })
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

pub struct ImageGen {
    /// None without config; Err for a broken one, told at session start.
    provider: Result<Option<Arc<dyn ImageProvider>>, String>,
}

/// Fails if the `images` config does not parse or names an unknown account.
pub(crate) fn check(config: &Value) -> anyhow::Result<()> {
    let parsed: Option<Config> = crate::config::section(config, KEY)?;
    if let Some(Config::Copilot(c)) = parsed {
        check_copilot_account(config, &c.account)?;
    }
    Ok(())
}

fn check_copilot_account(config: &Value, account: &ProviderName) -> anyhow::Result<()> {
    let accounts = crate::config::accounts::with_builtin(config)?;
    match accounts.get(account) {
        Some(a) if a.provider == crate::config::accounts::ProviderKind::GitHubCopilot => Ok(()),
        Some(_) => bail!(
            "{}: {KEY}: account {account:?} is not a github-copilot account",
            crate::config::DIR
        ),
        None => bail!(
            "{}: {KEY}: unknown github-copilot account {account:?}",
            crate::config::DIR
        ),
    }
}

impl ImageGen {
    pub fn from_config() -> Self {
        let provider = crate::config::load(&crate::config_dir()).and_then(|raw| {
            let c: Option<Config> = crate::config::section(&raw, KEY)?;
            Ok(match c {
                None => None,
                Some(Config::Openai(c)) => {
                    Some(OpenAi::new(c, std::env::var("OPENAI_API_KEY").ok())?)
                }
                Some(Config::Copilot(c)) => {
                    check_copilot_account(&raw, &c.account)?;
                    Some(OpenAi::copilot(c)?)
                }
            })
        });
        Self {
            provider: provider
                .map(|p| p.map(|p| Arc::new(p) as Arc<dyn ImageProvider>))
                .map_err(|e| format!("{e:#}")),
        }
    }
}

impl Extension for ImageGen {
    async fn session_start(&self, session: &mut SessionSetup) {
        match &self.provider {
            Ok(None) => {}
            Ok(Some(provider)) => session.tools.push(Arc::new(Generate {
                provider: provider.clone(),
            })),
            Err(e) => session.ctx.notify(NoteType::Info, "GenerateImage", e, true),
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct Input {
    /// What the image shows, or how to change the input images
    prompt: String,
    /// Where to save the image; the extension sets the format: .png, .jpg/.jpeg or .webp
    path: String,
    /// Up to 4 existing image files to edit or use as references
    #[serde(default)]
    images: Vec<String>,
    /// "auto" (default) or WIDTHxHEIGHT, e.g. 1024x1024, 1536x1024, 1024x1536. Edges are multiples of 16 and at most 3840, the ratio is between 1:3 and 3:1
    size: Option<String>,
    /// Higher quality costs more and takes longer; default auto
    quality: Option<Quality>,
    /// How much work goes into the image: low for simple images, high (default) for detailed scenes and text
    complexity: Option<Complexity>,
    /// transparent needs .png or .webp; default auto
    background: Option<Background>,
    /// what this call is for, at most 10 words; shown to the user as its title
    // Required for the model; calls without it still run.
    #[schemars(required, with = "String")]
    #[expect(dead_code, reason = "only for the schema, read by the frontend")]
    description: Option<String>,
}

struct Generate {
    provider: Arc<dyn ImageProvider>,
}

impl Tool for Generate {
    fn kind(&self) -> ToolKind {
        ToolKind::Edit
    }

    fn titled(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::from_static("GenerateImage"),
            description: "Generate an image from a prompt, or from up to 4 input images, and save it to `path`. Each call costs money and can take up to 2 minutes. You see the result.".into(),
            input_schema: input_schema::<Input>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: Input = parse(input)?;
        // Before paying for an image that cannot be saved.
        if ctx.profile().read_only {
            bail!("GenerateImage saves a file, which the current profile does not allow");
        }
        if i.images.len() > MAX_INPUTS {
            bail!("at most {MAX_INPUTS} input images, got {}", i.images.len());
        }
        let format = Format::from_path(&i.path)?;
        if i.background == Some(Background::Transparent) && format == Format::Jpeg {
            bail!("a transparent background needs .png or .webp");
        }
        let mut inputs = Vec::new();
        for path in &i.images {
            inputs.push(load_image(ctx, path).await?.0);
        }
        let generated = self
            .provider
            .generate(&ImageRequest {
                prompt: i.prompt,
                inputs,
                size: i.size,
                quality: i.quality,
                complexity: i.complexity,
                background: i.background,
                format,
            })
            .await?;

        let mut image = ImageSource::Base64 {
            media_type: format.media_type().into(),
            data: base64::engine::general_purpose::STANDARD
                .encode(&generated.bytes)
                .into(),
        };
        let size = generated.bytes.len().div_ceil(1024);
        let target = ctx.cwd().join(&i.path);
        let saved = ctx
            .run_sandboxed(move || {
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&target, &generated.bytes)
            })
            .await
            .and_then(|r| Ok(r?));
        // The image is paid for: hand it over even if saving failed.
        let saved = match saved {
            Ok(()) => format!("saved to {} ({size} KB)", i.path),
            Err(e) => format!("could not save to {}: {e:#}", i.path),
        };
        image.fit()?;
        Ok(ToolOutput {
            output: format!("{saved}\n{}", generated.note),
            images: vec![image],
            ..Default::default()
        })
    }
}

/// OpenAI's image API, directly or through GitHub Copilot.
struct OpenAi {
    http: reqwest::Client,
    auth: Auth,
    model: String,
}

enum Auth {
    Key {
        url: String,
        key: String,
    },
    /// Billed in AI credits.
    Copilot(crate::copilot::Copilot),
}

impl OpenAi {
    fn new(c: OpenAiConfig, env_key: Option<String>) -> Result<Self> {
        let Some(key) = c.key.or(env_key) else {
            bail!("{KEY}: no OpenAI key; set `key` or OPENAI_API_KEY");
        };
        Ok(Self {
            http: http()?,
            auth: Auth::Key { url: c.url, key },
            model: c.model,
        })
    }

    fn copilot(c: CopilotConfig) -> Result<Self> {
        use crate::auth::AuthStore;
        let http = http()?;
        let store = AuthStore::new(
            AuthStore::default_path(&crate::config_dir()),
            http.clone(),
            c.account.clone(),
        );
        if store.load()?.is_none() {
            bail!(
                "{KEY}: not signed in to GitHub Copilot ({}); run `rho login {}`",
                c.account,
                c.account
            );
        }
        Ok(Self {
            auth: Auth::Copilot(crate::copilot::Copilot::new(http.clone(), Arc::new(store))),
            http,
            model: c.model,
        })
    }

    async fn request(&self, req: &ImageRequest) -> Result<Generated> {
        #[derive(Serialize)]
        struct Body<'a> {
            model: &'a str,
            prompt: &'a str,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            images: Vec<Value>,
            #[serde(skip_serializing_if = "Option::is_none")]
            size: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            quality: Option<Quality>,
            #[serde(skip_serializing_if = "Option::is_none")]
            complexity: Option<Complexity>,
            #[serde(skip_serializing_if = "Option::is_none")]
            background: Option<Background>,
            output_format: Format,
        }
        #[derive(Deserialize)]
        struct Response {
            data: Vec<Datum>,
            usage: Option<Usage>,
        }
        #[derive(Deserialize)]
        struct Datum {
            b64_json: String,
            revised_prompt: Option<String>,
        }
        #[derive(Deserialize)]
        struct Usage {
            input_tokens: u64,
            output_tokens: u64,
            input_tokens_details: Option<Details>,
        }
        #[derive(Deserialize)]
        struct Details {
            text_tokens: u64,
            image_tokens: u64,
        }

        let images = req
            .inputs
            .iter()
            .map(|ImageSource::Base64 { media_type, data }| {
                serde_json::json!({"image_url": format!("data:{media_type};base64,{data}")})
            })
            .collect();
        let endpoint = if req.inputs.is_empty() {
            "generations"
        } else {
            "edits"
        };
        let post = match &self.auth {
            Auth::Key { url, key } => self
                .http
                .post(format!("{url}/images/{endpoint}"))
                .bearer_auth(key),
            Auth::Copilot(c) => c.post(&format!("/v1/images/{endpoint}")).await?,
        };
        let res = post
            .json(&Body {
                model: &self.model,
                prompt: &req.prompt,
                images,
                size: req.size.as_deref(),
                quality: req.quality,
                complexity: req.complexity,
                background: req.background,
                output_format: req.format,
            })
            .send()
            .await?;
        let status = res.status();
        let text = res.text().await?;
        if !status.is_success() {
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| Some(v["error"]["message"].as_str()?.to_string()))
                .unwrap_or(text);
            bail!("image API: {status}: {message}");
        }
        let res: Response = serde_json::from_str(&text).context("image API response")?;
        let Some(datum) = res.data.into_iter().next() else {
            bail!("image API returned no image");
        };
        let bytes = base64::engine::general_purpose::STANDARD.decode(datum.b64_json)?;
        let mut note = Vec::new();
        if let Some(p) = datum.revised_prompt {
            note.push(format!("revised prompt: {p}"));
        }
        if let Some(u) = res.usage {
            let (text, image) = match u.input_tokens_details {
                Some(d) => (d.text_tokens, d.image_tokens),
                None => (u.input_tokens, 0),
            };
            // shortcut: Standard prices of the gpt-image models as of 2026-11
            // (text in $5, image in $8, out $30 per 1M; Copilot charges 100 AI
            // credits per dollar of these), cache ignored; update when they change.
            let cost = (text * 5 + image * 8 + u.output_tokens * 30) as f64 / 1e6;
            let cost = match self.auth {
                Auth::Key { .. } => format!("${cost:.3}"),
                Auth::Copilot(_) => format!("{:.1} AI credits", cost * 100.0),
            };
            note.push(format!(
                "{} input and {} output tokens, about {cost}",
                u.input_tokens, u.output_tokens
            ));
        }
        Ok(Generated {
            bytes,
            note: note.join("\n"),
        })
    }
}

fn http() -> Result<reqwest::Client> {
    // Generation takes up to 2 minutes.
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?)
}

impl ImageProvider for OpenAi {
    fn generate<'a>(&'a self, req: &'a ImageRequest) -> BoxFuture<'a, Result<Generated>> {
        Box::pin(self.request(req))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::extension::NoFrontend;
    use crate::engine::profile::Profile;
    use crate::store::SessionId;
    use serde_json::json;
    use std::sync::Mutex;

    /// A 1x1 PNG.
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    fn png() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(PNG)
            .unwrap()
    }

    fn ctx(cwd: &std::path::Path) -> Context {
        Context::new(
            SessionId::new("s"),
            cwd,
            Arc::new(NoFrontend),
            Default::default(),
        )
    }

    #[test]
    fn parses_the_config() {
        let c: Config = serde_json::from_value(json!({"provider": "openai"})).unwrap();
        assert_eq!(
            c,
            Config::Openai(OpenAiConfig {
                key: None,
                model: "gpt-image-2.6-flare".into(),
                url: "https://api.openai.com/v1".into(),
            })
        );
        let typo = json!({"provider": "openai", "modle": "x"});
        assert!(serde_json::from_value::<Config>(typo).is_err());
        let copilot: Config = serde_json::from_value(json!({"provider": "copilot"})).unwrap();
        assert_eq!(
            copilot,
            Config::Copilot(CopilotConfig {
                model: "gpt-image-2.5-flare".into(),
                account: crate::copilot::KEY,
            })
        );
        check(&json!({"images": {"provider": "copilot"}})).unwrap();
        check(&json!({
            "accounts": {"cop-work": {"provider": "github-copilot"}},
            "images": {"provider": "copilot", "account": "cop-work"}
        }))
        .unwrap();
        assert!(
            check(&json!({
                "accounts": {"work": {"provider": "anthropic"}},
                "images": {"provider": "copilot", "account": "work"}
            }))
            .unwrap_err()
            .to_string()
            .contains("not a github-copilot account")
        );
        assert!(
            check(&json!({"images": {"provider": "copilot", "account": "nope"}}))
                .unwrap_err()
                .to_string()
                .contains("unknown github-copilot account")
        );
        let key = json!({"provider": "copilot", "key": "k"});
        assert!(serde_json::from_value::<Config>(key).is_err());
        let other = json!({"provider": "gemini"});
        assert!(serde_json::from_value::<Config>(other).is_err());
        let none: Option<Config> = crate::config::section(&json!({}), KEY).unwrap();
        assert_eq!(none, None);
    }

    /// Records the request and answers with a 1x1 PNG.
    #[derive(Default)]
    struct Fake(Mutex<Option<(usize, Format)>>);

    impl ImageProvider for Fake {
        fn generate<'a>(&'a self, req: &'a ImageRequest) -> BoxFuture<'a, Result<Generated>> {
            *self.0.lock().unwrap() = Some((req.inputs.len(), req.format));
            Box::pin(async {
                Ok(Generated {
                    bytes: png(),
                    note: "fake".into(),
                })
            })
        }
    }

    #[tokio::test]
    async fn saves_and_shows_the_image() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("in.png"), png()).unwrap();
        let fake = Arc::new(Fake::default());
        let tool = Generate {
            provider: fake.clone(),
        };
        let ctx = ctx(dir.path());

        let out = tool
            .run(
                json!({"prompt": "a cat", "path": "out/cat.webp", "images": ["in.png", "in.png"]}),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(out.output, "saved to out/cat.webp (1 KB)\nfake");
        assert_eq!(out.images.len(), 1);
        assert_eq!(
            std::fs::read(dir.path().join("out/cat.webp")).unwrap(),
            png()
        );
        assert_eq!(*fake.0.lock().unwrap(), Some((2, Format::Webp)));

        let err = async |input: Value| format!("{:#}", tool.run(input, &ctx).await.unwrap_err());
        let five = json!({"prompt": "x", "path": "a.png", "images": vec!["in.png"; 5]});
        assert!(err(five).await.contains("at most 4"));
        assert!(
            err(json!({"prompt": "x", "path": "a.gif"}))
                .await
                .contains(".png")
        );
        let clear = json!({"prompt": "x", "path": "a.jpg", "background": "transparent"});
        assert!(err(clear).await.contains("transparent"));

        *fake.0.lock().unwrap() = None;
        ctx.set_profiles(vec![Profile {
            read_only: true,
            ..Profile::write()
        }]);
        assert!(
            err(json!({"prompt": "x", "path": "a.png"}))
                .await
                .contains("profile")
        );
        assert_eq!(*fake.0.lock().unwrap(), None, "no paid call");
    }

    #[tokio::test]
    async fn openai_generates_and_edits() {
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let record = |endpoint: &'static str| {
            let seen = seen.clone();
            axum::routing::post(
                move |h: axum::http::HeaderMap, body: axum::Json<Value>| async move {
                    assert_eq!(h["authorization"], "Bearer k");
                    seen.lock().unwrap().push((endpoint.into(), body.0));
                    axum::Json(json!({
                        "data": [{"b64_json": PNG, "revised_prompt": "a fat cat"}],
                        "usage": {"input_tokens": 1000, "output_tokens": 2000,
                                  "input_tokens_details": {"text_tokens": 1000, "image_tokens": 0}}
                    }))
                },
            )
        };
        let app = axum::Router::new()
            .route("/images/generations", record("generations"))
            .route("/images/edits", record("edits"))
            .route(
                "/bad/images/generations",
                axum::routing::post(|| async {
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        axum::Json(
                            json!({"error": {"message": "blocked", "code": "moderation_blocked"}}),
                        ),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let config = |url: String| OpenAiConfig {
            key: None,
            model: "m".into(),
            url,
        };
        assert!(
            OpenAi::new(config(base.clone()), None).is_err(),
            "needs a key"
        );
        let openai = OpenAi::new(config(base.clone()), Some("k".into())).unwrap();
        let mut req = ImageRequest {
            prompt: "a cat".into(),
            inputs: vec![],
            size: Some("1024x1024".into()),
            quality: Some(Quality::Low),
            complexity: None,
            background: None,
            format: Format::Png,
        };
        let out = openai.generate(&req).await.unwrap();
        assert_eq!(out.bytes, png());
        assert_eq!(
            out.note,
            "revised prompt: a fat cat\n1000 input and 2000 output tokens, about $0.065"
        );

        req.inputs = vec![ImageSource::Base64 {
            media_type: "image/png".into(),
            data: PNG.into(),
        }];
        openai.generate(&req).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[0],
            (
                "generations".into(),
                json!({"model": "m", "prompt": "a cat", "size": "1024x1024",
                       "quality": "low", "output_format": "png"})
            )
        );
        assert_eq!(seen[1].0, "edits");
        assert_eq!(
            seen[1].1["images"],
            json!([{"image_url": format!("data:image/png;base64,{PNG}")}])
        );

        req.inputs.clear();
        let bad = OpenAi::new(config(format!("{base}/bad")), Some("k".into())).unwrap();
        let err = bad.generate(&req).await.err().unwrap();
        assert!(
            err.to_string().contains("400 Bad Request: blocked"),
            "{err}"
        );
    }
}
