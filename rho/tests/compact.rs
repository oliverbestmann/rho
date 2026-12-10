use std::sync::Arc;
use std::time::{Duration, Instant};

use rho::engine::agent::{Agent, Session};
use rho::provider::{Content, Event, ModelSpec, ProviderName, Role, ToolCallId, ToolName};
use serde_json::json;

mod common;
use common::{Scripted, text};

struct Run {
    main: Arc<Scripted>,
    cheap: Arc<Scripted>,
    session: Session,
}

/// Runs one prompt with a tool call, then compacts as if the last request
/// was `cache_age` ago.
async fn compact_after(cache_age: Option<Duration>) -> Run {
    let tool_use = Event::Block(Content::ToolUse {
        id: ToolCallId::new("t1"),
        name: ToolName::new("Bash"),
        input: json!({"command": "echo $((40+2))"}),
    });
    let main = Scripted::new(vec![
        vec![tool_use],
        vec![text("done")],
        // Only used on the warm path.
        vec![text("## Goal\nwarm summary")],
    ]);
    let cheap = Scripted::new(vec![vec![text("## Goal\ncold summary")]]);
    let mut agent = Agent {
        extensions: rho::builtin(),
        ..Agent::new(main.clone(), ModelSpec::new("test", "big"))
    };
    agent
        .registry
        .register(ProviderName::new("cheap"), cheap.clone());
    // The `models` config compaction model wins over the global one.
    agent.compact_model = Some(ModelSpec::new("cheap", "global"));
    agent.models = serde_json::from_str(r#"{"/": {"compact": "cheap/small"}}"#).unwrap();

    let cwd = std::env::current_dir().unwrap();
    let (mut session, _log) = common::session(&agent, &cwd).await;
    agent
        .run(&mut session, vec![Content::text("do it")])
        .await
        .unwrap();
    session.last_request = cache_age.map(|age| Instant::now() - age);
    agent
        .compact_with(&mut session, "focus on X", " keep /tmp/x ")
        .await
        .unwrap();
    Run {
        main,
        cheap,
        session,
    }
}

/// The last text block; notes may follow it.
fn only_text(content: &[Content]) -> &str {
    let text = content.iter().rev().find_map(|c| match c {
        Content::Text { text } => Some(text),
        _ => None,
    });
    text.unwrap_or_else(|| panic!("{content:?}"))
}

#[tokio::test]
async fn warm_cache_compacts_with_the_session_model_and_same_prefix() {
    let Run {
        main,
        cheap,
        session,
    } = compact_after(Some(Duration::from_secs(10))).await;
    assert_eq!(session.history.len(), 1);
    assert_eq!(session.history[0].role, Role::User);
    assert!(only_text(&session.history[0].content).contains("<summary>\n## Goal\nwarm summary"));
    assert_eq!(session.last_request, None);
    assert!(cheap.requests.lock().unwrap().is_empty());

    // The compaction request extends the last run's request, so it reads the cache.
    let reqs = main.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    let (last_run, compact) = (&reqs[1], &reqs[2]);
    assert_eq!(compact.model.as_str(), "big");
    assert_eq!(compact.system, last_run.system);
    assert_eq!(compact.tools, last_run.tools);
    assert_eq!(compact.thinking, last_run.thinking);
    let n = last_run.messages.len();
    assert_eq!(compact.messages[..n], last_run.messages[..]);
    assert_eq!(
        compact.messages.len(),
        n + 2,
        "assistant answer + instructions"
    );
    let instructions = only_text(&compact.messages[n + 1].content);
    assert!(instructions.contains("Additional focus: focus on X"));
    assert!(instructions.contains("<notes>\nkeep /tmp/x\n</notes>"));
    // The notes follow the summary unchanged.
    assert!(
        only_text(&session.history[0].content).contains("warm summary\n\n## Notes\nkeep /tmp/x\n")
    );
}

#[tokio::test]
async fn cold_cache_uses_the_cheap_model_without_tool_outputs() {
    for age in [None, Some(Duration::from_secs(600))] {
        let Run {
            main,
            cheap,
            session,
        } = compact_after(age).await;
        assert!(only_text(&session.history[0].content).contains("cold summary"));
        assert_eq!(
            main.requests.lock().unwrap().len(),
            2,
            "no request to the big model"
        );

        let reqs = cheap.requests.lock().unwrap();
        let req = &reqs[0];
        assert_eq!(req.model.as_str(), "small");
        assert!(req.tools.is_empty());
        let text = only_text(&req.messages[0].content);
        assert!(text.contains("[User]: do it"), "{text}");
        assert!(
            text.contains("Bash({\"command\":\"echo $((40+2))\"})"),
            "{text}"
        );
        assert!(text.contains("[Assistant]: done"), "{text}");
        assert!(!text.contains("42"), "tool output leaked: {text}");
        assert!(text.contains("Additional focus: focus on X"), "{text}");
        assert!(text.ends_with("<notes>\nkeep /tmp/x\n</notes>"), "{text}");
    }
}

/// Runs a prompt in which the model calls `Compact` after a request that
/// used `used` of the 200k context.
async fn model_compacts(used: u64) -> (Arc<Scripted>, Session) {
    let usage = rho::provider::Usage {
        input: used,
        ..Default::default()
    };
    let call = Event::Block(Content::ToolUse {
        id: ToolCallId::new("c1"),
        name: ToolName::new("Compact"),
        input: json!({"focus": "keep X"}),
    });
    let main = Scripted::new(vec![
        vec![Event::Usage(usage), call],
        vec![text("## Goal\nwarm summary")],
        vec![text("continued")],
    ]);
    let agent = Agent {
        extensions: rho::builtin(),
        ..Agent::new(main.clone(), ModelSpec::new("test", "big"))
    };
    let cwd = std::env::current_dir().unwrap();
    let (mut session, _log) = common::session(&agent, &cwd).await;
    agent
        .run(&mut session, vec![Content::text("do it")])
        .await
        .unwrap();
    (main, session)
}

#[tokio::test]
async fn the_compact_tool_compacts_and_the_run_goes_on() {
    let (main, session) = model_compacts(30_000).await;
    let reqs = main.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(
        only_text(reqs[1].messages.last().unwrap().content.as_slice())
            .contains("Additional focus: keep X")
    );
    // The run went on from the summary alone.
    let first = format!("{:?}", reqs[2].messages[0]);
    assert!(
        first.contains("warm summary") && first.contains("You compacted"),
        "{first}"
    );
    assert!(!format!("{:?}", reqs[2].messages).contains("do it"));
    // Summary, answer, then the run's notes.
    assert!(only_text(&session.history[0].content).contains("warm summary"));
    assert_eq!(only_text(&session.history[1].content), "continued");
}

#[tokio::test]
async fn the_compact_tool_does_nothing_below_a_tenth_of_the_context() {
    let (main, session) = model_compacts(19_000).await;
    let reqs = main.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2, "no summary request");
    let history = format!("{:?}", session.history);
    assert!(history.contains("do it"), "{history}");
    assert!(
        history.contains("Not compacted: only 9% of the context is used."),
        "{history}"
    );
    // The summary script answered the second request.
    assert!(history.contains("warm summary"), "{history}");
}

