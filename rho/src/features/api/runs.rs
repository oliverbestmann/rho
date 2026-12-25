//! The sessions and runs of the API (ADR 0089): a run is
//! a turn of a session in the hub, started by a request and finished in
//! the background; requests can wait for it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use futures::future::{AbortHandle, AbortRegistration};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::preset::Preset;
use super::start::{self, Choice};
use super::store::{ApiRun, ApiSession, ApiUser, Finish, Started, Status};
use super::{Api, Failure, json, submit};
use crate::engine::extension::Context;
use crate::engine::feature::FeatureId;
use crate::provider::ModelSpec;
use crate::server::acp::rfc3339;
use crate::store::SessionId;

/// The longest `wait`, in seconds.
const MAX_WAIT: u64 = 600;

/// The runs of this process, shared by the daemon's listeners
/// (`Hub::state`).
#[derive(Default)]
pub(crate) struct Runs {
    active: Mutex<HashMap<String, Active>>,
    /// Set once the runs a restart cut off are marked failed.
    pub(super) cleaned: tokio::sync::OnceCell<()>,
}

/// A run of this process.
#[derive(Clone)]
struct Active {
    /// To wait for it: `true` once it finished.
    finished: watch::Receiver<bool>,
    /// Stops it, also before its turn started.
    cancel: AbortHandle,
}

/// `POST /rho/v1/sessions`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    preset: String,
    prompt: String,
    output: Option<Value>,
    workdir: Option<String>,
    #[serde(default)]
    features: Vec<FeatureId>,
    model: Option<ModelSpec>,
    title: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    wait: Option<u64>,
}

/// What a run asks of its turn.
struct Turn {
    prompt: String,
    /// The schema of `SubmitResult`, `None` for text output.
    schema: Option<Value>,
    features: Vec<FeatureId>,
    /// The user's `run_timeout` and `max_cost`.
    timeout: Duration,
    max_cost: Option<f64>,
}

/// The `max_cost` of the session's running run, in its `Context::state`.
#[derive(Default)]
pub(crate) struct Budget(Mutex<Option<Limit>>);

struct Limit {
    /// The session's cost when the run started.
    start: f64,
    max: f64,
    /// Set once the run cost more.
    passed: Option<String>,
}

impl Budget {
    pub(crate) fn begin(ctx: &Context, max: Option<f64>) {
        let start = ctx.session_info().cost;
        *ctx.state::<Budget>().0.lock().unwrap() = max.map(|max| Limit {
            start,
            max,
            passed: None,
        });
    }

    /// Stops the run once it cost more than its limit; `preset::Lock` calls
    /// it after each model request.
    pub(super) fn check(ctx: &Context) {
        let state = ctx.state::<Budget>();
        let mut limit = state.0.lock().unwrap();
        let Some(limit) = limit.as_mut().filter(|l| l.passed.is_none()) else {
            return;
        };
        let cost = ctx.session_info().cost - limit.start;
        if cost > limit.max {
            let passed = format!(
                "the run cost {cost:.4} USD, more than max_cost {} USD",
                limit.max
            );
            ctx.stop(passed.clone());
            limit.passed = Some(passed);
        }
    }

    /// Ends the limit; why the run passed it, if it did.
    pub(crate) fn end(ctx: &Context) -> Option<String> {
        ctx.state::<Budget>().0.lock().unwrap().take()?.passed
    }
}

/// `POST /rho/v1/sessions/{id}/runs`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowUp {
    prompt: String,
    output: Option<Value>,
    #[serde(default)]
    features: Vec<FeatureId>,
    wait: Option<u64>,
}

