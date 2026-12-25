use crate::params::GraphQueryParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;

pub async fn run_graph_query(params: GraphQueryParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("query", params, limit, run_graph_query_report).await
}

pub(super) fn run_graph_query_report(
    params: &GraphQueryParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;

    validate_graph_query(params).map_err(invalid)?;
    let analysis = analysis_from_params(params, token, api::run::EnvSnapshot::capture());
    let queries = params
        .queries
        .iter()
        .map(|item| api::GraphQueryItem {
            op: item.op.clone(),
            params: item.params.clone(),
        })
        .collect();
    let options = api::GraphQueryOptions { analysis, queries };
    api::run_graph_query(&options).and_then(api::serialize_graph_query_programmatic_json)
}

pub(super) fn analysis_from_params(
    params: &GraphQueryParams,
    token: super::embedded::Token,
    env: fallow_engine::programmatic::run::EnvSnapshot,
) -> fallow_engine::programmatic::AnalysisOptions {
    use super::run_inputs::{ToolProduction, TypedTool, typed_call};
    typed_call(
        TypedTool::GraphQuery,
        super::api_runtime::shared_params!(params),
        ToolProduction::global(params.production),
        env,
        token,
    )
    .analysis
}

pub(super) fn validate_graph_query(params: &GraphQueryParams) -> Result<(), String> {
    if params.queries.is_empty() {
        return Err(validation_error_body(
            "queries must contain at least one query item",
        ));
    }
    if params.queries.len() > fallow_engine::programmatic::MAX_GRAPH_QUERIES {
        return Err(validation_error_body(format!(
            "queries must contain at most {} items",
            fallow_engine::programmatic::MAX_GRAPH_QUERIES
        )));
    }
    for item in &params.queries {
        if item.op.trim().is_empty() {
            return Err(validation_error_body("query op must not be empty"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::shared_settings::Scope;
    use super::analysis_from_params;
    use fallow_engine::programmatic::run::EnvSnapshot;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::shared_settings::assert_shared_settings(
            "graph_query",
            &serde_json::json!({ "queries": [{ "op": "graph.modules" }] }),
            Scope::PRODUCTION,
            |params| analysis_from_params(params, None, EnvSnapshot::capture()),
        );
    }
}
