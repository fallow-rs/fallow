//! Plan a PR comment from local files without a provider connection.

use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use serde::Serialize;

use crate::ci_input_file::read_text_file;
use crate::cli_args::CiCli;
use crate::error::emit_input_error_with_style;

pub fn run(
    command: CiCli,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let CiCli::PlanPrComment {
        body,
        marker_id,
        clean,
        existing_comment_id,
        existing_body,
    } = command
    else {
        unreachable!("ci plan-pr-comment runner called with different variant");
    };

    let body = match read_text_file(&body, "PR comment body") {
        Ok(body) => body,
        Err(e) => return emit_input_error_with_style(&e, output, json_style),
    };
    let existing = match existing_comment(existing_comment_id, existing_body.as_deref()) {
        Ok(existing) => existing,
        Err(e) => return emit_input_error_with_style(&e, output, json_style),
    };
    let envelope = fallow_output::PrCommentEnvelope {
        marker_id,
        body,
        is_clean: clean,
        details_url: None,
        check_summary: None,
        truncation: fallow_output::PrCommentTruncation::default(),
    };
    let plan = fallow_output::plan_pr_comment_post(&fallow_output::PrCommentPostPlanInput {
        envelope: &envelope,
        existing: existing.as_ref(),
    });
    emit_pr_comment_post_plan(&plan, output, json_style)
}

fn existing_comment(
    id: Option<String>,
    body: Option<&Path>,
) -> Result<Option<fallow_output::ExistingPrComment>, String> {
    let Some(id) = id else {
        return Ok(None);
    };
    let Some(body_path) = body else {
        return Ok(Some(fallow_output::ExistingPrComment {
            id,
            body: String::new(),
        }));
    };
    Ok(Some(fallow_output::ExistingPrComment {
        id,
        body: read_text_file(body_path, "existing PR comment body")?,
    }))
}

pub fn emit_pr_comment_post_plan(
    plan: &fallow_output::PrCommentPostPlan,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    emit_ci_command_json(plan, "PR comment post plan", output, json_style)
}

pub fn emit_ci_command_json<T: Serialize + ?Sized>(
    value: &T,
    kind: &str,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match serde_json::to_value(value) {
        Ok(value) => crate::report::emit_report_json(&value, kind, json_style),
        Err(e) => emit_input_error_with_style(
            &format!("JSON serialization error: {e}"),
            output,
            json_style,
        ),
    }
}
