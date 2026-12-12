//! Metrics to InfluxDB 2 (ADR 0086). Points go into one static channel
//! without waiting; one task sends them in batches as line protocol to
//! `/api/v2/write`. Without `metrics` in the config nothing is collected.
//!
//! ```json
//! { "metrics": { "url": "https://influx:8086", "org": "home", "bucket": "rho", "token": "..." } }
//! ```

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;

pub const KEY: &str = "metrics";

/// Points waiting to be sent, at most; newer ones are dropped.
const QUEUE: usize = 10_000;
/// Sent at once when this many are waiting, else every `FLUSH`.
const BATCH: usize = 500;
const FLUSH: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The server, e.g. `https://influx:8086`.
    pub url: String,
    pub org: String,
    pub bucket: String,
    pub token: String,
}

static SENDER: OnceLock<mpsc::Sender<String>> = OnceLock::new();

/// Starts sending; only the first call counts. Must run inside the tokio
/// runtime.
pub fn start(config: Config) {
    let (tx, rx) = mpsc::channel(QUEUE);
    if SENDER.set(tx).is_ok() {
        tokio::spawn(send_loop(reqwest::Client::new(), config, rx, FLUSH));
    }
}

/// Whether points are collected, so callers can skip measuring.
pub fn enabled() -> bool {
    SENDER.get().is_some()
}

/// Stores the size of `body` in `bytes`, if metrics are collected. For a
/// provider's `before_send`.
pub fn measure(bytes: &AtomicU64, body: &Value) {
    if enabled() {
        bytes.store(json_len(body), Ordering::Relaxed);
    }
}

/// The length of `body` as JSON, without building the text.
fn json_len(body: &Value) -> u64 {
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
    let _ = serde_json::to_writer(&mut count, body);
    count.0
}

/// One line of line protocol: add the tags, then the fields, then `send`.
pub struct Point {
    tags: String,
    fields: String,
}

impl Point {
    pub fn new(measurement: &str) -> Self {
        Self {
            tags: escape(measurement, &[',', ' ']),
            fields: String::new(),
        }
    }

    /// Empty values are left out; line protocol has no empty tags.
    pub fn tag(mut self, key: &str, value: &str) -> Self {
        if !value.is_empty() {
            let special = [',', '=', ' '];
            self.tags += &format!(",{}={}", escape(key, &special), escape(value, &special));
        }
        self
    }

    pub fn int(self, key: &str, value: i64) -> Self {
        self.field(key, format!("{value}i"))
    }

    /// Not finite values are left out; line protocol has none.
    pub fn float(self, key: &str, value: f64) -> Self {
        if !value.is_finite() {
            return self;
        }
        self.field(key, format!("{value:?}"))
    }

    fn field(mut self, key: &str, value: String) -> Self {
        if !self.fields.is_empty() {
            self.fields.push(',');
        }
        self.fields += &format!("{}={value}", escape(key, &[',', '=', ' ']));
        self
    }

    /// The line, `None` without fields.
    fn line(self, at_ms: i64) -> Option<String> {
        (!self.fields.is_empty()).then(|| format!("{} {} {at_ms}", self.tags, self.fields))
    }

    /// Queues the point at `at_ms` (Unix ms). Never waits: without metrics
    /// or with a full queue the point is dropped.
    pub fn send(self, at_ms: i64) {
        if let Some(tx) = SENDER.get()
            && let Some(line) = self.line(at_ms)
        {
            let _ = tx.try_send(line);
        }
    }
}

