use crate::params::SecurityCandidatesParams;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    fallback_policy::filled, push_global, push_remote_extends, push_str_flag, run_tool_with_limit,
    validation_error_body,
};

const VALID_SECURITY_GATES: &[&str] = &["new", "newly-reachable"];

/// Run `security_candidates`. This remains CLI-backed until the security
/// candidate surface has a command-neutral programmatic API.
pub async fn run_security_candidates(
    binary: &str,
    params: SecurityCandidatesParams,
) -> Result<CallToolResult, McpError> {
    match build_security_candidates_args(&params) {
        Ok(args) => {
            run_tool_with_limit(
                binary,
                "security_candidates",
                &args,
                params.max_output_bytes,
            )
            .await
        }
        Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    }
}

/// Build CLI arguments for the `security_candidates` tool.
pub fn build_security_candidates_args(
    params: &SecurityCandidatesParams,
) -> Result<Vec<String>, String> {
    if filled(params.workspace.as_deref()) && filled(params.changed_workspaces.as_deref()) {
        return Err(validation_error_body(
            "workspace and changed_workspaces are mutually exclusive for security_candidates",
        ));
    }
    if let Some(ref gate) = params.gate
        && !VALID_SECURITY_GATES.contains(&gate.as_str())
    {
        return Err(validation_error_body(format!(
            "Invalid gate '{gate}'. Valid values: new, newly-reachable"
        )));
    }
    if params.gate.as_deref() == Some("newly-reachable") && !filled(params.changed_since.as_deref())
    {
        return Err(validation_error_body(
            "gate=newly-reachable requires changed_since for security_candidates",
        ));
    }

    let mut args = vec![
        "security".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    if params.candidates == Some(true) {
        args.insert(1, "--candidates".into());
    }
    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_str_flag(&mut args, "--workspace", params.workspace.as_deref());
    push_str_flag(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    if let Some(paths) = params.paths.as_ref() {
        for path in paths {
            if path.trim().is_empty() {
                return Err(validation_error_body("paths entries must not be empty"));
            }
            args.extend(["--file".to_string(), path.clone()]);
        }
    }
    push_str_flag(
        &mut args,
        "--changed-workspaces",
        params.changed_workspaces.as_deref(),
    );
    if params.surface == Some(true) {
        args.push("--surface".to_string());
    }
    push_str_flag(&mut args, "--gate", params.gate.as_deref());

    Ok(args)
}
