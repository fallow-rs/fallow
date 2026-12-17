use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use crate::params::{InspectFormatParam, InspectTarget, InspectTargetParams};

use super::require_non_empty;
#[cfg(test)]
use super::{push_global, push_remote_extends, push_scope};

pub async fn inspect_target(params: &InspectTargetParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call(
        "inspect_target",
        params.clone(),
        limit,
        inspect_target_report,
    )
    .await
}

pub(super) fn inspect_target_report(
    params: &InspectTargetParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_target(params).map_err(invalid)?;
    let mut analysis = analysis(
        super::api_runtime::shared_params!(params),
        params.production,
        params.workspace.as_deref(),
        token,
    );
    analysis.type_aware_require_explicit = params.type_aware_require.is_some();
    analysis.type_aware = super::api_runtime::typed_type_aware(
        params.type_aware,
        params.type_aware_projects.as_deref(),
        params.type_aware_require,
    );
    let target = match &params.target {
        InspectTarget::File { file } => api::InspectTarget::File { file: file.clone() },
        InspectTarget::Symbol { file, export_name } => api::InspectTarget::Symbol {
            file: file.clone(),
            export_name: export_name.clone(),
        },
    };
    let cache = api::context::resolve_analysis_root(analysis.root.as_deref())?.join(".fallow");
    let opts = api::InspectOptions {
        analysis,
        target,
        symbol_chain: params.symbol_chain.unwrap_or(false),
        cloud: params.cloud.unwrap_or(false),
        churn_cache_dir: params
            .include_churn
            .unwrap_or(false)
            .then_some(cache.as_path()),
        analysis_run_id: None,
        max_file_size: None,
    };
    let host = fallow_type_aware::InspectCompanion(&opts.analysis, params.repo.as_deref());
    if params.format == Some(InspectFormatParam::Compact) {
        let run = api::inspect::run_inspect(&opts, &host)?;
        let text = fallow_output::inspect_compact::render(&run.output);
        if run.completeness_failed {
            return Err(fallow_output::ProgrammaticError::new(text, 1));
        }
        return Ok(serde_json::Value::String(text));
    }
    api::inspect::report(&opts, &host)
}

#[cfg(test)]
fn build_inspect_args(params: &InspectTargetParams) -> Result<Vec<String>, String> {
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

fn validate_target(params: &InspectTargetParams) -> Result<(), String> {
    match &params.target {
        InspectTarget::File { file } => require_non_empty("target.file", file)?,
        InspectTarget::Symbol { file, export_name } => {
            require_non_empty("target.file", file)?;
            require_non_empty("target.export_name", export_name)?;
        }
    }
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
    Ok(())
}

#[cfg(test)]
fn push_cloud(args: &mut Vec<String>, params: &InspectTargetParams) -> Result<(), String> {
    validate_target(params)?;
    if params.cloud != Some(true) {
        return Ok(());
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
