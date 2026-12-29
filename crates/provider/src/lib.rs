//! Provider-neutral conversation types and the `Provider` plug-in trait.
//!
//! The message types mirror the Anthropic wire format so they serialize
//! directly; other providers translate from them.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result};
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod anthropic;
pub mod auth;
pub mod copilot;
pub mod http;
pub mod id;
pub(crate) mod openai;
pub mod openai_chat;
pub(crate) mod sse;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Text {
        text: String,
    },
    /// An image from the user, e.g. pasted into the ACP client.
    Image {
        source: ImageSource,
    },
    ToolUse {
        id: ToolCallId,
        name: ToolName,
        input: Value,
    },
    ToolResult {
        tool_use_id: ToolCallId,
        content: String,
        #[serde(default)]
        is_error: bool,
        /// Sent after `content`. Not in the Anthropic format: providers
        /// translate results with images (see `anthropic::build_body`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageSource>,
        /// Shown to the user after `images`, kept for the replay; `for_model`
        /// drops them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shown: Vec<ImageSource>,
    },
    /// Must be sent back unchanged (with signature) in later requests.
    Thinking {
        thinking: String,
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
    /// Text for the model that the user did not write (reminders, check
    /// output). Sent as text, hidden in the UI (see `for_model`).
    SystemNote {
        text: String,
    },
    /// A notice for the user (`Context::notify`), kept for the replay.
    /// Never sent to the model.
    UserNote {
        kind: NoteType,
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
}

/// How a `Content::UserNote` is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteType {
    /// A short notice, like a turn report: a collapsed tool call in ACP.
    #[default]
    Info,
    /// A longer message, like a slash command's reply: shown as text.
    Text,
    /// A suggestion to the user: shown as text, highlighted.
    Hint,
    /// A message from another session: shown as text, like a prompt.
    Message,
}

impl Content {
    pub fn text(text: impl Into<String>) -> Self {
        Content::Text { text: text.into() }
    }

    pub fn system_note(text: impl Into<String>) -> Self {
        Content::SystemNote { text: text.into() }
    }

    /// A base64 image; see `ImageSource::check` for what models accept.
    pub fn image(media_type: impl Into<String>, data: impl Into<std::sync::Arc<str>>) -> Self {
        Content::Image {
            source: ImageSource::Base64 {
                media_type: media_type.into(),
                data: data.into(),
            },
        }
    }
}