/// Starts a session from a preset with its first run.
pub(super) async fn start(
    State(api): State<Arc<Api>>,
    Extension(user): Extension<Arc<ApiUser>>,
    body: Bytes,
) -> Result<Response, Failure> {
    let req: Start = parse(&body)?;
    let wait = wait(req.wait)?;
    check_prompt(&req.prompt)?;
    check_tags(&req.tags)?;
    // Before the session exists; `launch` checks again, atomically.
    if api.store.active_api_runs(&user.name).await? >= user.max_runs {
        return Err(Failure::too_many_runs(user.max_runs));
    }
    let presets = api.presets()?;
    let output = output(req.output, presets.get(&req.preset))?;
    let choice = Choice {
        preset: req.preset,
        workdir: req.workdir,
        features: req.features,
        model: req.model,
    };
    let prepared = start::prepare(&api.agent, &api.store, &user, &presets, &choice).await?;
    let id = prepared.id.clone();
    // Before the session: a session of the API is never without its row,
    // which locks it to the preset when it opens again (`preset::Restore`).
    let session = ApiSession {
        id: id.clone(),
        user: user.name.clone(),
        preset: choice.preset,
        workdir: prepared.workdir.clone(),
        temp: prepared.temp,
    };
    api.store.add_api_session(session.clone()).await?;
    let agent = api.agent.clone();
    let ctx = (api.hub)
        .start_api_session(&api.agent, &session.workdir, move |frontend| async move {
            prepared.start(&agent, frontend).await
        })
        .await?;
    if let Some(title) = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        ctx.set_title(title);
    }
    if !req.tags.is_empty() {
        api.store.set_tags(&id, req.tags).await?;
    }
    let run = launch(&api, &user, &id, req.prompt, output, vec![]).await?;
    api.answer(&user, &run, wait).await
}

