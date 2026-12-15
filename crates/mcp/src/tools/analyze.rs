use crate::nearest::nearest_name;
use crate::params::AnalyzeParams;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    DeadCodeOptions, run_boundary_violations, run_circular_dependencies, run_dead_code,
    serialize_boundary_violations_programmatic_json,
    serialize_circular_dependencies_programmatic_json, serialize_dead_code_programmatic_json,
};
use fallow_types::issue_filter_set::Selection;
use fallow_types::rules::{Selector, SelectorSet};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    ISSUE_TYPE_FLAGS,
    api_runtime::{
        call_cancellation, run_api_blocking, shared_params, typed_tool_result, typed_type_aware,
        workspace_patterns_from_param,
    },
    fallback_policy::{
        baseline_requested, grouped_requested, regression_requested, type_aware_requested,
    },
    push_baseline, push_global, push_no_baseline, push_regression, push_remote_extends, push_scope,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    run_tool, typed_validation_error_body,
};
use fallow_engine::programmatic::run::EnvSnapshot;

/// Run `analyze` through the typed API when parameters map cleanly to the
/// programmatic contract, falling back to the CLI for CLI-only surfaces.
pub async fn run_analyze(binary: &str, params: AnalyzeParams) -> Result<CallToolResult, McpError> {
    if !requires_cli_fallback(&params) {
        let family = analyze_family(&params);
        let cancellation = call_cancellation();
        let options = match dead_code_options_from_params(
            &params,
            Some(Arc::clone(&cancellation)),
            EnvSnapshot::capture(),
        ) {
            Ok(options) => options,
            Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
        };
        let result = run_api_blocking("analyze", cancellation, move || match family {
            AnalyzeFamily::Boundary => run_boundary_violations(&options)
                .and_then(serialize_boundary_violations_programmatic_json),
            AnalyzeFamily::Circular => run_circular_dependencies(&options)
                .and_then(serialize_circular_dependencies_programmatic_json),
            AnalyzeFamily::DeadCode => {
                run_dead_code(&options).and_then(serialize_dead_code_programmatic_json)
            }
        })
        .await?;
        if let Some(result) = typed_tool_result("analyze", result) {
            return Ok(result);
        }
    }

    match build_analyze_args(&params) {
        Ok(args) => run_tool(binary, "analyze", &args).await,
        Err(msg) => Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    }
}

