use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::FindDuplicationParams;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    DuplicationOptions, run_duplication, serialize_duplication_programmatic_json,
};
use fallow_types::rules::RuleSurface;
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, non_empty_string, run_api_blocking, shared_params, typed_tool_result,
        workspace_patterns_from_param,
    },
    duplication_mode_from_param, duplication_threshold_from_param, min_occurrences_from_param,
    min_tokens_from_param,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    test_duplication_profile_from_param,
};

pub async fn run_find_duplication(
    params: FindDuplicationParams,
) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match duplication_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };

    let result = run_api_blocking("analyze", cancellation, move || {
        run_duplication(&options).and_then(serialize_duplication_programmatic_json)
    })
    .await?;
    Ok(typed_tool_result("analyze", result))
}

pub(super) fn duplication_options_from_params(
    params: &FindDuplicationParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<DuplicationOptions, String> {
    let mut gates = fallow_engine::programmatic::GateOptions::report(
        params.group_by.as_deref(),
        params.explain_skipped.unwrap_or(false),
    )
    .map_err(super::validation_error_body)?;
    params.findings.apply(&mut gates);
    gates.baselines.duplication = super::api_runtime::non_empty_path(params.baseline.as_deref());
    let call = typed_call(
        TypedTool::FindDuplication,
        shared_params!(params),
        ToolProduction::default(),
        env,
        cancellation,
    );
    Ok(DuplicationOptions {
        selection: super::analyze::selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            RuleSurface::Duplication,
        )?,
        analysis: AnalysisOptions {
            gates,
            changed_since: non_empty_string(params.changed_since.as_deref()),
            no_package_baselines: params.no_package_baselines.unwrap_or(false),
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        mode: duplication_mode_from_param(params.mode.as_deref())?,
        near: params.near,
        min_tokens: min_tokens_from_param(params.min_tokens)?,
        min_lines: params.min_lines.map(|value| value as usize),
        min_occurrences: min_occurrences_from_param(params.min_occurrences)?,
        threshold: duplication_threshold_from_param(params.threshold)?,
        skip_local: params.skip_local,
        ignore_symlinks: params.ignore_symlinks,
        cross_language: params.cross_language,
        ignore_imports: params.ignore_imports,
        test_profile: test_duplication_profile_from_param(params.test_profile.as_deref())?,
        top: params.top,
        include_fragments: Some(params.include_fragments.unwrap_or(false)),
    })
}

#[cfg(test)]
mod tests {
    use fallow_config::DetectionMode as DuplicationMode;
    use rmcp::model::ContentBlock;

    use super::*;

    #[test]
    fn api_path_accepts_pure_analysis_params() {
        let params = FindDuplicationParams {
            root: Some(String::new()),
            config: Some(String::new()),
            mode: Some("loose".to_string()),
            near: Some(true),
            workspace: Some("apps/web".to_string()),
            min_tokens: Some(12),
            min_lines: Some(3),
            min_occurrences: Some(4),
            skip_local: Some(true),
            ignore_symlinks: Some(true),
            cross_language: Some(true),
            ignore_imports: Some(false),
            top: Some(7),
            changed_since: Some("main".to_string()),
            no_cache: Some(true),
            threads: Some(2),
            ..FindDuplicationParams::default()
        };

        let options = duplication_options_from_params(&params, None, EnvSnapshot::capture())
            .expect("options");
        assert!(options.analysis.root.is_none());
        assert!(options.analysis.config_path.is_none());
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["apps/web".to_string()])
        );
        assert_eq!(options.analysis.changed_since.as_deref(), Some("main"));
        assert!(options.analysis.no_cache);
        assert_eq!(options.analysis.threads, Some(2));
        assert!(matches!(options.mode, Some(DuplicationMode::Loose)));
        assert_eq!(options.near, Some(true));
        assert_eq!(options.min_tokens, Some(12));
        assert_eq!(options.min_lines, Some(3));
        assert_eq!(options.min_occurrences, Some(4));
        assert_eq!(options.skip_local, Some(true));
        assert_eq!(options.ignore_symlinks, Some(true));
        assert_eq!(options.cross_language, Some(true));
        assert_eq!(options.ignore_imports, Some(false));
        assert_eq!(options.top, Some(7));
    }

    #[test]
    fn api_path_reuses_cli_validation_for_bad_mode() {
        let params = FindDuplicationParams {
            mode: Some("LOOSE".to_string()),
            ..FindDuplicationParams::default()
        };
        let err = duplication_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid mode");
        assert!(err.contains("Invalid mode"), "{err}");

        let removed = FindDuplicationParams {
            mode: Some("SEMANTIC".to_string()),
            ..FindDuplicationParams::default()
        };
        let err = duplication_options_from_params(&removed, None, EnvSnapshot::capture())
            .expect_err("removed v3 mode");
        assert!(
            err.contains(
                "was removed in v4. Use loose (set normalization.consistentIdentifiers: false to keep v3 matches)."
            ),
            "{err}"
        );
    }

    #[test]
    fn api_path_reuses_cli_validation_for_min_occurrences() {
        let params = FindDuplicationParams {
            min_occurrences: Some(1),
            ..FindDuplicationParams::default()
        };
        let err = duplication_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid min occurrences");
        assert!(err.contains("min_occurrences must be at least 2"));
    }

    #[test]
    fn fragments_are_opt_in_over_mcp() {
        let default_options = duplication_options_from_params(
            &FindDuplicationParams::default(),
            None,
            EnvSnapshot::capture(),
        )
        .expect("options");
        assert_eq!(default_options.include_fragments, Some(false));

        let requested = duplication_options_from_params(
            &FindDuplicationParams {
                include_fragments: Some(true),
                ..FindDuplicationParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect("options");
        assert_eq!(requested.include_fragments, Some(true));
    }

    #[tokio::test]
    async fn run_find_duplication_api_path_returns_json_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("a.ts"),
            "export function first() {\n  const value = 1;\n  const next = value + 1;\n  return next;\n}\n",
        )
        .expect("write a");
        std::fs::write(
            project.path().join("b.ts"),
            "export function second() {\n  const value = 1;\n  const next = value + 1;\n  return next;\n}\n",
        )
        .expect("write b");

        let result = run_find_duplication(FindDuplicationParams {
            root: Some(project.path().display().to_string()),
            min_tokens: Some(5),
            min_lines: Some(1),
            no_cache: Some(true),
            ..FindDuplicationParams::default()
        })
        .await
        .expect("api result");

        assert_eq!(result.is_error, Some(false));
        let text = match &result.content[0] {
            ContentBlock::Text(text) => &text.text,
            _ => panic!("expected text content"),
        };
        let json: serde_json::Value = serde_json::from_str(text).expect("json");
        assert_eq!(json["kind"], "duplication");
        assert!(json["findings"].is_array());
    }

    /// `baselines.duplication` makes `fallow duplication` hide the clone groups of that
    /// file. The typed route applies it too, so the tool needs no CLI.
    #[tokio::test]
    async fn config_duplication_baseline_stays_on_the_typed_route() {
        use super::super::api_runtime::{baselines_config_project, typed_result_json};
        let project = baselines_config_project(r#"{"duplication":"x.json"}"#);
        let params = FindDuplicationParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..FindDuplicationParams::default()
        };
        let json = typed_result_json(run_find_duplication(params).await);
        assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    }

    #[test]
    fn duplication_threshold_params_reject_non_finite_and_out_of_range() {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 101.0] {
            let params = FindDuplicationParams {
                threshold: Some(invalid),
                ..FindDuplicationParams::default()
            };
            let err = duplication_options_from_params(&params, None, EnvSnapshot::capture())
                .expect_err(&format!("threshold {invalid:?} must fail"));
            assert!(
                err.contains("between 0 and 100"),
                "unexpected error for {invalid:?}: {err}"
            );
        }

        let neg_zero = duplication_options_from_params(
            &FindDuplicationParams {
                threshold: Some(-0.0),
                ..FindDuplicationParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect("-0.0 must succeed");
        assert_eq!(neg_zero.threshold, Some(0.0));
        assert!(!neg_zero.threshold.unwrap().is_sign_negative());
    }
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::shared_settings::Scope;
    use super::*;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::shared_settings::assert_shared_settings(
            "analyze",
            &serde_json::json!({}),
            Scope::WORKSPACE,
            |params: &FindDuplicationParams| {
                duplication_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}
