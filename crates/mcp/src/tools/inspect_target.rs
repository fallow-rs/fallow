use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use crate::params::{InspectFormatParam, InspectTarget, InspectTargetParams};

use super::{
    push_global, push_remote_extends, push_scope, require_non_empty, run_tool_with_limit,
    validation_error_body,
};

const TOOL: &str = "inspect_target";

/// Run the composed `inspect_target` MCP tool through the shared CLI inspect flow.
pub async fn inspect_target(
    binary: &str,
    params: &InspectTargetParams,
) -> Result<CallToolResult, McpError> {
    match build_inspect_args(params) {
        Ok(args) => run_tool_with_limit(binary, TOOL, &args, params.max_output_bytes).await,
        Err(message) => Ok(CallToolResult::error(vec![ContentBlock::text(
            validation_error_body(message),
        )])),
    }
}

pub(super) fn build_inspect_args(params: &InspectTargetParams) -> Result<Vec<String>, String> {
    let format = params.format.unwrap_or(InspectFormatParam::Json);
    let mut args = vec![
        "inspect".to_string(),
        "--format".to_string(),
        format.as_cli().to_string(),
        "--quiet".to_string(),
    ];
    if format == InspectFormatParam::Json {
        args.push("--explain".to_string());
    }
    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    super::push_type_aware(
        &mut args,
        params.type_aware,
        params.type_aware_projects.as_deref(),
        params.type_aware_require,
    );
    if params.production == Some(false) {
        args.push("--no-production".to_string());
        push_scope(&mut args, None, params.workspace.as_deref());
    } else {
        push_scope(&mut args, params.production, params.workspace.as_deref());
    }
    if params.include_churn == Some(true) {
        args.push("--churn".to_string());
    }

    match &params.target {
        InspectTarget::File { file } => {
            require_non_empty("target.file", file)?;
            args.extend(["--file".to_string(), file.clone()]);
        }
        InspectTarget::Symbol { file, export_name } => {
            require_non_empty("target.file", file)?;
            require_non_empty("target.export_name", export_name)?;
            args.extend(["--symbol".to_string(), format!("{file}:{export_name}")]);
            // OPT-IN: the symbol-level call chain is only meaningful for a
            // symbol target, and only attached when explicitly requested.
            if params.symbol_chain == Some(true) {
                args.push("--symbol-chain".to_string());
            }
        }
    }
    push_cloud(&mut args, params)?;

    Ok(args)
}

