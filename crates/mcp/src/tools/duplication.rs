use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::FindDuplicationParams;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    DuplicationOptions, run_duplication, serialize_duplication_programmatic_json,
};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    VALID_DUPLICATION_MODES,
    api_runtime::{
        call_cancellation, non_empty_string, run_api_blocking, shared_params, typed_tool_result,
        workspace_patterns_from_param,
    },
    duplication_mode_from_param,
    fallback_policy::{baseline_requested, duplication_needs_cli},
    min_occurrences_from_param, push_baseline, push_global, push_no_baseline, push_remote_extends,
    push_str_flag,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    run_tool, validation_error_body,
};

/// Run `find_duplication` through the typed API when parameters map cleanly to the
/// programmatic contract, falling back to the CLI for CLI-only surfaces.
pub async fn run_find_duplication(
    binary: &str,
    params: FindDuplicationParams,
) -> Result<CallToolResult, McpError> {
    if requires_cli_fallback(&params) {
        return match build_find_duplication_args(&params) {
            Ok(args) => run_tool(binary, "find_duplication", &args).await,
            Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
        };
    }

    let cancellation = call_cancellation();
    let options = match duplication_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };

    let result = run_api_blocking("find_duplication", cancellation, move || {
        run_duplication(&options).and_then(serialize_duplication_programmatic_json)
    })
    .await?;
    if let Some(result) = typed_tool_result("find_duplication", result) {
        return Ok(result);
    }
    match build_find_duplication_args(&params) {
        Ok(args) => run_tool(binary, "find_duplication", &args).await,
        Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    }
}

