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
    api_runtime::filled,
    api_runtime::{
        call_cancellation, run_api_blocking, shared_params, typed_tool_result,
        workspace_patterns_from_param,
    },
    run_inputs::{ToolProduction, TypedTool, typed_call},
};

pub async fn run_architecture(params: ArchitectureParams) -> Result<CallToolResult, McpError> {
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
    Ok(typed_tool_result("check_architecture", result))
}

pub(super) fn architecture_options_from_params(
    params: &ArchitectureParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<ArchitectureOptions, String> {
    let mut gates =
        fallow_engine::programmatic::GateOptions::report(params.group_by.as_deref(), false)
            .map_err(super::validation_error_body)?;
    params.findings.apply(&mut gates);
    gates.baselines.dead_code = super::api_runtime::non_empty_path(params.baseline.as_deref());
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
            gates,
            changed_since,
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            no_baseline: params.no_baseline.unwrap_or(false),
            ..call.analysis
        },
        files: params
            .files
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

        let bare = envelope(run_architecture(params(None)).await.expect("api result"));
        assert!(!bare.to_string().contains("Requested checks"), "{bare}");
        assert!(!bare.to_string().contains("requested-rule-off"), "{bare}");

        let selected = envelope(
            run_architecture(params(Some(vec!["cycles".to_owned()])))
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
    fn scope_baseline_and_files_reach_the_options() {
        let params = ArchitectureParams {
            changed_since: Some("main".to_string()),
            baseline: Some("baseline.json".to_string()),
            group_by: Some("directory".to_string()),
            files: Some(vec!["src/a.ts".to_string(), String::new()]),
            ..ArchitectureParams::default()
        };
        let options = architecture_options_from_params(&params, None, EnvSnapshot::none())
            .expect("architecture options");
        assert_eq!(options.analysis.changed_since.as_deref(), Some("main"));
        assert_eq!(
            options.analysis.gates.baselines.dead_code,
            Some(PathBuf::from("baseline.json"))
        );
        assert_eq!(
            options.analysis.gates.group_by,
            Some(fallow_output::GroupByMode::Directory)
        );
        assert_eq!(
            options.files,
            [PathBuf::from("src/a.ts")],
            "a blank entry is dropped"
        );
    }

    #[test]
    fn architecture_rules_and_groups_reach_the_options() {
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
        }
    }

    /// `baselines.dead_code` makes `fallow architecture` hide the findings of
    /// that file. The typed route applies it too, so the tool needs no CLI.
    #[tokio::test]
    async fn config_dead_code_baseline_stays_on_the_typed_route() {
        use super::super::api_runtime::{baselines_config_project, typed_result_json};
        let project = baselines_config_project(r#"{"dead_code":"d.json"}"#);
        let params = ArchitectureParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..ArchitectureParams::default()
        };
        let json = typed_result_json(run_architecture(params).await);
        assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    }
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::shared_settings::Scope;
    use super::*;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::shared_settings::assert_shared_settings(
            "check_architecture",
            &serde_json::json!({}),
            Scope::ALL,
            |params: &ArchitectureParams| {
                architecture_options_from_params(params, None, EnvSnapshot::capture())
                    .unwrap()
                    .analysis
            },
        );
    }
}