crate::id_type! {
    /// The id a model gives a tool call; its result refers to it.
    pub ToolCallId
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImageSource {
    /// `data` is shared: every request clones the history.
    Base64 {
        media_type: String,
        data: std::sync::Arc<str>,
    },
}

impl ImageSource {
    /// Media types the Anthropic API accepts.
    pub const MEDIA_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/gif", "image/webp"];
    /// Largest image the Anthropic API accepts, in decoded bytes.
    pub const MAX_BYTES: usize = 5 * 1024 * 1024;
    /// Longest side Anthropic keeps; it scales larger images down to this
    /// itself, so bigger ones only cost upload on every request.
    pub const MAX_SIDE: u32 = 1568;

    /// Longest side Claude 4.7 and later keep, for images that need the
    /// detail: they cost up to 4,784 tokens. Above 3000 px the API rejects
    /// requests with more than 20 images.
    pub const LARGE_SIDE: u32 = 2576;

    /// `fit_to` with `MAX_SIDE`.
    pub fn fit(&mut self) -> Result<()> {
        self.fit_to(Self::MAX_SIDE)
    }

    /// Scales the image down to `max_side` (as JPEG, like PNGs and images
    /// over `REENCODE_BYTES`; see `shrink`), then fails if a provider would
    /// still reject it. A rejected image in the history fails every later
    /// request of the session, so images are fitted before they are added.
    pub fn fit_to(&mut self, max_side: u32) -> Result<()> {
        use base64::Engine;
        let base64 = &base64::engine::general_purpose::STANDARD;
        let ImageSource::Base64 { media_type, data } = self;
        if !Self::MEDIA_TYPES.contains(&media_type.as_str()) {
            anyhow::bail!(
                "unsupported image type {media_type:?}, expected one of {}",
                Self::MEDIA_TYPES.join(", ")
            );
        }
        let mut bytes = base64
            .decode(&**data)
            .context("image is not valid base64")?;
        if let Some((smaller_type, smaller)) = shrink(&bytes, max_side)? {
            *media_type = smaller_type.into();
            *data = base64.encode(&smaller).into();
            bytes = smaller;
        } else {
            // Anthropic rejects an image whose type was given wrong.
            *media_type = image::guess_format(&bytes)?.to_mime_type().into();
        }
        if bytes.len() > Self::MAX_BYTES {
            anyhow::bail!(
                "image is {:.1} MB, the limit is {} MB",
                bytes.len() as f64 / (1024.0 * 1024.0),
                Self::MAX_BYTES / (1024 * 1024)
            );
        }
        Ok(())
    }
}

/// `bytes` scaled down to at most `max` pixels per side, and turned upright
/// if its EXIF data says so (phone photos; the result has no EXIF data), as
/// (media type, bytes); `None` if it is upright, fits and is a PNG or at most `REENCODE_BYTES`
/// where nothing smaller comes out. JPEG, except GIFs and images with
/// transparent pixels, which JPEG cannot hold: those become PNG, and only
/// when scaled.
fn shrink(bytes: &[u8], max: u32) -> Result<Option<(&'static str, Vec<u8>)>> {
    use image::metadata::Orientation;
    use image::{ImageDecoder, ImageReader};
    let reader = || ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
    let (width, height) = reader()?
        .into_dimensions()
        .context("cannot read the image")?;
    let resize = width.max(height) > max;
    let orientation = reader()?
        .into_decoder()
        .and_then(|mut d| d.orientation())
        .unwrap_or(Orientation::NoTransforms);
    let change = resize || orientation != Orientation::NoTransforms;
    let format = reader()?.format();
    let gif = format == Some(image::ImageFormat::Gif);
    // PNGs are often screenshots and photos that JPEG holds in less.
    let png = format == Some(image::ImageFormat::Png);
    if !change && (gif || (!png && bytes.len() <= REENCODE_BYTES)) {
        return Ok(None);
    }
    let mut img = reader()?.decode().context("cannot read the image")?;
    let transparent = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    if !change && transparent {
        return Ok(None);
    }
    if resize {
        img = img.resize(max, max, image::imageops::FilterType::Triangle);
    }
    img.apply_orientation(orientation);
    let mut out = vec![];
    if gif || transparent {
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)?;
        return Ok(Some(("image/png", out)));
    }
    img.to_rgb8()
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut out,
            JPEG_QUALITY,
        ))?;
    Ok((change || out.len() < bytes.len()).then_some(("image/jpeg", out)))
}

/// Images above this are sent as JPEG even when they need no scaling,
/// unless `shrink` keeps them.
const REENCODE_BYTES: usize = 2 * 1024 * 1024;
const JPEG_QUALITY: u8 = 90;

/// Bytes of `value` as JSON, counted without building the string.
pub fn json_size(value: &impl Serialize) -> u64 {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Writing to `Count` cannot fail, and our types serialize.
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Content>,
}

