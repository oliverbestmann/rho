//! Server-sent event streams, shared by the providers.

use anyhow::{Result, anyhow};
use futures::stream::{self, BoxStream, Stream};
use futures::{StreamExt, TryStreamExt};

use crate::Event;

/// Events of a streamed response; `send` makes the request, `feed` parses
/// the body chunks (e.g. `SseParser::feed`).
pub fn events(
    send: impl Future<Output = Result<reqwest::Response>> + Send + 'static,
    feed: impl FnMut(&[u8]) -> Vec<Result<Event>> + Send + 'static,
) -> BoxStream<'static, Result<Event>> {
    events_with(send, |_| None, feed)
}

/// `events`, starting with the event `head` makes of the response headers.
pub fn events_with(
    send: impl Future<Output = Result<reqwest::Response>> + Send + 'static,
    head: impl FnOnce(&reqwest::header::HeaderMap) -> Option<Event> + Send + 'static,
    feed: impl FnMut(&[u8]) -> Vec<Result<Event>> + Send + 'static,
) -> BoxStream<'static, Result<Event>> {
    let mut parts = Some((head, feed));
    stream::once(send)
        .map_ok(move |resp| {
            let (head, feed) = parts.take().expect("one response");
            let first = head(resp.headers()).map(Ok);
            stream::iter(first).chain(body(resp.bytes_stream().err_into(), feed))
        })
        .try_flatten()
        .boxed()
}

/// The events of the body `chunks`. A body that ends before the model is done
/// (a proxy or server closed the connection) is an error, not a full answer.
fn body<B: AsRef<[u8]>>(
    chunks: impl Stream<Item = Result<B>>,
    mut feed: impl FnMut(&[u8]) -> Vec<Result<Event>>,
) -> impl Stream<Item = Result<Event>> {
    let mut done = false;
    chunks
        .map(Some)
        .chain(stream::iter([None]))
        .flat_map(move |chunk| {
            let events = match chunk {
                Some(Ok(bytes)) => feed(bytes.as_ref()),
                Some(Err(e)) => vec![Err(e)],
                None if done => vec![],
                None => vec![Err(anyhow!("the model's answer ended early"))],
            };
            done |= events.iter().any(|e| matches!(e, Ok(Event::Done(_))));
            stream::iter(events)
        })
}

/// The `data:` payloads of the complete server-sent event lines in `buf`.
pub fn data(buf: &mut Vec<u8>, bytes: &[u8]) -> Vec<String> {
    buf.extend_from_slice(bytes);
    let mut out = Vec::new();
    while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = buf.drain(..=pos).collect();
        if let Some(data) = String::from_utf8_lossy(&line)
            .trim_end()
            .strip_prefix("data:")
            .map(str::trim)
            // OpenAI's end marker; Copilot sends it on Messages streams too.
            .filter(|data| *data != "[DONE]")
        {
            out.push(data.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StopReason;

    #[tokio::test]
    async fn a_body_without_the_end_of_the_answer_is_an_error() {
        let events = |chunks: &'static [&str]| {
            body(stream::iter(chunks).map(Ok), |bytes| {
                vec![Ok(match bytes {
                    b"end" => Event::Done(StopReason::EndTurn),
                    _ => Event::TextDelta("a".into()),
                })]
            })
            .map(|e| e.is_ok())
            .collect::<Vec<_>>()
        };
        assert_eq!(events(&["text", "end"]).await, [true, true]);
        assert_eq!(events(&["text"]).await, [true, false]);
        assert_eq!(events(&[]).await, [false]);
    }

    #[test]
    fn done_marker_is_ignored() {
        let mut buf = vec![];
        let data = data(
            &mut buf,
            b"data: {\"type\":\"message_stop\"}\n\ndata: [DONE]\n",
        );
        assert_eq!(data, [r#"{"type":"message_stop"}"#]);
    }
}
