//! Agent Client Protocol frontend: exposes the agent loop to editors (Zed).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate,
    CancelNotification, CloseSessionRequest, CloseSessionResponse, ConfigOptionUpdate,
    ContentBlock, ContentChunk, EmbeddedResourceResource, Implementation, InitializeRequest,
    InitializeResponse, ListSessionsRequest, ListSessionsResponse, LoadSessionRequest,
    LoadSessionResponse, McpCapabilities, NewSessionRequest, NewSessionResponse,
    PromptCapabilities, PromptRequest, PromptResponse, ResumeSessionRequest, ResumeSessionResponse,
    SessionAdditionalDirectoriesCapabilities, SessionCapabilities, SessionCloseCapabilities,
    SessionId, SessionInfo as AcpSessionInfo, SessionListCapabilities, SessionNotification,
    SessionResumeCapabilities, SessionUpdate, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, StopReason, TextContent, UnstructuredCommandInput,
};
use agent_client_protocol::{Client, ConnectTo, Error, v1::ConnectionTo, v1::Responder};
use futures::future::{AbortHandle, AbortRegistration, Abortable};

use crate::engine::agent::{Agent, Session, push_user};
use crate::engine::extension::{Context, ProfileId};
use crate::provider::{self, Content, ImageSource, NoteType};
use crate::server::uploads;
use crate::store::{self, Store};

mod api;
mod config;
mod cwd;
mod dirs;
mod frontend;
mod hub;
mod images;
mod join;
mod load;
mod mcp;
mod message;
mod queue;
mod seen;
mod shell;
mod stats;
mod tasks;
mod titles;
mod update;

use config::{PROFILE_OPTION, config_options, set_config};
use frontend::{AcpFrontend, To, Viewer};
use hub::Entry;
pub use hub::Hub;
use load::{Replay, attach};
pub(crate) use message::{Message, daemon, deliver};
pub(crate) use update::fenced;
use update::{image_block, meta, to_stop, turn_usage};

/// The answer to a command that ends or changes a session with work left.
const NOT_IDLE: &str = "wait until the turn and the queued prompts are done";

type SharedSession = Arc<tokio::sync::Mutex<Session>>;

/// One ACP connection, unique in the process.
type ConnId = u64;

static NEXT_CONN: AtomicU64 = AtomicU64::new(0);

/// What the client told us in `initialize`.
#[derive(Default)]
struct ClientCaps {
    /// Can show elicitation forms.
    forms: AtomicBool,
    /// Understands Zed's `_meta` terminal output for tool calls.
    terminal_output: AtomicBool,
    /// Fetches tool call images with `_rho/image`: `_meta.rho.imageRefs`.
    image_refs: AtomicBool,
}

/// One connection's view: the agent, the shared hub and what this client
/// can do.
struct State {
    agent: Arc<Agent>,
    hub: Arc<Hub>,
    conn: ConnId,
    caps: ClientCaps,
    /// The web client's connection: new sessions only under `$HOME` or `/tmp`.
    web_limits: bool,
    /// The earlier tasks the client opened, see `titles::view`.
    views: Mutex<HashMap<SessionId, Arc<AcpFrontend>>>,
}

impl State {
    /// A viewer for `cx` that knows the session as `sid`, ready after the
    /// response (`AcpFrontend::ready`). While the session `starts`, its
    /// updates are held until then.
    fn viewer(&self, cx: &ConnectionTo<Client>, sid: &SessionId, starts: bool) -> Viewer {
        Viewer {
            conn: self.conn,
            sid: sid.clone(),
            cx: cx.clone(),
            forms: self.caps.forms.load(Ordering::Relaxed),
            terminal: self.caps.terminal_output.load(Ordering::Relaxed),
            image_refs: self.caps.image_refs.load(Ordering::Relaxed),
            share_key: self.hub.share_key.filter(|_| self.web_limits),
            web: self.web_limits,
            ready: false,
            held: starts.then(Vec::new),
        }
    }
}

/// The handlers own the state, so it goes when the connection ends.
impl Drop for State {
    fn drop(&mut self) {
        for sid in self.hub.detach(self.conn) {
            next_queued(&self.agent, &self.hub, &sid, None, None);
        }
    }
}

/// Builds the ACP agent with its own hub; connect it to a transport, e.g.
/// `Stdio::new()`.
pub fn agent(agent: Arc<Agent>) -> impl ConnectTo<Client> {
    agent_in(agent, Arc::default(), false)
}

