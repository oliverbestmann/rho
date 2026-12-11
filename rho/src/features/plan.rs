//! `PresentPlan`: shows a plan to the user and asks for approval on the
//! tool call. The web client lets the user comment on it block by block
//! (ADR 0076).

use std::sync::Arc;

use crate::engine::extension::{Context, Decision, Extension, SessionSetup, ToolCall, ToolOutput};
use crate::engine::tools::{Tool, input_schema, parse};
use crate::provider::{ToolName, ToolSpec};
use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

pub(crate) const PRESENT: ToolName = ToolName::from_static("PresentPlan");

pub struct Plans;

impl Extension for Plans {
    async fn session_start(&self, session: &mut SessionSetup) {
        session.tools.push(Arc::new(PresentPlan));
    }

    /// The user approves the plan here, where the call id is known, so the
    /// question appears on the tool call that shows the plan.
    async fn tool_call(&self, ctx: &Context, call: &mut ToolCall) -> Decision {
        if call.name != PRESENT {
            return Decision::Allow;
        }
        if ctx
            .confirm_with(
                Some(&call.id),
                "Approve this plan and start implementing?",
                "Approve",
                "Skip, let me add something",
            )
            .await
        {
            return Decision::Allow;
        }
        ctx.stop("Plan not approved; tell the agent what to change.");
        Decision::Block(
            "The user did not approve the plan. Wait for their feedback; do not change anything yet."
                .into(),
        )
    }
}

#[derive(Deserialize, JsonSchema)]
struct PresentInput {
    /// The implementation plan as markdown, shown to the user for approval.
    plan: String,
}

struct PresentPlan;

impl Tool for PresentPlan {
    /// It only asks; the answer takes effect after it.
    fn repeatable(&self) -> bool {
        true
    }

    fn kind(&self) -> crate::engine::tools::ToolKind {
        crate::engine::tools::ToolKind::SwitchMode
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: PRESENT,
            description: "Present an implementation plan to the user for approval. \
                Only for plans of changes to make; not for research questions."
                .into(),
            input_schema: input_schema::<PresentInput>(),
        }
    }

    fn describe(&self, input: &Value) -> Option<String> {
        Some(input["plan"].as_str()?.to_string())
    }

    /// Runs only after `Plans::tool_call` got the approval.
    async fn run(&self, input: Value, _ctx: &Context) -> Result<ToolOutput> {
        let i: PresentInput = parse(input)?;
        if i.plan.trim().is_empty() {
            bail!("the plan is empty");
        }
        Ok("The user approved the plan. Start implementing it.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::agent::AgentEvent;
    use crate::engine::extension::{BoxFuture, Frontend};
    use crate::provider::ToolCallId;
    use crate::store::SessionId;
    use serde_json::json;
    use std::sync::Mutex;

    /// Answers confirmations with `approve` and records the call ids.
    struct Confirms {
        approve: bool,
        asked: Mutex<Vec<Option<String>>>,
    }

    impl Frontend for Confirms {
        fn event(&self, _event: AgentEvent<'_>) {}

        fn confirm<'a>(
            &'a self,
            id: Option<&'a ToolCallId>,
            _title: &'a str,
        ) -> BoxFuture<'a, bool> {
            self.asked
                .lock()
                .unwrap()
                .push(id.map(ToolCallId::to_string));
            let approve = self.approve;
            Box::pin(async move { approve })
        }
    }

    fn ctx(approve: bool) -> (Arc<Confirms>, Context) {
        let frontend = Arc::new(Confirms {
            approve,
            asked: Mutex::default(),
        });
        let ctx = Context::new(
            SessionId::new("s"),
            "/tmp",
            frontend.clone(),
            Default::default(),
        );
        (frontend, ctx)
    }

    fn present_call() -> ToolCall {
        ToolCall {
            id: ToolCallId::new("t1"),
            name: PRESENT,
            input: json!({"plan": "1. do it"}),
        }
    }

    #[tokio::test]
    async fn approve() {
        let (frontend, ctx) = ctx(true);
        let mut call = present_call();
        assert_eq!(Plans.tool_call(&ctx, &mut call).await, Decision::Allow);
        assert_eq!(*frontend.asked.lock().unwrap(), [Some("t1".to_string())]);
        PresentPlan.run(call.input, &ctx).await.unwrap();
        assert!(!ctx.is_stopped());
    }

    #[tokio::test]
    async fn skipped_stops() {
        let (_, ctx) = ctx(false);
        let decision = Plans.tool_call(&ctx, &mut present_call()).await;
        assert!(matches!(decision, Decision::Block(r) if r.contains("did not approve")));
        assert!(ctx.is_stopped());
    }

    #[tokio::test]
    async fn other_calls_are_not_asked() {
        let (frontend, ctx) = ctx(false);
        let mut read = ToolCall {
            name: ToolName::new("Read"),
            ..present_call()
        };
        assert_eq!(Plans.tool_call(&ctx, &mut read).await, Decision::Allow);
        assert!(frontend.asked.lock().unwrap().is_empty());
        assert!(PresentPlan.run(json!({"plan": " "}), &ctx).await.is_err());
    }
}
