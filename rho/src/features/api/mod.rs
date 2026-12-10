//! The HTTP API for other applications under `/rho/v1` (`docs/api.md`).
//! Every request needs the token of an API user (`rho user`); the ACP token
//! does not open it, and API tokens open nothing else.

pub(crate) mod preset;
// Until the endpoints of `docs/api.md` step 4 use it.
#[allow(dead_code)]
pub(crate) mod start;
pub(crate) mod store;
pub(crate) mod users;

use std::path::Path;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};

use crate::engine::agent::Agent;
use crate::store::Store;
use store::ApiUser;

struct Api {
    store: Store,
}

/// The `/rho/v1` routes, or `None` if sessions are not saved.
pub(crate) fn router<S: Clone + Send + Sync + 'static>(agent: &Agent) -> Option<Router<S>> {
    let db = agent.sessions_db.as_ref()?;
    // shortcut: users live in the database of `/`; give them their own path if `sessions_db` ever splits by cwd.
    let store = match Store::open(db(Path::new("/"))) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("rho: no API for other applications: {e:#}");
            return None;
        }
    };
    let api = Arc::new(Api { store });
    let routes = Router::new()
        .route("/rho/v1/user", get(user))
        .route_layer(middleware::from_fn_with_state(api.clone(), authenticate))
        .with_state(api);
    Some(routes)
}

/// Finds the user of the bearer token and hands them to the handler.
async fn authenticate(State(api): State<Arc<Api>>, mut req: Request, next: Next) -> Response {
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
        let app: Router = router(&agent).unwrap();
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