/// Builds the ACP agent for one connection; connections on the same `hub`
/// share open sessions. `web_limits`: see `State`.
pub fn agent_in(agent: Arc<Agent>, hub: Arc<Hub>, web_limits: bool) -> impl ConnectTo<Client> {
    let state = Arc::new(State {
        agent,
        hub,
        conn: NEXT_CONN.fetch_add(1, Ordering::Relaxed),
        caps: ClientCaps::default(),
        web_limits,
        views: Mutex::default(),
    });
    let (init_state, new_state, prompt_state, config_state, cancel_state) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    let (load_state, resume_state, list_state) = (state.clone(), state.clone(), state.clone());
    let (queue_state, unqueue_state, image_state) = (state.clone(), state.clone(), state.clone());
    let (stats_state, usage_state) = (state.clone(), state.clone());
    let (tasks_state, stop_task_state) = (state.clone(), state.clone());
    let seen_state = state.clone();
    let titles_state = state.clone();
    let fork_state = state.clone();
    let close_state = state;

    agent_client_protocol::Agent
        .v1()
        .name("rho")
        .on_receive_request(
            async move |req: InitializeRequest, responder: Responder<InitializeResponse>, _cx| {
                let caps = &req.client_capabilities;
                init_state.caps.forms.store(
                    caps.elicitation.as_ref().is_some_and(|e| e.supports_form()),
                    Ordering::Relaxed,
                );
                init_state.caps.terminal_output.store(
                    caps.meta
                        .as_ref()
                        .and_then(|m| m.get("terminal_output"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    Ordering::Relaxed,
                );
                init_state.caps.image_refs.store(
                    caps.meta
                        .as_ref()
                        .and_then(|m| m.get("rho")?.get("imageRefs")?.as_bool())
                        .unwrap_or(false),
                    Ordering::Relaxed,
                );
                let saved = init_state.agent.sessions_db.is_some();
                let mut sessions = SessionCapabilities::new()
                    .additional_directories(SessionAdditionalDirectoriesCapabilities::new())
                    .close(SessionCloseCapabilities::new());
                if saved {
                    sessions = sessions
                        .list(SessionListCapabilities::new())
                        .resume(SessionResumeCapabilities::new());
                }
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(
                            AgentCapabilities::new()
                                .load_session(saved)
                                .mcp_capabilities(McpCapabilities::new().http(true))
                                .prompt_capabilities(
                                    PromptCapabilities::new().image(true).embedded_context(true),
                                )
                                .session_capabilities(sessions),
                        )
                        .agent_info(Implementation::new("rho", env!("CARGO_PKG_VERSION"))),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: NewSessionRequest,
                        responder: Responder<NewSessionResponse>,
                        cx: ConnectionTo<Client>| {
                if new_state.web_limits {
                    let roots = dirs::roots();
                    let checked = std::iter::once(&req.cwd)
                        .chain(&req.additional_directories)
                        .try_for_each(|d| dirs::allowed(d, &roots).map(drop));
                    if let Err(e) = checked {
                        return responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}")));
                    }
                }
                // Unique across processes: sessions are stored by id.
                let id = store::SessionId::generate();
                let sid = SessionId::new(id.as_str());
                let (agent, state) = (new_state.agent.clone(), new_state.clone());
                // Extension session_start hooks are async; keep them off the dispatch loop.
                cx.clone().spawn(async move {
                    let frontend = AcpFrontend::new(&req.cwd);
                    // session_start hooks must not ask: questions wait for the response.
                    frontend.attach(state.viewer(&cx, &sid, true));
                    let started = agent
                        .start_session(id, req.cwd, req.additional_directories, frontend.clone())
                        .await;
                    let session = match started {
                        Ok(s) => s,
                        Err(e) => return responder.respond_with_internal_error(format!("{e:#}")),
                    };
                    mcp::set(&session.ctx, req.mcp_servers);
                    let (options, commands) = (
                        frontend.remember(config_options(&session)),
                        commands(&agent, &session),
                    );
                    if let Some(dirs) = session.dirs_notice() {
                        session
                            .ctx
                            .notify(NoteType::Info, "Additional directories", &dirs, false);
                    }
                    register(
                        &agent,
                        &state.hub,
                        &sid,
                        session,
                        frontend.clone(),
                        commands.clone(),
                    );
                    responder
                        .respond(NewSessionResponse::new(sid.clone()).config_options(options))?;
                    frontend.ready(state.conn);
                    send_commands(&cx, &sid, commands)
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: LoadSessionRequest,
                        responder: Responder<LoadSessionResponse>,
                        cx: ConnectionTo<Client>| {
                let (agent, state) = (load_state.agent.clone(), load_state.clone());
                cx.clone().spawn(async move {
                    let (sid, cwd, dirs) = (req.session_id, req.cwd, req.additional_directories);
                    let replay = Replay::of_load(req.meta.as_ref());
                    if let Some(part) = titles::parse(&sid)
                        && let Replay::Since(since) = replay
                    {
                        return match titles::view(&state, &cx, &sid, part, &cwd, since).await {
                            Ok(frontend) => {
                                responder.respond(LoadSessionResponse::new())?;
                                frontend.ready(state.conn);
                                Ok(())
                            }
                            Err(e) => responder.respond_with_internal_error(format!("{e:#}")),
                        };
                    }
                    let respond = |o| LoadSessionResponse::new().config_options(o);
                    let servers = req.mcp_servers;
                    attach(
                        &agent, &state, &cx, sid, cwd, dirs, replay, servers, responder, respond,
                    )
                    .await
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: ResumeSessionRequest,
                        responder: Responder<ResumeSessionResponse>,
                        cx: ConnectionTo<Client>| {
                let (agent, state) = (resume_state.agent.clone(), resume_state.clone());
                cx.clone().spawn(async move {
                    let (sid, cwd, dirs) = (req.session_id, req.cwd, req.additional_directories);
                    let respond = |o| ResumeSessionResponse::new().config_options(o);
                    attach(
                        &agent,
                        &state,
                        &cx,
                        sid,
                        cwd,
                        dirs,
                        Replay::Nothing,
                        req.mcp_servers,
                        responder,
                        respond,
                    )
                    .await
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: ListSessionsRequest,
                        responder: Responder<ListSessionsResponse>,
                        cx: ConnectionTo<Client>| {
                let (agent, hub) = (list_state.agent.clone(), list_state.hub.clone());
                cx.spawn(async move {
                    match list_sessions(&agent, &hub, req).await {
                        Ok(list) => responder.respond(list),
                        Err(e) => responder.respond_with_internal_error(format!("{e:#}")),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: CloseSessionRequest,
                        responder: Responder<CloseSessionResponse>,
                        _cx| {
                close_state.hub.close(&req.session_id, close_state.conn);
                close_state.views.lock().unwrap().remove(&req.session_id);
                responder.respond(CloseSessionResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: PromptRequest,
                        responder: Responder<PromptResponse>,
                        cx: ConnectionTo<Client>| {
                if prompt_state.hub.api_run(&req.session_id) {
                    return responder.respond_with_error(api_run_error());
                }
                match slash_command(&req.prompt) {
                    Some((join::COMMAND, target)) => {
                        let (agent, state) = (prompt_state.agent.clone(), prompt_state.clone());
                        let sid = req.session_id;
                        return cx.clone().spawn(async move {
                            join::join(&agent, &state, &cx, sid, target, responder).await
                        });
                    }
                    Some((name @ (cwd::CHANGE | cwd::ADD), arg)) => {
                        let (agent, state) = (prompt_state.agent.clone(), prompt_state.clone());
                        let (sid, name) = (req.session_id, name.to_string());
                        return cx.clone().spawn(async move {
                            cwd::run(&agent, &state, &cx, sid, &name, arg, responder).await
                        });
                    }
                    _ => {}
                }
                let conn = prompt_state.conn;
                let Some((session, frontend, run, registration)) =
                    prompt_state.hub.start_run(&req.session_id, Some(conn))
                else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                let (hub, sid) = (prompt_state.hub.clone(), req.session_id.clone());
                echo_prompt(&hub, &sid, &frontend, &req.prompt, Some(conn));
                let agent = prompt_state.agent.clone();
                // Not on the connection: the turn goes on if it drops, and
                // cancel notifications get through.
                tokio::spawn(async move {
                    let mut session = session.lock().await;
                    let usage_before = session.usage;
                    let result =
                        turn(&agent, &mut session, &frontend, req.prompt, registration).await;
                    let usage = turn_usage(session.usage - usage_before);
                    drop(session);
                    next_queued(&agent, &hub, &sid, Some(ended_normally(&result)), Some(run));
                    // The connection may be gone; the session is saved anyway.
                    let _ = match result {
                        Some(Ok(stop)) => {
                            responder.respond(PromptResponse::new(to_stop(stop)).usage(usage))
                        }
                        Some(Err(e)) => responder.respond_with_internal_error(format!("{e:#}")),
                        None => responder
                            .respond(PromptResponse::new(StopReason::Cancelled).usage(usage)),
                    };
                });
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: SetSessionConfigOptionRequest,
                        responder: Responder<SetSessionConfigOptionResponse>,
                        _cx| {
                let Some((session, ctx, frontend)) =
                    config_state.hub.session(&req.session_id, config_state.conn)
                else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                // A running turn picks it up with its next request.
                if *req.config_id.0 == *PROFILE_OPTION {
                    let value = req.value.as_value_id().map(|v| v.0.to_string());
                    return match ctx.set_profile(&ProfileId::new(value.unwrap_or_default())) {
                        Ok(()) => responder
                            .respond(SetSessionConfigOptionResponse::new(frontend.options())),
                        Err(e) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                    };
                }
                let agent = config_state.agent.clone();
                let conn = config_state.conn;
                // Waits for a running turn: the change applies from the next one. Not
                // `cx.spawn`, which ends with the connection and would drop the change.
                tokio::spawn(async move {
                    let mut session = session.lock().await;
                    let reconfigured = agent.reconfigure(&mut session).await;
                    let result = set_config(&agent, &mut session, &req);
                    if reconfigured || result.is_ok() {
                        session.save().await;
                    }
                    match result {
                        Ok(()) => {
                            let options = frontend.remember(config_options(&session));
                            // The other viewers' selectors would stay stale.
                            frontend.send_update(
                                SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(
                                    options.clone(),
                                )),
                                To::Except(conn),
                            );
                            responder.respond(SetSessionConfigOptionResponse::new(options))
                        }
                        Err(e) => {
                            if reconfigured {
                                frontend.publish_options(config_options(&session), To::All);
                            }
                            responder
                                .respond_with_error(Error::invalid_params().data(format!("{e:#}")))
                        }
                    }
                });
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: dirs::DirsRequest, responder: Responder<dirs::DirsResponse>, cx| {
                cx.spawn(async move {
                    let found =
                        tokio::task::spawn_blocking(move || dirs::dirs(&req.path, &dirs::roots()))
                            .await;
                    match found {
                        Ok(Ok(r)) => responder.respond(r),
                        Ok(Err(e)) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                        Err(e) => responder.respond_with_internal_error(format!("{e:#}")),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: dirs::MkdirRequest, responder: Responder<dirs::MkdirResponse>, _cx| {
                match dirs::mkdir(&req.path, &dirs::roots()) {
                    Ok(dir) => responder.respond(dirs::MkdirResponse { dir }),
                    Err(e) => {
                        responder.respond_with_error(Error::invalid_params().data(format!("{e:#}")))
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: queue::QueueRequest,
                        responder: Responder<queue::QueueResponse>,
                        _cx| {
                let (hub, sid) = (&queue_state.hub, &req.session_id);
                if hub.api_run(sid) {
                    return responder.respond_with_error(api_run_error());
                }
                // They answer the connection that sent them with another
                // session, which a queued one cannot.
                let block = [ContentBlock::from(req.text.as_str())];
                if let Some((name @ (join::COMMAND | cwd::CHANGE | cwd::ADD), _)) =
                    slash_command(&block)
                {
                    return responder.respond_with_error(Error::invalid_params().data(format!(
                        "/{name} cannot wait in the queue; send it when the turn is done"
                    )));
                }
                if req.steer {
                    if !steer(hub, sid, queue_state.conn, req.text).await {
                        return responder
                            .respond_with_error(Error::invalid_params().data("unknown session"));
                    }
                    return responder.respond(queue::QueueResponse {});
                }
                if !hub.enqueue(sid, queue_state.conn, req.text, req.first) {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                }
                // Starts it if the session is idle.
                next_queued(&queue_state.agent, hub, sid, None, None);
                responder.respond(queue::QueueResponse {})
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: queue::UnqueueRequest,
                        responder: Responder<queue::QueueResponse>,
                        _cx| {
                let (hub, sid, conn) = (&unqueue_state.hub, &req.session_id, unqueue_state.conn);
                if (req.steer || req.now) && hub.api_run(sid) {
                    return responder.respond_with_error(api_run_error());
                }
                if req.now {
                    if !hub.run_now(sid, conn, req.id) {
                        return responder
                            .respond_with_error(Error::invalid_params().data("unknown session"));
                    }
                    // If nothing ran.
                    next_queued(&unqueue_state.agent, hub, sid, None, None);
                    return responder.respond(queue::QueueResponse {});
                }
                let Some(text) = hub.unqueue(sid, conn, req.id) else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                if req.steer
                    && let Some(text) = text
                {
                    steer(hub, sid, conn, text).await;
                }
                responder.respond(queue::QueueResponse {})
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: images::ImageRequest,
                        responder: Responder<images::ImageResponse>,
                        _cx| {
                let session = image_state.hub.session(&req.session_id, image_state.conn);
                let frontend = session.map(|(_, _, frontend)| frontend).or_else(|| {
                    let views = image_state.views.lock().unwrap();
                    views.get(&req.session_id).cloned()
                });
                let image = frontend.and_then(|f| f.image(&req.uri));
                match image {
                    Some(i) => responder.respond(images::ImageResponse {
                        mime_type: i.mime_type,
                        data: i.data,
                    }),
                    None => {
                        responder.respond_with_error(Error::invalid_params().data("unknown image"))
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: tasks::TasksRequest,
                        responder: Responder<tasks::TasksResponse>,
                        _cx| {
                let Some((_, ctx, _)) = tasks_state.hub.session(&req.session_id, tasks_state.conn)
                else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                let tasks = crate::features::background_task::running(&ctx, true);
                responder.respond(tasks::TasksResponse { tasks })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: seen::SeenRequest,
                        responder: Responder<seen::SeenResponse>,
                        cx: ConnectionTo<Client>| {
                let Some((_, ctx, _)) = seen_state.hub.session(&req.session_id, seen_state.conn)
                else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                cx.spawn(async move {
                    seen::set_unread(&ctx, false).await;
                    responder.respond(seen::SeenResponse {})
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: titles::TitlesRequest,
                        responder: Responder<titles::TitlesResponse>,
                        cx: ConnectionTo<Client>| {
                let state = titles_state.clone();
                cx.spawn(async move {
                    match titles::titles(&state.agent, req).await {
                        Ok(r) => responder.respond(r),
                        Err(e) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: titles::ForkRequest,
                        responder: Responder<titles::ForkResponse>,
                        cx: ConnectionTo<Client>| {
                let state = fork_state.clone();
                cx.spawn(async move {
                    match titles::fork(&state.agent, &state.hub, req).await {
                        Ok(r) => responder.respond(r),
                        Err(e) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: tasks::CancelRequest,
                        responder: Responder<tasks::CancelResponse>,
                        _cx| {
                let Some((_, ctx, _)) =
                    (stop_task_state.hub).session(&req.session_id, stop_task_state.conn)
                else {
                    return responder
                        .respond_with_error(Error::invalid_params().data("unknown session"));
                };
                let id = crate::features::background_task::TaskId::new(req.id);
                // The model gets no end message for it, so it learns with its next step.
                if crate::features::background_task::cancel(&ctx, &id) {
                    ctx.send(format!("The user stopped background task {id}."), false);
                }
                responder.respond(tasks::CancelResponse {})
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: stats::StatsRequest,
                        responder: Responder<stats::StatsResponse>,
                        cx| {
                let agent = stats_state.agent.clone();
                cx.spawn(async move {
                    // The daemon keeps all sessions in one database.
                    let stats = match agent.open_store(std::path::Path::new("/")).await {
                        Ok(Some(store)) => store.stats(req.days, req.compare).await,
                        Ok(None) => Err(anyhow::anyhow!("sessions are not saved")),
                        Err(e) => Err(e),
                    };
                    match stats {
                        Ok(s) => responder.respond(s.into()),
                        Err(e) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: stats::SessionUsageRequest,
                        responder: Responder<stats::StatsResponse>,
                        cx| {
                let agent = usage_state.agent.clone();
                cx.spawn(async move {
                    let usage = match agent.open_store(std::path::Path::new("/")).await {
                        Ok(Some(store)) => store.session_usage(req.session_id).await,
                        Ok(None) => Err(anyhow::anyhow!("sessions are not saved")),
                        Err(e) => Err(e),
                    };
                    match usage {
                        Ok(u) => responder.respond(u.into()),
                        Err(e) => responder
                            .respond_with_error(Error::invalid_params().data(format!("{e:#}"))),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |n: CancelNotification, _cx| {
                cancel_state.hub.cancel(&n.session_id, cancel_state.conn);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
}

/// Built-in slash commands plus the extensions'.
fn commands(agent: &Agent, session: &Session) -> Vec<AvailableCommand> {
    let commands = agent.commands(session).into_iter();
    let join = crate::engine::extension::SlashCommand {
        name: crate::engine::extension::CommandName::from_static(join::COMMAND),
        description: "Continue another session here; this one is gone for clients".into(),
        hint: Some("session id or its start, see /sessions:list".into()),
    };
    let change = crate::engine::extension::SlashCommand {
        name: crate::engine::extension::CommandName::from_static(cwd::CHANGE),
        description: "Move the session to another directory, without the additional ones".into(),
        hint: Some("directory, relative to the current one or ~/...".into()),
    };
    let add = crate::engine::extension::SlashCommand {
        name: crate::engine::extension::CommandName::from_static(cwd::ADD),
        description: "Give the session one more directory to work in".into(),
        hint: Some("directory, relative to the current one or ~/...".into()),
    };
    commands
        .chain([join, change, add])
        .map(|c| {
            let command = AvailableCommand::new(c.name.to_string(), c.description);
            match c.hint {
                Some(hint) => command.input(AvailableCommandInput::Unstructured(
                    UnstructuredCommandInput::new(hint),
                )),
                None => command,
            }
        })
        .collect()
}

fn send_commands(
    cx: &ConnectionTo<Client>,
    sid: &SessionId,
    commands: Vec<AvailableCommand>,
) -> Result<(), Error> {
    cx.send_notification(SessionNotification::new(
        sid.clone(),
        SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(commands)),
    ))
}

/// Makes an opened session reachable for prompts and triggered messages.
fn register(
    agent: &Arc<Agent>,
    hub: &Arc<Hub>,
    sid: &SessionId,
    session: Session,
    frontend: Arc<AcpFrontend>,
    commands: Vec<AvailableCommand>,
) -> SharedSession {
    let ctx = session.ctx.clone();
    message::Messenger::set(&ctx, agent, hub);
    let tools = session.tools().map(|(n, t)| (n.clone(), t.clone()));
    let _ = frontend.tools.set(tools.collect());
    let session = Arc::new(tokio::sync::Mutex::new(session));
    let (watch, registration) = AbortHandle::new_pair();
    let inbox = watch_inbox(agent.clone(), hub.clone(), sid.clone(), ctx.clone());
    let idle = Hub::unload_when_idle(Arc::downgrade(hub), sid.clone());
    tokio::spawn(Abortable::new(
        async move {
            tokio::select! {
                () = inbox => {}
                () = idle => {}
            }
        },
        registration,
    ));
    // Stored sessions open under `Hub::opening`, so this is the only one.
    hub.sessions.lock().unwrap().insert(
        sid.clone(),
        Entry {
            session: session.clone(),
            running: vec![],
            ctx,
            frontend,
            commands,
            watch,
            queue: Default::default(),
            held: false,
        },
    );
    session
}

const LIST_PAGE: usize = 100;

pub(super) const INTERRUPTED: &str = "Interrupted by the user";

/// `session/list`. Without a cwd filter, the database for rho's own cwd is
/// listed.
async fn list_sessions(
    agent: &Agent,
    hub: &Hub,
    req: ListSessionsRequest,
) -> anyhow::Result<ListSessionsResponse> {
    let db = agent
        .sessions_db
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("sessions are not saved"))?;
    let path = match &req.cwd {
        Some(cwd) => db(cwd),
        None => db(&std::env::current_dir()?),
    };
    let store = tokio::task::spawn_blocking(move || Store::open(path)).await??;
    let page = store
        .list(req.cwd.as_deref(), req.cursor.as_deref(), LIST_PAGE)
        .await?;
    // A page may hold fewer sessions then; the cursor still works.
    let listed: Vec<_> = page
        .sessions
        .into_iter()
        .filter(|s| s.alias_of.is_none())
        .collect();
    let ids: Vec<_> = listed.iter().map(|s| s.id.clone()).collect();
    let mut own_tags = store.tags(&ids).await?;
    let mut earlier = store.earlier_titles(&ids).await?;
    let sessions = listed
        .into_iter()
        .map(|s| {
            let sid = SessionId::new(s.id.to_string());
            let mut rho = serde_json::Map::new();
            // Like `AcpFrontend::set_busy`.
            if hub.busy(&sid) {
                rho.insert("running".into(), true.into());
            }
            if hub.asking(&sid) {
                rho.insert("waiting".into(), true.into());
            }
            if s.unread {
                rho.insert("unread".into(), true.into());
            }
            if let Some(from) = &s.forked_from {
                rho.insert("forkedFrom".into(), from.to_string().into());
            }
            if let Some(titles) = earlier.remove(&s.id) {
                let titles = titles.into_iter().map(|t| {
                    let ended_at = rfc3339(t.ended_at);
                    serde_json::json!({ "seq": t.seq, "title": t.title, "endedAt": ended_at })
                });
                rho.insert("earlier".into(), titles.collect());
            }
            let own = own_tags.remove(&s.id).unwrap_or_default();
            let tags = crate::store::tags(own, s.project.as_deref());
            if !tags.is_empty() {
                rho.insert("tags".into(), tags.into());
            }
            let info = AcpSessionInfo::new(sid, s.cwd)
                .additional_directories(s.additional_dirs)
                .title(s.title)
                .updated_at(rfc3339(s.updated_at));
            if rho.is_empty() {
                info
            } else {
                info.meta(meta(serde_json::json!({ "rho": rho })))
            }
        })
        .collect();
    Ok(ListSessionsResponse::new(sessions).next_cursor(page.next))
}

/// Unix milliseconds as an RFC 3339 UTC timestamp.
pub(crate) fn rfc3339(ms: i64) -> String {
    let (secs, ms) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, t) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

/// Runs turns for extension messages sent with `trigger_turn` while no
/// prompt is active. ACP has no agent-initiated prompts, so these runs only
/// stream `session/update`s (like pi-acp does). Aborted when the session is
/// dropped.
async fn watch_inbox(agent: Arc<Agent>, hub: Arc<Hub>, sid: SessionId, ctx: Context) {
    loop {
        ctx.wait_inbox().await;
        if !ctx.has_triggered() {
            continue;
        }
        if !run_unprompted(&agent, &hub, &sid, &ctx).await {
            return;
        }
    }
}

/// A run without a prompt, see `Agent::run_triggered`. `false` if the
/// session is gone.
pub(super) async fn run_unprompted(
    agent: &Arc<Agent>,
    hub: &Arc<Hub>,
    sid: &SessionId,
    ctx: &Context,
) -> bool {
    let Some((session, frontend, run, registration)) = hub.start_run(sid, None) else {
        return false;
    };
    let mut session = session.lock().await;
    // A prompt may have consumed the message while we waited for the lock.
    let turn = agent.run_triggered(&mut session);
    let ended = match Abortable::new(turn, registration).await {
        Ok(None) => None,
        Ok(Some(Err(e))) => {
            ctx.notify(NoteType::Info, "rho", &format!("{e:#}"), true);
            Some(false)
        }
        Ok(Some(Ok(stop))) => Some(stop == provider::StopReason::EndTurn),
        Err(_aborted) => {
            interrupted(&mut session).await;
            Some(false)
        }
    };
    if ended.is_some() {
        frontend.publish_options(config_options(&session), To::All);
        seen::turn_ended(&session, &frontend).await;
    }
    drop(session);
    if ended.is_none() {
        // Nothing ran, but a prompt queued meanwhile waited for this.
        drop(run);
        next_queued(agent, hub, sid, None, None);
    } else {
        next_queued(agent, hub, sid, ended, Some(run));
    }
    true
}

/// Saves a cancelled turn now, so a restart does not call its open tool
/// calls interrupted.
async fn interrupted(session: &mut Session) {
    crate::engine::agent::close_open_calls(&mut session.history, crate::engine::agent::CANCELLED);
    // The model still learns what the user wrote, as in a turn that got further.
    let unsent = std::mem::take(&mut session.unsent);
    if !unsent.is_empty() {
        push_user(&mut session.history, unsent);
    }
    // The dropped run did not clear it; a load would report a crash.
    session.ctx.remove_stored(crate::engine::agent::RUNNING);
    session.ctx.notify(NoteType::Info, INTERRUPTED, "", false);
    session.save().await;
}

/// Runs a prompt or a slash command as a turn; `None` if it was cancelled.
async fn turn(
    agent: &Agent,
    session: &mut Session,
    frontend: &AcpFrontend,
    prompt: Vec<ContentBlock>,
    registration: AbortRegistration,
) -> Option<anyhow::Result<provider::StopReason>> {
    let mut named = vec![];
    for block in &prompt {
        if let ContentBlock::Text(t) = block {
            named.extend(uploads::grant_named(&session.ctx, &uploads::dir(), &t.text));
        }
    }
    let command = slash_command(&prompt);
    let mut unsent = match command {
        Some(_) => vec![],
        None => to_content(prompt.clone()).unwrap_or_default(),
    };
    let turn = async {
        if let Some((name, args)) = &command
            && let Some(done) = agent.slash_command(session, name, args).await
        {
            return done.map(|()| provider::StopReason::EndTurn);
        }
        // An unknown command, or it failed above.
        if unsent.is_empty() {
            unsent = to_content(prompt.clone())?;
        }
        let images = uploaded_images(frontend, named).await;
        let content = [std::mem::take(&mut unsent), images].concat();
        if agent.reconfigure(session).await {
            frontend.publish_options(config_options(session), To::All);
        }
        agent.run(session, content).await
    };
    let result = match Abortable::new(turn, registration).await {
        Ok(result) => Some(result),
        Err(_aborted) => {
            // Cancelled before it ran, e.g. while it waited for another run.
            session.unsent.extend(unsent);
            interrupted(session).await;
            None
        }
    };
    frontend.publish_options(config_options(session), To::All);
    seen::turn_ended(session, frontend).await;
    result
}

/// For prompts while a run of the API is active, so they cannot change
/// its result.
fn api_run_error() -> Error {
    Error::invalid_params().data("An API run is in progress; wait until it ends.")
}

/// The turn ended normally; a stopped or failed one holds the queue.
fn ended_normally(result: &Option<anyhow::Result<provider::StopReason>>) -> bool {
    matches!(result, Some(Ok(provider::StopReason::EndTurn)))
}

/// The images among the uploads in `dirs` for the model. Every viewer sees
/// them after the prompt that names them, its sender too.
async fn uploaded_images(frontend: &AcpFrontend, dirs: Vec<PathBuf>) -> Vec<Content> {
    let images = uploads::images(dirs).await;
    for source in &images {
        let chunk = ContentChunk::new(image_block(source));
        frontend.echo(SessionUpdate::UserMessageChunk(chunk), None);
    }
    images
        .into_iter()
        .map(|source| Content::Image { source })
        .collect()
}

/// Gives `text` to the model with the next tool results, or starts a turn
/// if idle. Every viewer sees it as a user message right away; false if
/// `conn` did not open the session.
async fn steer(hub: &Hub, sid: &SessionId, conn: ConnId, text: String) -> bool {
    let Some((_, ctx, frontend)) = hub.session(sid, conn) else {
        return false;
    };
    let block = ContentBlock::from(text.as_str());
    frontend.echo(user_chunk(block, true), None);
    let named = uploads::grant_named(&ctx, &uploads::dir(), &text);
    let mut content = vec![Content::text(text)];
    content.extend(uploaded_images(&frontend, named).await);
    ctx.send_user(content);
    true
}

/// The other connections on the session see a prompt from `conn` (all of
/// them one from the queue), later ones too; a command only by the note it
/// replies with.
fn echo_prompt(
    hub: &Hub,
    sid: &SessionId,
    frontend: &AcpFrontend,
    prompt: &[ContentBlock],
    conn: Option<ConnId>,
) {
    if slash_command(prompt).is_some_and(|(name, _)| hub.is_command(sid, name)) {
        return;
    }
    for (i, block) in prompt.iter().enumerate() {
        frontend.echo(user_chunk(block.clone(), i == 0), conn);
    }
}

/// A block of a user message. `_meta.rho.start` marks a message's first, so
/// the web client does not join two in a row.
fn user_chunk(block: ContentBlock, start: bool) -> SessionUpdate {
    let mark = start.then(|| meta(serde_json::json!({ "rho": { "start": true } })));
    SessionUpdate::UserMessageChunk(ContentChunk::new(block).meta(mark))
}

/// Starts the next queued prompt, unless the queue is held: after a turn
/// that `ended` (normally or not), or with `None` when something was
/// queued, if nothing runs. The ended turn's `run` is dropped once the
/// next one is registered, so the session stays busy in between.
fn next_queued(
    agent: &Arc<Agent>,
    hub: &Arc<Hub>,
    sid: &SessionId,
    ended: Option<bool>,
    run: Option<hub::Run>,
) {
    let next = hub
        .take_queued(sid, ended)
        .and_then(|text| Some((text, hub.start_run(sid, None)?)));
    drop(run);
    let Some((text, (session, frontend, run, registration))) = next else {
        return;
    };
    let (agent, hub, sid) = (agent.clone(), hub.clone(), sid.clone());
    tokio::spawn(async move {
        let prompt = vec![ContentBlock::Text(TextContent::new(text))];
        echo_prompt(&hub, &sid, &frontend, &prompt, None);
        let mut session = session.lock().await;
        let result = turn(&agent, &mut session, &frontend, prompt, registration).await;
        // Nobody waits for a response.
        if let Some(Err(e)) = &result {
            session
                .ctx
                .notify(NoteType::Info, "rho", &format!("{e:#}"), true);
        }
        drop(session);
        next_queued(&agent, &hub, &sid, Some(ended_normally(&result)), Some(run));
    });
}

/// `/name [args]` -> `Some((name, args))`.
fn slash_command(prompt: &[ContentBlock]) -> Option<(&str, String)> {
    let [ContentBlock::Text(t)] = prompt else {
        return None;
    };
    let rest = t.text.trim().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (!name.is_empty()).then(|| (name, args.trim().to_string()))
}

/// The prompt for the model. Fails on an image the model would reject, so
/// it never gets into the history.
fn to_content(blocks: Vec<ContentBlock>) -> anyhow::Result<Vec<Content>> {
    let image = |media_type: String, data: String| -> anyhow::Result<Content> {
        let mut source = ImageSource::Base64 {
            media_type,
            data: data.into(),
        };
        source.fit()?;
        Ok(Content::Image { source })
    };
    let mut content = vec![];
    for b in blocks {
        content.push(match b {
            ContentBlock::Text(t) => Content::text(t.text),
            ContentBlock::Image(i) => image(i.mime_type, i.data)?,
            ContentBlock::ResourceLink(l) => Content::text(format!("@{}", l.uri)),
            ContentBlock::Resource(r) => match r.resource {
                EmbeddedResourceResource::TextResourceContents(t) => {
                    Content::text(format!("<file uri=\"{}\">\n{}\n</file>", t.uri, t.text))
                }
                EmbeddedResourceResource::BlobResourceContents(b)
                    if b.mime_type
                        .as_deref()
                        .is_some_and(|m| m.starts_with("image/")) =>
                {
                    image(b.mime_type.unwrap_or_default(), b.blob)?
                }
                _ => continue,
            },
            // We advertise no audio capability.
            _ => continue,
        });
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use agent_client_protocol::v1::schema::TextContent;

    use super::*;

    #[test]
    fn timestamps_are_rfc3339() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
        assert_eq!(rfc3339(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
    #[test]
    fn parses_slash_command() {
        let blocks = |s: &str| [ContentBlock::Text(TextContent::new(s))];
        let b = blocks("/compact");
        assert_eq!(slash_command(&b), Some(("compact", String::new())));
        let b = blocks(" /compact  keep the API notes ");
        assert_eq!(
            slash_command(&b),
            Some(("compact", "keep the API notes".into()))
        );
        let b = blocks("/compactly");
        assert_eq!(slash_command(&b), Some(("compactly", String::new())));
        assert_eq!(slash_command(&blocks("please /compact")), None);
        assert_eq!(slash_command(&blocks("/")), None);
    }
}
