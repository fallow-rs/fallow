use fallow_engine::programmatic::ComplexityFlags;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::HealthParams;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    ComplexityOptions, ComplexitySort, CoverageInputs, OwnershipEmailMode, TargetEffort,
    run_health as run_api_health, serialize_health_programmatic_json,
};
use fallow_output::ProgrammaticError;
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, non_empty_path, non_empty_string, resolve_typed_coverage_inputs,
        run_api_blocking, shared_params, typed_tool_result, typed_type_aware,
        workspace_patterns_from_param,
    },
    run_inputs::{ToolProduction, TypedTool, typed_call},
    validation_error_body,
};
#[cfg(test)]
use super::{
    push_baseline, push_global, push_no_baseline, push_remote_extends, push_scope, push_str_flag,
};

pub async fn run_health(params: HealthParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match health_report_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(msg) => return Ok(CallToolResult::error(vec![ContentBlock::text(msg)])),
    };
    let result = run_api_blocking("check_health", cancellation, move || {
        health_typed_value(options, None)
    })
    .await?;
    Ok(typed_tool_result("check_health", result))
}

/// The typed route's blocking body: resolve the coverage inputs with the CLI's
/// precedence (#2368), run the health analysis, and serialize it. `env`
/// supplies the environment coverage layer, with `None` reading the process
/// environment as [`run_health`] does. Production and the precedence tests both
/// call this, so the tests hold the shipping code rather than a parallel copy
/// of it.
pub(super) fn health_typed_value(
    mut options: fallow_engine::programmatic::HealthReportOptions,
    env: Option<CoverageInputs>,
) -> Result<serde_json::Value, ProgrammaticError> {
    options.complexity = with_resolved_coverage(options.complexity, env)?;
    run_api_health(&options).and_then(serialize_health_programmatic_json)
}

/// Run the same parameter mapping as [`run_health`] with a test environment.
#[cfg(test)]
fn run_health_api_value_with_env(
    params: &HealthParams,
    env: Option<CoverageInputs>,
) -> Result<Option<serde_json::Value>, String> {
    let options = health_report_from_params(params, None, EnvSnapshot::capture())?;
    super::api_runtime::typed_api_value(health_typed_value(options, env))
}

/// Fill the typed route's coverage inputs from the explicit parameters, the
/// environment, and the project config with the CLI's precedence (#2368).
fn with_resolved_coverage(
    mut options: ComplexityOptions,
    env: Option<CoverageInputs>,
) -> Result<ComplexityOptions, ProgrammaticError> {
    let explicit = CoverageInputs {
        coverage: options.coverage.take(),
        coverage_root: options.coverage_root.take(),
    };
    let resolved =
        resolve_typed_coverage_inputs(&options.analysis, explicit, env, "health.coverage_root")?;
    options.coverage = resolved.coverage;
    options.coverage_root = resolved.coverage_root;
    Ok(options)
}

/// Build CLI arguments for the `check_health` tool.
#[cfg(test)]
pub fn build_health_args(params: &HealthParams) -> Vec<String> {
    HealthArgsBuilder {
        args: vec![
            "health".to_string(),
            "--format".to_string(),
            "json".to_string(),
            "--quiet".to_string(),
            "--explain".to_string(),
        ],
        params,
    }
    .build()
}

#[cfg(test)]
struct HealthArgsBuilder<'a> {
    args: Vec<String>,
    params: &'a HealthParams,
}

