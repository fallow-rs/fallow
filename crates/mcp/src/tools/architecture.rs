use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::ArchitectureParams;
use fallow_types::rules::RuleSurface;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    ArchitectureOptions, run_architecture as run_api_architecture,
    serialize_architecture_programmatic_json,
};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, run_api_blocking, shared_params, typed_tool_result,
        workspace_patterns_from_param,
    },
    fallback_policy::{filled, grouped_requested},
    push_baseline, push_global, push_no_baseline, push_remote_extends, push_scope, push_str_flag,
    run_inputs::{ToolProduction, TypedTool, typed_call},
    run_tool,
};

/// Run the architecture analysis. Forward baselines and grouping to the CLI.
pub async fn run_architecture(
    binary: &str,
    params: ArchitectureParams,
) -> Result<CallToolResult, McpError> {
    if !requires_cli_fallback(&params) {
        let cancellation = call_cancellation();
        let options = match architecture_options_from_params(
            &params,
            Some(Arc::clone(&cancellation)),
            EnvSnapshot::capture(),
        ) {
            Ok(options) => options,
            Err(body) => return Ok(CallToolResult::error(vec![ContentBlock::text(body)])),
        };
        let result = run_api_blocking("check_architecture", cancellation, move || {
            run_api_architecture(&options).and_then(serialize_architecture_programmatic_json)
        })
        .await?;
        if let Some(result) = typed_tool_result("check_architecture", result) {
            return Ok(result);
        }
    }
    match build_architecture_args(&params) {
        Ok(args) => run_tool(binary, "check_architecture", &args).await,
        Err(body) => Ok(CallToolResult::error(vec![ContentBlock::text(body)])),
    }
}

