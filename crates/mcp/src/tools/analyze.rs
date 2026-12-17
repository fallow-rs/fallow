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
    api_runtime::type_aware_requested,
    api_runtime::{
        call_cancellation, run_api_blocking, shared_params, typed_tool_result, typed_type_aware,
        workspace_patterns_from_param,
    },
    run_inputs::{ToolProduction, TypedTool, typed_call},
    typed_validation_error_body,
};
#[cfg(test)]
use super::{
    push_baseline, push_global, push_no_baseline, push_regression, push_remote_extends, push_scope,
};
use fallow_engine::programmatic::run::EnvSnapshot;

pub async fn run_analyze(params: AnalyzeParams) -> Result<CallToolResult, McpError> {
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
    Ok(typed_tool_result("analyze", result))
}

pub(super) fn run_changed_api_value(
    params: &AnalyzeParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = dead_code_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    super::api_runtime::typed_api_value(
        run_dead_code(&options).and_then(serialize_dead_code_programmatic_json),
    )
}

/// Build CLI arguments for the `analyze` tool.
/// Reject unknown rule names before the CLI starts.
#[cfg(test)]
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
    if let Some(ref files) = params.files {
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

pub(super) fn dead_code_options_from_params(
    params: &AnalyzeParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<DeadCodeOptions, String> {
    let mut gates =
        fallow_engine::programmatic::GateOptions::report(params.group_by.as_deref(), false)
            .map_err(super::validation_error_body)?;
    params.findings.apply(&mut gates);
    gates.baselines.dead_code = super::api_runtime::non_empty_path(params.baseline.as_deref());
    gates
        .regression(
            params.fail_on_regression.unwrap_or(false),
            super::api_runtime::non_empty_path(params.regression_baseline.as_deref()),
            params.tolerance.as_deref(),
        )
        .map_err(super::validation_error_body)?;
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
            gates,
            changed_since: params.changed_since.clone(),
            no_package_baselines: params.no_package_baselines.unwrap_or(false),
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            type_aware: typed_type_aware(
                params.type_aware,
                params.type_aware_projects.as_deref(),
                params.type_aware_require,
            ),
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        selection: selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            RuleSurface::DeadCode,
        )?,
        files: params
            .files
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
#[cfg(test)]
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
            files: Some(vec!["src/index.ts".to_string()]),
            include_entry_exports: Some(true),
            no_cache: Some(true),
            threads: Some(2),
            ..AnalyzeParams::default()
        };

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
        let result = run_analyze(AnalyzeParams {
            root: Some(project.path().display().to_string()),
            only_rules: Some(vec!["unused-deps".into()]),
            no_cache: Some(true),
            ..AnalyzeParams::default()
        })
        .await
        .expect("typed result");
        let ContentBlock::Text(text) = &result.content[0] else {
            panic!("expected text content");
        };
        let report: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        assert_eq!(report["total_findings"], 0);
        assert_eq!(report["misplaced_dependencies_hidden"], 1);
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
        let default_result = run_analyze(params).await.expect("default result");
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
        let result = run_analyze(AnalyzeParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            only_rules: Some(vec!["absent-component-prop".to_string()]),
            ..AnalyzeParams::default()
        })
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

        let result = run_analyze(AnalyzeParams {
            root: Some(project.path().display().to_string()),
            only_rules: Some(vec!["unused-export".to_string()]),
            no_cache: Some(true),
            ..AnalyzeParams::default()
        })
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
                "boundary-violation":"off","test-only-export":"off","missing-suppression-reason":"off"}}"#,
        )
        .expect("write config");
        project
    }

    /// The caller needs the diagnostic in the report because MCP discards stderr.
    #[tokio::test]
    async fn typed_route_reports_a_requested_rule_that_is_off() {
        let project = requested_rule_off_project();
        let result = run_analyze(AnalyzeParams {
            root: Some(project.path().display().to_string()),
            only_rules: Some(vec![
                "unused-deps".to_string(),
                "test-only-export".to_string(),
                "suppressions".to_string(),
            ]),
            no_cache: Some(true),
            ..AnalyzeParams::default()
        })
        .await
        .expect("api result");
        assert_eq!(result.is_error, Some(false));
        let ContentBlock::Text(text) = &result.content[0] else {
            panic!("expected text content");
        };
        let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        let entries: Vec<_> = json["workspace_diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .filter(|entry| entry["kind"] == "requested-rule-off")
            .collect();
        assert_eq!(entries.len(), 2, "{json}");
        assert!(
            entries
                .iter()
                .any(|entry| entry["rule"] == "test-only-export"
                    && entry["flag"] == "--only-rules test-only-export")
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry["rule"] == "unused-dependency"
                    && entry["flag"] == "--only-rules unused-deps")
        );
    }

    #[tokio::test]
    async fn configured_type_aware_runs_in_process() {
        use super::super::api_runtime::{assert_report, write_type_aware_config};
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
            assert_report(run_analyze(params).await, "dead-code");
        }

        // `type_aware: false` keeps the run syntactic on both routes.
        let off = || AnalyzeParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            type_aware: Some(false),
            ..AnalyzeParams::default()
        };
        let result = run_analyze(off()).await.expect("the typed route answers");
        assert_eq!(result.is_error, Some(false));
        let args = build_analyze_args(&off()).expect("analyze args");
        assert!(args.contains(&"--no-type-aware".to_string()), "{args:?}");
        assert!(!args.contains(&"--type-aware".to_string()), "{args:?}");
    }

    #[tokio::test]
    async fn issue_6708_automatic_plugins_use_the_config_directory() {
        use super::super::api_runtime::typed_result_json;
        let top = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../tests/fixtures/config-ancestor-plugins")
            .canonicalize()
            .unwrap();
        let app = top.join("packages/app");
        for (root, expected) in [
            (&top, "packages/app/local-only.ts"),
            (&app, "local-only.ts"),
        ] {
            let params = AnalyzeParams {
                root: Some(root.display().to_string()),
                no_cache: Some(true),
                ..AnalyzeParams::default()
            };
            let report = typed_result_json(run_analyze(params).await);
            let unused: Vec<_> = report["findings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|finding| finding["rule"] == "unused-file")
                .map(|finding| &finding["location"]["path"])
                .collect();
            assert_eq!(unused, [expected], "{report}");
            let warnings: Vec<_> = report["workspace_diagnostics"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["kind"] == "plugin-files-ignored")
                .collect();
            assert_eq!(warnings.len(), usize::from(root == &app), "{report}");
            if let Some(warning) = warnings.first() {
                assert_eq!(
                    warning["files"],
                    serde_json::json!([
                        "packages/app/.fallow/plugins/old.json",
                        "packages/app/fallow-plugin-local.json"
                    ])
                );
            }
        }
    }

    #[tokio::test]
    async fn issue_6708_ancestor_globs_match_the_same_files_in_both_roots() {
        use super::super::api_runtime::typed_result_json;
        let project = tempfile::tempdir().unwrap();
        let top = project.path();
        let app = top.join("packages/app");
        std::fs::create_dir_all(app.join("src/generated")).unwrap();
        std::fs::create_dir(top.join(".git")).unwrap();
        std::fs::write(
            app.join("package.json"),
            r#"{"name":"app","main":"index.ts"}"#,
        )
        .unwrap();
        std::fs::write(app.join("index.ts"), "export {};").unwrap();
        std::fs::write(app.join("src/generated/a.ts"), "export const a = 1;").unwrap();
        for (glob, count) in [
            ("packages/app/src/generated/**", 0),
            ("src/generated/**", 1),
        ] {
            std::fs::write(
                top.join(".fallowrc.json"),
                serde_json::json!({"ignorePatterns":[glob]}).to_string(),
            )
            .unwrap();
            for root in [top, &app] {
                let params = AnalyzeParams {
                    root: Some(root.display().to_string()),
                    no_cache: Some(true),
                    ..AnalyzeParams::default()
                };
                let report = typed_result_json(run_analyze(params).await);
                assert_eq!(report["summary"]["unused_files"], count, "{report}");
            }
        }
    }

    /// `baselines.dead_code` makes `fallow dead-code` hide the findings of
    /// that file. The typed route applies it too for every family, so the
    /// tool needs no CLI.
    #[tokio::test]
    async fn config_dead_code_baseline_stays_on_the_typed_route() {
        use super::super::api_runtime::{baselines_config_project, typed_result_json};
        let project = baselines_config_project(r#"{"dead_code":"d.json"}"#);

        for only_rules in [None, Some(vec!["unused-file".to_string()])] {
            let params = AnalyzeParams {
                root: Some(project.path().display().to_string()),
                only_rules,
                no_cache: Some(true),
                ..AnalyzeParams::default()
            };
            let json = typed_result_json(run_analyze(params).await);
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