/// Build CLI arguments for the `analyze` tool.
/// Returns `Err(message)` if an invalid issue type is provided.
pub fn build_analyze_args(params: &AnalyzeParams) -> Result<Vec<String>, String> {
    let mut args = vec![
        "dead-code".to_string(),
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
    super::push_type_aware(
        &mut args,
        params.type_aware,
        params.type_aware_projects.as_deref(),
        params.type_aware_require,
    );
    push_scope(&mut args, params.production, params.workspace.as_deref());
    if params.no_package_baselines == Some(true) {
        args.push("--no-package-baselines".to_string());
    }

    push_analyze_issue_type_flags(&mut args, params)?;
    push_baseline(
        &mut args,
        params.baseline.as_deref(),
        params.save_baseline.as_deref(),
    );
    push_no_baseline(&mut args, params.no_baseline);
    push_regression(
        &mut args,
        params.fail_on_regression,
        params.tolerance.as_deref(),
        params.regression_baseline.as_deref(),
        params.save_regression_baseline.as_deref(),
    );
    if let Some(ref gb) = params.group_by {
        args.extend(["--group-by".to_string(), gb.clone()]);
    }
    if let Some(ref files) = params.file {
        for f in files {
            args.extend(["--file".to_string(), f.clone()]);
        }
    }
    for id in params.finding_ids.as_deref().unwrap_or_default() {
        args.extend(["--finding-id".to_string(), id.clone()]);
    }
    if params.include_entry_exports == Some(true) {
        args.push("--include-entry-exports".to_string());
    }
    if params.show_cascade == Some(true) {
        args.push("--show-cascade".to_string());
    }

    Ok(args)
}

/// Whether the call runs type-aware analysis: its parameters ask for it, or
/// `FALLOW_TYPE_AWARE` or the project config turns it on while the
/// parameters leave the choice open. The typed route refuses the second case,
/// so the call then runs the type-aware CLI. The check can read the project
/// config file, so call it on a blocking thread.
///
/// The check never fetches a remote `extends`, so the decision stays fast and
/// offline. A config that needs one does not load here, and the call stays
/// synchronous.
pub fn analyze_runs_type_aware(params: &AnalyzeParams) -> bool {
    analyze_requests_type_aware(params)
        || dead_code_options_from_params(params, None, EnvSnapshot::capture()).is_ok_and(
            |options| {
                let analysis = AnalysisOptions {
                    allow_remote_extends: false,
                    ..options.analysis
                };
                fallow_engine::programmatic::layers_turn_on_type_aware(&analysis)
            },
        )
}

/// Whether the call asks for type-aware analysis through its parameters.
fn analyze_requests_type_aware(params: &AnalyzeParams) -> bool {
    type_aware_requested(
        params.type_aware,
        params.type_aware_projects.as_deref(),
        params.type_aware_require.as_ref(),
    )
}

fn requires_cli_fallback(params: &AnalyzeParams) -> bool {
    analyze_requests_type_aware(params)
        || baseline_requested(params.baseline.as_deref(), params.save_baseline.as_deref())
        || regression_requested(
            params.fail_on_regression,
            params.tolerance.as_deref(),
            params.regression_baseline.as_deref(),
            params.save_regression_baseline.as_deref(),
        )
        || grouped_requested(params.group_by.as_deref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnalyzeFamily {
    DeadCode,
    Circular,
    Boundary,
}

fn analyze_family(params: &AnalyzeParams) -> AnalyzeFamily {
    // A finding-id query must see every issue family, so the narrow family
    // runners never answer it.
    if params
        .finding_ids
        .as_ref()
        .is_some_and(|ids| !ids.is_empty())
    {
        return AnalyzeFamily::DeadCode;
    }
    if params.boundary_violations == Some(true)
        && params
            .issue_types
            .as_ref()
            .is_none_or(|types| types.iter().all(|issue| issue == "boundary-violations"))
    {
        return AnalyzeFamily::Boundary;
    }
    // The circular runner keeps only file-level cycles. Re-export cycles and
    // package cycles go through the dead-code runner, which keeps each
    // selected issue type.
    if params.issue_types.as_ref().is_some_and(|types| {
        !types.is_empty() && types.iter().all(|issue| issue == "circular-deps")
    }) {
        return AnalyzeFamily::Circular;
    }
    AnalyzeFamily::DeadCode
}

pub(super) fn dead_code_options_from_params(
    params: &AnalyzeParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<DeadCodeOptions, String> {
    let call = typed_call(
        TypedTool::Analyze,
        shared_params!(params),
        ToolProduction::global(params.production),
        env,
        cancellation,
    );
    Ok(DeadCodeOptions {
        finding_ids: params.finding_ids.clone().unwrap_or_default(),
        analysis: AnalysisOptions {
            no_package_baselines: params.no_package_baselines.unwrap_or(false),
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            type_aware: typed_type_aware(params.type_aware),
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        selection: Selection::from_flags(filters_from_params(params)?),
        files: params
            .file
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .collect(),
        include_entry_exports: params.include_entry_exports.unwrap_or(false),
        show_cascade: params.show_cascade.unwrap_or(false),
    })
}

fn filters_from_params(params: &AnalyzeParams) -> Result<SelectorSet, String> {
    let mut filters = SelectorSet::empty();
    filters.insert_if(
        Selector::BoundaryViolations,
        params.boundary_violations == Some(true),
    );
    for name in params.issue_types.iter().flatten() {
        let selector =
            Selector::from_registry_selector(name).ok_or_else(|| unknown_issue_type_error(name))?;
        filters.insert(selector);
    }
    Ok(filters)
}

/// Refusal for an issue-type selector the `analyze` tool does not accept.
///
/// Edit distance catches typos. The affinity score catches names that spell
/// out an abbreviation, such as `unused-dependencies`.
fn unknown_issue_type_error(issue_type: &str) -> String {
    let names = ISSUE_TYPE_FLAGS.iter().map(|&(name, _)| name);
    let suggestion = nearest_name(issue_type, names.clone())
        .map_or_else(String::new, |nearest| format!(" Did you mean '{nearest}'?"));
    let valid = names.collect::<Vec<_>>().join(", ");
    typed_validation_error_body(
        format!("Unknown issue type '{issue_type}'.{suggestion} Valid values: {valid}"),
        "unknown_issue_type",
        "Pass a registered issue type from `fallow://issue-types`, or omit \
         `issue_types` to analyze every one.",
        "analyze.issue_types",
    )
}

/// The CLI groups all three cycle rules. A partial selection or a mix
/// with dead-code rules would change the scope of the requested gate.
fn push_analyze_issue_type_flags(
    args: &mut Vec<String>,
    params: &AnalyzeParams,
) -> Result<(), String> {
    let filters = filters_from_params(params)?;
    let cycles = [
        filters.contains(Selector::CircularDeps),
        filters.contains(Selector::ReExportCycles),
        filters.contains(Selector::PackageCycles),
    ];
    let any_cycles = cycles.contains(&true);
    let architecture = any_cycles
        || filters.contains(Selector::BoundaryViolations)
        || filters.contains(Selector::PolicyViolations);
    let types = params.issue_types.as_deref().unwrap_or_default();
    if architecture {
        if (any_cycles && cycles.contains(&false))
            || types.iter().any(|name| {
                fallow_types::issue_meta::issue_meta_for_contract_token(name)
                    .and_then(|row| row.architecture_flag())
                    .is_none()
            })
        {
            return Err(typed_validation_error_body(
                "The CLI cannot apply this combination of filters.",
                "incompatible_issue_types",
                "Use check_architecture for cycles, boundaries and policy rules. Run analyze separately for dead code. The cycles selector includes all three cycle rules.",
                "analyze.issue_types",
            ));
        }
        "architecture".clone_into(&mut args[0]);
        for (flag, selected) in [
            ("--cycles", any_cycles),
            (
                "--boundaries",
                filters.contains(Selector::BoundaryViolations),
            ),
            ("--policy", filters.contains(Selector::PolicyViolations)),
        ] {
            if selected {
                args.push(flag.to_owned());
            }
        }
    } else {
        for name in types {
            if let Some(&(_, flag)) = ISSUE_TYPE_FLAGS.iter().find(|&&(key, _)| key == name) {
                args.push(flag.to_owned());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    #[test]
    fn constant_parameter_selection_matches_typed_and_fallback_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["constant-parameters".to_string()]),
            ..AnalyzeParams::default()
        };
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::ConstantParameters)
        );
        assert!(
            !options
                .selection
                .explicit()
                .includes(Selector::AbsentComponentProps)
        );
        let fallback_params = AnalyzeParams {
            group_by: Some("directory".to_string()),
            ..params
        };
        let args = build_analyze_args(&fallback_params).expect("args");
        assert!(args.iter().any(|arg| arg == "--constant-parameters"));
    }

    #[test]
    fn namespace_escape_selection_matches_typed_and_fallback_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["namespace-escapes".to_string()]),
            ..AnalyzeParams::default()
        };
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::NamespaceEscapes)
        );
        assert!(
            !options
                .selection
                .explicit()
                .includes(Selector::ConstantParameters)
        );
        let fallback_params = AnalyzeParams {
            group_by: Some("directory".to_string()),
            ..params
        };
        let args = build_analyze_args(&fallback_params).expect("args");
        assert!(args.iter().any(|arg| arg == "--namespace-escapes"));
    }

    #[test]
    fn test_only_export_selection_matches_typed_and_fallback_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["test-only-exports".to_string()]),
            ..AnalyzeParams::default()
        };
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::TestOnlyExports)
        );
        assert!(
            !options
                .selection
                .explicit()
                .includes(Selector::NamespaceEscapes)
        );
        let fallback_params = AnalyzeParams {
            group_by: Some("directory".to_string()),
            ..params
        };
        let args = build_analyze_args(&fallback_params).expect("args");
        assert!(args.iter().any(|arg| arg == "--test-only-exports"));
    }

    #[test]
    fn low_signal_test_selection_matches_typed_and_fallback_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["low-signal-tests".to_string()]),
            ..AnalyzeParams::default()
        };
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::LowSignalTests)
        );
        assert!(
            !options
                .selection
                .explicit()
                .includes(Selector::TestOnlyExports)
        );
        let fallback_params = AnalyzeParams {
            group_by: Some("directory".to_string()),
            ..params
        };
        let args = build_analyze_args(&fallback_params).expect("args");
        assert!(args.iter().any(|arg| arg == "--low-signal-tests"));
    }

    #[test]
    fn absent_component_prop_selection_matches_typed_and_fallback_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["absent-component-props".to_string()]),
            ..AnalyzeParams::default()
        };
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::AbsentComponentProps)
        );
        assert!(
            !options
                .selection
                .explicit()
                .includes(Selector::UnusedComponentProps)
        );
        assert!(!requires_cli_fallback(&params));
        let fallback_params = AnalyzeParams {
            group_by: Some("directory".to_string()),
            ..params
        };
        assert!(requires_cli_fallback(&fallback_params));
        let args = build_analyze_args(&fallback_params).expect("args");
        assert!(args.iter().any(|arg| arg == "--absent-component-props"));
        assert!(!args.iter().any(|arg| arg == "--unused-component-props"));
    }

    #[test]
    fn cli_fallback_uses_architecture_without_widening_a_cycle_selector() {
        let mut params = AnalyzeParams {
            issue_types: Some(vec!["package-cycles".to_owned()]),
            ..AnalyzeParams::default()
        };
        assert!(
            build_analyze_args(&params)
                .unwrap_err()
                .contains("check_architecture")
        );
        params.issue_types = Some(
            [
                "circular-deps",
                "re-export-cycles",
                "package-cycles",
                "policy-violations",
            ]
            .map(str::to_owned)
            .to_vec(),
        );
        let args = build_analyze_args(&params).expect("args");
        assert_eq!(args[0], "architecture");
        assert!(args.ends_with(&["--cycles".to_owned(), "--policy".to_owned()]));
    }

    #[test]
    fn finding_ids_reach_both_paths_and_force_the_full_family() {
        let id = "dc1:unused-export:0123456789abcdef";
        let params = AnalyzeParams {
            issue_types: Some(vec!["boundary-violations".to_string()]),
            finding_ids: Some(vec![id.to_string()]),
            ..AnalyzeParams::default()
        };

        assert_eq!(analyze_family(&params), AnalyzeFamily::DeadCode);
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert_eq!(options.finding_ids, vec![id.to_string()]);
        let args = build_analyze_args(&params).expect("args");
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "--finding-id" && pair[1] == id),
            "{args:?}"
        );
    }

    #[test]
    fn api_path_maps_supported_analyze_params() {
        let params = AnalyzeParams {
            root: Some(String::new()),
            config: Some(String::new()),
            production: Some(true),
            workspace: Some("apps/web".to_string()),
            issue_types: Some(vec![
                "unused-exports".to_string(),
                "circular-deps".to_string(),
            ]),
            file: Some(vec!["src/index.ts".to_string()]),
            include_entry_exports: Some(true),
            no_cache: Some(true),
            threads: Some(2),
            ..AnalyzeParams::default()
        };

        assert!(!requires_cli_fallback(&params));
        let options =
            dead_code_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(options.analysis.root.is_none());
        assert!(options.analysis.config_path.is_none());
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["apps/web".to_string()])
        );
        assert!(options.analysis.production);
        assert_eq!(options.analysis.production_override, Some(true));
        assert!(options.analysis.no_cache);
        assert_eq!(options.analysis.threads, Some(2));
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::UnusedExports)
        );
        assert!(
            options
                .selection
                .explicit()
                .includes(Selector::CircularDeps)
        );
        assert_eq!(options.files, vec![PathBuf::from("src/index.ts")]);
        assert!(options.include_entry_exports);
    }

    #[test]
    fn analyze_family_uses_typed_family_runners_for_narrow_requests() {
        assert_eq!(
            analyze_family(&AnalyzeParams {
                issue_types: Some(vec!["circular-deps".to_string()]),
                ..AnalyzeParams::default()
            }),
            AnalyzeFamily::Circular
        );
        assert_eq!(
            analyze_family(&AnalyzeParams {
                issue_types: Some(vec!["re-export-cycles".to_string()]),
                ..AnalyzeParams::default()
            }),
            AnalyzeFamily::DeadCode
        );
        assert_eq!(
            analyze_family(&AnalyzeParams {
                issue_types: Some(vec![
                    "circular-deps".to_string(),
                    "package-cycles".to_string(),
                ]),
                ..AnalyzeParams::default()
            }),
            AnalyzeFamily::DeadCode
        );
        assert_eq!(
            analyze_family(&AnalyzeParams {
                boundary_violations: Some(true),
                ..AnalyzeParams::default()
            }),
            AnalyzeFamily::Boundary
        );
        assert_eq!(
            analyze_family(&AnalyzeParams {
                issue_types: Some(vec![
                    "unused-exports".to_string(),
                    "circular-deps".to_string(),
                ]),
                ..AnalyzeParams::default()
            }),
            AnalyzeFamily::DeadCode
        );
    }

    #[test]
    fn near_miss_issue_type_names_the_selector_the_caller_meant() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["unused-exort".to_string()]),
            ..AnalyzeParams::default()
        };

        let err = dead_code_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid issue type");
        assert!(
            err.contains("Did you mean 'unused-exports'?"),
            "near-miss selector should name the intended one: {err}"
        );
    }

    /// `unused-dependencies` is the long form of `unused-deps`, seven edits
    /// away, so the typo matcher cannot reach it. It is also the selector an
    /// agent is most likely to guess, so it must name the abbreviation instead
    /// of a bare dump of the whole vocabulary.
    #[test]
    fn long_form_issue_type_names_the_abbreviation_fallow_registers() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["unused-dependencies".to_string()]),
            ..AnalyzeParams::default()
        };

        let err = dead_code_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid issue type");
        assert!(
            err.contains("Did you mean 'unused-deps'?"),
            "the highest-traffic near miss must name the selector it meant: {err}"
        );
    }

    /// Every other fallow refusal carries a stable `code`; matching this one
    /// on its prose is the only thing an agent could do before.
    #[test]
    fn unknown_issue_type_refusal_carries_the_typed_error_fields() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["not-real".to_string()]),
            ..AnalyzeParams::default()
        };

        let err = dead_code_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid issue type");
        let body: serde_json::Value = serde_json::from_str(&err).expect("refusal body is JSON");
        assert_eq!(body["error"], true);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["code"], "unknown_issue_type");
        assert_eq!(body["context"], "analyze.issue_types");
        assert!(body["help"].as_str().is_some_and(|help| !help.is_empty()));
    }

    #[test]
    fn novel_issue_type_stays_silent_rather_than_guessing() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["teleport".to_string()]),
            ..AnalyzeParams::default()
        };

        let err = dead_code_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid issue type");
        assert!(
            !err.contains("Did you mean"),
            "a completely novel selector must not get a misleading suggestion: {err}"
        );
    }

    #[tokio::test]
    async fn unused_deps_reports_hidden_findings_on_the_typed_path() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","main":"index.ts","devDependencies":{"left-pad":"1"}}"#,
        )
        .expect("manifest");
        std::fs::write(project.path().join("index.ts"), "import 'left-pad';").expect("entry");
        let result = run_analyze(
            "unused-binary-on-api-path",
            AnalyzeParams {
                root: Some(project.path().display().to_string()),
                issue_types: Some(vec!["unused-deps".into()]),
                no_cache: Some(true),
                ..AnalyzeParams::default()
            },
        )
        .await
        .expect("typed result");
        let ContentBlock::Text(text) = &result.content[0] else {
            panic!("expected text content");
        };
        let report: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        assert_eq!(report["total_issues"], 0);
        assert_eq!(report["misplaced_dependencies_hidden"], 1);
        assert!(
            report["warnings"]
                .as_array()
                .expect("warnings")
                .iter()
                .any(|warning| warning
                    .as_str()
                    .is_some_and(|s| s.contains("misplaced-deps")))
        );
    }

    #[test]
    fn dependency_selectors_combine_on_typed_and_cli_paths() {
        let params = AnalyzeParams {
            issue_types: Some(vec!["unused-deps".into(), "misplaced-deps".into()]),
            ..AnalyzeParams::default()
        };
        let filters = filters_from_params(&params).expect("typed selectors");
        assert!(
            filters.contains(Selector::UnusedDeps) && filters.contains(Selector::MisplacedDeps)
        );
        let mut args = Vec::new();
        push_analyze_issue_type_flags(&mut args, &params).expect("CLI selectors");
        assert_eq!(args, ["--unused-deps", "--misplaced-deps"]);
    }

    #[test]
    fn api_path_accepts_every_registry_issue_type() {
        for (issue_type, _) in ISSUE_TYPE_FLAGS.iter() {
            let params = AnalyzeParams {
                issue_types: Some(vec![(*issue_type).to_string()]),
                ..AnalyzeParams::default()
            };

            dead_code_options_from_params(&params, None, EnvSnapshot::capture())
                .unwrap_or_else(|err| panic!("{issue_type} should map through API path: {err}"));
        }
    }

    #[test]
    fn cli_fallback_keeps_cli_only_analyze_surfaces() {
        for params in [
            AnalyzeParams {
                baseline: Some("baseline.json".to_string()),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                save_baseline: Some("baseline.json".to_string()),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                fail_on_regression: Some(true),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                tolerance: Some("2%".to_string()),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                regression_baseline: Some("regression.json".to_string()),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                save_regression_baseline: Some("regression.json".to_string()),
                ..AnalyzeParams::default()
            },
            AnalyzeParams {
                group_by: Some("owner".to_string()),
                ..AnalyzeParams::default()
            },
        ] {
            assert!(requires_cli_fallback(&params));
        }
    }

    #[tokio::test]
    async fn absent_prop_typed_run_preserves_candidates_and_manual_evidence() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","private":true,"dependencies":{"react":"19.0.0"}}"#,
        )
        .expect("package");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{"entry":["App.tsx"]}"#,
        )
        .expect("config");
        std::fs::write(project.path().join("Card.tsx"), "export const Card = ({highlight}: {highlight?: boolean}) => <div>{highlight && <b>Featured</b>}</div>;\n").expect("component");
        std::fs::write(
            project.path().join("App.tsx"),
            "import {Card} from './Card'; export const App = () => <Card />;\n",
        )
        .expect("caller");
        let params = AnalyzeParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..AnalyzeParams::default()
        };
        let default_result = run_analyze("unused-binary-on-api-path", params)
            .await
            .expect("default result");
        let ContentBlock::Text(default_text) = &default_result.content[0] else {
            panic!("text")
        };
        let default_json: serde_json::Value =
            serde_json::from_str(&default_text.text).expect("json");
        assert!(
            default_json["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .all(|row| row["rule"] != "absent-component-prop")
        );
        let result = run_analyze(
            "unused-binary-on-api-path",
            AnalyzeParams {
                root: Some(project.path().display().to_string()),
                no_cache: Some(true),
                issue_types: Some(vec!["absent-component-props".to_string()]),
                ..AnalyzeParams::default()
            },
        )
        .await
        .expect("result");
        assert_eq!(result.is_error, Some(false));
        let ContentBlock::Text(text) = &result.content[0] else {
            panic!("text")
        };
        let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        let findings = json["findings"].as_array().expect("candidate array");
        assert_eq!(findings.len(), 1, "{json}");
        let finding = &findings[0];
        assert_eq!(finding["details"]["prop_name"], "highlight");
        assert_eq!(finding["location"]["path"], "Card.tsx");
        assert_eq!(
            finding["details"]["inspected_call_sites"][0]["path"],
            "App.tsx"
        );
        assert!(
            finding["finding_id"]
                .as_str()
                .expect("id")
                .contains("absent-component-prop")
        );
        let actions = finding["actions"].as_array().expect("manual actions");
        assert!(!actions.is_empty());
        assert!(actions.iter().all(|action| action["auto_fixable"] == false));
    }

    #[tokio::test]
    async fn run_analyze_api_path_returns_json_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","type":"module","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir(project.path().join("src")).expect("create src");
        std::fs::write(
            project.path().join("src/index.ts"),
            "export const used = 1;\nexport const dead = 2;\nconsole.log(used);\n",
        )
        .expect("write source");

        let result = run_analyze(
            "unused-binary-on-api-path",
            AnalyzeParams {
                root: Some(project.path().display().to_string()),
                issue_types: Some(vec!["unused-exports".to_string()]),
                no_cache: Some(true),
                ..AnalyzeParams::default()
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
        assert_eq!(json["kind"], "dead-code");
        assert!(json["findings"].is_array());
    }

    #[tokio::test]
    async fn run_analyze_circular_only_uses_api_family_path_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","type":"module","main":"src/a.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir(project.path().join("src")).expect("create src");
        std::fs::write(project.path().join("src/a.ts"), "import './b';\n").expect("write a");
        std::fs::write(project.path().join("src/b.ts"), "import './a';\n").expect("write b");

        let result = run_analyze(
            "unused-binary-on-api-path",
            AnalyzeParams {
                root: Some(project.path().display().to_string()),
                issue_types: Some(vec!["circular-deps".to_string()]),
                no_cache: Some(true),
                ..AnalyzeParams::default()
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
        assert_eq!(json["kind"], "dead-code");
        let rows = json["findings"].as_array().expect("findings");
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row["rule"] == "circular-dependency"));
    }

    fn requested_rule_off_project() -> tempfile::TempDir {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","type":"module","main":"src/a.ts",
                "dependencies":{"left-pad":"1.3.0"}}"#,
        )
        .expect("write package");
        std::fs::create_dir(project.path().join("node_modules")).expect("create node_modules");
        std::fs::create_dir(project.path().join("src")).expect("create src");
        std::fs::write(project.path().join("src/a.ts"), "import './b';\n").expect("write a");
        std::fs::write(project.path().join("src/b.ts"), "import './a';\n").expect("write b");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{"rules":{"unused-dependencies":"off","circular-dependencies":"off",
                "boundary-violation":"off"}}"#,
        )
        .expect("write config");
        project
    }

    /// MCP drops stderr on an envelope path, so the fact must reach the root
    /// `warnings` array and the entry on each typed family.
    #[tokio::test]
    async fn typed_families_report_a_requested_rule_that_is_off() {
        let project = requested_rule_off_project();
        let root = Some(project.path().display().to_string());
        let cases = [
            (
                AnalyzeParams {
                    issue_types: Some(vec!["unused-deps".to_string()]),
                    ..AnalyzeParams::default()
                },
                "unused-dependencies",
                "--only-rules unused-deps",
            ),
            (
                AnalyzeParams {
                    issue_types: Some(vec!["circular-deps".to_string()]),
                    ..AnalyzeParams::default()
                },
                "circular-dependencies",
                "--only-rules circular-dependency",
            ),
            (
                AnalyzeParams {
                    boundary_violations: Some(true),
                    ..AnalyzeParams::default()
                },
                "boundary-violation",
                "--only-rules boundaries",
            ),
        ];
        for (params, rule, flag) in cases {
            let result = run_analyze(
                "unused-binary-on-api-path",
                AnalyzeParams {
                    root: root.clone(),
                    no_cache: Some(true),
                    ..params
                },
            )
            .await
            .expect("api result");
            assert_eq!(result.is_error, Some(false));
            let ContentBlock::Text(text) = &result.content[0] else {
                panic!("expected text content");
            };
            let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
            let entries: Vec<&serde_json::Value> = json["workspace_diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .filter(|entry| entry["kind"] == "requested-rule-off")
                .collect();
            assert_eq!(entries.len(), 1, "{rule}: {json}");
            assert_eq!(entries[0]["rule"], rule);
            assert_eq!(entries[0]["flag"], flag);
            assert_eq!(
                json["warnings"],
                serde_json::json!([format!(
                    "Requested checks did not run because their rules are off in config: {rule} \
                     ({flag}). A zero count for these rules measures nothing."
                )])
            );
        }
    }

    /// `typeAware.enabled` in config makes `fallow dead-code` type-aware. The
    /// typed route cannot run that, so the tool runs the CLI for every family.
    #[tokio::test]
    async fn config_type_aware_falls_back_to_the_cli() {
        use super::super::api_runtime::{
            MISSING_FALLBACK_BINARY, assert_cli_fallback_ran, write_type_aware_config,
        };
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","type":"module","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir(project.path().join("src")).expect("create src");
        std::fs::write(project.path().join("src/index.ts"), "export const a = 1;\n")
            .expect("write source");
        write_type_aware_config(project.path(), r#"{"typeAware":{"enabled":true}}"#);

        for issue_types in [None, Some(vec!["boundary-violations".to_string()])] {
            let params = AnalyzeParams {
                root: Some(project.path().display().to_string()),
                issue_types,
                no_cache: Some(true),
                ..AnalyzeParams::default()
            };
            assert!(!requires_cli_fallback(&params));
            assert_cli_fallback_ran(run_analyze(MISSING_FALLBACK_BINARY, params).await);
        }

        // `type_aware: false` keeps the run syntactic on both routes.
        let off = || AnalyzeParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            type_aware: Some(false),
            ..AnalyzeParams::default()
        };
        let result = run_analyze(MISSING_FALLBACK_BINARY, off())
            .await
            .expect("the typed route answers");
        assert_eq!(result.is_error, Some(false));
        let args = build_analyze_args(&off()).expect("analyze args");
        assert!(args.contains(&"--no-type-aware".to_string()), "{args:?}");
        assert!(!args.contains(&"--type-aware".to_string()), "{args:?}");
    }

    /// `baselines.dead_code` makes `fallow dead-code` hide the findings of
    /// that file. The typed route applies it too for every family, so the
    /// tool needs no CLI.
    #[tokio::test]
    async fn config_dead_code_baseline_stays_on_the_typed_route() {
        use super::super::api_runtime::{
            MISSING_FALLBACK_BINARY, baselines_config_project, typed_result_json,
        };
        let project = baselines_config_project(r#"{"dead_code":"d.json"}"#);

        for issue_types in [None, Some(vec!["circular-deps".to_string()])] {
            let params = AnalyzeParams {
                root: Some(project.path().display().to_string()),
                issue_types,
                no_cache: Some(true),
                ..AnalyzeParams::default()
            };
            let json = typed_result_json(run_analyze(MISSING_FALLBACK_BINARY, params).await);
            assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
        }
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `analyze` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "analyze",
            &serde_json::json!({}),
            |params: AnalyzeParams| build_analyze_args(&params).expect("argv"),
            |params: AnalyzeParams| {
                dead_code_options_from_params(&params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}
