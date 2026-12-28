use std::collections::BTreeMap;
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::{
    BooleanSchema, CallToolResponse, CallToolResult, ContentBlock, ElicitRequest,
    ElicitRequestParams, ElicitationSchema, InputRequest, InputRequests, InputRequiredResult,
    InputResponses, PrimitiveSchemaDefinition,
};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Value, json};

use super::fix_confirm::{self, Answer, ConfirmRoute, ElicitFailure, confirm_route};
use super::run_tool_with_limit;
use crate::params::SubmitFeedbackParams;

/// A submit needs the digest of a preview, so the issue holds the text that
/// the user saw.
const MISSING_CONFIRM: &str = r#"{"error":true,"message":"submit: true needs confirm: call feedback without submit, show the preview to the user, then pass its feedback.digest as confirm","exit_code":2}"#;

/// The key of the feedback confirmation form in `inputRequests` and
/// `inputResponses`.
pub const FEEDBACK_CONFIRM_INPUT_KEY: &str = "confirm_feedback_submit";

/// The boolean field of the feedback confirmation form.
const FEEDBACK_CONFIRM_FIELD: &str = "submit";

/// The prefix of `requestState` for a pending feedback submission.
const FEEDBACK_STATE_PREFIX: &str = "feedback-v1:";

/// Run `fallow feedback` with human confirmation before creating a public
/// GitHub issue.
///
/// Preview calls (`submit` unset or `false`) run directly and never start
/// `gh`. Submit calls first compute the preview to verify `confirm` and obtain
/// the exact title, body, digest, and prefilled URL. Clients with form
/// elicitation confirm the title and body before `gh` runs. Clients without
/// form elicitation receive the prefilled `new_issue_url` and start no `gh`
/// process.
pub async fn run_submit_feedback_confirmed(
    binary: &str,
    params: SubmitFeedbackParams,
    context: &RequestContext<RoleServer>,
    responses: Option<&InputResponses>,
    state: Option<&str>,
    confirm_timeout: Duration,
) -> Result<CallToolResponse, McpError> {
    if params.submit != Some(true) {
        let args = build_submit_feedback_args(&params);
        return run_tool_with_limit(binary, "feedback", &args, None)
            .await
            .map(Into::into);
    }
    let Some(expected_confirm) = params.confirm.as_deref() else {
        return Ok(
            CallToolResult::error(vec![ContentBlock::text(MISSING_CONFIRM.to_owned())]).into(),
        );
    };

    // Run a preview without `--yes` first so the CLI validates all fields and
    // computes the redacted title, body, digest, and URL without invoking `gh`.
    let preview_args = build_preview_feedback_args(&params);
    let preview_result = run_tool_with_limit(binary, "feedback", &preview_args, None).await?;
    if preview_result.is_error == Some(true) {
        return Ok(preview_result.into());
    }
    let Some(preview) = parse_preview(&preview_result) else {
        return Ok(preview_result.into());
    };
    if expected_confirm.trim() != preview.digest {
        let message = format!(
            "the report changed since the preview (digest {}, expected {}); show the new preview \
             to the user",
            preview.digest,
            expected_confirm.trim()
        );
        return Ok(
            CallToolResult::error(vec![ContentBlock::text(super::validation_error_body(
                message,
            ))])
            .into(),
        );
    }

    let route = confirm_route(
        context.protocol_version().as_ref(),
        context.client_capabilities().as_ref(),
    );
    if route == ConfirmRoute::Unconfirmed {
        return Ok(not_submitted(NotSubmitted::Unsupported, &preview));
    }

    let answer = if route == ConfirmRoute::InputRequired {
        match fix_confirm::read_retry_field(
            responses,
            state,
            FEEDBACK_CONFIRM_INPUT_KEY,
            FEEDBACK_STATE_PREFIX,
            &preview.digest,
            FEEDBACK_CONFIRM_FIELD,
        ) {
            Some(answer) => Ok(answer),
            None => return Ok(feedback_input_required(&preview).into()),
        }
    } else {
        fix_confirm::request_elicitation(
            context,
            feedback_elicit_params(&preview),
            FEEDBACK_CONFIRM_FIELD,
            confirm_timeout,
            "the feedback call was cancelled",
            "feedback",
        )
        .await
        .map_err(|failure| match failure {
            ElicitFailure::TimedOut => NotSubmitted::TimedOut,
            ElicitFailure::Cancelled => NotSubmitted::Cancelled,
            ElicitFailure::Failed => NotSubmitted::Failed,
        })
    };

    match answer {
        Ok(Answer::Accepted) => {
            let mut submit_params = params;
            submit_params.confirm = Some(preview.digest);
            let args = build_submit_feedback_args(&submit_params);
            run_tool_with_limit(binary, "feedback", &args, None)
                .await
                .map(Into::into)
        }
        Ok(Answer::Declined) => Ok(not_submitted(NotSubmitted::Declined, &preview)),
        Ok(Answer::Cancelled) => Ok(not_submitted(NotSubmitted::Cancelled, &preview)),
        Err(reason) => Ok(not_submitted(reason, &preview)),
    }
}

