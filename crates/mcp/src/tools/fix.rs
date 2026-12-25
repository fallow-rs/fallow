use std::sync::Arc;
use std::time::Duration;

use fallow_engine::programmatic::{FixApproval, WriteGate};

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
    let call = FixCall {
        params,
        approval: None,
        write_gate: None,
    };
    super::embedded::call("fix_preview", call, limit, fix_report).await
}

/// The inputs of one fix run.
struct FixCall {
    params: FixParams,
    /// The approved preview. `None` for a preview.
    approval: Option<FixApproval>,
    /// Decides whether a stop comes before the first write.
    write_gate: Option<Arc<WriteGate>>,
}

fn fix_report(call: &FixCall, token: super::embedded::Token) -> super::embedded::Report {
    use super::embedded::{analysis, invalid, serialization};
    use fallow_engine::programmatic::{self as api, FixMode, FixRequest, run::ProgrammaticEntry};
    use fallow_engine::resolved_run::AnalysisSlot;
    let FixCall {
        params,
        approval,
        write_gate,
    } = call;
    let mut options = analysis(
        super::api_runtime::shared_params!(params),
        params.production,
        params.workspace.as_deref(),
        token,
    );
    options.ambient_diff_file = options
        .host
        .as_ref()
        .and_then(|host| super::api_runtime::env_diff_file(&host.env));
    let context = api::analysis_context::resolve_programmatic_analysis_context(&options)?;
    let reload = || {
        let run = api::run::resolve_programmatic_run(&options, &ProgrammaticEntry::DeadCode)?;
        let AnalysisSlot::Runs(slot) = run.analysis(fallow_config::PlannedAnalysis::DeadCode)
        else {
            return Err(invalid("Fix requires dead-code analysis.".into()));
        };
        let mut config = slot.config().clone();
        let semantic = run.type_aware().map_err(|error| invalid(error.message()))?;
        run.validate_type_aware_projects(semantic)
            .map_err(invalid)?;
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
        diff: context.diff_with_text(),
        changed_since: |root, base| fallow_engine::changed_files::changed_files(root, base).ok(),
        report_baselines: |_| {},
        baselines: context.package_baselines(),
        seed: |root| {
            use api::runtime::config_seed;
            config_seed::build_json_config(&config_seed::detect_project(root))
        },
        reload: &reload,
        refine: fallow_type_aware::fix::refine,
        stop: api::FixStop {
            cancellation: context.cancellation(),
            write_gate: write_gate.as_deref(),
        },
    };
    let output = api::fix::run(&request)?;
    let mut report = output.report();
    report.request_outcomes = context.request_outcomes();
    let mut report = report.into_envelope().map_err(serialization)?;
    if output.exit_code != 0 {
        report["exit_code"] = output.exit_code.into();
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
    let write_gate = Arc::new(WriteGate::default());
    super::embedded::call_with_gate(
        "fix_apply",
        FixCall {
            params: params.clone(),
            approval: Some(approved),
            write_gate: Some(Arc::clone(&write_gate)),
        },
        params.max_output_bytes,
        Some(write_gate),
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
        options: mut params,
        plan: preview,
    } = request;
    params.no_cache = Some(true);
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
            // Only the plan that the person confirmed may apply.
            if route == ConfirmRoute::Request {
                match preview_plan(&params).await? {
                    Ok(current) if current.digest == plan.digest => {}
                    Ok(_) => return Ok(fix_confirm::not_applied(NotApplied::PlanChanged, &plan)),
                    Err(error) => return Ok(error.into()),
                }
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
///
/// The dry run is a step of `fix_apply`, so a timeout names that tool. The
/// unused write gate makes the timeout say that no file was changed.
async fn preview_plan(params: &FixParams) -> Result<Result<FixPlan, CallToolResult>, McpError> {
    let call = FixCall {
        params: params.clone(),
        approval: None,
        write_gate: None,
    };
    let preview = super::embedded::call_with_gate(
        "fix_apply",
        call,
        params.max_output_bytes,
        Some(Arc::new(WriteGate::default())),
        fix_report,
    )
    .await?;
    let plan = fix_confirm::summarize_preview(&result_text(&preview));
    if plan.counts.is_none() {
        return Ok(Err(preview));
    }
    Ok(Ok(plan))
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    const LIBRARY: &str = "export const used = 1;\nexport const unused = 2;\n";

    /// The cancellation must reach the analysis of the fix run, and the write
    /// gate must reach its commit.
    #[test]
    fn a_stopped_apply_changes_no_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir(root.join("src")).expect("source dir");
        for (path, text) in [
            ("package.json", r#"{"name":"a","main":"src/index.ts"}"#),
            (
                "src/index.ts",
                "import { used } from './lib';\nconsole.log(used);\n",
            ),
            ("src/lib.ts", LIBRARY),
        ] {
            std::fs::write(root.join(path), text).expect("write project");
        }
        let params = FixParams {
            root: Some(root.to_string_lossy().into_owned()),
            no_cache: Some(true),
            no_create_config: Some(true),
            ..Default::default()
        };
        let run = |approved: Option<&str>, cancelled: bool, stopped: bool| {
            let write_gate = Arc::new(WriteGate::default());
            assert!(!stopped || write_gate.stop());
            let call = FixCall {
                params: params.clone(),
                approval: approved.map(|text| serde_json::from_str(text).expect("a preview")),
                write_gate: Some(write_gate),
            };
            fix_report(&call, Some(Arc::new(AtomicBool::new(cancelled))))
        };
        let preview = run(None, false, false).expect("the preview").to_string();
        let library = || std::fs::read_to_string(root.join("src/lib.ts")).expect("read library");
        for (cancelled, stopped) in [(true, false), (false, true)] {
            let error = run(Some(&preview), cancelled, stopped).expect_err("the run stops");
            assert_eq!(error.code.as_deref(), Some("FALLOW_CANCELLED"));
            assert_eq!(library(), LIBRARY);
        }
        run(Some(&preview), false, false).expect("the apply");
        assert_ne!(library(), LIBRARY);
    }
}
