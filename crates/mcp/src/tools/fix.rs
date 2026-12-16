use std::time::Duration;

use crate::params::FixParams;

use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolResponse, CallToolResult, CancelledNotificationParam, ClientResult, ElicitRequest,
    InputResponses, ServerRequest,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RoleServer, ServiceError};

use super::fix_confirm::{self, Answer, ConfirmRoute, FixPlan, NotApplied, confirm_route};

pub async fn run_fix_preview(params: FixParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("fix_preview", (params, None), limit, fix_report).await
}

fn fix_report(
    input: &(FixParams, Option<fallow_engine::programmatic::FixApproval>),
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::{analysis, invalid, serialization};
    use fallow_engine::programmatic::{self as api, FixMode, FixRequest, run::ProgrammaticEntry};
    use fallow_engine::resolved_run::AnalysisSlot;
    let (params, approval) = input;
    let options = analysis(
        super::api_runtime::shared_params!(params),
        params.production,
        params.workspace.as_deref(),
        token,
    );
    let context = api::analysis_context::resolve_programmatic_analysis_context(&options)?;
    let reload = || {
        let run = api::run::resolve_programmatic_run(&options, &ProgrammaticEntry::DeadCode)?;
        let AnalysisSlot::Runs(slot) = run.analysis(fallow_config::PlannedAnalysis::DeadCode)
        else {
            return Err(invalid("Fix requires dead-code analysis.".into()));
        };
        let mut config = slot.config().clone();
        let semantic = run.type_aware().map_err(|error| invalid(error.message()))?;
        config.type_aware.enabled = *semantic.enabled.value();
        config.type_aware.require = *semantic.require.value();
        config.type_aware.projects = semantic
            .projects
            .value()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if params.show_cascade.unwrap_or(false) {
            config.runtime = config
                .runtime
                .with(fallow_config::ResolvedConfigFlags::SHOW_CASCADE);
        }
        Ok((run, config))
    };
    let (run, config) = reload()?;
    let AnalysisSlot::Runs(slot) = run.analysis(fallow_config::PlannedAnalysis::DeadCode) else {
        return Err(invalid("Fix requires dead-code analysis.".into()));
    };
    let workspace = if options.workspace.is_some() {
        let session = slot.open_session();
        api::analysis_context::workspace_roots_for_session(&context, &session)?
    } else {
        None
    };
    let scope = fallow_engine::fix_plan::confidence::FixScope {
        workspace: options.workspace.as_deref(),
        ..Default::default()
    };
    let request = FixRequest {
        run: slot,
        config: &config,
        config_path: options.config_path.as_ref(),
        mode: approval
            .as_ref()
            .map_or(FixMode::PreviewForApproval, FixMode::Apply),
        output: fallow_config::OutputFormat::Json,
        no_create_config: params.no_create_config.unwrap_or(false),
        scope: &scope,
        workspace,
        diff: None,
        changed_since: |root, base| fallow_engine::changed_files::changed_files(root, base).ok(),
        report_baselines: |_| {},
        baselines: &fallow_engine::change_scope::PackageBaselineCache::new(),
        seed: |root| {
            use api::runtime::config_seed;
            config_seed::build_json_config(&config_seed::detect_project(root))
        },
        reload: &reload,
        refine: fallow_type_aware::fix::refine,
    };
    context.ensure_not_cancelled("fix")?;
    let output = api::fix::run(&request)?;
    let mut report = output.report().into_envelope().map_err(serialization)?;
    if output.exit_code != 0 {
        report["exit_code"] = output.exit_code.into();
    } else if output
        .plan
        .as_ref()
        .is_some_and(|plan| !plan.files.is_empty())
    {
        report["apply_hint"] = crate::tool_guides::FIX_HINT.into();
    }
    Ok(report)
}

#[cfg(test)]
pub async fn run_fix_apply(params: FixParams) -> Result<CallToolResult, McpError> {
    let plan = match preview_plan(&params).await? {
        Ok(plan) => plan,
        Err(preview) => return Ok(preview),
    };
    apply_plan(&params, &plan).await
}

async fn apply_plan(params: &FixParams, plan: &FixPlan) -> Result<CallToolResult, McpError> {
    let approved = match serde_json::from_str(&plan.preview) {
        Ok(value) => value,
        Err(error) => {
            return Ok(crate::server::invalid(format!(
                "Invalid fix preview: {error}"
            )));
        }
    };
    super::embedded::call(
        "fix_apply",
        (params.clone(), Some(approved)),
        params.max_output_bytes,
        fix_report,
    )
    .await
}

