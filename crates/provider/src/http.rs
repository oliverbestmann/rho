//! Requests to model APIs, repeated while the server is busy.

use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, StatusCode};

const RETRIES: u32 = 4;
/// A server that asks for a longer wait (a used up limit) gets no retry.
const MAX_WAIT: Duration = Duration::from_secs(60);

/// A model API's answer with an error status.
#[derive(Debug)]
pub struct StatusError {
    pub status: StatusCode,
    pub message: String,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StatusError {}

/// For a request with a small answer.
pub(crate) const SHORT: Duration = Duration::from_secs(30);

/// A client that gives up on dead servers. The read timeout is for each read
/// and leaves room for a model that thinks before it answers.
pub fn client() -> Client {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(600))
        .build()
        .expect("HTTP client")
}

/// Sends `request`, again with growing pauses if the connection fails or the
/// server is overloaded, like Anthropic's SDK. Returns the last response.
pub(crate) async fn send(request: RequestBuilder) -> reqwest::Result<Response> {
    let mut pause = Duration::from_secs(1);
    for _ in 0..RETRIES {
        let again = request.try_clone().expect("the body is not a stream");
        let wait = match again.send().await {
            Ok(response) => match wait(&response, pause) {
                Some(wait) => {
                    eprintln!("rho: {}: {}, retrying", response.url(), response.status());
                    wait
                }
                None => return Ok(response),
            },
            Err(e) if e.is_connect() || e.is_request() && !e.is_timeout() => {
                eprintln!("rho: {e}, retrying");
                pause
            }
            Err(e) => return Err(e),
        };
        tokio::time::sleep(wait).await;
        pause *= 2;
    }
    request.send().await
}

/// How long to wait before the request is sent again; `None` if it should not be.
fn wait(response: &Response, pause: Duration) -> Option<Duration> {
    let header = |name| response.headers().get(name)?.to_str().ok();
    let status = response.status().as_u16();
    let retry = match header("x-should-retry") {
        Some(value) => value == "true",
        None => matches!(status, 408 | 409 | 429 | 500..),
    };
    let asked = header("retry-after").and_then(|v| v.parse().ok());
    let wait = asked.map_or(pause, Duration::from_secs);
    (retry && !response.status().is_success() && wait <= MAX_WAIT).then_some(wait)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    /// Sends a request to a server that gives `answers`; returns the last
    /// status and how many requests came.
    async fn statuses(answers: &'static [&str]) -> (u16, usize) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (count, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                count.send(()).unwrap();
                let end = "content-length: 0\r\nconnection: close\r\n\r\n";
                write!(stream, "HTTP/1.1 {answer}\r\n{end}").unwrap();
            }
        });
        let response = send(client().post(url).body("x")).await.unwrap();
        (response.status().as_u16(), requests.try_iter().count())
    }

    #[tokio::test]
    async fn a_busy_server_is_asked_again() {
        let busy = &[
            "429 Too Many Requests\r\nretry-after: 0",
            "529 Overloaded\r\nretry-after: 0",
            "200 OK",
        ];
        assert_eq!(statuses(busy).await, (200, 3));
        assert_eq!(statuses(&["400 Bad Request"]).await, (400, 1));
        let limit = &["429 Too Many Requests\r\nretry-after: 3600"];
        assert_eq!(statuses(limit).await, (429, 1));
        let final_error = &["500 Internal Server Error\r\nx-should-retry: false"];
        assert_eq!(statuses(final_error).await, (500, 1));
    }
}
