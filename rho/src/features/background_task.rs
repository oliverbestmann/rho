//! Long shell commands in the background (pi's background-task). The model
//! gets a message with the exit status and the last output lines when a
//! task ends, which starts a new run if the session is idle. Tasks run in
//! the session's sandbox and are killed when the session ends. The frontend
//! gets the running tasks on every change (`Context::show_tasks`).

use std::collections::{HashMap, VecDeque};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::engine::extension::{
    Context, Extension, NoteType, RunningTask, SessionSetup, ToolOutput,
};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{ToolName, ToolSpec};
use anyhow::{Context as _, Result, bail};
use futures::future::AbortHandle;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};

pub const BACKGROUND_TASK: ToolName = ToolName::from_static("BackgroundTask");
const TAIL_LINES: usize = 10;
/// Longer lines are cut into several, so output without newlines stays small.
const MAX_LINE: u64 = 4096;

crate::id_type! {
    /// A background task's id, unique within its session.
    pub TaskId
}
const MAX_TIMEOUT: u64 = 3600;

pub struct BackgroundTasks;

/// One session's tasks, in `Context::state`.
#[derive(Default)]
struct Tasks {
    next_id: AtomicU32,
    running: Mutex<HashMap<TaskId, Task>>,
}

struct Task {
    command: String,
    title: String,
    started: Instant,
    /// Milliseconds since the Unix epoch, for the frontend.
    started_at: u64,
    stop: Stop,
    /// The session of a sub agent in the background (ADR 0095).
    session: Option<String>,
    tail: Tail,
}

/// The last `TAIL_LINES` lines of a task's output.
pub(crate) type Tail = Arc<Mutex<VecDeque<String>>>;

/// How `cancel` stops a task.
enum Stop {
    /// The process group of a command.
    Process(i32),
    /// A sub agent's run.
    Abort(AbortHandle),
}

/// Stops a task: kills a command's whole process group, so children of
/// `bash -c` die too, or aborts a sub agent's run.
fn kill(task: &Task) {
    match &task.stop {
        // SAFETY: plain syscall; the group was created by `process_group(0)`.
        Stop::Process(pid) => unsafe {
            libc::kill(-pid, libc::SIGKILL);
        },
        Stop::Abort(handle) => handle.abort(),
    }
}

/// Adds a running task to the session's list and tells the frontend.
fn insert(
    ctx: &Context,
    title: String,
    command: String,
    stop: Stop,
    session: Option<String>,
) -> (TaskId, Tail) {
    let tasks = ctx.state::<Tasks>();
    let id = TaskId::new((tasks.next_id.fetch_add(1, Ordering::Relaxed) + 1).to_string());
    let tail = Tail::default();
    let started_at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let task = Task {
        command,
        title,
        started: Instant::now(),
        started_at,
        stop,
        session,
        tail: tail.clone(),
    };
    tasks.running.lock().unwrap().insert(id.clone(), task);
    publish(ctx);
    (id, tail)
}

/// Lists a sub agent's run in the background as a task of the session of
/// `ctx` until `finish`; `cancel` aborts `stop`. Its steps go into the
/// returned tail.
pub(crate) fn add_agent(
    ctx: &Context,
    title: &str,
    session: &str,
    stop: AbortHandle,
) -> (TaskId, Tail) {
    let command = format!("Agent session {session}");
    let session = Some(session.to_string());
    insert(ctx, title.into(), command, Stop::Abort(stop), session)
}

/// Takes an ended task off the list; false if `cancel` took it already.
pub(crate) fn finish(ctx: &Context, id: &TaskId) -> bool {
    let ended = ctx
        .state::<Tasks>()
        .running
        .lock()
        .unwrap()
        .remove(id)
        .is_some();
    if ended {
        publish(ctx);
    }
    ended
}

/// Adds `line` to `tail`, dropping the oldest beyond `TAIL_LINES`.
pub(crate) fn push(tail: &Mutex<VecDeque<String>>, line: String) {
    let mut tail = tail.lock().unwrap();
    tail.push_back(line);
    if tail.len() > TAIL_LINES {
        tail.pop_front();
    }
}