/// The history as the model gets it: system notes become text, user notes
/// are dropped, and so are messages left empty. Requests that should share
/// a cached prefix must all be built from it.
pub fn for_model(history: &[Message]) -> Vec<Message> {
    history
        .iter()
        .filter_map(|m| {
            let content: Vec<Content> = m
                .content
                .iter()
                .filter_map(|c| match c {
                    Content::SystemNote { text } => Some(Content::text(text.clone())),
                    Content::UserNote { .. } => None,
                    Content::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                        images,
                        shown: _,
                    } => Some(Content::ToolResult {
                        tool_use_id: tool_use_id.clone(),
                        content: content.clone(),
                        is_error: *is_error,
                        images: images.clone(),
                        shown: vec![],
                    }),
                    c => Some(c.clone()),
                })
                .collect();
            (!content.is_empty()).then_some(Message {
                role: m.role,
                content,
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: ToolName,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub model: ModelId,
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    pub thinking: Thinking,
}

/// Reasoning effort. Providers map it to their own knobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub enum Thinking {
    Off,
    Low,
    Medium,
    #[default]
    High,
    XHigh,
    Max,
}

impl Thinking {
    pub const ALL: [Thinking; 6] = [
        Self::Off,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::XHigh,
        Self::Max,
    ];

    /// The name `FromStr` accepts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

impl TryFrom<String> for Thinking {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl std::str::FromStr for Thinking {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "off" => Self::Off,
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "xhigh" => Self::XHigh,
            "max" => Self::Max,
            _ => anyhow::bail!("thinking must be off|low|medium|high|xhigh|max, got {s:?}"),
        })
    }
}

/// Token counts for one model request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Uncached input tokens.
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    /// Prompt size: everything the model read for this request.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

/// A subscription's usage limits as a response reports them (Anthropic's
/// `anthropic-ratelimit-unified-*` headers).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    pub five_hour: Option<LimitWindow>,
    pub seven_day: Option<LimitWindow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitWindow {
    /// Share used, 1.0 is the limit.
    pub utilization: f64,
    /// Unix milliseconds.
    pub resets_at: i64,
}

/// USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    pub fn cost(&self, usage: &Usage) -> f64 {
        self.costs(usage).iter().sum()
    }

    /// USD for input, output, cache read and cache write.
    pub fn costs(&self, usage: &Usage) -> [f64; 4] {
        [
            usage.input as f64 * self.input / 1e6,
            usage.output as f64 * self.output / 1e6,
            usage.cache_read as f64 * self.cache_read / 1e6,
            usage.cache_write as f64 * self.cache_write / 1e6,
        ]
    }
}

/// From `[input, output, cache read, cache write]`.
impl From<[f64; 4]> for Price {
    fn from([input, output, cache_read, cache_write]: [f64; 4]) -> Self {
        Self {
            input,
            output,
            cache_read,
            cache_write,
        }
    }
}

/// The models of `provider` in `models.json`, newest first. Run
/// `scripts/models.sh` to update it.
pub fn embedded_models(provider: &ProviderName) -> Vec<ModelInfo> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        id: String,
        name: String,
        context_window: u64,
        price: [f64; 4],
        price_above: Option<(u64, [f64; 4])>,
    }
    static MODELS: LazyLock<HashMap<String, Vec<ModelInfo>>> = LazyLock::new(|| {
        let rows: HashMap<String, Vec<Row>> =
            serde_json::from_str(include_str!("models.json")).expect("models.json is valid");
        rows.into_iter()
            .map(|(provider, rows)| {
                let models = rows
                    .into_iter()
                    .map(|r| ModelInfo {
                        id: ModelId::new(r.id),
                        name: r.name,
                        context_window: r.context_window,
                        price: Some(r.price.into()),
                        price_above: r.price_above.map(|(tokens, p)| (tokens, p.into())),
                    })
                    .collect();
                (provider, models)
            })
            .collect()
    });
    MODELS.get(provider.as_str()).cloned().unwrap_or_default()
}

/// A model a provider offers, for model pickers and usage reporting.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub id: ModelId,
    pub name: String,
    pub context_window: u64,
    pub price: Option<Price>,
    /// Price for requests whose prompt is larger than the given token count
    /// (long-context pricing applies to the whole request).
    pub price_above: Option<(u64, Price)>,
}

impl ModelInfo {
    /// USD for one request, `None` if the price is unknown.
    pub fn cost(&self, usage: &Usage) -> Option<f64> {
        Some(self.price_for(usage)?.cost(usage))
    }

    /// The price that applies to a request with this usage.
    pub fn price_for(&self, usage: &Usage) -> Option<Price> {
        match self.price_above {
            Some((tokens, above)) if usage.prompt() > tokens => Some(above),
            _ => self.price,
        }
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }
}

impl std::ops::Sub for Usage {
    type Output = Usage;

