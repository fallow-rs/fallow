use crate::params::ImpactClosureParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::{
    push_global, push_remote_extends, push_scope, run_tool_with_limit, validation_error_body,
};

/// Run the read-only `impact_closure` evidence query through the existing
/// `dead-code --impact-closure` CLI path.
pub async fn run_impact_closure(
    binary: &str,
    params: ImpactClosureParams,
) -> Result<CallToolResult, McpError> {
    let args = match build_impact_closure_args(&params) {
        Ok(args) => args,
        Err(msg) => {
            return Ok(CallToolResult::error(vec![
                rmcp::model::ContentBlock::text(msg),
            ]));
        }
    };
    run_tool_with_limit(binary, "impact_closure", &args, params.max_output_bytes).await
}

/// Build CLI arguments for the `impact_closure` tool.
pub fn build_impact_closure_args(params: &ImpactClosureParams) -> Result<Vec<String>, String> {
    if params.path.trim().is_empty() {
        return Err(validation_error_body("path must not be empty"));
    }

    let mut args = vec![
        "dead-code".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_scope(&mut args, params.production, params.workspace.as_deref());
    args.extend(["--impact-closure".to_string(), params.path.clone()]);

    Ok(args)
}