/// Continues a session of the user with a new run.
pub(super) async fn follow_up(
    State(api): State<Arc<Api>>,
    Extension(user): Extension<Arc<ApiUser>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, Failure> {
    let req: FollowUp = parse(&body)?;
    let wait = wait(req.wait)?;
    let id = SessionId::new(id);
    let session = api.own_session(&user, &id).await?;
    // Stored canonical: another session of the user may have replaced it
    // with a symlink that leads out of the user's directory.
    if session.workdir.canonicalize().ok().as_ref() != Some(&session.workdir) {
        return Err(Failure::bad_request(
            "the session's directory was deleted or replaced",
        ));
    }
    check_prompt(&req.prompt)?;
    // The user may have lost it since the session started.
    if !user.presets.contains(&session.preset) {
        return Err(Failure::forbidden(format!(
            "preset {} is not allowed",
            session.preset
        )));
    }
    start::check_features(&api.agent, &user, &req.features)?;
    let presets = api.presets()?;
    let output = output(req.output, presets.get(&session.preset))?;
    let run = launch(&api, &user, &id, req.prompt, output, req.features).await?;
    api.answer(&user, &run, wait).await
}

/// `GET /rho/v1/runs/{id}?wait=secs`.
pub(super) async fn run(
    State(api): State<Arc<Api>>,
    Extension(user): Extension<Arc<ApiUser>>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, Failure> {
    let secs = (query.iter().flat_map(|q| q.split('&')))
        .find_map(|p| p.strip_prefix("wait="))
        .map(|s| s.parse())
        .transpose()
        .map_err(|_| Failure::bad_request("wait must be a number of seconds"))?;
    api.answer(&user, &id, wait(secs)?).await
}

/// `GET /rho/v1/sessions/{id}`: the session and its runs, newest first.
pub(super) async fn session(
    State(api): State<Arc<Api>>,
    Extension(user): Extension<Arc<ApiUser>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let id = SessionId::new(id);
    let session = api.own_session(&user, &id).await?;
    let title = api.store.session(&id).await?.and_then(|s| s.title);
    let mut tags = api.store.tags(std::slice::from_ref(&id)).await?;
    let runs = api.store.api_runs(&id).await?;
    let body = json!({
        "id": id.as_str(),
        "preset": session.preset,
        "workdir": session.workdir,
        "title": title,
        "tags": tags.remove(&id).unwrap_or_default(),
        "runs": runs.iter().map(run_json).collect::<Vec<_>>(),
    });
    Ok(json(StatusCode::OK, &body))
}

/// `POST /rho/v1/runs/{id}/cancel`.
pub(super) async fn cancel(
    State(api): State<Arc<Api>>,
    Extension(user): Extension<Arc<ApiUser>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let run = api.own_run(&user, &id).await?;
    if run.status == Status::Running {
        let active = api.runs.active.lock().unwrap().get(&id).cloned();
        if let Some(active) = active {
            active.cancel.abort();
        }
        // The run's own end then finds it ended.
        api.store
            .finish_api_run(&id, Status::Cancelled, Finish::default())
            .await?;
    }
    api.answer(&user, &id, None).await
}

/// `Api::launch` in its own task: a client that disconnects drops the
/// handler, and a run saved as running would never start.
async fn launch(
    api: &Arc<Api>,
    user: &Arc<ApiUser>,
    id: &SessionId,
    prompt: String,
    output: Value,
    features: Vec<FeatureId>,
) -> Result<String, Failure> {
    let (api, user, id) = (api.clone(), user.clone(), id.clone());
    let task = async move { api.launch(&user, &id, prompt, output, features).await };
    tokio::spawn(task).await.map_err(anyhow::Error::from)?
}

impl Api {
    /// The presets in the config, read on each request like the users.
    fn presets(&self) -> Result<std::collections::BTreeMap<String, Preset>, Failure> {
        let dir = self
            .agent
            .config_dir
            .clone()
            .unwrap_or_else(crate::config_dir);
        Ok(super::preset::from_dir(&dir)?)
    }

    /// Session `id`, if it is one of `user`'s.
    async fn own_session(&self, user: &ApiUser, id: &SessionId) -> Result<ApiSession, Failure> {
        let session = self.store.api_session(id).await?;
        (session.filter(|s| s.user == user.name)).ok_or_else(Failure::not_found)
    }

    /// Run `id`, if it is one of `user`'s.
    async fn own_run(&self, user: &ApiUser, id: &str) -> Result<ApiRun, Failure> {
        let run = self.store.api_run(id).await?;
        (run.filter(|r| r.user == user.name)).ok_or_else(Failure::not_found)
    }

    /// Adds a run of `prompt` in session `id` and starts it in the
    /// background; `409` if the session has an active run.
    async fn launch(
        self: &Arc<Self>,
        user: &ApiUser,
        id: &SessionId,
        prompt: String,
        output: Value,
        features: Vec<FeatureId>,
    ) -> Result<String, Failure> {
        let schema = submit::schema(&output).map_err(Failure::bad_request)?;
        let random = getrandom::u64().map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
        let run = format!("run_{random:016x}");
        let started = (self.store)
            .start_api_run(&run, id, &user.name, user.max_runs, &output)
            .await?;
        match started {
            Started::Yes => {}
            Started::SessionBusy => {
                return Err(Failure(
                    StatusCode::CONFLICT,
                    "conflict",
                    "the session has an active run".into(),
                ));
            }
            Started::UserFull => return Err(Failure::too_many_runs(user.max_runs)),
        }
        let (done, finished) = watch::channel(false);
        let (cancel, registration) = AbortHandle::new_pair();
        let active = Active { finished, cancel };
        self.runs.active.lock().unwrap().insert(run.clone(), active);
        let (api, run_id, id) = (self.clone(), run.clone(), id.clone());
        let turn = Turn {
            prompt,
            schema,
            features,
            timeout: Duration::from_secs(user.run_timeout.into()),
            max_cost: user.max_cost,
        };
        tokio::spawn(api.execute(run_id, id, turn, registration, done));
        Ok(run)
    }

    /// Runs `turn` and saves how it ended, also if it panicked.
    async fn execute(
        self: Arc<Self>,
        run: String,
        id: SessionId,
        turn: Turn,
        cancel: AbortRegistration,
        done: watch::Sender<bool>,
    ) {
        let api = self.clone();
        let timeout = turn.timeout;
        let mut turn = tokio::spawn(async move { api.turn(&id, turn, cancel).await });
        let failed = |error| {
            let end = Finish {
                error: Some(error),
                ..Finish::default()
            };
            (Status::Failed, end)
        };
        let ended = match tokio::time::timeout(timeout, &mut turn).await {
            Ok(ended) => ended,
            Err(_) => {
                let active = self.runs.active.lock().unwrap().get(&run).cloned();
                active.inspect(|a| a.cancel.abort());
                let _ = turn.await;
                let limit = timeout.as_secs();
                Ok(Ok(Some(failed(format!("run_timeout of {limit} s passed")))))
            }
        };
        let (status, end) = match ended {
            Ok(Ok(Some(ended))) => ended,
            Ok(Ok(None)) => (Status::Cancelled, Finish::default()),
            Ok(Err(e)) => failed(format!("{e:#}")),
            Err(panic) => failed(format!("rho failed: {panic}")),
        };
        let saved = self.store.finish_api_run(&run, status, end).await;
        if let Err(e) = saved {
            eprintln!("rho: API run {run} not saved: {e:#}");
        }
        self.runs.active.lock().unwrap().remove(&run);
        let _ = done.send(true);
    }

    /// Opens the session if it is not, turns on the run's features and runs
    /// the turn, unless `cancel` stopped the run first. `None` if cancelled.
    async fn turn(
        &self,
        id: &SessionId,
        turn: Turn,
        cancel: AbortRegistration,
    ) -> anyhow::Result<Option<(Status, Finish)>> {
        let cancelled = cancel.handle();
        if cancelled.is_aborted() {
            return Ok(None);
        }
        let info = (self.store.session(id).await?).context("the session is gone")?;
        let ctx = self.hub.open_api_session(&self.agent, &info).await?;
        if cancelled.is_aborted() {
            return Ok(None);
        }
        let begin = || {
            for f in &turn.features {
                ctx.set_feature(f, true)?;
            }
            submit::begin(&ctx, turn.schema)?;
            Budget::begin(&ctx, turn.max_cost);
            Ok(())
        };
        let (mut job, mut passed) = (None, None);
        let end = || (job, passed) = (submit::end(&ctx), Budget::end(&ctx));
        let text = (self.hub)
            .api_turn(&self.agent, id.as_str(), turn.prompt, cancel, begin, end)
            .await;
        let Some(text) = text.transpose()? else {
            return Ok(None);
        };
        if let Some(passed) = passed {
            let end = Finish {
                text: Some(text),
                error: Some(passed),
                attempts: job.map_or(0, |j| j.attempts),
                ..Finish::default()
            };
            return Ok(Some((Status::Failed, end)));
        }
        let mut end = Finish {
            text: Some(text),
            ..Finish::default()
        };
        let Some(job) = job else {
            return Ok(Some((Status::Done, end)));
        };
        end.attempts = job.attempts;
        let status = match job.result {
            Some(_) => Status::Done,
            None => Status::Failed,
        };
        end.result = job.result;
        end.error = (status == Status::Failed)
            .then(|| job.error.unwrap_or_else(|| "no result submitted".into()));
        Ok(Some((status, end)))
    }

    /// Answers with run `id` of `user`: `200` if it ended, else `202`.
    /// With `wait`, a running run gets that long to end first.
    async fn answer(
        &self,
        user: &ApiUser,
        id: &str,
        wait: Option<Duration>,
    ) -> Result<Response, Failure> {
        let mut run = self.own_run(user, id).await?;
        let active = self.runs.active.lock().unwrap().get(id).cloned();
        if let (Some(wait), Some(Active { mut finished, .. }), Status::Running) =
            (wait, active, run.status)
        {
            let ended = async move { finished.wait_for(|done| *done).await.map(drop) };
            let _ = tokio::time::timeout(wait, ended).await;
            run = self.own_run(user, id).await?;
        }
        let status = match run.status {
            Status::Running => StatusCode::ACCEPTED,
            _ => StatusCode::OK,
        };
        Ok(json(status, &run_json(&run)))
    }
}

fn run_json(run: &ApiRun) -> Value {
    let [input, output, cache_read, cache_write] = run.tokens;
    json!({
        "id": run.id,
        "session_id": run.session_id.as_str(),
        "status": run.status.as_str(),
        "result": run.result,
        "text": run.text,
        "attempts": run.attempts,
        "error": run.error,
        "usage": {
            "input_tokens": input,
            "output_tokens": output,
            "cache_read_tokens": cache_read,
            "cache_write_tokens": cache_write,
        },
        "cost": run.cost,
        "created_at": rfc3339(run.created_at),
        "finished_at": run.finished_at.map(rfc3339),
    })
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(body).map_err(|e| Failure::bad_request(format!("body: {e}")))
}

fn wait(secs: Option<u64>) -> Result<Option<Duration>, Failure> {
    match secs {
        Some(s) if s > MAX_WAIT => Err(Failure::bad_request(format!(
            "wait is at most {MAX_WAIT} seconds"
        ))),
        s => Ok(s.map(Duration::from_secs)),
    }
}

fn check_prompt(prompt: &str) -> Result<(), Failure> {
    if prompt.trim().is_empty() {
        return Err(Failure::bad_request("prompt is empty"));
    }
    Ok(())
}

/// Tags of a request follow the `/tag:add` rules; the derived ones are
/// reserved.
fn check_tags(tags: &[String]) -> Result<(), Failure> {
    for tag in tags {
        if crate::store::derived_tag(tag) {
            return Err(Failure::bad_request(format!("tag {tag} is reserved")));
        }
        if !crate::engine::agent::valid_tag(tag) {
            return Err(Failure::bad_request(format!(
                "tag {tag}: a tag has letters, digits, `.`, `_`, `-` and `:`, \
                 starts with a letter or digit, at most 64"
            )));
        }
    }
    Ok(())
}

/// The run's output: the request's, else the preset's, else text.
fn output(asked: Option<Value>, preset: Option<&Preset>) -> Result<Value, Failure> {
    let output = (asked.or_else(|| preset?.output.clone())).unwrap_or(json!({"type": "text"}));
    submit::schema(&output).map_err(Failure::bad_request)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use futures::stream::{self, BoxStream};
    use reqwest::Method;

    use super::*;
    use crate::engine::agent::Agent;
    use crate::engine::extension::DynExtension;
    use crate::features::api::preset::{Lock, Restore};
    use crate::features::api::{router, users};
    use crate::provider::{
        Content, Event, ModelId, ModelInfo, Price, Provider, Request, StopReason, ToolCallId,
        ToolName, Usage,
    };
    use crate::server::acp::Hub;
    use crate::store::Store;

    /// Answers "ok", never if the last prompt says "slow" or the session
    /// says "hang", and panics if the last prompt says "panic". In a session that says "json-bad" it submits an
    /// invalid result, with "json-fix" a valid one after an invalid one.
    /// Each request of a session that says "costly" costs 1 USD.
    struct Gate;

    impl Provider for Gate {
        fn stream(
            &self,
            req: Request,
            _: &dyn Fn(&mut Value),
        ) -> BoxStream<'static, anyhow::Result<Event>> {
            // After a cancel the next prompt joins the dangling one.
            let last = req.messages.last().and_then(|m| m.content.last());
            assert!(!format!("{last:?}").contains("panic"), "a bug in a turn");
            let all = format!("{:?}", req.messages);
            if format!("{last:?}").contains("slow") || all.contains("hang") {
                return stream::pending().boxed();
            }
            let submit = |input: Value| {
                let id = ToolCallId::new(format!("c{}", req.messages.len()));
                let name = submit::NAME;
                Event::Block(Content::ToolUse { id, name, input })
            };
            let events = match () {
                _ if all.contains("json-fix") && format!("{last:?}").contains("does not match") => {
                    submit(json!({"a": 1}))
                }
                _ if all.contains("json-fix") || all.contains("json-bad") => {
                    submit(json!({"a": "x"}))
                }
                _ => Event::TextDelta("ok".into()),
            };
            let stop = match events {
                Event::Block(_) => StopReason::ToolUse,
                _ => StopReason::EndTurn,
            };
            let usage = Usage {
                output: u64::from(all.contains("costly")) * 1_000_000,
                ..Usage::default()
            };
            stream::iter([events, Event::Usage(usage), Event::Done(stop)].map(Ok)).boxed()
        }

        fn model_info(&self, id: &ModelId) -> Option<ModelInfo> {
            let price = Price {
                input: 0.0,
                output: 1.0,
                cache_read: 0.0,
                cache_write: 0.0,
            };
            Some(ModelInfo {
                id: id.clone(),
                name: "m".into(),
                context_window: 1_000_000,
                price: Some(price),
                price_above: None,
            })
        }
    }

    async fn serve(agent: &Arc<Agent>, hub: &Arc<Hub>) -> String {
        let app: axum::Router = router(agent, hub).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/rho/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    async fn call(method: Method, url: &str, token: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = reqwest::Client::new().request(method, url);
        req = req.bearer_auth(format!("{}{token}", users::TOKEN_PREFIX));
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.unwrap();
        (res.status().as_u16(), res.json().await.unwrap())
    }

    /// A daemon with preset `t`, users `crm` and `other`, user `tight` with
    /// one run of at most 1 s and 0.5 USD, and its URL.
    async fn setup() -> (tempfile::TempDir, Arc<Agent>, Store, Arc<Hub>, String) {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let config = dir.join("config");
        std::fs::create_dir_all(config.join(crate::config::DIR)).unwrap();
        let presets = json!({"presets": {"t": {"tools": ["Read"]}}});
        let file = config.join(crate::config::DIR).join("p.json");
        std::fs::write(file, presets.to_string()).unwrap();
        let db = dir.join("sessions.db");
        let mut agent = Agent::new(Arc::new(Gate), ModelSpec::new("test", "m"));
        let path = db.clone();
        agent.sessions_db = Some(Arc::new(move |_| path.clone()));
        agent.config_dir = Some(config.clone());
        let restore: Arc<dyn DynExtension> = Arc::new(Restore { config_dir: config });
        agent.extensions = [vec![restore], crate::builtin(), vec![Arc::new(Lock)]].concat();
        let agent = Arc::new(agent);
        let store = Store::open(&db).unwrap();
        for name in ["crm", "other", "tight"] {
            let mut user = ApiUser::new(name, dir.clone());
            user.presets = vec!["t".into()];
            if name == "tight" {
                (user.max_runs, user.run_timeout, user.max_cost) = (1, 1, Some(0.5));
            }
            let token = format!("{}{name}", users::TOKEN_PREFIX);
            store.add_api_user(user, users::hash(&token)).await.unwrap();
        }
        let hub = Arc::new(Hub::default());
        let url = serve(&agent, &hub).await;
        (home, agent, store, hub, url)
    }

    #[tokio::test]
    async fn no_run_in_a_directory_replaced_by_a_symlink() {
        let (home, _agent, _store, _hub, url) = setup().await;
        let sub = home.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let body = json!({"preset": "t", "prompt": "hi", "workdir": "sub", "wait": 10});
        let url = format!("{url}/sessions");
        let (_, run) = call(Method::POST, &url, "crm", Some(body)).await;
        let url = format!("{url}/{}/runs", run["session_id"].as_str().unwrap());
        let next = || {
            call(
                Method::POST,
                &url,
                "crm",
                Some(json!({"prompt": "again", "wait": 10})),
            )
        };
        assert_eq!(next().await.0, 200);
        std::fs::remove_dir(&sub).unwrap();
        std::os::unix::fs::symlink("/", &sub).unwrap();
        assert_eq!(next().await.0, 400);
    }

    #[tokio::test]
    async fn a_run_waits_for_another_turn_only_as_long_as_it_may() {
        let (_home, _agent, store, hub, url) = setup().await;
        let url = format!("{url}/sessions");
        let body = json!({"preset": "t", "prompt": "hi", "wait": 10});
        let (_, run) = call(Method::POST, &url, "tight", Some(body)).await;
        let sid = run["session_id"].as_str().unwrap();
        let url = format!("{url}/{sid}/runs");
        // Like a message from another session; its turn never ends.
        let ctx = hub.context(sid).unwrap();
        ctx.send("slow", true);
        while ctx.has_triggered() {
            tokio::task::yield_now().await;
        }
        let body = json!({"prompt": "again", "wait": 10});
        let (_, run) = call(Method::POST, &url, "tight", Some(body.clone())).await;
        assert!(
            run["error"].as_str().unwrap().contains("run_timeout"),
            "{run}"
        );

        let mut user = store.api_user("tight").await.unwrap().unwrap();
        user.presets.clear();
        store.update_api_user(user).await.unwrap();
        let (status, _) = call(Method::POST, &url, "tight", Some(body)).await;
        assert_eq!(status, 403, "the user lost the preset");
    }

    #[tokio::test]
    async fn limits() {
        let (_home, _, _, _, url) = setup().await;
        let sessions = format!("{url}/sessions");
        let start = |prompt: &str| {
            let body = json!({"preset": "t", "prompt": prompt});
            call(Method::POST, &sessions, "tight", Some(body))
        };
        let (status, costly) = start("costly").await;
        assert_eq!(status, 202, "{costly}");
        let costly = format!("{url}/runs/{}?wait=10", costly["id"].as_str().unwrap());
        let (_, costly) = call(Method::GET, &costly, "tight", None).await;
        assert_eq!(costly["status"], "failed", "{costly}");
        assert!(
            costly["error"].as_str().unwrap().contains("max_cost"),
            "{costly}"
        );

        let (_, slow) = start("hang").await;
        let (status, full) = start("hi").await;
        assert_eq!(status, 429, "{full}");
        let slow = format!("{url}/runs/{}?wait=10", slow["id"].as_str().unwrap());
        let (_, slow) = call(Method::GET, &slow, "tight", None).await;
        assert_eq!(slow["status"], "failed", "{slow}");
        assert!(
            slow["error"].as_str().unwrap().contains("run_timeout"),
            "{slow}"
        );

        let big = json!({"preset": "t", "prompt": "x".repeat(1 << 20)});
        let res = reqwest::Client::new()
            .post(&sessions)
            .bearer_auth(format!("{}tight", users::TOKEN_PREFIX))
            .json(&big)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 413);
    }

    #[tokio::test]
    async fn json_results() {
        let (_home, _, _, _, url) = setup().await;
        let url = format!("{url}/sessions");
        let schema = json!({"type": "object", "properties": {"a": {"type": "number"}},
            "required": ["a"]});
        let output = json!({"type": "json", "schema": schema});
        let start = |prompt: &str, output: &Value| {
            let body = json!({"preset": "t", "prompt": prompt, "output": output, "wait": 10});
            call(Method::POST, &url, "crm", Some(body))
        };
        let (status, fixed) = start("json-fix", &output).await;
        assert_eq!(
            (status, fixed["status"].as_str()),
            (200, Some("done")),
            "{fixed}"
        );
        assert_eq!(
            (&fixed["result"], &fixed["attempts"]),
            (&json!({"a": 1}), &json!(2))
        );

        let (_, bad) = start("json-bad", &output).await;
        assert_eq!(
            (bad["status"].as_str(), &bad["attempts"]),
            (Some("failed"), &json!(3)),
            "{bad}"
        );
        assert!(
            bad["error"].as_str().unwrap().contains("not of type"),
            "{bad}"
        );

        let (_, lazy) = start("json-lazy", &output).await;
        assert_eq!(
            (lazy["status"].as_str(), &lazy["attempts"]),
            (Some("failed"), &json!(2)),
            "{lazy}"
        );
        assert_eq!(lazy["text"], "ok");

        let (_, text) = start("plain", &json!({"type": "text"})).await;
        assert_eq!(
            (&text["result"], &text["attempts"]),
            (&Value::Null, &json!(0)),
            "{text}"
        );
        let string = json!({"type": "json", "schema": {"type": "string"}});
        assert_eq!(start("hi", &string).await.0, 400);
    }

    #[tokio::test]
    async fn sessions_and_runs() {
        let (_home, agent, store, hub, url) = setup().await;
        let post = |path: &str, token: &'static str, body: Value| {
            let url = format!("{url}{path}");
            async move { call(Method::POST, &url, token, Some(body)).await }
        };
        let get = |path: &str, token: &'static str| {
            let url = format!("{url}{path}");
            async move { call(Method::GET, &url, token, None).await }
        };

        let start = json!({"preset": "t", "prompt": "hi", "wait": 10,
            "title": "Ticket 1", "tags": ["ticket"]});
        let (status, run) = post("/sessions", "crm", start).await;
        assert_eq!(
            (status, run["status"].as_str()),
            (200, Some("done")),
            "{run}"
        );
        assert_eq!(run["text"], "ok");
        let sid = run["session_id"].as_str().unwrap().to_string();
        for (body, code) in [
            (json!({"preset": "t", "prompt": "hi", "tags": ["api"]}), 400),
            (
                json!({"preset": "t", "prompt": "hi", "tags": ["preset:x"]}),
                400,
            ),
            (json!({"preset": "t", "prompt": " "}), 400),
            (json!({"preset": "t", "prompt": "hi", "wait": 601}), 400),
            (json!({"preset": "t", "prompt": "hi", "tools": []}), 400),
            (json!({"preset": "x", "prompt": "hi"}), 403),
        ] {
            assert_eq!(
                post("/sessions", "crm", body.clone()).await.0,
                code,
                "{body}"
            );
        }

        let session = format!("/sessions/{sid}");
        assert_eq!(get(&session, "other").await.0, 404);
        let (status, info) = get(&session, "crm").await;
        assert_eq!(status, 200);
        assert_eq!(
            (info["title"].as_str(), info["preset"].as_str()),
            (Some("Ticket 1"), Some("t"))
        );
        assert_eq!(
            info["tags"],
            json!(["api", "preset:t", "ticket", "user:crm"])
        );
        assert_eq!(info["runs"].as_array().unwrap().len(), 1);

        // A slow run: a second one conflicts until it is cancelled.
        let runs = format!("{session}/runs");
        let (status, slow) = post(&runs, "crm", json!({"prompt": "slow"})).await;
        assert_eq!((status, slow["status"].as_str()), (202, Some("running")));
        assert!(
            hub.context(&sid)
                .unwrap()
                .tool_available(&ToolName::new("Read"))
        );
        assert_eq!(post(&runs, "other", json!({"prompt": "hi"})).await.0, 404);
        assert_eq!(post(&runs, "crm", json!({"prompt": "hi"})).await.0, 409);
        let slow_url = format!("/runs/{}", slow["id"].as_str().unwrap());
        assert_eq!(get(&format!("{slow_url}?wait=1"), "crm").await.0, 202);
        assert_eq!(
            post(&format!("{slow_url}/cancel"), "other", json!({}))
                .await
                .0,
            404
        );
        let (status, cancelled) = post(&format!("{slow_url}/cancel"), "crm", json!({})).await;
        assert_eq!(
            (status, cancelled["status"].as_str()),
            (200, Some("cancelled"))
        );
        let (status, next) = post(&runs, "crm", json!({"prompt": "again", "wait": 10})).await;
        assert_eq!((status, next["text"].as_str()), (200, Some("ok")), "{next}");

        // A panic fails the run and leaves the session free for the next.
        let (status, failed) = post(&runs, "crm", json!({"prompt": "panic", "wait": 10})).await;
        assert_eq!((status, failed["status"].as_str()), (200, Some("failed")));
        assert!(
            failed["error"]
                .as_str()
                .unwrap()
                .contains("a bug in a turn")
        );
        let (status, next) = post(&runs, "crm", json!({"prompt": "fine", "wait": 10})).await;
        assert_eq!((status, next["text"].as_str()), (200, Some("ok")), "{next}");

        // A restart: a run left running fails, the session opens again,
        // still locked to its preset.
        let text = json!({"type": "text"});
        let id = SessionId::new(sid.clone());
        let started = store.start_api_run("run_cut", &id, "crm", 2, &text).await;
        assert_eq!(started.unwrap(), Started::Yes);
        let hub = Arc::new(Hub::default());
        let url = serve(&agent, &hub).await;
        let (_, cut) = call(Method::GET, &format!("{url}/runs/run_cut"), "crm", None).await;
        assert_eq!(cut["status"], "failed");
        assert_eq!(cut["error"], "interrupted by a restart");
        let body = json!({"prompt": "after", "wait": 10});
        let (status, after) = call(Method::POST, &format!("{url}{runs}"), "crm", Some(body)).await;
        assert_eq!(
            (status, after["text"].as_str()),
            (200, Some("ok")),
            "{after}"
        );
        let ctx = hub.context(&sid).unwrap();
        assert!(!ctx.tool_available(&ToolName::new("Bash")), "still locked");

        // A run cancelled before its turn starts does not start it.
        let api = Arc::new(Api {
            store: store.clone(),
            agent: agent.clone(),
            hub: hub.clone(),
            runs: hub.state(),
        });
        let started = store.start_api_run("run_early", &id, "crm", 2, &text).await;
        assert_eq!(started.unwrap(), Started::Yes);
        let (cancel, registration) = AbortHandle::new_pair();
        cancel.abort();
        let early = Turn {
            prompt: "early".into(),
            schema: None,
            features: vec![],
            timeout: Duration::from_secs(60),
            max_cost: None,
        };
        let done = watch::channel(false).0;
        (api.execute("run_early".into(), id, early, registration, done)).await;
        let early = store.api_run("run_early").await.unwrap().unwrap();
        assert_eq!((early.status, early.text), (Status::Cancelled, None));
    }
}