/// `s` with backslashes before `special`; line breaks become spaces.
fn escape(s: &str, special: &[char]) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            c if special.contains(&c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// Sends what `rx` brings every `flush`, or at `BATCH` waiting lines. A
/// failed batch is kept and sent again; beyond `QUEUE` the oldest go.
async fn send_loop(
    client: reqwest::Client,
    config: Config,
    mut rx: mpsc::Receiver<String>,
    flush: Duration,
) {
    let url = format!("{}/api/v2/write", config.url.trim_end_matches('/'));
    let url = match reqwest::Url::parse(&url) {
        Ok(mut url) => {
            url.query_pairs_mut()
                .append_pair("org", &config.org)
                .append_pair("bucket", &config.bucket)
                .append_pair("precision", "ms");
            url
        }
        Err(e) => {
            eprintln!("rho metrics: url {url}: {e}; not sending");
            return;
        }
    };
    let mut waiting: VecDeque<String> = VecDeque::new();
    let mut failing = false;
    let mut tick = tokio::time::interval(flush);
    loop {
        let closed = tokio::select! {
            line = rx.recv() => match line {
                Some(line) => {
                    waiting.push_back(line);
                    if waiting.len() > QUEUE {
                        waiting.pop_front();
                    }
                    // While failing, only the tick tries again.
                    if waiting.len() < BATCH || failing {
                        continue;
                    }
                    false
                }
                None => true,
            },
            _ = tick.tick() => false,
        };
        if !waiting.is_empty() {
            let body = waiting.iter().map(String::as_str).collect::<Vec<_>>();
            let sent = client
                .post(url.clone())
                .header("Authorization", format!("Token {}", config.token))
                .timeout(TIMEOUT)
                .body(body.join("\n"))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status);
            match sent {
                Ok(_) => {
                    waiting.clear();
                    if failing {
                        eprintln!("rho metrics: sending again");
                    }
                    failing = false;
                }
                Err(e) => {
                    if !failing {
                        eprintln!(
                            "rho metrics: sending to {}: {e:#}; keeping the points",
                            config.url
                        );
                    }
                    failing = true;
                }
            }
        }
        if closed {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn writes_line_protocol() {
        let line = Point::new("rho_request")
            .tag("model", "anthropic/claude x")
            .tag("source", "/home/a,b=c")
            .tag("empty", "")
            .int("input_tokens", 12)
            .float("cost_usd", 0.5)
            .float("nan", f64::NAN)
            .line(1000)
            .unwrap();
        assert_eq!(
            line,
            r"rho_request,model=anthropic/claude\ x,source=/home/a\,b\=c input_tokens=12i,cost_usd=0.5 1000"
        );
        assert_eq!(Point::new("x").tag("a", "b").line(1), None, "no fields");
        assert_eq!(json_len(&serde_json::json!({"a": "é"})), 10);
    }

    #[tokio::test]
    async fn sends_batches_and_retries() {
        let got: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let app = axum::Router::new().route(
            "/api/v2/write",
            axum::routing::post({
                let (got, calls) = (got.clone(), calls.clone());
                async move |q: axum::extract::RawQuery, h: axum::http::HeaderMap, body: String| {
                    // The first post fails.
                    if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        return axum::http::StatusCode::INTERNAL_SERVER_ERROR;
                    }
                    let auth = h["authorization"].to_str().unwrap().to_string();
                    got.lock()
                        .unwrap()
                        .push((format!("{} {auth}", q.0.unwrap()), body));
                    axum::http::StatusCode::NO_CONTENT
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let config = Config {
            url: format!("http://{addr}/"),
            org: "o".into(),
            bucket: "b".into(),
            token: "t".into(),
        };
        let (tx, rx) = mpsc::channel(QUEUE);
        let task = tokio::spawn(send_loop(
            reqwest::Client::new(),
            config,
            rx,
            Duration::from_millis(50),
        ));
        tx.send("a 1".into()).await.unwrap();
        tx.send("b 2".into()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send("c 3".into()).await.unwrap();
        drop(tx);
        task.await.unwrap();

        let got = got.lock().unwrap();
        assert!(calls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        assert_eq!(got[0].0, "org=o&bucket=b&precision=ms Token t");
        let all: Vec<&str> = got.iter().flat_map(|(_, b)| b.lines()).collect();
        assert_eq!(
            all,
            ["a 1", "b 2", "c 3"],
            "kept after the failure, once each"
        );
    }
}