/// The session's running tasks in start order, with their last output line
/// if `last`.
pub fn running(ctx: &Context, last: bool) -> Vec<RunningTask> {
    let tasks = ctx.state::<Tasks>();
    let running = tasks.running.lock().unwrap();
    let mut list: Vec<_> = (running.iter())
        .map(|(id, t)| RunningTask {
            id: id.to_string(),
            title: t.title.clone(),
            started: t.started_at,
            session: t.session.clone(),
            last: last
                .then(|| t.tail.lock().unwrap().back().cloned())
                .flatten(),
        })
        .collect();
    list.sort_by_key(|t| t.id.parse::<u32>().unwrap_or_default());
    list
}

fn publish(ctx: &Context) {
    ctx.show_tasks(&running(ctx, false));
}

/// Kills task `id` without a message to the model; false if it is not running.
pub fn cancel(ctx: &Context, id: &TaskId) -> bool {
    let Some(task) = ctx.state::<Tasks>().running.lock().unwrap().remove(id) else {
        return false;
    };
    kill(&task);
    publish(ctx);
    true
}

impl Extension for BackgroundTasks {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.tools.push(Arc::new(Start));
        session.tools.push(Arc::new(List));
        session.tools.push(Arc::new(Cancel));
    }

    fn session_end(&self, ctx: &Context) {
        for (_, task) in ctx.state::<Tasks>().running.lock().unwrap().drain() {
            kill(&task);
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct StartInput {
    /// Shell command, run with bash -c
    command: String,
    /// working directory, absolute or relative to the session's; default the session's
    cwd: Option<String>,
    /// Timeout in seconds (max 3600), the task is killed after this
    #[schemars(range(min = 1, max = 3600))]
    timeout: u64,
    /// what the command does, at most 10 words; shown to the user as its title
    // Required for the model; calls without it (older sessions) still run.
    #[schemars(required, with = "String")]
    description: Option<String>,
}

struct Start;

impl Tool for Start {
    fn kind(&self) -> crate::engine::tools::ToolKind {
        crate::engine::tools::ToolKind::Execute
    }

    fn titled(&self) -> bool {
        true
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: BACKGROUND_TASK,
            description: format!(
                "Run a shell command in the background (e.g. a long build, or a while loop waiting for a process). Returns a task id immediately. When the command exits or times out, you get a message with the id, exit status and the last {TAIL_LINES} output lines, even after your turn has ended. Do not sleep or poll to wait for it: do other work or end your turn. Sandboxed like Bash."
            ),
            input_schema: input_schema::<StartInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: StartInput = parse(input)?;
        if !(1..=MAX_TIMEOUT).contains(&i.timeout) {
            bail!("timeout must be between 1 and {MAX_TIMEOUT} seconds");
        }
        let cwd = i.cwd.map_or(ctx.cwd().into(), |d| ctx.cwd().join(d));
        let mut cmd = tokio::process::Command::new("bash");
        cmd.arg("-c")
            .arg(&i.command)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        ctx.sandbox_command(&mut cmd)?;
        let mut child = cmd.spawn()?;
        // Not 0: `kill(-0)` would hit rho's own process group.
        let pid = child.id().context("the command has no process id")? as i32;

        let title = i.description.unwrap_or_else(|| i.command.clone());
        let (id, tail) = insert(ctx, title, i.command.clone(), Stop::Process(pid), None);

        let ctx = ctx.clone();
        let started = format!("Started background task {id}");
        // Unloading the session would kill the task, see `session_end`.
        let alive = ctx.keep_alive();
        tokio::spawn(async move {
            let _alive = alive;
            let (out, err) = (child.stdout.take(), child.stderr.take());
            let done = async {
                tokio::join!(collect(out, &tail), collect(err, &tail));
                child.wait().await
            };
            let status = match tokio::time::timeout(Duration::from_secs(i.timeout), done).await {
                Ok(Ok(status)) => describe(status),
                Ok(Err(e)) => format!("failed: {e}"),
                Err(_) => {
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                    let _ = child.wait().await;
                    format!("timed out after {}s", i.timeout)
                }
            };
            // Cancelled: stay silent.
            if !finish(&ctx, &id) {
                return;
            }
            let lines = Vec::from(std::mem::take(&mut *tail.lock().unwrap())).join("\n");
            let lines = if lines.is_empty() {
                "(no output)".into()
            } else {
                lines
            };
            let failed = status != "exited with code 0";
            ctx.notify(
                NoteType::Info,
                &format!("background task {id} {status}"),
                &lines,
                failed,
            );
            ctx.send(
                format!(
                    "Background task {id} {status}.\nCommand: {}\nLast {TAIL_LINES} lines:\n{lines}",
                    i.command
                ),
                true,
            );
        });
        Ok(started.into())
    }
}

/// Keeps the last `TAIL_LINES` lines of `stream`.
async fn collect(stream: Option<impl AsyncRead + Unpin>, tail: &Mutex<VecDeque<String>>) {
    let Some(stream) = stream else { return };
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    while let Ok(n) = (&mut reader)
        .take(MAX_LINE)
        .read_until(b'\n', &mut buf)
        .await
        && n > 0
    {
        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches('\n')
            .to_string();
        push(tail, line);
        buf.clear();
    }
}

fn describe(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(sig)) => format!("killed by signal {sig}"),
        (None, None) => "ended".into(),
    }
}