/// Edits every request, like a context pruning extension, and the run's
/// system prompt, like project context files.
struct Tag;

impl rho::engine::extension::Extension for Tag {
    async fn before_prompt(
        &self,
        _ctx: &rho::engine::extension::Context,
        p: &mut rho::engine::extension::PromptSetup,
    ) {
        p.system.push_str(" +context");
    }

    async fn before_request(
        &self,
        _ctx: &rho::engine::extension::Context,
        r: &mut rho::provider::Request,
    ) {
        r.system.push_str(" +tag");
        r.messages[0].content.insert(0, Content::text("[tag]"));
    }
}

#[tokio::test]
async fn warm_compaction_sends_the_runs_system_and_runs_before_request() {
    let main = Scripted::new(vec![vec![text("done")], vec![text("## Goal\nwarm")]]);
    let mut agent = Agent::new(main.clone(), ModelSpec::new("test", "big"));
    agent.extensions.push(Arc::new(Tag));
    let cwd = std::env::current_dir().unwrap();
    let (mut session, _log) = common::session(&agent, &cwd).await;
    agent
        .run(&mut session, vec![Content::text("hi")])
        .await
        .unwrap();
    session.last_request = Some(Instant::now());
    agent.compact(&mut session, "").await.unwrap();

    let reqs = main.requests.lock().unwrap();
    let (run, compact) = (&reqs[0], &reqs[1]);
    assert!(run.system.ends_with(" +context +tag"), "{}", run.system);
    assert_eq!(compact.system, run.system);
    assert_eq!(compact.messages[..run.messages.len()], run.messages[..]);
}

