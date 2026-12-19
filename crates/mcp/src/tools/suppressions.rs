use crate::params::ListSuppressionsParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;

pub async fn run_list_suppressions(
    params: ListSuppressionsParams,
) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("suppressions", params, limit, run_list_suppressions_report).await
}

pub(super) fn run_list_suppressions_report(
    params: &ListSuppressionsParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_list_suppressions(params).map_err(invalid)?;
    let analysis = analysis_from_params(params, token);
    let context = api::analysis_context::resolve_programmatic_analysis_context(&analysis)?;
    let run =
        api::run::resolve_programmatic_run(&analysis, &api::run::ProgrammaticEntry::DeadCode)?;
    let fallow_engine::resolved_run::AnalysisSlot::Runs(slot) =
        run.analysis(fallow_config::PlannedAnalysis::DeadCode)
    else {
        return Err(invalid("Suppressions require dead-code analysis.".into()));
    };
    let session = slot.open_session();
    let scope = api::SuppressionScope {
        changed: api::analysis_context::changed_files_for_run(&context)?,
        workspaces: api::analysis_context::workspace_roots_for_session(&context, &session)?,
        files: params
            .files
            .as_ref()
            .filter(|files| !files.is_empty())
            .map(|files| files.iter().map(|file| session.root().join(file)).collect()),
    };
    let options = api::SuppressionsOptions {
        session: &session,
        scope,
        request_outcomes: context.request_outcomes(),
    };
    let output = api::suppressions::run_suppressions(options, |results| {
        let config = session.config();
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(std::path::PathBuf::from)
            .collect::<Vec<_>>();
        fallow_type_aware::refine_type_aware_results_with_config(
            config,
            results,
            &projects,
            &[],
            true,
            false,
            false,
        )
        .map(|_| ())
        .map_err(|error| invalid(error.to_string()))
    })
    .map_err(fallow_output::ProgrammaticError::from)?;
    fallow_output::serialize_suppression_inventory_json_output(output, None).map_err(serialization)
}

pub(super) fn analysis_from_params(
    params: &ListSuppressionsParams,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    let mut analysis = super::embedded::analysis(
        super::api_runtime::shared_params!(params),
        params.production,
        params.workspace.as_deref(),
        token,
    );
    analysis.changed_since.clone_from(&params.changed_since);
    analysis
}

pub(super) fn validate_list_suppressions(params: &ListSuppressionsParams) -> Result<(), String> {
    if params
        .files
        .iter()
        .flatten()
        .any(|path| path.trim().is_empty())
    {
        return Err(validation_error_body("Entries in files must not be empty"));
    }
    Ok(())
}
