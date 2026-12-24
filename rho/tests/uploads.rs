//! Uploaded images reach the model with the prompt that names them, also a
//! queued or steered one (ADR 0101). Alone in this file, as it sets the
//! cache directory of the process.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, InitializeRequest, LoadSessionRequest, NewSessionRequest,
    PromptRequest, SessionId, SessionNotification, SessionUpdate, TextContent,
};
use agent_client_protocol::{Client, v1::ConnectionTo};
use futures::StreamExt;
use futures::stream::{self, BoxStream};
use rho::engine::agent::Agent;
use rho::provider::{
    Content, Event, ModelSpec, Provider, Request, Role, StopReason, ToolCallId, ToolName,
};
use rho::server::acp::Hub;
use tokio::sync::Semaphore;

mod common;
use common::{Scripted, text};

/// Answers a request once `go` has a permit.
struct Gated {
    inner: Arc<Scripted>,
    go: Arc<Semaphore>,
}

impl Provider for Gated {
    fn stream(
        &self,
        request: Request,
        before_send: &dyn Fn(&mut serde_json::Value),
    ) -> BoxStream<'static, anyhow::Result<Event>> {
        let events = self.inner.stream(request, before_send);
        let go = self.go.clone();
        stream::once(async move {
            go.acquire().await.unwrap().forget();
            events
        })
        .flatten()
        .boxed()
    }
}

#[derive(
    Debug, Clone, serde::Serialize, serde::Deserialize, agent_client_protocol::JsonRpcRequest,
)]
#[serde(rename_all = "camelCase")]
#[request(method = "_rho/queue", response = Empty)]
struct Queue {
    session_id: SessionId,
    text: String,
    steer: bool,
}

#[derive(
    Debug, Clone, serde::Serialize, serde::Deserialize, agent_client_protocol::JsonRpcResponse,
)]
struct Empty {}

type Seen = Arc<Mutex<Vec<String>>>;

/// User messages as their first word, images as "image".
fn record(seen: &Seen, update: SessionUpdate) {
    let SessionUpdate::UserMessageChunk(ContentChunk { content, .. }) = update else {
        return;
    };
    seen.lock().unwrap().push(match content {
        ContentBlock::Text(t) => word(&t.text),
        ContentBlock::Image(_) => "image".into(),
        other => format!("{other:?}"),
    });
}

fn word(text: &str) -> String {
    text.split_whitespace().next().unwrap_or_default().into()
}

macro_rules! client {
    ($seen:expr) => {{
        let seen = $seen.clone();
        Client.v1().on_receive_notification(
            async move |n: SessionNotification, _cx| {
                record(&seen, n.update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
    }};
}

async fn requests(inner: &Scripted, n: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while inner.requests.lock().unwrap().len() < n {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

/// Stores `bytes` like an upload and returns a prompt that names it.
fn upload(cache: &Path, id: char, bytes: &[u8]) -> String {
    let dir = cache.join("rho/uploads").join(id.to_string().repeat(32));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.png");
    std::fs::write(&path, bytes).unwrap();
    format!("Uploaded files:\n- `{}`", path.display())
}

#[tokio::test]
async fn uploaded_images_go_to_the_model() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: the only test of this process, and nothing reads the environment yet.
    unsafe { std::env::set_var("XDG_CACHE_HOME", dir.path()) };
    let mut png = vec![];
    image::RgbImage::new(3, 2)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let broken = upload(dir.path(), 'a', &png[..20]);
    let named = upload(dir.path(), 'b', &png);

    let done = |t: &str| vec![text(t), Event::Done(StopReason::EndTurn)];
    let call = vec![Event::Block(Content::ToolUse {
        id: ToolCallId::new("t0"),
        name: ToolName::new("Nope"),
        input: serde_json::json!({}),
    })];
    let inner = Scripted::new(vec![call, done("One."), done("Two.")]);
    let go = Arc::new(Semaphore::new(0));
    let provider = Arc::new(Gated {
        inner: inner.clone(),
        go: go.clone(),
    });
    let mut agent = Agent::new(provider, ModelSpec::new("test", "m"));
    let db = dir.path().join("sessions.db");
    agent.sessions_db = Some(Arc::new(move |_| db.clone()));
    let agent = Arc::new(agent);

    let live = Seen::default();
    let sid = client!(live)
        .connect_with(
            rho::server::acp::agent_in(agent.clone(), Arc::new(Hub::default()), false),
            async |cx: ConnectionTo<_>| {
                cx.send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                let sid = cx
                    .send_request(NewSessionRequest::new(dir.path()))
                    .block_task()
                    .await?
                    .session_id;
                let prompt = TextContent::new(format!("prompt {broken} {named}"));
                let prompt = PromptRequest::new(sid.clone(), vec![ContentBlock::Text(prompt)]);
                let pending = cx.send_request(prompt);
                requests(&inner, 1).await;
                for (word, steer) in [("queued", false), ("steered", true)] {
                    let queue = Queue {
                        session_id: sid.clone(),
                        text: format!("{word} {named}"),
                        steer,
                    };
                    cx.send_request(queue).block_task().await?;
                }
                go.add_permits(3);
                pending.block_task().await?;
                requests(&inner, 3).await;
                Ok(sid)
            },
        )
        .await
        .unwrap();

    // Each prompt with its text, which has the path, and then its image.
    let expected = ["prompt", "image", "steered", "image", "queued", "image"];
    let sent: Vec<String> = inner.requests.lock().unwrap()[2]
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .flat_map(|m| &m.content)
        .filter_map(|c| match c {
            Content::Text { text } if text.contains("uploads/") => Some(word(text)),
            Content::Image { .. } => Some("image".into()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, expected);
    // The sender knows the text of its prompt, but not the image.
    assert_eq!(*live.lock().unwrap(), expected[1..]);

    // A replay after a restart shows the same.
    let replayed = Seen::default();
    client!(replayed)
        .connect_with(
            rho::server::acp::agent_in(agent, Arc::new(Hub::default()), false),
            async |cx: ConnectionTo<_>| {
                cx.send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                cx.send_request(LoadSessionRequest::new(sid, dir.path()))
                    .block_task()
                    .await?;
                Ok(())
            },
        )
        .await
        .unwrap();
    assert_eq!(*replayed.lock().unwrap(), expected);
}