/// Forward the OPT-IN cloud section. The CLI refuses `--cloud` with
/// `--symbol` and `--repo` without `--cloud`, so the tool refuses the same
/// calls before it starts a process.
fn push_cloud(args: &mut Vec<String>, params: &InspectTargetParams) -> Result<(), String> {
    let cloud = params.cloud == Some(true);
    if let Some(repo) = params.repo.as_deref() {
        if !cloud {
            return Err("repo needs cloud: true".to_string());
        }
        require_non_empty("repo", repo)?;
    }
    if !cloud {
        return Ok(());
    }
    if matches!(params.target, InspectTarget::Symbol { .. }) {
        return Err(
            "cloud: true needs a file target; production data is per file, not per symbol"
                .to_string(),
        );
    }
    args.push("--cloud".to_string());
    if let Some(repo) = params.repo.as_deref() {
        args.extend(["--repo".to_string(), repo.to_string()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_false_forces_inspect_out_of_production_mode() {
        let params = InspectTargetParams {
            root: None,
            config: None,
            allow_remote_extends: None,
            no_cache: None,
            threads: None,
            type_aware: None,
            type_aware_projects: None,
            type_aware_require: None,
            production: Some(false),
            workspace: Some("pkg-a".to_string()),
            target: InspectTarget::File {
                file: "src/api.ts".to_string(),
            },
            symbol_chain: None,
            include_churn: None,
            cloud: None,
            repo: None,
            format: None,
            max_output_bytes: None,
        };

        let args = build_inspect_args(&params).unwrap();

        assert!(args.contains(&"--explain".to_string()));
        assert!(args.contains(&"--no-production".to_string()));
        assert!(args.windows(2).any(|pair| pair == ["--workspace", "pkg-a"]));
        assert!(!args.contains(&"--production".to_string()));
    }

    #[test]
    fn symbol_chain_opt_in_forwards_flag_only_for_symbol_target() {
        let params = InspectTargetParams {
            root: None,
            config: None,
            allow_remote_extends: None,
            no_cache: None,
            threads: None,
            type_aware: None,
            type_aware_projects: None,
            type_aware_require: None,
            production: None,
            workspace: None,
            target: InspectTarget::Symbol {
                file: "src/api.ts".to_string(),
                export_name: "handler".to_string(),
            },
            symbol_chain: Some(true),
            include_churn: None,
            cloud: None,
            repo: None,
            format: None,
            max_output_bytes: None,
        };

        let args = build_inspect_args(&params).unwrap();
        assert!(args.contains(&"--symbol-chain".to_string()));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--symbol", "src/api.ts:handler"])
        );
    }

    #[test]
    fn symbol_chain_default_off_omits_flag() {
        let params = InspectTargetParams {
            root: None,
            config: None,
            allow_remote_extends: None,
            no_cache: None,
            threads: None,
            type_aware: None,
            type_aware_projects: None,
            type_aware_require: None,
            production: None,
            workspace: None,
            target: InspectTarget::Symbol {
                file: "src/api.ts".to_string(),
                export_name: "handler".to_string(),
            },
            symbol_chain: None,
            include_churn: None,
            cloud: None,
            repo: None,
            format: None,
            max_output_bytes: None,
        };

        let args = build_inspect_args(&params).unwrap();
        assert!(!args.contains(&"--symbol-chain".to_string()));
    }

    #[test]
    fn symbol_chain_ignored_for_file_target() {
        let params = InspectTargetParams {
            root: None,
            config: None,
            allow_remote_extends: None,
            no_cache: None,
            threads: None,
            type_aware: None,
            type_aware_projects: None,
            type_aware_require: None,
            production: None,
            workspace: None,
            target: InspectTarget::File {
                file: "src/api.ts".to_string(),
            },
            symbol_chain: Some(true),
            include_churn: None,
            cloud: None,
            repo: None,
            format: None,
            max_output_bytes: None,
        };

        let args = build_inspect_args(&params).unwrap();
        // A file target carries no symbol, so the chain flag is never forwarded.
        assert!(!args.contains(&"--symbol-chain".to_string()));
    }

    #[test]
    fn churn_opt_in_forwards_flag_for_any_target() {
        let params = InspectTargetParams {
            root: None,
            config: None,
            allow_remote_extends: None,
            no_cache: None,
            threads: None,
            type_aware: None,
            type_aware_projects: None,
            type_aware_require: None,
            production: None,
            workspace: None,
            target: InspectTarget::File {
                file: "src/api.ts".to_string(),
            },
            symbol_chain: None,
            include_churn: Some(true),
            cloud: None,
            repo: None,
            format: None,
            max_output_bytes: None,
        };

        let args = build_inspect_args(&params).unwrap();

        assert!(args.contains(&"--churn".to_string()));
    }

    fn file_params() -> InspectTargetParams {
        serde_json::from_value(serde_json::json!({
            "target": { "type": "file", "file": "src/api.ts" }
        }))
        .unwrap()
    }

    #[test]
    fn cloud_default_off_omits_cloud_flags() {
        let args = build_inspect_args(&file_params()).unwrap();

        assert!(!args.contains(&"--cloud".to_string()));
        assert!(!args.contains(&"--repo".to_string()));
        assert!(args.windows(2).any(|pair| pair == ["--format", "json"]));
        assert!(args.contains(&"--explain".to_string()));
    }

    #[test]
    fn cloud_opt_in_forwards_cloud_and_repo_for_a_file_target() {
        let mut params = file_params();
        params.cloud = Some(true);
        params.repo = Some("acme/app".to_string());

        let args = build_inspect_args(&params).unwrap();

        assert!(args.contains(&"--cloud".to_string()));
        assert!(args.windows(2).any(|pair| pair == ["--repo", "acme/app"]));
    }

    #[test]
    fn cloud_with_a_symbol_target_is_refused() {
        let mut params: InspectTargetParams = serde_json::from_value(serde_json::json!({
            "target": { "type": "symbol", "file": "src/api.ts", "export_name": "loadUser" },
            "cloud": true
        }))
        .unwrap();

        let error = build_inspect_args(&params).unwrap_err();
        assert!(error.contains("file target"), "{error}");

        params.cloud = Some(false);
        assert!(build_inspect_args(&params).is_ok());
    }

    #[test]
    fn repo_without_cloud_is_refused() {
        let mut params = file_params();
        params.repo = Some("acme/app".to_string());

        let error = build_inspect_args(&params).unwrap_err();
        assert_eq!(error, "repo needs cloud: true");
    }

    #[test]
    fn empty_repo_is_refused() {
        let mut params = file_params();
        params.cloud = Some(true);
        params.repo = Some("  ".to_string());

        let error = build_inspect_args(&params).unwrap_err();
        assert_eq!(error, "repo must not be empty");
    }

    #[test]
    fn compact_format_forwards_compact_without_explain() {
        let mut params = file_params();
        params.format = Some(InspectFormatParam::Compact);

        let args = build_inspect_args(&params).unwrap();

        assert!(args.windows(2).any(|pair| pair == ["--format", "compact"]));
        assert!(!args.contains(&"--explain".to_string()));
    }

    /// The config can require complete type-aware evidence, and the compact
    /// text cannot show it, so exit 1 of every compact call is an error.
    #[test]
    fn compact_symbol_call_reads_exit_one_as_the_completeness_error() {
        let mut params: InspectTargetParams = serde_json::from_value(serde_json::json!({
            "target": { "type": "symbol", "file": "src/api.ts", "export_name": "loadUser" },
            "format": "compact"
        }))
        .unwrap();
        let args = build_inspect_args(&params).unwrap();
        assert!(super::super::type_aware_complete_required(&args));

        params.format = None;
        let args = build_inspect_args(&params).unwrap();
        assert!(
            !super::super::type_aware_complete_required(&args),
            "the JSON envelope shows the requirement itself"
        );
    }

    #[test]
    fn unknown_format_is_rejected_by_the_schema() {
        let result: Result<InspectTargetParams, _> = serde_json::from_value(serde_json::json!({
            "target": { "type": "file", "file": "src/api.ts" },
            "format": "sarif"
        }));
        assert!(result.is_err());
    }
}
