use crate::params::AnalyzeParams;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    DeadCodeOptions, run_dead_code, serialize_dead_code_programmatic_json,
};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{RuleSet, RuleSurface};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, run_api_blocking, shared_params, typed_tool_result, typed_type_aware,
        workspace_patterns_from_param,
    },
    fallback_policy::{filled, grouped_requested, regression_requested, type_aware_requested},
    push_baseline, push_global, push_no_baseline, push_regression, push_remote_extends, push_scope,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    run_tool, typed_validation_error_body,
};
use fallow_engine::programmatic::run::EnvSnapshot;

/// Run `analyze` through the typed API when parameters map cleanly to the
/// programmatic contract, falling back to the CLI for CLI-only surfaces.
pub async fn run_analyze(binary: &str, params: AnalyzeParams) -> Result<CallToolResult, McpError> {
    if !requires_cli_fallback(&params) {
        let cancellation = call_cancellation();
        let options = match dead_code_options_from_params(
            &params,
            Some(Arc::clone(&cancellation)),
            EnvSnapshot::capture(),
        ) {
            Ok(options) => options,
            Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
        };
        let result = run_api_blocking("analyze", cancellation, move || {
            run_dead_code(&options).and_then(serialize_dead_code_programmatic_json)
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

pub(super) fn run_changed_api_value(
    params: &AnalyzeParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    if requires_cli_fallback(params) {
        return Ok(None);
    }
    let options = dead_code_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    super::api_runtime::typed_api_value(
        run_dead_code(&options).and_then(serialize_dead_code_programmatic_json),
    )
}

/// Build CLI arguments for the `analyze` tool.
/// Reject unknown rule names before the CLI starts.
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

    super::push_str_flag(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    push_rules(
        &mut args,
        params.only_rules.as_deref(),
        params.skip_rules.as_deref(),
        RuleSurface::DeadCode,
    )?;
    push_baseline(&mut args, params.baseline.as_deref());
    push_no_baseline(&mut args, params.no_baseline);
    push_regression(
        &mut args,
        params.fail_on_regression,
        params.tolerance.as_deref(),
        params.regression_baseline.as_deref(),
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
        || filled(params.baseline.as_deref())
        || regression_requested(
            params.fail_on_regression,
            params.tolerance.as_deref(),
            params.regression_baseline.as_deref(),
        )
        || grouped_requested(params.group_by.as_deref())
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
            changed_since: params.changed_since.clone(),
            no_package_baselines: params.no_package_baselines.unwrap_or(false),
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            type_aware: typed_type_aware(params.type_aware),
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        selection: selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            RuleSurface::DeadCode,
        )?,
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

pub(super) fn selection(
    only: Option<&[String]>,
    skip: Option<&[String]>,
    surface: RuleSurface,
) -> Result<Selection<RuleSet>, String> {
    fallow_types::mcp_manifest::rule_selection(only, skip, surface).map_err(|message| {
        typed_validation_error_body(
            message,
            "FALLOW_MCP_INVALID_ARGUMENT",
            "Use a report code or rule group.",
            if only.is_some() {
                "analyze.only_rules"
            } else {
                "analyze.skip_rules"
            },
        )
    })
}

/// Keep an explicit empty list distinct from the project defaults.
pub(super) fn push_rules(
    args: &mut Vec<String>,
    only: Option<&[String]>,
    skip: Option<&[String]>,
    surface: RuleSurface,
) -> Result<(), String> {
    selection(only, skip, surface)?;
    for (flag, names) in [("--only-rules", only), ("--skip-rules", skip)] {
        if let Some(names) = names {
            args.push(format!("{flag}={}", names.join(",")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    #[test]
    fn dead_code_rule_codes_and_groups_reach_both_routes() {
        for (name, rules) in RuleSurface::DeadCode.names() {
            let params = AnalyzeParams {
                only_rules: Some(vec![name.to_owned()]),
                ..Default::default()
            };
            let options =
                dead_code_options_from_params(&params, None, EnvSnapshot::none()).expect(name);
            assert_eq!(options.selection, Selection::Only(rules), "{name}");
            let args = build_analyze_args(&params).expect(name);
            assert!(args.contains(&format!("--only-rules={name}")));
        }
    }

    #[test]
    fn finding_ids_reach_both_paths() {
        let id = "dc1:unused-export:0123456789abcdef";
        let params = AnalyzeParams {
            finding_ids: Some(vec![id.to_string()]),
            ..AnalyzeParams::default()
        };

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
            only_rules: Some(vec!["unused-export".to_string(), "unused-file".to_string()]),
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
                .contains(fallow_types::rules::Rule::UnusedExport)
        );
        assert!(
            options
                .selection
                .explicit()
                .contains(fallow_types::rules::Rule::UnusedFile)
        );
        assert_eq!(options.files, vec![PathBuf::from("src/index.ts")]);
        assert!(options.include_entry_exports);
    }

    #[test]
    fn unknown_rule_refusal_carries_the_typed_error_fields() {
        let params = AnalyzeParams {
            only_rules: Some(vec!["not-real".to_string()]),
            ..AnalyzeParams::default()
        };

        let err = dead_code_options_from_params(&params, None, EnvSnapshot::capture())
            .expect_err("invalid rule");
        let body: serde_json::Value = serde_json::from_str(&err).expect("refusal body is JSON");
        assert_eq!(body["error"], true);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["code"], "FALLOW_MCP_INVALID_ARGUMENT");
        assert_eq!(body["context"], "analyze.only_rules");
        assert!(body["help"].as_str().is_some_and(|help| !help.is_empty()));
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
                only_rules: Some(vec!["unused-deps".into()]),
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
        assert_eq!(report["total_findings"], 0);
        assert_eq!(report["misplaced_dependencies_hidden"], 1);
    }

    #[test]
    fn cli_fallback_keeps_cli_only_analyze_surfaces() {
        for params in [
            AnalyzeParams {
                baseline: Some("baseline.json".to_string()),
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
                only_rules: Some(vec!["absent-component-prop".to_string()]),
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
                only_rules: Some(vec!["unused-export".to_string()]),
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
            r#"{"rules":{"unused-dependency":"off","circular-dependency":"off",
                "boundary-violation":"off"}}"#,
        )
        .expect("write config");
        project
    }

    /// MCP drops stderr on an envelope path, so the fact must reach the root
    /// `warnings` array and the entry on each typed family.
    #[tokio::test]
    async fn typed_route_reports_a_requested_rule_that_is_off() {
        let project = requested_rule_off_project();
        let root = Some(project.path().display().to_string());
        let cases = [(
            AnalyzeParams {
                only_rules: Some(vec!["unused-deps".to_string()]),
                ..AnalyzeParams::default()
            },
            "unused-dependency",
            "--only-rules unused-deps",
        )];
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

        for only_rules in [None, Some(vec!["unused-file".to_string()])] {
            let params = AnalyzeParams {
                root: Some(project.path().display().to_string()),
                only_rules,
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

        for only_rules in [None, Some(vec!["unused-file".to_string()])] {
            let params = AnalyzeParams {
                root: Some(project.path().display().to_string()),
                only_rules,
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
