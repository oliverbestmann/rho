//! JSON output of a run (`docs/api.md`, "Results"): for the run the
//! session gets a `SubmitResult` tool with the caller's schema, and rho
//! asks for it until the model submits a valid result or the corrections
//! are used up.

use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::extension::{Context, ToolOutput};
use crate::engine::tools::Tool;
use crate::provider::{ToolName, ToolSpec};

pub(super) const NAME: ToolName = ToolName::from_static("SubmitResult");

/// Invalid calls plus reminders a run may have; one more fails it.
const CORRECTIONS: u32 = 2;

/// The `output` of a request or preset.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Output {
    Text {},
    Json { schema: Value },
}

/// The schema of `output`, `None` for text. Providers take only object
/// schemas as tool input, so the schema must have `"type": "object"`.
pub(super) fn schema(output: &Value) -> Result<Option<Value>, String> {
    let output = Output::deserialize(output).map_err(|e| {
        format!(r#"output must be {{"type": "text"}} or {{"type": "json", "schema": {{…}}}}: {e}"#)
    })?;
    let Output::Json { schema } = output else {
        return Ok(None);
    };
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return Err(r#"output: the schema needs "type": "object""#.into());
    }
    jsonschema::validator_for(&schema).map_err(|e| format!("output: schema: {e}"))?;
    Ok(Some(schema))
}

/// The JSON output of the session's running run, in its `Context::state`.
#[derive(Default)]
pub(super) struct Submission(Mutex<Option<Job>>);

pub(super) struct Job {
    validator: Validator,
    pub result: Option<Value>,
    /// `SubmitResult` calls plus reminders.
    pub attempts: u32,
    /// Invalid calls plus reminders.
    corrections: u32,
    /// Why there is no result: the last validation errors.
    pub error: Option<String>,
}

/// Gives the session the `SubmitResult` tool for `schema` until `end`;
/// without a schema it takes the tool away, also one a panicked run left.
pub(super) fn begin(ctx: &Context, schema: Option<Value>) -> Result<()> {
    let Some(schema) = schema else {
        end(ctx);
        return Ok(());
    };
    let validator = jsonschema::validator_for(&schema)?;
    *ctx.state::<Submission>().0.lock().unwrap() = Some(Job {
        validator,
        result: None,
        attempts: 0,
        corrections: 0,
        error: None,
    });
    ctx.add_tools([Arc::new(SubmitResult { schema }) as _]);
    Ok(())
}

/// Takes the tool away and returns what the run submitted.
pub(super) fn end(ctx: &Context) -> Option<Job> {
    ctx.remove_tools([NAME]);
    ctx.state::<Submission>().0.lock().unwrap().take()
}

/// The reminder when a turn of a JSON run ends without a valid result,
/// `None` if there is a result, no JSON run, or no correction left.
pub(super) fn remind(ctx: &Context) -> Option<String> {
    let state = ctx.state::<Submission>();
    let mut job = state.0.lock().unwrap();
    let job = job.as_mut().filter(|j| j.result.is_none())?;
    job.corrections += 1;
    if job.corrections > CORRECTIONS {
        job.error
            .get_or_insert_with(|| format!("the model did not call {NAME}"));
        return None;
    }
    job.attempts += 1;
    Some(format!(
        "Submit the result with the {NAME} tool. The run ends when it matches the tool's schema."
    ))
}

struct SubmitResult {
    schema: Value,
}

impl Tool for SubmitResult {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME,
            description: "Submit the result of the task. The run ends once the input \
                matches the schema; if it does not, you get the errors to correct it."
                .into(),
            input_schema: self.schema.clone(),
        }
    }

    async fn run(&self, input: Value, ctx: &Context) -> Result<ToolOutput> {
        let state = ctx.state::<Submission>();
        let mut job = state.0.lock().unwrap();
        let Some(job) = job.as_mut() else {
            bail!("no run waits for a result");
        };
        job.attempts += 1;
        let errors: Vec<String> = (job.validator.iter_errors(&input))
            .map(|e| match e.instance_path().to_string() {
                at if at.is_empty() => e.to_string(),
                at => format!("{at}: {e}"),
            })
            .collect();
        if errors.is_empty() {
            job.result = Some(input);
            job.error = None;
            ctx.stop("result accepted");
            return Ok("Result accepted".into());
        }
        let errors = errors.join("\n");
        job.corrections += 1;
        job.error = Some(errors.clone());
        if job.corrections > CORRECTIONS {
            ctx.stop("the result is still invalid");
        }
        bail!("The result does not match the schema:\n{errors}")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn checks_the_output() {
        let object = json!({"type": "object", "required": ["a"]});
        assert_eq!(schema(&json!({"type": "text"})), Ok(None));
        let json = json!({"type": "json", "schema": object});
        assert_eq!(schema(&json), Ok(Some(object)));
        for bad in [
            json!({"type": "xml"}),
            json!({"type": "text", "schema": {}}),
            json!({"type": "json"}),
            json!({"type": "json", "schema": {"type": "string"}}),
            json!({"type": "json", "schema": {"type": "object", "minProperties": "x"}}),
        ] {
            assert!(schema(&bad).is_err(), "{bad}");
        }
    }
}
