//! The HTTP API for other applications under `/rho/v1` (ADR 0089).
//! Every request needs the token of an API user (`rho user`); the ACP token
//! does not open it, and API tokens open nothing else.

pub(crate) mod preset;
pub(crate) mod runs;
pub(crate) mod start;
pub(crate) mod store;
pub(crate) mod submit;
pub(crate) mod users;

use std::path::Path;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};

use crate::engine::agent::Agent;
use crate::server::acp::Hub;
use crate::store::Store;
use store::ApiUser;

/// The largest request body: 1 MB.
const MAX_BODY: usize = 1 << 20;

struct Api {
    store: Store,
    agent: Arc<Agent>,
    /// Sessions of the API open here, like the clients'.
    hub: Arc<Hub>,
    runs: Arc<runs::Runs>,
}

/// The `/rho/v1` routes, or `None` if sessions are not saved. Listeners
/// that share `hub` share the runs.
pub(crate) fn router<S: Clone + Send + Sync + 'static>(
    agent: &Arc<Agent>,
    hub: &Arc<Hub>,
) -> Option<Router<S>> {
    let db = agent.sessions_db.as_ref()?;
    // Users have no cwd. rho keeps all sessions in one database, so any path finds it.
    let store = match Store::open(db(Path::new("/"))) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("rho: no API for other applications: {e:#}");
            return None;
        }
    };
    let api = Arc::new(Api {
        store,
        agent: agent.clone(),
        hub: hub.clone(),
        runs: hub.state(),
    });
    let routes = Router::new()
        .route("/rho/v1/user", get(user))
        .route("/rho/v1/sessions", post(runs::start))
        .route("/rho/v1/sessions/{id}", get(runs::session))
        .route("/rho/v1/sessions/{id}/runs", post(runs::follow_up))
        .route("/rho/v1/runs/{id}", get(runs::run))
        .route("/rho/v1/runs/{id}/cancel", post(runs::cancel))
        .route_layer(middleware::from_fn_with_state(api.clone(), authenticate))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(api);
    Some(routes)
}

/// Finds the user of the bearer token and hands them to the handler. The
/// first request after a start marks the runs a restart cut off as failed.
async fn authenticate(State(api): State<Arc<Api>>, mut req: Request, next: Next) -> Response {
    let cleaned = api.runs.cleaned.get_or_init(async || {
        if let Err(e) = api.store.fail_running_api_runs().await {
            eprintln!("rho: interrupted API runs not marked: {e:#}");
        }
    });
    cleaned.await;
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.starts_with(users::TOKEN_PREFIX));
    let user = match token {
        Some(t) => api.store.api_user_by_token(users::hash(t.trim())).await,
        None => Ok(None),
    };
    match user {
        Ok(Some(user)) => {
            req.extensions_mut().insert(Arc::new(user));
            next.run(req).await
        }
        Ok(None) => error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or unknown token",
        ),
        Err(e) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &format!("{e:#}"),
        ),
    }
}

/// `GET /rho/v1/user`: the token's user and their settings.
async fn user(Extension(user): Extension<Arc<ApiUser>>) -> Response {
    json(StatusCode::OK, &*user)
}

fn json(status: StatusCode, body: &impl serde::Serialize) -> Response {
    let body = serde_json::to_string(body).expect("API bodies serialize");
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// `{"error": {"code", "message"}}`.
fn error(status: StatusCode, code: &str, message: &str) -> Response {
    let body = serde_json::json!({"error": {"code": code, "message": message}});
    json(status, &body)
}

/// An error answer: its status, code and message.
#[derive(Debug)]
pub(crate) struct Failure(StatusCode, &'static str, String);

impl Failure {
    fn bad_request(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, "invalid", message.into())
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self(StatusCode::FORBIDDEN, "forbidden", message.into())
    }

    fn too_many_runs(max_runs: u32) -> Self {
        let message = format!("the user has {max_runs} active runs, the most allowed");
        Self(StatusCode::TOO_MANY_REQUESTS, "too_many_runs", message)
    }

    /// Also for another user's ids, so they cannot be probed.
    fn not_found() -> Self {
        Self(StatusCode::NOT_FOUND, "not_found", "no such id".into())
    }
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            format!("{e:#}"),
        )
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        error(self.0, self.1, &self.2)
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use futures::stream::{self, BoxStream};

    use super::*;
    use crate::provider::{Event, ModelSpec, Provider, Request, StopReason};

    struct Echo;

    impl Provider for Echo {
        fn stream(
            &self,
            _: Request,
            _: &dyn Fn(&mut serde_json::Value),
        ) -> BoxStream<'static, anyhow::Result<Event>> {
            let events = [
                Event::TextDelta("ok".into()),
                Event::Done(StopReason::EndTurn),
            ];
            stream::iter(events.map(Ok)).boxed()
        }
    }

    #[tokio::test]
    async fn needs_a_user_token() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sessions.db");
        let mut agent = Agent::new(Arc::new(Echo), ModelSpec::new("test", "m"));
        let path = db.clone();
        agent.sessions_db = Some(Arc::new(move |_| path.clone()));
        let app: Router = router(&Arc::new(agent), &Arc::default()).unwrap();
        let token = "rho_secret";
        let store = Store::open(&db).unwrap();
        let user = ApiUser::new("crm", "/".into());
        store.add_api_user(user, users::hash(token)).await.unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/rho/v1/user", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::new();
        for auth in [None, Some("rho_wrong"), Some("secret")] {
            let mut req = http.get(&url);
            if let Some(a) = auth {
                req = req.bearer_auth(a);
            }
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), 401);
            let body: serde_json::Value = res.json().await.unwrap();
            assert_eq!(body["error"]["code"], "unauthorized");
        }
        let res = http.get(&url).bearer_auth(token).send().await.unwrap();
        assert_eq!(res.status(), 200);
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(
            (body["name"].as_str(), body["dir"].as_str()),
            (Some("crm"), Some("/"))
        );
        assert!(body.get("token_hash").is_none());
    }
}