#[cfg(test)]
impl HealthArgsBuilder<'_> {
    fn build(mut self) -> Vec<String> {
        self.push_global_scope();
        for (flag, names) in [
            ("--only-rules", &self.params.only_rules),
            ("--skip-rules", &self.params.skip_rules),
        ] {
            if let Some(names) = names {
                self.args.push(format!("{flag}={}", names.join(",")));
            }
        }
        self.push_thresholds();
        self.push_sort_and_diff();
        self.push_analysis_sections();
        self.push_ownership();
        self.push_target_and_coverage_gates();
        self.push_score_and_severity();
        self.push_history();
        self.push_baselines();
        self.push_coverage();
        self.push_runtime_coverage();
        push_str_flag(
            &mut self.args,
            "--group-by",
            self.params.group_by.as_deref(),
        );
        push_str_flag(&mut self.args, "--group", self.params.group.as_deref());
        self.args
    }

    fn push_global_scope(&mut self) {
        push_global(
            &mut self.args,
            self.params.root.as_deref(),
            self.params.config.as_deref(),
            self.params.no_cache,
            self.params.threads,
        );
        push_remote_extends(&mut self.args, self.params.allow_remote_extends);
        super::push_type_aware(
            &mut self.args,
            self.params.type_aware,
            self.params.type_aware_projects.as_deref(),
            self.params.type_aware_require,
        );
        push_scope(
            &mut self.args,
            self.params.production,
            self.params.workspace.as_deref(),
        );
    }

    fn push_thresholds(&mut self) {
        if let Some(max_cyclomatic) = self.params.max_cyclomatic {
            self.args
                .extend(["--max-cyclomatic".to_string(), max_cyclomatic.to_string()]);
        }
        if let Some(max_cognitive) = self.params.max_cognitive {
            self.args
                .extend(["--max-cognitive".to_string(), max_cognitive.to_string()]);
        }
        if let Some(max_crap) = self.params.max_crap {
            self.args
                .extend(["--max-crap".to_string(), format!("{max_crap}")]);
        }
        if let Some(max_file_lines) = self.params.max_file_lines {
            self.args
                .extend(["--max-file-lines".to_string(), max_file_lines.to_string()]);
        }
        if let Some(top) = self.params.top {
            self.args.extend(["--top".to_string(), top.to_string()]);
        }
    }

    fn push_sort_and_diff(&mut self) {
        push_str_flag(&mut self.args, "--sort", self.params.sort.as_deref());
        push_str_flag(
            &mut self.args,
            "--changed-since",
            self.params.changed_since.as_deref(),
        );
    }

    fn push_analysis_sections(&mut self) {
        if self.params.complexity == Some(true) {
            self.args.push("--complexity".to_string());
        }
        if self.params.complexity_breakdown == Some(true) {
            self.args.push("--complexity-breakdown".to_string());
        }
        if self.params.file_scores == Some(true) {
            self.args.push("--file-scores".to_string());
        }
        if self.params.css == Some(true) {
            self.args.push("--css".to_string());
        }
        if self.params.type_coupling == Some(true) {
            self.args.push("--type-coupling".to_string());
        }
    }

    fn push_ownership(&mut self) {
        let ownership_active =
            self.params.ownership == Some(true) || self.params.ownership_email_mode.is_some();
        if self.params.hotspots == Some(true) || ownership_active {
            self.args.push("--hotspots".to_string());
        }
        if ownership_active {
            self.args.push("--ownership".to_string());
        }
        if let Some(mode) = self.params.ownership_email_mode {
            self.args
                .extend(["--ownership-emails".to_string(), mode.as_cli().to_string()]);
        }
    }

    fn push_target_and_coverage_gates(&mut self) {
        if self.params.targets == Some(true) {
            self.args.push("--targets".to_string());
        }
        if self.params.coverage_gaps == Some(true) {
            self.args.push("--coverage-gaps".to_string());
        }
        if self.params.shallow_directories == Some(true) {
            self.args.push("--shallow-directories".to_string());
        }
    }

    fn push_score_and_severity(&mut self) {
        if self.params.score == Some(true) {
            self.args.push("--score".to_string());
        }
        if let Some(min_score) = self.params.min_score {
            self.args
                .extend(["--min-score".to_string(), min_score.to_string()]);
        }
        push_str_flag(
            &mut self.args,
            "--min-severity",
            self.params.min_severity.as_deref(),
        );
    }

    fn push_history(&mut self) {
        push_str_flag(&mut self.args, "--since", self.params.since.as_deref());
        if let Some(min_commits) = self.params.min_commits {
            self.args
                .extend(["--min-commits".to_string(), min_commits.to_string()]);
        }
        push_str_flag(
            &mut self.args,
            "--churn-file",
            self.params.churn_file.as_deref(),
        );
    }

    fn push_baselines(&mut self) {
        push_baseline(&mut self.args, self.params.baseline.as_deref());
        push_no_baseline(&mut self.args, self.params.no_baseline);
        push_str_flag(
            &mut self.args,
            "--baseline-mode",
            self.params.baseline_mode.map(|mode| mode.as_cli()),
        );
        if self.params.trend == Some(true) {
            self.args.push("--trend".to_string());
        }
        push_str_flag(
            &mut self.args,
            "--trend-from",
            self.params.trend_from.as_deref(),
        );
        push_str_flag(&mut self.args, "--effort", self.params.effort.as_deref());
        if self.params.summary == Some(true) {
            self.args.push("--summary".to_string());
        }
    }

    fn push_coverage(&mut self) {
        push_str_flag(
            &mut self.args,
            "--coverage",
            self.params.coverage.as_deref(),
        );
        push_str_flag(
            &mut self.args,
            "--coverage-root",
            self.params.coverage_root.as_deref(),
        );
        push_str_flag(
            &mut self.args,
            "--runtime-coverage",
            self.params.runtime_coverage.as_deref(),
        );
    }

    fn push_runtime_coverage(&mut self) {
        if let Some(min_invocations_hot) = self.params.min_invocations_hot {
            self.args.extend([
                "--min-invocations-hot".to_string(),
                min_invocations_hot.to_string(),
            ]);
        }
        if let Some(min_observation_volume) = self.params.min_observation_volume {
            self.args.extend([
                "--min-observation-volume".to_string(),
                min_observation_volume.to_string(),
            ]);
        }
        if let Some(low_traffic_threshold) = self.params.low_traffic_threshold {
            self.args.extend([
                "--low-traffic-threshold".to_string(),
                format!("{low_traffic_threshold}"),
            ]);
        }
    }
}