    /// Saturating, e.g. the usage of one prompt: totals after minus before.
    fn sub(self, o: Self) -> Usage {
        Usage {
            input: self.input.saturating_sub(o.input),
            output: self.output.saturating_sub(o.output),
            cache_read: self.cache_read.saturating_sub(o.cache_read),
            cache_write: self.cache_write.saturating_sub(o.cache_write),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal,
    /// An extension called `Context::stop`.
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TextDelta(String),
    /// Reasoning text, for display only; the full block follows as `Block`.
    ThinkingDelta(String),
    /// A complete non-text block (tool call, thinking) to keep in history.
    Block(Content),
    Usage(Usage),
    /// The subscription's limits, from the response headers.
    Limits(Limits),
    /// Why the provider blocked the answer, before `Done(Refusal)`; can be empty.
    Refusal(String),
    Done(StopReason),
}

/// A complete tool call from its streamed arguments.
fn tool_call(id: ToolCallId, name: ToolName, args: &str) -> Result<Content> {
    let args = if args.trim().is_empty() { "{}" } else { args };
    let input =
        serde_json::from_str(args).with_context(|| format!("arguments of the {name} call"))?;
    Ok(Content::ToolUse { id, name, input })
}

/// The end of an answer. `cut` is the error of a tool call that could not be
/// read: expected if the answer was cut off, that call is left out then.
fn done(stop: StopReason, cut: Option<anyhow::Error>) -> Result<Event> {
    match cut {
        Some(e) if !matches!(stop, StopReason::MaxTokens | StopReason::Refusal) => Err(e),
        _ => Ok(Event::Done(stop)),
    }
}

/// A model backend. Implementations stream events for a single request;
/// dropping the stream cancels the request.
pub trait Provider: Send + Sync {
    /// `before_send` must be called with the JSON body right before it is
    /// posted, see `Extension::before_send`.
    fn stream(
        &self,
        request: Request,
        before_send: &dyn Fn(&mut Value),
    ) -> BoxStream<'static, Result<Event>>;

    /// The models offered to the user to pick from. Other models can still
    /// be requested by id.
    fn models(&self) -> Vec<ModelInfo> {
        vec![]
    }

    fn model_info(&self, model: &ModelId) -> Option<ModelInfo> {
        self.models().into_iter().find(|m| m.id == *model)
    }

    /// Context window of `model` in tokens, for usage reporting.
    fn context_window(&self, model: &ModelId) -> u64 {
        self.model_info(model).map_or(200_000, |m| m.context_window)
    }
}

/// A model as "provider/model", e.g. `anthropic/claude-sonnet-5-5`: the
/// provider's name in the `Registry` and the id sent in `Request::model`.
/// Parse user input with `FromStr`; `Display` gives the same form back.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ModelSpec {
    provider: ProviderName,
    id: ModelId,
}

impl ModelSpec {
    pub fn new(provider: impl Into<String>, id: impl Into<String>) -> Self {
        Self::of(ProviderName::new(provider), ModelId::new(id))
    }

    pub fn of(provider: ProviderName, id: ModelId) -> Self {
        Self { provider, id }
    }

    /// For constants, e.g. a default model.
    pub const fn from_static(provider: &'static str, id: &'static str) -> Self {
        Self {
            provider: ProviderName::from_static(provider),
            id: ModelId::from_static(id),
        }
    }

    pub fn provider(&self) -> &ProviderName {
        &self.provider
    }

    pub fn id(&self) -> &ModelId {
        &self.id
    }
}

crate::id_type! {
    /// A provider's name in the `Registry`, e.g. `anthropic`; also its
    /// entry in the credential file.
    pub ProviderName
}

crate::id_type! {
    /// A model's id at its provider, without the provider name, as in
    /// `Request::model`.
    pub ModelId
}

crate::id_type! {
    /// A tool's name, as the model calls it.
    pub ToolName
}

impl std::str::FromStr for ModelSpec {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.split_once('/') {
            Some((provider, id)) if !provider.is_empty() && !id.is_empty() => {
                Ok(Self::new(provider, id))
            }
            _ => anyhow::bail!("model must be provider/model, got {s:?}"),
        }
    }
}

impl TryFrom<String> for ModelSpec {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl std::fmt::Display for ModelSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.provider, self.id)
    }
}

/// Providers by name, see `ModelSpec`; optionally limited to some models
/// (the `models` config).
#[derive(Default, Clone)]
pub struct Registry {
    providers: HashMap<ProviderName, Arc<dyn Provider>>,
    allow: Option<Arc<[crate::Pattern]>>,
}

impl Registry {
    pub fn register(&mut self, name: ProviderName, provider: Arc<dyn Provider>) {
        self.providers.insert(name, provider);
    }

    pub fn contains(&self, name: &ProviderName) -> bool {
        self.providers.contains_key(name)
    }

    /// The same providers, limited to the models `allow` matches.
    pub fn restricted(&self, allow: Option<Arc<[crate::Pattern]>>) -> Self {
        Self {
            providers: self.providers.clone(),
            allow,
        }
    }