/// Build CLI arguments for the `check_architecture` tool.
pub fn build_architecture_args(params: &ArchitectureParams) -> Result<Vec<String>, String> {
    let mut args = vec![
        "architecture".to_string(),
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
    push_scope(&mut args, params.production, params.workspace.as_deref());
    push_str_flag(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    super::analyze::push_rules(
        &mut args,
        params.only_rules.as_deref(),
        params.skip_rules.as_deref(),
        RuleSurface::Architecture,
    )?;
    push_baseline(&mut args, params.baseline.as_deref());
    push_no_baseline(&mut args, params.no_baseline);
    push_str_flag(&mut args, "--group-by", params.group_by.as_deref());
    for file in params.file.as_deref().unwrap_or_default() {
        if !file.is_empty() {
            args.extend(["--file".to_string(), file.clone()]);
        }
    }
    Ok(args)
}

fn requires_cli_fallback(params: &ArchitectureParams) -> bool {
    filled(params.baseline.as_deref()) || grouped_requested(params.group_by.as_deref())
}

pub(super) fn architecture_options_from_params(
    params: &ArchitectureParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<ArchitectureOptions, String> {
    let call = typed_call(
        TypedTool::CheckArchitecture,
        shared_params!(params),
        ToolProduction::global(params.production),
        env,
        cancellation,
    );
    let changed_since = params
        .changed_since
        .as_deref()
        .filter(|value| filled(Some(value)))
        .map(str::to_string);
    Ok(ArchitectureOptions {
        shared_state: false,
        selection: super::analyze::selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            RuleSurface::Architecture,
        )?,
        analysis: AnalysisOptions {
            changed_since,
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        files: params
            .file
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    /// The typed route reports only an explicit selector, and the root
    /// `warnings` array states the fact, because MCP drops stderr.
    #[tokio::test]
    async fn typed_route_reports_a_requested_rule_that_is_off() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"fixture","type":"module","main":"src/a.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir(project.path().join("node_modules")).expect("create node_modules");
        std::fs::create_dir(project.path().join("src")).expect("create src");
        std::fs::write(project.path().join("src/a.ts"), "import './b';\n").expect("write a");
        std::fs::write(project.path().join("src/b.ts"), "import './a';\n").expect("write b");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{"rules":{"circular-dependency":"off"}}"#,
        )
        .expect("write config");
        let envelope = |result: CallToolResult| -> serde_json::Value {
            let ContentBlock::Text(text) = &result.content[0] else {
                panic!("expected text content");
            };
            serde_json::from_str(&text.text).expect("json")
        };
        let params = |only_rules| ArchitectureParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            only_rules,
            ..ArchitectureParams::default()
        };

        let bare = envelope(
            run_architecture("unused-binary-on-api-path", params(None))
                .await
                .expect("api result"),
        );
        assert!(!bare.to_string().contains("Requested checks"), "{bare}");
        assert!(!bare.to_string().contains("requested-rule-off"), "{bare}");

        let selected = envelope(
            run_architecture(
                "unused-binary-on-api-path",
                params(Some(vec!["cycles".to_owned()])),
            )
            .await
            .expect("api result"),
        );
        assert!(
            selected["workspace_diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .any(|entry| entry["kind"] == "requested-rule-off"
                    && entry["rule"] == "circular-dependency"
                    && entry["flag"] == "--only-rules cycles"),
            "{selected}"
        );
    }

    #[test]
    fn architecture_args_start_with_the_architecture_command() {
        let args = build_architecture_args(&ArchitectureParams::default()).unwrap();
        assert_eq!(
            args,
            ["architecture", "--format", "json", "--quiet", "--explain"]
        );
    }

    #[test]
    fn architecture_args_forward_selectors_scope_and_baseline() {
        let args = build_architecture_args(&ArchitectureParams {
            root: Some("/project".to_string()),
            only_rules: Some(vec!["re-export-cycle".into(), "policy-violation".into()]),
            changed_since: Some("main".to_string()),
            baseline: Some("baseline.json".to_string()),
            group_by: Some("directory".to_string()),
            file: Some(vec!["src/a.ts".to_string(), String::new()]),
            ..ArchitectureParams::default()
        })
        .unwrap();
        let joined = args.join(" ");
        for expected in [
            "--root /project",
            "--only-rules=re-export-cycle,policy-violation",
            "--changed-since main",
            "--baseline baseline.json",
            "--group-by directory",
            "--file src/a.ts",
        ] {
            assert!(joined.contains(expected), "{expected} missing: {joined}");
        }
        assert!(!args.contains(&"--boundaries".to_string()));
        assert_eq!(args.iter().filter(|arg| *arg == "--file").count(), 1);
    }

    #[test]
    fn baseline_and_grouping_use_the_cli() {
        assert!(!requires_cli_fallback(&ArchitectureParams::default()));
        assert!(requires_cli_fallback(&ArchitectureParams {
            baseline: Some("baseline.json".to_string()),
            ..ArchitectureParams::default()
        }));
        assert!(requires_cli_fallback(&ArchitectureParams {
            group_by: Some("owner".to_string()),
            ..ArchitectureParams::default()
        }));
    }

    #[test]
    fn architecture_rules_and_groups_reach_both_routes() {
        for (name, rules) in RuleSurface::Architecture.names() {
            let params = ArchitectureParams {
                skip_rules: Some(vec![name.to_owned()]),
                ..Default::default()
            };
            let options =
                architecture_options_from_params(&params, None, EnvSnapshot::none()).expect(name);
            assert_eq!(
                options.selection,
                fallow_types::finding_filter_set::Selection::AllExcept(rules),
                "{name}"
            );
            assert!(options.analysis.explain);
            let args = build_architecture_args(&params).expect(name);
            assert!(args.contains(&format!("--skip-rules={name}")));
        }
    }

    /// `baselines.dead_code` makes `fallow architecture` hide the findings of
    /// that file. The typed route applies it too, so the tool needs no CLI.
    #[tokio::test]
    async fn config_dead_code_baseline_stays_on_the_typed_route() {
        use super::super::api_runtime::{
            MISSING_FALLBACK_BINARY, baselines_config_project, typed_result_json,
        };
        let project = baselines_config_project(r#"{"dead_code":"d.json"}"#);
        let params = ArchitectureParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..ArchitectureParams::default()
        };
        assert!(!requires_cli_fallback(&params));
        let json = typed_result_json(run_architecture(MISSING_FALLBACK_BINARY, params).await);
        assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `architecture` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "check_architecture",
            &serde_json::json!({}),
            |params: ArchitectureParams| build_architecture_args(&params).unwrap(),
            |params: ArchitectureParams| {
                architecture_options_from_params(&params, None, EnvSnapshot::capture())
                    .unwrap()
                    .analysis
            },
        );
    }
}