#[derive(Deserialize, JsonSchema)]
struct ListInput {}

struct List;

impl Tool for List {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::from_static("BackgroundTaskList"),
            description:
                "List running background tasks with id, runtime, command and last output line."
                    .into(),
            input_schema: input_schema::<ListInput>(),
        }
    }

    async fn run(&self, _input: Value, ctx: &Context) -> Result<ToolOutput> {
        let tasks = ctx.state::<Tasks>();
        let running = tasks.running.lock().unwrap();
        let mut ids: Vec<_> = running.keys().collect();
        ids.sort_by_key(|id| id.as_str().parse::<u32>().unwrap_or_default());
        let lines: Vec<String> = ids
            .into_iter()
            .map(|id| {
                let t = &running[id];
                let last = t.tail.lock().unwrap().back().cloned();
                format!(
                    "{id}  {}s  {}\n    last: {}",
                    t.started.elapsed().as_secs(),
                    t.command,
                    last.as_deref().unwrap_or("(no output)")
                )
            })
            .collect();
        if lines.is_empty() {
            return Ok("No running background tasks".into());
        }
        Ok(lines.join("\n").into())
    }
}

#[derive(Deserialize, JsonSchema)]
struct CancelInput {
    /// Task id
    id: TaskId,
}

struct Cancel;

