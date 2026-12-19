use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use crate::params::{InspectFormatParam, InspectTarget, InspectTargetParams};

use super::require_non_empty;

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
    let analysis = analysis_from_params(params, token);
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

fn analysis_from_params(
    params: &InspectTargetParams,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    let mut analysis = super::embedded::analysis(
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
    analysis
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
mod tests {
    use super::*;

    fn file_params() -> InspectTargetParams {
        serde_json::from_value(serde_json::json!({
            "target": { "type": "file", "file": "src/api.ts" }
        }))
        .unwrap()
    }

    #[test]
    fn scope_and_type_aware_params_reach_the_analysis() {
        let mut params = file_params();
        params.production = Some(false);
        params.workspace = Some("pkg-a".to_string());
        params.type_aware = Some(true);
        params.type_aware_require = Some(crate::params::TypeAwareRequireParam::Complete);

        let analysis = analysis_from_params(&params, None);

        assert!(!analysis.production);
        assert_eq!(analysis.production_override, Some(false));
        assert_eq!(analysis.workspace, Some(vec!["pkg-a".to_string()]));
        assert_eq!(analysis.type_aware.enabled, Some(true));
        assert_eq!(
            analysis.type_aware.require,
            fallow_config::TypeAwareRequire::Complete
        );
        assert!(analysis.type_aware_require_explicit);
    }

    /// The report of one call on a repository with one commit and one
    /// symbol that a second file calls.
    fn report(target: serde_json::Value) -> serde_json::Value {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::create_dir(root.join("src")).unwrap();
        for (file, source) in [
            (
                "package.json",
                r#"{"name":"inspect","main":"src/index.ts"}"#,
            ),
            (
                "src/index.ts",
                "import { handler } from './api';\nconsole.log(handler());\n",
            ),
            ("src/api.ts", "export const handler = () => 1;\n"),
        ] {
            std::fs::write(root.join(file), source).unwrap();
        }
        super::super::base_root_fixture::git(root, &["init", "-b", "main"]);
        super::super::base_root_fixture::commit_all(root, "initial");
        let mut params = target;
        params["root"] = root.display().to_string().into();
        params["no_cache"] = true.into();
        inspect_target_report(&serde_json::from_value(params).unwrap(), None).unwrap()
    }

    #[test]
    fn symbol_chain_is_opt_in_and_needs_a_symbol_target() {
        let symbol = serde_json::json!({
            "type": "symbol", "file": "src/api.ts", "export_name": "handler"
        });
        let file = serde_json::json!({ "type": "file", "file": "src/api.ts" });

        let chain = report(serde_json::json!({ "target": symbol, "symbol_chain": true }));
        assert_eq!(
            chain["evidence"]["symbol_chain"]["status"], "ok",
            "{chain:#}"
        );
        for params in [
            serde_json::json!({ "target": symbol }),
            serde_json::json!({ "target": file, "symbol_chain": true }),
        ] {
            let json = report(params);
            assert!(json["evidence"]["symbol_chain"].is_null(), "{json:#}");
        }
    }

    #[test]
    fn include_churn_adds_the_churn_section_to_a_file_target() {
        let json = report(serde_json::json!({
            "target": { "type": "file", "file": "src/api.ts" },
            "include_churn": true,
        }));
        assert_eq!(json["evidence"]["churn"]["status"], "ok", "{json:#}");
    }

    #[test]
    fn compact_format_returns_text() {
        let compact = report(serde_json::json!({
            "target": { "type": "file", "file": "src/api.ts" },
            "format": "compact",
        }));
        assert!(
            compact
                .as_str()
                .is_some_and(|text| text.contains("src/api.ts")),
            "{compact}"
        );
    }

    #[test]
    fn cloud_with_a_symbol_target_is_refused() {
        let mut params: InspectTargetParams = serde_json::from_value(serde_json::json!({
            "target": { "type": "symbol", "file": "src/api.ts", "export_name": "loadUser" },
            "cloud": true
        }))
        .unwrap();

        let error = validate_target(&params).unwrap_err();
        assert!(error.contains("file target"), "{error}");

        params.cloud = Some(false);
        assert!(validate_target(&params).is_ok());
    }

    #[test]
    fn repo_without_cloud_is_refused() {
        let mut params = file_params();
        params.repo = Some("acme/app".to_string());

        let error = validate_target(&params).unwrap_err();
        assert_eq!(error, "repo needs cloud: true");
    }

    #[test]
    fn empty_repo_is_refused() {
        let mut params = file_params();
        params.cloud = Some(true);
        params.repo = Some("  ".to_string());

        let error = validate_target(&params).unwrap_err();
        assert_eq!(error, "repo must not be empty");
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