/// Run `fix_apply` behind the confirmation form when the client declares form
/// elicitation. See [`fix_confirm`] for the two protocol routes.
///
/// The caller supplies the preview. An empty plan applies without a question. A
/// decline, cancel, timeout, client failure or changed plan returns an
/// `applied: false` result and writes no file. `confirm_timeout` bounds the
/// wait for an answer to `elicitation/create`.
pub async fn run_fix_apply_confirmed(
    request: crate::params::FixApplyParams,
    context: &RequestContext<RoleServer>,
    responses: Option<&InputResponses>,
    state: Option<&str>,
    confirm_timeout: Duration,
) -> Result<CallToolResponse, McpError> {
    let crate::params::FixApplyParams {
        options: params,
        plan: preview,
    } = request;
    let route = confirm_route(
        context.protocol_version().as_ref(),
        context.client_capabilities().as_ref(),
    );
    let plan = fix_confirm::summarize_preview(&preview.to_string());
    if plan.counts.is_none()
        || preview["protocol_version"] != fallow_output::wire::REPORT_PROTOCOL_VERSION
    {
        return Ok(crate::server::invalid_for_tool(
            "fix_apply",
            "Pass the full fix_preview report for the current protocol.",
            "plan",
        )
        .into());
    }
    if route == ConfirmRoute::Unconfirmed || plan.is_empty() {
        return apply_plan(&params, &plan).await.map(Into::into);
    }
    let answer = if route == ConfirmRoute::InputRequired {
        match fix_confirm::read_retry(responses, state, &plan) {
            Some(answer) => Ok(answer),
            None => return Ok(fix_confirm::input_required(&plan).into()),
        }
    } else {
        request_answer(context, &plan, confirm_timeout).await
    };
    match answer {
        Ok(Answer::Accepted) => {
            if route == ConfirmRoute::Request && !plan_is_current(&params, &plan).await? {
                return Ok(fix_confirm::not_applied(NotApplied::PlanChanged, &plan));
            }
            apply_plan(&params, &plan).await.map(Into::into)
        }
        Ok(Answer::Declined) => Ok(fix_confirm::not_applied(NotApplied::Declined, &plan)),
        Ok(Answer::Cancelled) => Ok(fix_confirm::not_applied(NotApplied::Cancelled, &plan)),
        Err(reason) => Ok(fix_confirm::not_applied(reason, &plan)),
    }
}

/// Run the dry run and summarize its plan. `Err` carries a preview result
/// that is no fix envelope, such as a config error, for the caller to return.
///
/// `fallow fix --dry-run` exits 2 when it skips a `content_changed` or
/// `mixed_line_endings` file. That result has `is_error` set but still holds
/// the plan. The form shows the skipped files with the proposed edits.
async fn preview_plan(params: &FixParams) -> Result<Result<FixPlan, CallToolResult>, McpError> {
    let preview = run_fix_preview(params.clone()).await?;
    let plan = fix_confirm::summarize_preview(&result_text(&preview));
    if plan.counts.is_none() {
        return Ok(Err(preview));
    }
    Ok(Ok(plan))
}

/// True when a fresh dry run gives the plan that the person confirmed.
async fn plan_is_current(params: &FixParams, confirmed: &FixPlan) -> Result<bool, McpError> {
    Ok(preview_plan(params)
        .await?
        .is_ok_and(|plan| plan.digest == confirmed.digest))
}

/// Send `elicitation/create` and wait for the answer, the timeout, or the
/// cancellation of the tool call, whichever comes first.
async fn request_answer(
    context: &RequestContext<RoleServer>,
    plan: &FixPlan,
    timeout: Duration,
) -> Result<Answer, NotApplied> {
    let request =
        ServerRequest::ElicitRequest(ElicitRequest::new(fix_confirm::elicit_params(plan)));
    let mut options = PeerRequestOptions::no_options();
    options.timeout = Some(timeout);
    let handle = context
        .peer
        .send_request_with_option(request, options)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "fix_apply confirmation request failed");
            NotApplied::Failed
        })?;
    let id = handle.id.clone();
    let result = tokio::select! {
        result = handle.await_response() => result,
        () = context.ct.cancelled() => {
            // rmcp cancels its own request only on a timeout. Without this
            // notification the client keeps the form open after the call ends.
            let cancel = CancelledNotificationParam::new(
                Some(id),
                Some("the fix_apply call was cancelled".to_string()),
            );
            let _ = context.peer.notify_cancelled(cancel).await;
            return Err(NotApplied::Cancelled);
        }
    };
    match result {
        Ok(ClientResult::ElicitResult(result)) => Ok(fix_confirm::answer_from_result(&result)),
        Err(ServiceError::Timeout { .. }) => Err(NotApplied::TimedOut),
        Err(ServiceError::Cancelled { .. }) => Err(NotApplied::Cancelled),
        Ok(_) => Err(NotApplied::Failed),
        Err(error) => {
            tracing::warn!(%error, "fix_apply confirmation request failed");
            Err(NotApplied::Failed)
        }
    }
}

/// The concatenated text blocks of a tool result.
fn result_text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
        .collect()
}