impl Tool for Cancel {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::from_static("BackgroundTaskCancel"),
            description: "Stop a background task by id. No completion message is sent for it."
                .into(),
            input_schema: input_schema::<CancelInput>(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let i: CancelInput = parse(input)?;
        if !cancel(ctx, &i.id) {
            bail!("no running background task {}", i.id);
        }
        Ok(format!("Cancelled background task {}", i.id).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::agent::AgentEvent;
    use crate::engine::extension::Frontend;
    use crate::store::SessionId;
    use serde_json::json;

    /// Records notices, and the titles of each task list.
    #[derive(Default)]
    struct Notices(Mutex<Vec<(String, String, bool)>>, Mutex<Vec<Vec<String>>>);

    impl Frontend for Notices {
        fn tasks(&self, tasks: &[RunningTask]) {
            let titles = tasks.iter().map(|t| t.title.clone()).collect();
            self.1.lock().unwrap().push(titles);
        }

        fn event(&self, event: AgentEvent<'_>) {
            if let AgentEvent::Notice {
                title,
                text,
                is_error,
                ..
            } = event
            {
                self.0
                    .lock()
                    .unwrap()
                    .push((title.into(), text.into(), is_error));
            }
        }
    }

    fn setup() -> (tempfile::TempDir, Arc<Notices>, Context) {
        let dir = tempfile::tempdir().unwrap();
        let notices = Arc::new(Notices::default());
        let ctx = Context::new(
            SessionId::new("s"),
            dir.path(),
            notices.clone(),
            Default::default(),
        );
        (dir, notices, ctx)
    }

    async fn wait_notice(notices: &Notices) -> (String, String, bool) {
        for _ in 0..100 {
            if let Some(n) = notices.0.lock().unwrap().first() {
                return n.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no notice");
    }

    async fn wait_for(what: impl Fn() -> bool) {
        for _ in 0..100 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    #[tokio::test]
    async fn reports_exit_status_and_tail() {
        let (_dir, notices, ctx) = setup();
        let cmd = "for i in $(seq 1 12); do echo $i; done; sleep 0.2; echo err >&2; exit 3";
        let out = Start
            .run(json!({"command": cmd, "timeout": 10}), &ctx)
            .await
            .unwrap();
        assert_eq!(out.output, "Started background task 1");
        assert!(ctx.kept_alive());
        let (title, text, failed) = wait_notice(&notices).await;
        assert_eq!(title, "background task 1 exited with code 3");
        assert!(failed);
        assert!(
            !text.contains("\n2\n") && text.contains("12") && text.contains("err"),
            "{text}"
        );
        assert!(ctx.has_triggered());
        assert!(ctx.state::<Tasks>().running.lock().unwrap().is_empty());
        // Without a description, the command titles the task.
        assert_eq!(*notices.1.lock().unwrap(), [vec![cmd], vec![]]);
        wait_for(|| !ctx.kept_alive()).await;
    }

    #[tokio::test]
    async fn endless_lines_are_cut() {
        let tail = Tail::default();
        let output = [vec![b'x'; 1 << 20], b"\nend\n".to_vec()].concat();
        collect(Some(&output[..]), &tail).await;
        let tail = tail.lock().unwrap();
        assert!(tail.iter().all(|line| line.len() <= MAX_LINE as usize));
        assert_eq!(tail.back().unwrap(), "end");
    }

    #[tokio::test]
    async fn runs_in_cwd() {
        let (dir, notices, ctx) = setup();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        Start
            .run(json!({"command": "pwd", "cwd": "sub", "timeout": 10}), &ctx)
            .await
            .unwrap();
        let (_, text, _) = wait_notice(&notices).await;
        assert!(text.trim_end().ends_with("/sub"), "{text}");
    }

    #[tokio::test]
    async fn times_out() {
        let (_dir, notices, ctx) = setup();
        Start
            .run(json!({"command": "sleep 30", "timeout": 1}), &ctx)
            .await
            .unwrap();
        let (title, _, failed) = wait_notice(&notices).await;
        assert_eq!(title, "background task 1 timed out after 1s");
        assert!(failed);
    }

    #[tokio::test]
    async fn lists_and_cancels_silently() {
        let (_dir, notices, ctx) = setup();
        Start
            .run(
                json!({"command": "echo up; sleep 30", "timeout": 60, "description": "Wait"}),
                &ctx,
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let shown = running(&ctx, true);
        assert_eq!(
            (shown[0].title.as_str(), shown[0].last.as_deref()),
            ("Wait", Some("up"))
        );
        let list = List.run(json!({}), &ctx).await.unwrap();
        assert!(
            list.output.starts_with("1  ") && list.output.contains("last: up"),
            "{}",
            list.output
        );

        Cancel.run(json!({"id": "1"}), &ctx).await.unwrap();
        let list = List.run(json!({}), &ctx).await.unwrap();
        assert_eq!(list.output, "No running background tasks");
        assert!(Cancel.run(json!({"id": "1"}), &ctx).await.is_err());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(notices.0.lock().unwrap().is_empty());
        assert!(!ctx.has_triggered());
        assert_eq!(*notices.1.lock().unwrap(), [vec!["Wait"], vec![]]);
    }
}