/// Run `fallow feedback` without MCP elicitation (unit-test helper for preview
/// and missing-confirm checks).
#[cfg(test)]
async fn run_submit_feedback(
    binary: &str,
    params: SubmitFeedbackParams,
) -> Result<CallToolResult, McpError> {
    if params.submit == Some(true) && params.confirm.is_none() {
        return Ok(CallToolResult::error(vec![ContentBlock::text(
            MISSING_CONFIRM.to_owned(),
        )]));
    }
    let args = build_submit_feedback_args(&params);
    run_tool_with_limit(binary, "feedback", &args, None).await
}

/// Build `fallow feedback` arguments that compute the preview without passing
/// `--yes` or `--confirm` (clap requires `--yes` with `--confirm`), so no
/// GitHub CLI process starts.
fn build_preview_feedback_args(params: &SubmitFeedbackParams) -> Vec<String> {
    let mut args = build_base_feedback_args(params);
    push_feedback_tail(&mut args, params);
    args
}

/// Build the `fallow feedback` arguments for the tool parameters.
pub fn build_submit_feedback_args(params: &SubmitFeedbackParams) -> Vec<String> {
    let mut args = build_base_feedback_args(params);
    if params.submit == Some(true) {
        args.push("--yes".to_owned());
        if let Some(confirm) = &params.confirm {
            args.push(format!("--confirm={confirm}"));
        }
    }
    push_feedback_tail(&mut args, params);
    args
}