    pub fn allows(&self, spec: &ModelSpec) -> bool {
        crate::allows(self.allow.as_deref(), spec)
    }

    /// Every allowed model of every provider, providers in name order.
    pub fn models(&self) -> Vec<(ModelSpec, ModelInfo)> {
        let mut providers: Vec<_> = self.providers.iter().collect();
        providers.sort_by_key(|(name, _)| name.as_str());
        providers
            .into_iter()
            .flat_map(|(name, provider)| {
                provider
                    .models()
                    .into_iter()
                    .map(move |m| (ModelSpec::of(name.clone(), m.id.clone()), m))
            })
            .filter(|(spec, _)| self.allows(spec))
            .collect()
    }

    /// The provider serving `spec`; fails if `spec` is not allowed.
    pub fn resolve(&self, spec: &ModelSpec) -> Result<Arc<dyn Provider>> {
        if !self.allows(spec) {
            anyhow::bail!("model {spec} is not allowed here (config.d: models)");
        }
        let name = spec.provider();
        let provider = self
            .providers
            .get(name)
            .with_context(|| format!("unknown provider {:?}", name.as_str()))?;
        Ok(provider.clone())
    }
}

/// A `provider/model` name where `*` matches anything, `/` included:
/// `*`, `anthropic/*`, `home/anthropic/*`, `*/claude-*`.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "String")]
pub struct Pattern {
    source: String,
    regex: regex::Regex,
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl TryFrom<String> for Pattern {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Self> {
        let named = s
            .split_once('/')
            .is_some_and(|(p, m)| !p.is_empty() && !m.is_empty());
        if s != "*" && !named {
            anyhow::bail!("model pattern must be `*` or `provider/model`, got {s:?}");
        }
        let regex = format!("^{}$", regex::escape(&s).replace(r"\*", ".*"));
        Ok(Self {
            regex: regex::Regex::new(&regex)?,
            source: s,
        })
    }
}

impl Pattern {
    pub fn matches(&self, spec: &ModelSpec) -> bool {
        self.regex.is_match(&spec.to_string())
    }
}

/// Whether `spec` matches one of `allow`; `None` allows every model.
pub fn allows(allow: Option<&[Pattern]>, spec: &ModelSpec) -> bool {
    allow.is_none_or(|a| a.iter().any(|p| p.matches(spec)))
}

/// Stored as "provider/model".
impl rusqlite::types::FromSql for ModelSpec {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|e: anyhow::Error| rusqlite::types::FromSqlError::Other(e.into()))
    }
}