/// Build CLI arguments for the `find_duplication` tool.
/// Returns `Err(message)` if an invalid mode is provided.
pub fn build_find_duplication_args(params: &FindDuplicationParams) -> Result<Vec<String>, String> {
    let mut args = vec![
        "duplication".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
        "--explain".to_string(),
    ];

    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_str_flag(&mut args, "--workspace", params.workspace.as_deref());
    if params.no_package_baselines == Some(true) {
        args.push("--no-package-baselines".to_string());
    }
    push_duplication_detection_flags(&mut args, params)?;
    push_duplication_toggle_flags(&mut args, params);
    push_baseline(
        &mut args,
        params.baseline.as_deref(),
        params.save_baseline.as_deref(),
    );
    push_no_baseline(&mut args, params.no_baseline);
    push_str_flag(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    push_str_flag(&mut args, "--group-by", params.group_by.as_deref());

    Ok(args)
}

fn requires_cli_fallback(params: &FindDuplicationParams) -> bool {
    baseline_requested(params.baseline.as_deref(), params.save_baseline.as_deref())
        || duplication_needs_cli(
            params.group_by.as_deref(),
            params.explain_skipped,
            params.threshold,
        )
}

pub(super) fn duplication_options_from_params(
    params: &FindDuplicationParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<DuplicationOptions, String> {
    let call = typed_call(
        TypedTool::FindDuplication,
        shared_params!(params),
        ToolProduction::default(),
        env,
        cancellation,
    );
    Ok(DuplicationOptions {
        analysis: AnalysisOptions {
            changed_since: non_empty_string(params.changed_since.as_deref()),
            no_package_baselines: params.no_package_baselines.unwrap_or(false),
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        mode: duplication_mode_from_param(params.mode.as_deref())?,
        near: params.near,
        min_tokens: params.min_tokens.map(|value| value as usize),
        min_lines: params.min_lines.map(|value| value as usize),
        min_occurrences: min_occurrences_from_param(params.min_occurrences)?,
        threshold: params.threshold,
        skip_local: params.skip_local,
        ignore_symlinks: params.ignore_symlinks,
        cross_language: params.cross_language,
        ignore_imports: params.ignore_imports,
        top: params.top,
        include_fragments: Some(params.include_fragments.unwrap_or(false)),
    })
}

/// Push the validated detection-tuning flags (`--mode`, `--min-tokens`,
/// `--min-lines`, `--min-occurrences`, `--threshold`) for `find_duplication`.
fn push_duplication_detection_flags(
    args: &mut Vec<String>,
    params: &FindDuplicationParams,
) -> Result<(), String> {
    if let Some(ref mode) = params.mode
        && !mode.is_empty()
    {
        if !VALID_DUPLICATION_MODES.contains(&mode.as_str()) {
            return Err(validation_error_body(format!(
                "Invalid mode '{mode}'. Valid values: {}",
                VALID_DUPLICATION_MODES.join(", ")
            )));
        }
        args.extend(["--mode".to_string(), mode.clone()]);
    }
    if let Some(min_tokens) = params.min_tokens {
        args.extend(["--min-tokens".to_string(), min_tokens.to_string()]);
    }
    if let Some(min_lines) = params.min_lines {
        args.extend(["--min-lines".to_string(), min_lines.to_string()]);
    }
    if let Some(min_occurrences) = params.min_occurrences {
        if min_occurrences < 2 {
            return Err(validation_error_body(format!(
                "min_occurrences must be at least 2 (got {min_occurrences})"
            )));
        }
        args.extend(["--min-occurrences".to_string(), min_occurrences.to_string()]);
    }
    if let Some(threshold) = params.threshold {
        args.extend(["--threshold".to_string(), threshold.to_string()]);
    }
    Ok(())
}

/// Push the boolean toggle flags (`--skip-local`, `--cross-language`,
/// ignore-symlinks, ignore-imports, `--explain-skipped`, `--top`, `--no-fragments`) for
/// `find_duplication`.
///
/// Fragments are opt-in over MCP: the CLI emits them by default, so the
/// fallback has to pass `--no-fragments` unless the caller asked for them.
fn push_duplication_toggle_flags(args: &mut Vec<String>, params: &FindDuplicationParams) {
    if params.near == Some(true) {
        args.push("--near".to_string());
    }
    if params.skip_local == Some(true) {
        args.push("--skip-local".to_string());
    }
    if params.cross_language == Some(true) {
        args.push("--cross-language".to_string());
    }
    match params.ignore_symlinks {
        Some(true) => args.push("--ignore-symlinks".to_string()),
        Some(false) => args.push("--no-ignore-symlinks".to_string()),
        None => {}
    }
    match params.ignore_imports {
        Some(true) => args.push("--ignore-imports".to_string()),
        Some(false) => args.push("--no-ignore-imports".to_string()),
        None => {}
    }
    if params.explain_skipped == Some(true) {
        args.push("--explain-skipped".to_string());
    }
    if let Some(top) = params.top {
        args.extend(["--top".to_string(), top.to_string()]);
    }
    if params.include_fragments != Some(true) {
        args.push("--no-fragments".to_string());
    }
}

#[cfg(test)]
mod tests {
    use fallow_config::DetectionMode as DuplicationMode;
    use rmcp::model::ContentBlock;

    use super::*;

    /// `threshold` is not a pure analysis parameter: it arms the duplication
    /// gate, and the programmatic route has no gate to arm. A typed call would
    /// compare nothing, publish no `gate_outcomes`, and read as a pass.
    #[test]
    fn a_threshold_takes_the_cli_because_the_api_evaluates_no_gate() {
        let params = FindDuplicationParams {
            threshold: Some(0.1),
            ..FindDuplicationParams::default()
        };

        assert!(requires_cli_fallback(&params));
        let args = build_find_duplication_args(&params).expect("args build");
        assert!(
            args.windows(2).any(|pair| pair == ["--threshold", "0.1"]),
            "{args:?}"
        );
    }

    #[test]
    fn api_path_accepts_pure_analysis_params() {
        let params = FindDuplicationParams {
            root: Some(String::new()),
            config: Some(String::new()),
            mode: Some("semantic".to_string()),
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

        assert!(!requires_cli_fallback(&params));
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
            mode: Some("SEMANTIC".to_string()),
            ..FindDuplicationParams::default()
        };
        let err = duplication_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid mode");
        assert!(err.contains("Invalid mode"));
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
    fn cli_fallback_keeps_cli_only_surfaces() {
        for params in [
            FindDuplicationParams {
                baseline: Some("baseline.json".to_string()),
                ..FindDuplicationParams::default()
            },
            FindDuplicationParams {
                save_baseline: Some("baseline.json".to_string()),
                ..FindDuplicationParams::default()
            },
            FindDuplicationParams {
                group_by: Some("owner".to_string()),
                ..FindDuplicationParams::default()
            },
            FindDuplicationParams {
                explain_skipped: Some(true),
                ..FindDuplicationParams::default()
            },
        ] {
            assert!(requires_cli_fallback(&params));
        }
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

    #[test]
    fn cli_fallback_suppresses_fragments_unless_requested() {
        let default_args = build_find_duplication_args(&FindDuplicationParams::default())
            .expect("duplication args");
        assert!(default_args.contains(&"--no-fragments".to_string()));

        let requested_args = build_find_duplication_args(&FindDuplicationParams {
            include_fragments: Some(true),
            ..FindDuplicationParams::default()
        })
        .expect("duplication args");
        assert!(!requested_args.contains(&"--no-fragments".to_string()));
    }

    #[test]
    fn cli_arguments_forward_near_detection() {
        let args = build_find_duplication_args(&FindDuplicationParams {
            near: Some(true),
            ..FindDuplicationParams::default()
        })
        .expect("duplication args");

        assert!(args.contains(&"--near".to_string()));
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

        let result = run_find_duplication(
            "unused-binary-on-api-path",
            FindDuplicationParams {
                root: Some(project.path().display().to_string()),
                min_tokens: Some(5),
                min_lines: Some(1),
                no_cache: Some(true),
                ..FindDuplicationParams::default()
            },
        )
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
        use super::super::api_runtime::{
            MISSING_FALLBACK_BINARY, baselines_config_project, typed_result_json,
        };
        let project = baselines_config_project(r#"{"duplication":"x.json"}"#);
        let params = FindDuplicationParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..FindDuplicationParams::default()
        };
        assert!(!requires_cli_fallback(&params));
        let json = typed_result_json(run_find_duplication(MISSING_FALLBACK_BINARY, params).await);
        assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `duplication` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "find_duplication",
            &serde_json::json!({}),
            |params: FindDuplicationParams| build_find_duplication_args(&params).expect("argv"),
            |params: FindDuplicationParams| {
                duplication_options_from_params(&params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}