#[tokio::test]
async fn compaction_counts_its_usage() {
    let usage = rho::provider::Usage {
        input: 100,
        output: 20,
        ..Default::default()
    };
    let main = Scripted::new(vec![vec![text("done")]]);
    let cheap = Scripted::new(vec![vec![text("## Goal\nsummary"), Event::Usage(usage)]]);
    let mut agent = Agent::new(main, ModelSpec::new("test", "big"));
    agent
        .registry
        .register(ProviderName::new("cheap"), cheap.clone());
    agent.compact_model = Some(ModelSpec::new("cheap", "small"));
    let cwd = std::env::current_dir().unwrap();
    let (mut session, _log) = common::session(&agent, &cwd).await;
    agent
        .run(&mut session, vec![Content::text("hi")])
        .await
        .unwrap();
    let (before, requests) = (session.usage, session.requests);
    assert_eq!(session.epoch_requests, 1);
    session.last_request = None;
    agent.compact(&mut session, "").await.unwrap();
    assert_eq!(session.usage - before, usage);
    assert_eq!(session.requests, requests + 1);
    // The compaction request belongs to the old epoch.
    assert_eq!(session.epoch_requests, 0);
}

#[tokio::test]
async fn the_model_hears_about_the_profile_again_after_compaction() {
    use rho::engine::extension::{Profile, ProfileId};
    let main = Scripted::new(vec![
        vec![text("done")],
        vec![text("## Goal\nwarm summary")],
        vec![text("again")],
    ]);
    let agent = Agent::new(main.clone(), ModelSpec::new("test", "big"));
    let cwd = std::env::current_dir().unwrap();
    let (mut session, _log) = common::session(&agent, &cwd).await;
    let look = Profile {
        id: ProfileId::new("look"),
        name: "Look".into(),
        description: "read only".into(),
        hidden_tools: vec![],
        allowed_tools: None,
        read_only: false,
        instructions: Some("Only look.".into()),
    };
    session
        .ctx
        .set_profiles(vec![look.clone(), Profile::write()]);
    for prompt in ["hi", "/compact", "more"] {
        if prompt == "/compact" {
            session.last_request = Some(Instant::now());
            agent.compact(&mut session, "").await.unwrap();
        } else {
            agent
                .run(&mut session, vec![Content::text(prompt)])
                .await
                .unwrap();
        }
    }
    let reqs = main.requests.lock().unwrap();
    let note = |i: usize| {
        let texts: Vec<_> = reqs[i].messages.iter().flat_map(|m| &m.content).collect();
        texts
            .iter()
            .any(|c| matches!(c, Content::Text { text } if text.contains("Only look.")))
    };
    assert!(note(0), "told on the first request");
    assert!(note(2), "told again after the compaction");
}

#[tokio::test]
async fn a_running_card_shows_the_compaction_until_it_is_done() {
    let main = Scripted::new(vec![
        vec![text("done")],
        vec![text("## Goal\nsummary")],
        vec![],
    ]);
    let agent = Agent::new(main, ModelSpec::new("test", "big"));
    let cwd = std::env::current_dir().unwrap();
    let (mut session, log) = common::session(&agent, &cwd).await;
    agent
        .run(&mut session, vec![Content::text("hi")])
        .await
        .unwrap();
    // The second compaction gets no summary and fails.
    for _ in 0..2 {
        session.last_request = Some(Instant::now());
        let _ = agent.compact(&mut session, "").await;
    }
    let log = log.0.lock().unwrap();
    let cards: Vec<_> = log
        .iter()
        .filter(|l| l.starts_with("Progress") || l.contains("card: Some"))
        .collect();
    assert_eq!(cards.len(), 4, "{cards:#?}");
    let id = |l: &str| l.split("\"compact-").nth(1).unwrap()[..36].to_string();
    assert!(cards[0].contains("Compacting…"), "{}", cards[0]);
    assert!(
        cards[1].contains("Compacted (test/big, cache warm)"),
        "{}",
        cards[1]
    );
    assert_eq!(id(cards[0]), id(cards[1]));
    assert!(cards[3].contains("Compaction failed") && cards[3].contains("is_error: true"));
    assert_eq!(id(cards[2]), id(cards[3]));
    assert_ne!(id(cards[0]), id(cards[2]));
}