impl rusqlite::types::ToSql for ModelSpec {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(self.to_string().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModelId;

    #[test]
    fn embedded_models_parse_for_each_provider() {
        for name in ["anthropic", "github-copilot"] {
            let models = embedded_models(&ProviderName::new(name));
            assert!(!models.is_empty(), "{name}");
            assert!(
                models
                    .iter()
                    .all(|m| m.context_window > 0 && m.price.is_some())
            );
        }
        assert!(embedded_models(&ProviderName::new("none")).is_empty());
    }

    #[test]
    fn for_model_sends_system_notes_as_text_and_drops_user_notes() {
        let note = Content::UserNote {
            kind: NoteType::Info,
            title: "Turn".into(),
            text: String::new(),
            is_error: false,
        };
        let msg = |role, content| Message { role, content };
        let history = [
            msg(
                Role::User,
                vec![Content::text("hi"), Content::system_note("r")],
            ),
            msg(Role::Assistant, vec![Content::text("ok")]),
            msg(Role::User, vec![note.clone()]),
        ];
        assert_eq!(
            for_model(&history),
            [
                msg(Role::User, vec![Content::text("hi"), Content::text("r")]),
                msg(Role::Assistant, vec![Content::text("ok")]),
            ]
        );
        // Saved as JSON with the session.
        let json = serde_json::to_string(&note).unwrap();
        assert_eq!(json, r#"{"type":"user_note","kind":"info","title":"Turn"}"#);
        assert_eq!(serde_json::from_str::<Content>(&json).unwrap(), note);
    }

    #[test]
    fn for_model_drops_images_shown_only_to_the_user() {
        let png = |data: &str| ImageSource::Base64 {
            media_type: "image/png".into(),
            data: data.into(),
        };
        let result = |shown| Content::ToolResult {
            tool_use_id: ToolCallId::new("t"),
            content: "shown".into(),
            is_error: false,
            images: vec![png("model")],
            shown,
        };
        let history = [Message {
            role: Role::User,
            content: vec![result(vec![png("user")])],
        }];
        assert_eq!(for_model(&history)[0].content, [result(vec![])]);
    }

    fn price(input: f64) -> Price {
        Price {
            input,
            output: 0.0,
            cache_read: 0.0,
            cache_write: 0.0,
        }
    }

    #[test]
    fn long_prompts_use_the_higher_price_for_the_whole_request() {
        let model = ModelInfo {
            id: ModelId::new("m"),
            name: "M".into(),
            context_window: 1_000_000,
            price: Some(price(1.0)),
            price_above: Some((100_000, price(5.0))),
        };
        let usage = |input| Usage {
            input,
            ..Default::default()
        };
        assert_eq!(model.cost(&usage(100_000)), Some(0.1));
        assert_eq!(model.cost(&usage(200_000)), Some(1.0));
        let unpriced = ModelInfo {
            price: None,
            price_above: None,
            ..model
        };
        assert_eq!(unpriced.cost(&usage(1)), None);
    }

    #[test]
    fn usage_difference_saturates() {
        let a = Usage {
            input: 5,
            output: 1,
            cache_read: 0,
            cache_write: 2,
        };
        let b = Usage {
            input: 3,
            output: 4,
            ..Default::default()
        };
        assert_eq!(
            a - b,
            Usage {
                input: 2,
                output: 0,
                cache_read: 0,
                cache_write: 2
            }
        );
    }

    #[test]
    fn images_use_the_anthropic_wire_format() {
        assert_eq!(
            serde_json::to_value(Content::image("image/png", "AAAA")).unwrap(),
            serde_json::json!({
                "type": "image",
                "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"},
            })
        );
    }

    #[test]
    fn image_checks() {
        let source = |media_type: &str, data: &str| ImageSource::Base64 {
            media_type: media_type.into(),
            data: data.into(),
        };
        use base64::Engine;
        let b64 = &base64::engine::general_purpose::STANDARD;
        let png = |w, h| {
            let mut out = vec![];
            image::RgbImage::new(w, h)
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            b64.encode(out)
        };
        let small = png(10, 10);
        let mut fits = source("image/png", &small);
        fits.fit().unwrap();
        assert_eq!(fits, source("image/png", &small), "JPEG is larger");
        let mut wrong = source("image/jpeg", &small);
        wrong.fit().unwrap();
        assert_eq!(wrong, fits, "the type comes from the data");

        let err = |mut s: ImageSource| s.fit().unwrap_err().to_string();
        assert!(err(source("image/tiff", "AAAA")).contains("unsupported image type"));
        assert!(err(source("image/png", "not base64!")).contains("base64"));
        assert!(err(source("image/png", "AAAA")).contains("cannot read"));
        // Noise does not compress: 1000x1000 RGB is about 3 MB, within MAX_SIDE.
        let mut seed = 1u32;
        let noise = image::RgbImage::from_fn(1000, 1000, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb(seed.to_le_bytes()[..3].try_into().unwrap())
        });
        let mut photo = vec![];
        image::imageops::crop_imm(&noise, 0, 0, 200, 200)
            .to_image()
            .write_to(
                &mut std::io::Cursor::new(&mut photo),
                image::ImageFormat::Png,
            )
            .unwrap();
        let mut s = source("image/png", &b64.encode(&photo));
        s.fit().unwrap();
        let ImageSource::Base64 { media_type, .. } = &s;
        assert_eq!(
            media_type, "image/jpeg",
            "a small PNG that JPEG holds in less"
        );
        let mut big = vec![];
        noise
            .write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png)
            .unwrap();
        assert!(big.len() > REENCODE_BYTES);
        let mut s = source("image/png", &b64.encode(&big));
        s.fit().unwrap();
        let ImageSource::Base64 { media_type, data } = &s;
        assert_eq!(media_type, "image/jpeg", "over 2 MB becomes JPEG");
        let img = image::load_from_memory(&b64.decode(&**data).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (1000, 1000));
    }

    #[test]
    fn transparent_images_and_gifs_stay_png() {
        use base64::Engine;
        let b64 = &base64::engine::general_purpose::STANDARD;
        let encode = |img: image::DynamicImage, format| {
            let mut out = vec![];
            img.write_to(&mut std::io::Cursor::new(&mut out), format)
                .unwrap();
            out
        };
        let mut clear = image::RgbaImage::new(2000, 10);
        clear.put_pixel(0, 0, image::Rgba([1, 2, 3, 255]));
        for (img, format, from) in [
            (clear.into(), image::ImageFormat::Png, "image/png"),
            (
                image::RgbaImage::from_pixel(2000, 10, image::Rgba([9, 9, 9, 255])).into(),
                image::ImageFormat::Gif,
                "image/gif",
            ),
        ] {
            let mut s = ImageSource::Base64 {
                media_type: from.into(),
                data: b64.encode(encode(img, format)).into(),
            };
            s.fit().unwrap();
            let ImageSource::Base64 { media_type, .. } = &s;
            assert_eq!(media_type, "image/png", "{from}");
        }
    }

    #[test]
    fn photos_are_turned_upright() {
        use base64::Engine;
        use image::ImageEncoder;
        let b64 = &base64::engine::general_purpose::STANDARD;
        // EXIF with one entry: orientation (0x112) 6, turn 90 degrees clockwise.
        let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        for (size, turned) in [((40, 20), (20, 40)), ((3136, 100), (50, 1568))] {
            // Red on the left, which is the top once turned.
            let img = image::RgbImage::from_fn(size.0, size.1, |x, _| {
                image::Rgb(if x < size.0 / 2 {
                    [255, 0, 0]
                } else {
                    [0, 0, 255]
                })
            });
            let mut photo = vec![];
            let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut photo);
            encoder.set_exif_metadata(exif.to_vec()).unwrap();
            img.write_with_encoder(encoder).unwrap();
            let mut s = ImageSource::Base64 {
                media_type: "image/jpeg".into(),
                data: b64.encode(photo).into(),
            };
            s.fit().unwrap();
            let once = s.clone();
            s.fit().unwrap();
            assert_eq!(s, once, "turned only once");
            let ImageSource::Base64 { data, .. } = &s;
            let img = image::load_from_memory(&b64.decode(&**data).unwrap())
                .unwrap()
                .to_rgb8();
            assert_eq!(img.dimensions(), turned);
            let top = img.get_pixel(5, 5);
            assert!(top[0] > 200 && top[2] < 50, "{top:?}");
        }
    }

    #[test]
    fn large_images_are_scaled_down() {
        use base64::Engine;
        let b64 = &base64::engine::general_purpose::STANDARD;
        let encode = |format| {
            let mut out = vec![];
            image::RgbImage::new(1024, 6144)
                .write_to(&mut std::io::Cursor::new(&mut out), format)
                .unwrap();
            b64.encode(out)
        };
        for (format, from, to) in [
            (image::ImageFormat::Jpeg, "image/jpeg", "image/jpeg"),
            (image::ImageFormat::Png, "image/png", "image/jpeg"),
            (image::ImageFormat::WebP, "image/webp", "image/jpeg"),
        ] {
            let mut s = ImageSource::Base64 {
                media_type: from.into(),
                data: encode(format).into(),
            };
            s.fit().unwrap();
            let ImageSource::Base64 { media_type, data } = &s;
            assert_eq!(media_type, to);
            let img = image::load_from_memory(&b64.decode(&**data).unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (261, 1568), "{from}");
        }
    }

    #[test]
    fn model_specs_parse_and_print() {
        let spec: ModelSpec = "openrouter/meta/llama".parse().unwrap();
        assert_eq!(
            (spec.provider().as_str(), spec.id().as_str()),
            ("openrouter", "meta/llama")
        );
        assert_eq!(spec.to_string(), "openrouter/meta/llama");
        for bad in ["m", "/m", "p/"] {
            assert!(bad.parse::<ModelSpec>().is_err(), "{bad}");
        }
    }

    #[test]
    fn thinking_names_roundtrip() {
        for t in Thinking::ALL {
            assert_eq!(t.as_str().parse::<Thinking>().unwrap(), t);
        }
    }
}