fn build_base_feedback_args(params: &SubmitFeedbackParams) -> Vec<String> {
    let mut args = vec!["feedback".to_owned()];
    let fields = [
        ("--type", &params.r#type),
        ("--impact", &params.impact),
        ("--task", &params.task),
        ("--command", &params.command),
        ("--expected", &params.expected),
        ("--actual", &params.actual),
        ("--agent", &params.agent),
    ];
    // `--flag=value` keeps a value that starts with `-` a value.
    for (flag, value) in fields {
        if let Some(value) = value {
            args.push(format!("{flag}={value}"));
        }
    }
    args
}

fn push_feedback_tail(args: &mut Vec<String>, params: &SubmitFeedbackParams) {
    if params.no_diagnostics == Some(true) {
        args.push("--no-diagnostics".to_owned());
    }
    args.extend(["--format", "json", "--quiet", "--"].map(str::to_owned));
    // After `--`, a message that starts with a dash stays a message.
    args.push(params.message.clone());
}

struct FeedbackPreview {
    repository: String,
    title: String,
    body: String,
    digest: String,
    new_issue_url: String,
    new_issue_url_truncated: bool,
    raw_feedback: Value,
}

fn parse_preview(result: &CallToolResult) -> Option<FeedbackPreview> {
    let text: String = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
        .collect();
    let parsed: Value = serde_json::from_str(&text).ok()?;
    let feedback = parsed.get("feedback")?;
    Some(FeedbackPreview {
        repository: feedback
            .get("repository")
            .and_then(Value::as_str)
            .unwrap_or("fallow-rs/fallow")
            .to_owned(),
        title: feedback.get("title")?.as_str()?.to_owned(),
        body: feedback.get("body")?.as_str()?.to_owned(),
        digest: feedback.get("digest")?.as_str()?.to_owned(),
        new_issue_url: feedback.get("new_issue_url")?.as_str()?.to_owned(),
        new_issue_url_truncated: feedback
            .get("new_issue_url_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        raw_feedback: feedback.clone(),
    })
}

fn feedback_confirmation_message(preview: &FeedbackPreview) -> String {
    format!(
        "fallow feedback wants to create a public GitHub issue on github.com/{}.\n\n\
         Title: {}\n\n\
         Body:\n{}\n\n\
         Create this public issue?",
        preview.repository,
        preview.title,
        preview.body.trim_end(),
    )
}

fn feedback_confirmation_schema() -> ElicitationSchema {
    let field = BooleanSchema::new()
        .with_default(true)
        .title("Create public GitHub issue")
        .description("Clear this box, or decline the form, to cancel submission.");
    let mut properties = BTreeMap::new();
    properties.insert(
        FEEDBACK_CONFIRM_FIELD.to_owned(),
        PrimitiveSchemaDefinition::Boolean(field),
    );
    ElicitationSchema::new(properties)
}

fn feedback_elicit_params(preview: &FeedbackPreview) -> ElicitRequestParams {
    ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: feedback_confirmation_message(preview),
        requested_schema: feedback_confirmation_schema(),
    }
}

fn feedback_input_required(preview: &FeedbackPreview) -> InputRequiredResult {
    let mut requests = InputRequests::new();
    requests.insert(
        FEEDBACK_CONFIRM_INPUT_KEY.to_owned(),
        InputRequest::Elicitation(ElicitRequest::new(feedback_elicit_params(preview))),
    );
    InputRequiredResult::new(
        Some(requests),
        Some(format!("{FEEDBACK_STATE_PREFIX}{}", preview.digest)),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotSubmitted {
    Unsupported,
    Declined,
    Cancelled,
    TimedOut,
    Failed,
}

impl NotSubmitted {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Failed => "failed",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::Unsupported => {
                "This MCP client does not support form confirmation, so fallow created no public \
                 GitHub issue. Give the user new_issue_url to review and open in a browser. Do \
                 not run gh or submit the issue in another way."
            }
            Self::Declined => {
                "The user declined to create the public GitHub issue. fallow created no issue. \
                 Do not submit this feedback in another way."
            }
            Self::Cancelled => {
                "The confirmation form closed without an answer. fallow created no issue. Do not \
                 submit this feedback in another way. Tell the user the issue was not submitted."
            }
            Self::TimedOut => {
                "No answer to the confirmation form came in time. fallow created no issue. Do not \
                 submit this feedback in another way. Ask the user, then call feedback again."
            }
            Self::Failed => {
                "The client could not show the confirmation form. fallow created no issue. Give \
                 the user new_issue_url to review and open in a browser. Do not run gh or submit \
                 the issue in another way."
            }
        }
    }
}

fn not_submitted(reason: NotSubmitted, preview: &FeedbackPreview) -> CallToolResponse {
    let mut feedback = preview.raw_feedback.clone();
    if let Some(obj) = feedback.as_object_mut() {
        obj.insert("status".to_owned(), json!("manual"));
        obj.insert("reason".to_owned(), json!(reason.message()));
        obj.remove("submit_command");
    }
    let mut body = json!({
        "submitted": false,
        "confirmation": reason.as_str(),
        "repository": preview.repository,
        "title": preview.title,
        "digest": preview.digest,
        "message": reason.message(),
    });
    if matches!(reason, NotSubmitted::Unsupported | NotSubmitted::Failed) {
        body["new_issue_url"] = json!(preview.new_issue_url);
        body["new_issue_url_truncated"] = json!(preview.new_issue_url_truncated);
        body["feedback"] = feedback;
    }
    CallToolResult::structured(body).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_the_default() {
        let args = build_submit_feedback_args(&SubmitFeedbackParams {
            message: "--looks like a flag".to_owned(),
            ..SubmitFeedbackParams::default()
        });
        assert_eq!(
            args,
            [
                "feedback",
                "--format",
                "json",
                "--quiet",
                "--",
                "--looks like a flag"
            ]
        );
    }

    #[tokio::test]
    async fn submit_without_confirm_runs_nothing() {
        let result = run_submit_feedback(
            "binary-that-must-not-run",
            SubmitFeedbackParams {
                message: "m".to_owned(),
                submit: Some(true),
                ..SubmitFeedbackParams::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(result.is_error, Some(true));
        let text = result.content[0].as_text().expect("text error");
        let body: serde_json::Value = serde_json::from_str(&text.text).expect("json error");
        let message = body["message"].as_str().expect("error message");
        assert!(
            message.contains("call feedback without submit"),
            "{message}"
        );
        assert!(!message.contains("submit_feedback"), "{message}");
    }

    #[test]
    fn submit_and_fields_map_to_flags() {
        let args = build_submit_feedback_args(&SubmitFeedbackParams {
            message: "m".to_owned(),
            r#type: Some("false-positive".to_owned()),
            impact: Some("worked-around".to_owned()),
            command: Some("fallow dead-code".to_owned()),
            actual: Some("-1 returned".to_owned()),
            agent: Some("claude-code".to_owned()),
            submit: Some(true),
            confirm: Some("abc".to_owned()),
            no_diagnostics: Some(true),
            ..SubmitFeedbackParams::default()
        });
        let joined = args.join(" ");
        assert!(joined.contains("--type=false-positive --impact=worked-around"));
        assert!(
            joined.contains("--command=fallow dead-code --actual=-1 returned --agent=claude-code")
        );
        assert!(joined.contains("--yes --confirm=abc --no-diagnostics --format json"));
    }
}