pub(super) fn health_report_from_params(
    params: &HealthParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<fallow_engine::programmatic::HealthReportOptions, String> {
    let complexity = health_options_from_params(params, cancellation, env)?;
    let min_severity = params
        .min_severity
        .as_ref()
        .map(|name| {
            serde_json::from_value(serde_json::Value::String(name.clone()))
                .map_err(|err| validation_error_body(err.to_string()))
        })
        .transpose()?;
    Ok(fallow_engine::programmatic::HealthReportOptions {
        complexity,
        min_score: params.min_score,
        min_severity,
        churn_file: non_empty_path(params.churn_file.as_deref()),
        trend_from: non_empty_path(params.trend_from.as_deref()),
        trend: params.trend.unwrap_or(false),
        shallow_directories: params.shallow_directories.unwrap_or(false),
        type_coupling: params.type_coupling.unwrap_or(false),
        companion: Some(fallow_type_aware::programmatic_coupling),
        group_filter: workspace_patterns_from_param(params.group.as_deref()),
        ..Default::default()
    })
}

pub(super) fn health_options_from_params(
    params: &HealthParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<ComplexityOptions, String> {
    let mut gates =
        fallow_engine::programmatic::GateOptions::report(params.group_by.as_deref(), false)
            .map_err(super::validation_error_body)?;
    // Health baselines always use identity matching.
    let (None | Some(crate::params::BaselineModeParam::Identity)) = params.baseline_mode;
    params.findings.apply(&mut gates);
    gates.baselines.health = super::api_runtime::non_empty_path(params.baseline.as_deref());
    let call = typed_call(
        TypedTool::CheckHealth,
        shared_params!(params),
        ToolProduction::global(params.production),
        env,
        cancellation,
    );
    Ok(ComplexityOptions {
        selection: super::analyze::selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            fallow_types::rules::RuleSurface::Health,
        )?,
        runtime_coverage: non_empty_path(params.runtime_coverage.as_deref()).map(|path| {
            fallow_engine::health::RuntimeCoverageOptions {
                path,
                min_invocations_hot: params.min_invocations_hot.unwrap_or(100),
                min_observation_volume: params.min_observation_volume,
                low_traffic_threshold: params.low_traffic_threshold,
            }
        }),
        analysis: AnalysisOptions {
            gates,
            changed_since: non_empty_string(params.changed_since.as_deref()),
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
        max_cyclomatic: params.max_cyclomatic,
        max_cognitive: params.max_cognitive,
        max_crap: params.max_crap,
        max_file_lines: params.max_file_lines,
        top: params.top,
        sort: complexity_sort_from_param(params.sort.as_deref())?,
        flags: fallow_types::flag_set!(ComplexityFlags {
            COMPLEXITY_BREAKDOWN: params.complexity_breakdown.unwrap_or(false),
            COMPLEXITY: params.complexity.unwrap_or(false),
            FILE_SCORES: params.file_scores.unwrap_or(false),
            COVERAGE_GAPS: params.coverage_gaps.unwrap_or(false),
            HOTSPOTS: params.hotspots.unwrap_or(false),
            OWNERSHIP: params.ownership.unwrap_or(false),
            TARGETS: params.targets.unwrap_or(false),
            CSS: params.css.unwrap_or(false),
            // Same as `fallow health --css`: the project-wide stylesheet pass runs.
            CSS_DEEP: params.css.unwrap_or(false),
            SCORE: params.score.unwrap_or(false),
        }),
        ownership_emails: params
            .ownership_email_mode
            .map(ownership_email_mode_from_param),
        effort: target_effort_from_param(params.effort.as_deref())?,
        since: non_empty_string(params.since.as_deref()),
        min_commits: params.min_commits,
        coverage: non_empty_path(params.coverage.as_deref()),
        coverage_root: non_empty_path(params.coverage_root.as_deref()),
    })
}

fn complexity_sort_from_param(value: Option<&str>) -> Result<ComplexitySort, String> {
    match value {
        None | Some("" | "cyclomatic") => Ok(ComplexitySort::Cyclomatic),
        Some("cognitive") => Ok(ComplexitySort::Cognitive),
        Some("lines") => Ok(ComplexitySort::Lines),
        Some("severity") => Ok(ComplexitySort::Severity),
        Some(value) => Err(validation_error_body(format!(
            "Invalid sort '{value}'. Valid values: cyclomatic, cognitive, lines, severity"
        ))),
    }
}

const fn ownership_email_mode_from_param(
    value: crate::params::EmailModeParam,
) -> OwnershipEmailMode {
    match value {
        crate::params::EmailModeParam::Raw => OwnershipEmailMode::Raw,
        crate::params::EmailModeParam::Handle => OwnershipEmailMode::Handle,
        crate::params::EmailModeParam::Anonymized => OwnershipEmailMode::Anonymized,
        crate::params::EmailModeParam::Hash => OwnershipEmailMode::Hash,
    }
}

fn target_effort_from_param(value: Option<&str>) -> Result<Option<TargetEffort>, String> {
    match value {
        None | Some("") => Ok(None),
        Some("low") => Ok(Some(TargetEffort::Low)),
        Some("medium") => Ok(Some(TargetEffort::Medium)),
        Some("high") => Ok(Some(TargetEffort::High)),
        Some(value) => Err(validation_error_body(format!(
            "Invalid effort '{value}'. Valid values: low, medium, high"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use fallow_engine::programmatic::ComplexityFlags;
    use std::path::PathBuf;

    use rmcp::model::ContentBlock;

    use super::super::coverage_fixture::{CoverageFixture, branchy_finding};
    use super::*;

    #[test]
    fn api_path_splits_comma_list_workspace_like_the_cli() {
        let params = HealthParams {
            workspace: Some("web,admin".to_string()),
            ..HealthParams::default()
        };

        let options =
            health_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["web".to_string(), "admin".to_string()])
        );
    }

    #[test]
    fn api_path_maps_supported_health_params() {
        let params = HealthParams {
            root: Some(String::new()),
            config: Some(String::new()),
            max_cyclomatic: Some(9),
            max_cognitive: Some(8),
            max_crap: Some(24.5),
            top: Some(5),
            sort: Some("severity".to_string()),
            changed_since: Some("main".to_string()),
            complexity_breakdown: Some(true),
            complexity: Some(true),
            css: Some(true),
            file_scores: Some(true),
            hotspots: Some(true),
            ownership: Some(true),
            ownership_email_mode: Some(crate::params::EmailModeParam::Anonymized),
            targets: Some(true),
            coverage_gaps: Some(true),
            score: Some(true),
            since: Some("90d".to_string()),
            min_commits: Some(2),
            workspace: Some("apps/web".to_string()),
            production: Some(false),
            no_cache: Some(true),
            threads: Some(3),
            coverage: Some("coverage/coverage-final.json".to_string()),
            coverage_root: Some("/tmp/project".to_string()),
            effort: Some("high".to_string()),
            ..HealthParams::default()
        };

        let options =
            health_options_from_params(&params, None, EnvSnapshot::capture()).expect("options");
        assert!(options.analysis.root.is_none());
        assert!(options.analysis.config_path.is_none());
        assert_eq!(options.analysis.changed_since.as_deref(), Some("main"));
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["apps/web".to_string()])
        );
        assert_eq!(options.analysis.production_override, Some(false));
        assert!(options.analysis.no_cache);
        assert_eq!(options.analysis.threads, Some(3));
        assert_eq!(options.max_cyclomatic, Some(9));
        assert_eq!(options.max_cognitive, Some(8));
        assert_eq!(options.max_crap, Some(24.5));
        assert_eq!(options.top, Some(5));
        assert!(matches!(options.sort, ComplexitySort::Severity));
        assert!(
            options
                .flags
                .contains(ComplexityFlags::COMPLEXITY_BREAKDOWN)
        );
        assert!(options.flags.contains(ComplexityFlags::COMPLEXITY));
        assert!(options.flags.contains(ComplexityFlags::CSS));
        assert!(
            options.flags.contains(ComplexityFlags::CSS_DEEP),
            "css runs the stylesheet pass of `health --css`"
        );
        assert!(options.flags.contains(ComplexityFlags::FILE_SCORES));
        assert!(options.flags.contains(ComplexityFlags::HOTSPOTS));
        assert!(options.flags.contains(ComplexityFlags::OWNERSHIP));
        assert!(matches!(
            options.ownership_emails,
            Some(OwnershipEmailMode::Anonymized)
        ));
        assert!(options.flags.contains(ComplexityFlags::TARGETS));
        assert!(options.flags.contains(ComplexityFlags::COVERAGE_GAPS));
        assert!(options.flags.contains(ComplexityFlags::SCORE));
        assert_eq!(options.since.as_deref(), Some("90d"));
        assert_eq!(options.min_commits, Some(2));
        assert_eq!(
            options.coverage,
            Some(PathBuf::from("coverage/coverage-final.json"))
        );
        assert_eq!(options.coverage_root, Some(PathBuf::from("/tmp/project")));
        assert!(matches!(options.effort, Some(TargetEffort::High)));
    }

    #[test]
    fn api_path_skips_the_stylesheet_pass_without_css() {
        let options =
            health_options_from_params(&HealthParams::default(), None, EnvSnapshot::capture())
                .expect("options");
        assert!(!options.flags.contains(ComplexityFlags::CSS));
        assert!(!options.flags.contains(ComplexityFlags::CSS_DEEP));
    }

    #[test]
    fn api_path_reuses_cli_validation_for_bad_sort_and_effort() {
        let bad_sort = HealthParams {
            sort: Some("weighted".to_string()),
            ..HealthParams::default()
        };
        let err = health_options_from_params(&bad_sort, None, EnvSnapshot::capture())
            .expect_err("invalid sort");
        assert!(err.contains("Invalid sort"));

        let bad_effort = HealthParams {
            effort: Some("extreme".to_string()),
            ..HealthParams::default()
        };
        let err = health_options_from_params(&bad_effort, None, EnvSnapshot::capture())
            .expect_err("invalid effort");
        assert!(err.contains("Invalid effort"));
    }

    #[tokio::test]
    async fn run_health_api_path_returns_json_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("index.ts"),
            "export function score(value: number) {\n  if (value > 1) {\n    return value;\n  }\n  return 0;\n}\n",
        )
        .expect("write source");

        let result = run_health(HealthParams {
            root: Some(project.path().display().to_string()),
            complexity: Some(true),
            no_cache: Some(true),
            ..HealthParams::default()
        })
        .await
        .expect("mcp result");

        assert!(!result.is_error.unwrap_or(false));
        let [content] = result.content.as_slice() else {
            panic!("expected one content item");
        };
        let ContentBlock::Text(text) = content else {
            panic!("expected text content");
        };
        let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        assert_eq!(json["kind"], "health");
    }

    /// #2368: `check_health` on the typed route scores CRAP from the
    /// configured Istanbul map instead of the reachability estimate. The
    /// config is discovered from `root` and its coverage path is
    /// project-relative.
    #[test]
    fn typed_route_config_only_coverage_scores_from_istanbul_map() {
        let uncovered = CoverageFixture::new(false);
        uncovered.write_health_config(&CoverageFixture::config_health_section());
        let json = typed_route_json(&health_params(&uncovered), CoverageInputs::default());
        let branchy = branchy_finding(&json["findings"]).expect("branchy above max_crap");
        assert_eq!(branchy["coverage_source"], "istanbul", "{json}");

        let covered = CoverageFixture::new(true);
        covered.write_health_config(&CoverageFixture::config_health_section());
        let json = typed_route_json(&health_params(&covered), CoverageInputs::default());
        assert!(
            branchy_finding(&json["findings"]).is_none(),
            "a covered map scores branchy below max_crap: {json}"
        );
    }

    /// #2368 precedence on `check_health`: the `coverage` parameter beats
    /// `FALLOW_COVERAGE`, which beats `health.coverage`, with each input
    /// resolving independently. `branchy` is reported only while the winning
    /// layer fails to match it.
    #[test]
    fn typed_route_parameter_beats_env_beats_config_coverage() {
        let fixture = CoverageFixture::new(true);
        fixture.write_stale_coverage("artifacts/stale.json");
        let branchy_reported = |params: &HealthParams, env: CoverageInputs| {
            branchy_finding(&typed_route_json(params, env)["findings"]).is_some()
        };

        fixture.write_health_config(
            r#"{"coverage":"artifacts/stale.json","coverageRoot":"/ci/workspace"}"#,
        );
        assert!(
            branchy_reported(&health_params(&fixture), CoverageInputs::default()),
            "a stale config map falls back to the estimate"
        );
        let env_map = CoverageInputs {
            coverage: Some(fixture.coverage_path()),
            coverage_root: None,
        };
        assert!(
            !branchy_reported(&health_params(&fixture), env_map),
            "FALLOW_COVERAGE beats health.coverage while health.coverageRoot still applies"
        );
        let stale_env = CoverageInputs {
            coverage: Some(fixture.path("artifacts/stale.json")),
            coverage_root: Some(PathBuf::from("/ci/workspace")),
        };
        assert!(
            branchy_reported(&health_params(&fixture), stale_env.clone()),
            "a stale env map falls back to the estimate"
        );
        let with_parameter = HealthParams {
            coverage: Some(fixture.coverage_path().display().to_string()),
            ..health_params(&fixture)
        };
        assert!(
            !branchy_reported(&with_parameter, stale_env),
            "the coverage parameter beats FALLOW_COVERAGE while FALLOW_COVERAGE_ROOT still applies"
        );

        fixture.write_health_config(
            r#"{"coverage":"artifacts/coverage-final.json","coverageRoot":"/wrong/root"}"#,
        );
        assert!(
            branchy_reported(&health_params(&fixture), CoverageInputs::default()),
            "a wrong config root strips nothing and matches nothing"
        );
        let env_root = CoverageInputs {
            coverage: None,
            coverage_root: Some(PathBuf::from("/ci/workspace")),
        };
        assert!(
            !branchy_reported(&health_params(&fixture), env_root),
            "FALLOW_COVERAGE_ROOT beats health.coverageRoot while health.coverage still applies"
        );
    }

    /// #2368: the configured map's existence is checked under `root`, and a
    /// missing one keeps the structured `FALLOW_INVALID_COVERAGE_PATH` error.
    #[test]
    fn typed_route_missing_config_coverage_is_structured_error() {
        let fixture = CoverageFixture::new(true);
        fixture.write_health_config(r#"{"coverage":"artifacts/missing.json"}"#);

        let error = typed_route_error(&health_params(&fixture));
        assert_eq!(error["code"], "FALLOW_INVALID_COVERAGE_PATH", "{error}");
        assert_eq!(error["exit_code"], 2, "{error}");
        let message = error["message"].as_str().expect("message");
        assert!(
            message.contains("missing.json") && message.contains(&fixture.root_string()),
            "the message names the path under root: {message}"
        );
    }

    /// #2368: a relative `health.coverageRoot` keeps the structured
    /// `FALLOW_INVALID_COVERAGE_ROOT` error and names the config key.
    #[test]
    fn typed_route_relative_config_coverage_root_is_structured_error() {
        let fixture = CoverageFixture::new(true);
        fixture.write_health_config(r#"{"coverageRoot":"src"}"#);

        let error = typed_route_error(&health_params(&fixture));
        assert_eq!(error["code"], "FALLOW_INVALID_COVERAGE_ROOT", "{error}");
        assert_eq!(error["context"], "health.coverageRoot", "{error}");
        let message = error["message"].as_str().expect("message");
        assert!(
            message.contains("--coverage-root expects an absolute path")
                && message.contains("got 'src'"),
            "{message}"
        );
    }

    fn typed_route_json(params: &HealthParams, env: CoverageInputs) -> serde_json::Value {
        run_health_api_value_with_env(params, Some(env))
            .expect("typed route result")
            .expect("typed route")
    }

    fn typed_route_error(params: &HealthParams) -> serde_json::Value {
        let body = run_health_api_value_with_env(params, Some(CoverageInputs::default()))
            .expect_err("the typed route rejects the inputs");
        serde_json::from_str(&body).expect("structured error body")
    }

    fn health_params(fixture: &CoverageFixture) -> HealthParams {
        HealthParams {
            root: Some(fixture.root_string()),
            max_crap: Some(10.0),
            complexity: Some(true),
            no_cache: Some(true),
            ..HealthParams::default()
        }
    }

    #[tokio::test]
    async fn configured_type_aware_runs_in_process() {
        use super::super::api_runtime::{assert_report, write_type_aware_config};
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("index.ts"),
            "export function score(value: number) {\n  return value;\n}\n",
        )
        .expect("write source");
        write_type_aware_config(project.path(), r#"{"typeAware":{"enabled":true}}"#);
        let params = || HealthParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..HealthParams::default()
        };

        assert_report(run_health(params()).await, "health");

        // `type_aware: false` keeps the run syntactic on both routes.
        let off = || HealthParams {
            type_aware: Some(false),
            ..params()
        };
        assert!(
            run_health_api_value_with_env(&off(), Some(CoverageInputs::default()))
                .expect("typed health")
                .is_some(),
            "`type_aware: false` stays on the typed route"
        );
        assert!(build_health_args(&off()).contains(&"--no-type-aware".to_string()));

        let section = HealthParams {
            complexity: Some(true),
            ..params()
        };
        let value = run_health_api_value_with_env(&section, Some(CoverageInputs::default()))
            .expect("typed health")
            .expect("a health section stays on the typed route");
        assert_eq!(value["kind"], "health");
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `health` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "check_health",
            &serde_json::json!({}),
            |params: HealthParams| build_health_args(&params),
            |params: HealthParams| {
                health_options_from_params(&params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}
