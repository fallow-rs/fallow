use crate::duplication::EngineCloneMetadata;
use crate::health::HealthExecutionFlags;
use crate::programmatic::CombinedFlags;
use crate::programmatic::ComplexityFlags;
use crate::programmatic::ProjectInfoFlags;
use std::path::{Path, PathBuf};

use fallow_output::{CHECK_SCHEMA_VERSION, DiffIndex, HealthReport};
use fallow_types::duplication::{CloneInstance, DuplicationReport, DuplicationStats};
use fallow_types::output::NextStep;

use super::*;
use crate::programmatic::AnalysisOptions;
use crate::programmatic::runtime_json::{
    serialize_boundary_violations_programmatic_json,
    serialize_circular_dependencies_programmatic_json, serialize_combined_programmatic_json,
    serialize_dead_code_programmatic_json, serialize_duplication_programmatic_json,
    serialize_feature_flags_programmatic_json, serialize_health_programmatic_json,
};
use crate::programmatic::{
    CombinedOptions, DeadCodeOptions, DuplicationOptions, FeatureFlagsOptions,
};
use fallow_output::runtime_output::{
    DeadCodeProgrammaticOutput, HEALTH_SCHEMA_VERSION, HealthJsonReportInput,
    serialize_health_report_json,
};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{RuleSet, Selector};

struct FakeHealthRunner {
    root: PathBuf,
    telemetry_analysis_run_id: Option<String>,
}

impl ProgrammaticHealthRunner for FakeHealthRunner {
    fn run_programmatic_health(
        &self,
        _options: &ComplexityOptions,
    ) -> Result<ProgrammaticHealthRun, ProgrammaticError> {
        Ok(ProgrammaticHealthRun {
            analysis: ProgrammaticHealthAnalysis {
                gate_outcomes: None,
                type_aware: None,
                report: HealthReport::default(),
                grouping: None,
                root: self.root.clone(),
                elapsed: std::time::Duration::ZERO,
                split_facts: rustc_hash::FxHashMap::default(),
            },
            workspace_diagnostics: vec![WorkspaceDiagnostic::new(
                &self.root,
                self.root.join("package.json"),
                fallow_types::workspace::WorkspaceDiagnosticKind::UndeclaredWorkspace,
            )],
            next_step_facts: ProgrammaticHealthNextStepFacts {
                suggestions_enabled: true,
                offer_setup: false,
                impact_digest: Some(fallow_output::ImpactDigestCounts {
                    containment_count: 1,
                    resolved_total: 0,
                }),
                audit_changed: false,
            },
            telemetry_analysis_run_id: self.telemetry_analysis_run_id.clone(),
            request_outcomes: None,
        })
    }
}

fn analysis_at(root: &Path) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        ..AnalysisOptions::default()
    }
}

#[test]
fn metadata_and_duplication_do_not_inherit_analysis_stage_diagnostics() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"diagnostic-ownership","main":"src/index.ts","overrides":{"ws":"^8"}}"#,
    )
    .expect("write package");
    std::fs::write(root.join("bun.lockb"), "binary lock placeholder").expect("write lockb");
    std::fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
    let analysis = analysis_at(root);

    let analyzed = dead_code_json(&DeadCodeOptions {
        analysis: analysis.clone(),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code analysis");
    assert!(has_diagnostic_kind(
        &analyzed,
        "bun-lockb-override-resolution-skipped"
    ));

    let project_info = crate::programmatic::serialize_project_info_programmatic_json(
        crate::programmatic::run_project_info(&crate::programmatic::ProjectInfoOptions {
            flags: crate::programmatic::ProjectInfoFlags::empty(),
            analysis: analysis.clone(),
        })
        .expect("project info"),
    )
    .expect("project info json");
    assert!(!has_diagnostic_kind(
        &project_info,
        "bun-lockb-override-resolution-skipped"
    ));

    let duplication = duplication_json(&DuplicationOptions {
        analysis,
        ..DuplicationOptions::default()
    })
    .expect("duplication");
    assert!(!has_diagnostic_kind(
        &duplication,
        "bun-lockb-override-resolution-skipped"
    ));
}

/// `project_info` runs the analysis plugin stage, so an entry-point listing
/// carries the plugin diagnostics the analysis records, root-relative, and
/// names the entry points the analysis uses (issue #2804).
#[test]
fn project_info_runs_the_analysis_plugin_stage() {
    let fixtures = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures");
    let listing = |fixture: &str| {
        crate::programmatic::serialize_project_info_programmatic_json(
            crate::programmatic::run_project_info(&crate::programmatic::ProjectInfoOptions {
                analysis: AnalysisOptions {
                    no_cache: true,
                    ..analysis_at(&fixtures.join(fixture))
                },
                flags: ProjectInfoFlags::ENTRY_POINTS,
            })
            .expect("project info"),
        )
        .expect("project info json")
    };

    let unreadable = listing("list-nuxt-auto-imports-unreadable");
    let plugin_paths: Vec<&str> = unreadable["workspace_diagnostics"]
        .as_array()
        .expect("the plugin stage recorded diagnostics")
        .iter()
        .filter(|diagnostic| diagnostic["kind"] == "plugin-effect-not-modeled")
        .filter_map(|diagnostic| diagnostic["path"].as_str())
        .collect();
    assert_eq!(plugin_paths, vec!["nuxt.config.ts", "nuxt.config.ts"]);

    let gated = listing("list-nuxt-auto-imports-gate");
    let entries: Vec<&str> = gated["entry_points"]
        .as_array()
        .expect("entry points")
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert_eq!(entries, vec!["app/app.vue", "nuxt.config.ts"]);
}

fn has_diagnostic_kind(output: &serde_json::Value, kind: &str) -> bool {
    output["workspace_diagnostics"]
        .as_array()
        .is_some_and(|diagnostics| {
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["kind"] == kind)
        })
}

#[test]
fn health_engine_message_keeps_structured_programmatic_details() {
    let error = programmatic_health_error(
        "health",
        crate::health::HealthError::Message {
            message: "coverage: failed to parse coverage data from artifacts/coverage-final.json"
                .to_string(),
            exit_code: 2,
            code: None,
        },
    );

    assert_eq!(
        error.message,
        "coverage: failed to parse coverage data from artifacts/coverage-final.json"
    );
    assert_eq!(error.exit_code, 2);
    assert_eq!(error.code.as_deref(), Some("FALLOW_HEALTH_FAILED"));
    assert_eq!(error.context.as_deref(), Some("fallow health"));
}

#[test]
fn health_engine_message_retains_provider_error_code() {
    let error = programmatic_health_error(
        "health",
        crate::health::HealthError::Message {
            message: "No signed fallow-coverage extension was found.".to_string(),
            exit_code: 2,
            code: Some("FALLOW_EXTENSION".to_string()),
        },
    );

    assert_eq!(error.code.as_deref(), Some("FALLOW_EXTENSION"));
    assert_eq!(error.exit_code, 2);
}

fn canonical_root(root: &Path) -> PathBuf {
    dunce::canonicalize(root).expect("canonical root")
}

fn finding_exclusion_project(ignore_findings: &[&str]) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"finding-exclusion-api","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(root.join("src/index.ts"), "console.log('entry');\n").expect("write entry");
    std::fs::write(root.join("src/hidden.ts"), "export const hidden = 1;\n")
        .expect("write hidden source");
    std::fs::write(root.join("src/visible.ts"), "export const visible = 1;\n")
        .expect("write visible source");
    std::fs::write(
        root.join(".fallowrc.json"),
        serde_json::to_vec(&serde_json::json!({"ignoreFindings": ignore_findings}))
            .expect("serialize config"),
    )
    .expect("write config");
    project
}

fn health_json_with_runner(
    options: &ComplexityOptions,
    runner: &impl ProgrammaticHealthRunner,
) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_health_programmatic_json(run_health_with_runner(options, runner)?)
}

fn duplication_json(options: &DuplicationOptions) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_duplication_programmatic_json(run_duplication(options)?)
}

fn feature_flags_json(
    options: &FeatureFlagsOptions,
) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_feature_flags_programmatic_json(run_feature_flags(options)?)
}

fn dead_code_json(options: &DeadCodeOptions) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_dead_code_programmatic_json(run_dead_code(options)?)
}

fn circular_dependencies_json(
    options: &DeadCodeOptions,
) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_circular_dependencies_programmatic_json(run_circular_dependencies(options)?)
}

fn boundary_violations_json(
    options: &DeadCodeOptions,
) -> Result<serde_json::Value, ProgrammaticError> {
    serialize_boundary_violations_programmatic_json(run_boundary_violations(options)?)
}

#[test]
fn runtime_entrypoint_modules_return_typed_outputs_before_json() {
    let json_result = concat!("Result<serde_json::", "Value");
    let programmatic_json_result = concat!("ProgrammaticResult<serde_json::", "Value");
    let detect_inner = concat!("detect_", "_inner");
    let typed_output_source = include_str!("../../../../output/src/runtime_output.rs");

    assert!(
        !typed_output_source.contains("fn into_json"),
        "typed programmatic output structs must not own JSON serialization methods"
    );

    for (module, source) in [
        ("combined", include_str!("combined.rs")),
        ("dead_code", include_str!("dead_code.rs")),
        ("duplication", include_str!("duplication.rs")),
        ("feature_flags", include_str!("feature_flags.rs")),
        ("trace", include_str!("trace.rs")),
    ] {
        assert!(
            !source.contains(json_result),
            "runtime::{module} must return typed output and leave JSON to runtime_json serializers"
        );
        assert!(
            !source.contains(programmatic_json_result),
            "runtime::{module} must not expose JSON as its programmatic result"
        );
        assert!(
            !source.contains(detect_inner),
            "runtime::{module} must use typed run_* naming for inner execution"
        );
    }
}

#[test]
fn run_combined_returns_typed_sections_before_json() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"combined-api","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/index.ts"),
        "export const used = 1;\nconsole.log(used);\n",
    )
    .expect("write entry");
    std::fs::write(root.join("src/unused.ts"), "export const unused = 1;\n").expect("write unused");

    let output = run_combined(&CombinedOptions {
        analysis: analysis_at(root),
        health_options: ComplexityOptions {
            flags: fallow_types::flag_set!(ComplexityFlags {
                COMPLEXITY: true,
                FILE_SCORES: true,
                SCORE: true,
            }),
            ..ComplexityOptions::default()
        },
        ..CombinedOptions::default()
    })
    .expect("combined output");

    assert!(output.dead_code.is_some());
    assert!(output.duplication.is_some());
    assert!(output.health.is_some());

    let json = serialize_combined_programmatic_json(output).expect("combined json");
    assert_eq!(json["kind"], "combined");
    assert!(json.get("dead_code").is_some());
    assert!(json.get("duplication").is_some());
    assert!(json.get("health").is_some());
}

/// Issue #2366: the programmatic combined route must report the analysis-stage
/// diagnostics its run recorded even when the dead-code section is switched
/// off, the way the CLI's `--skip-analyses dead-code` and `--only-analyses health` do.
///
/// The health run captures diagnostics after its own dead-code precompute, so
/// the section-owned lists are sufficient and the combined serializer does not
/// need to reread process-global history. Each case gets its own project root
/// to keep the analysis inputs independent.
#[test]
fn combined_programmatic_json_carries_diagnostics_without_a_dead_code_section() {
    for (name, dead_code, duplication) in [
        ("combined-diag-all", true, true),
        ("combined-diag-no-dead-code", false, true),
        ("combined-diag-health-only", false, false),
    ] {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::write(
            root.join("package.json"),
            format!(
                r#"{{"name":"{name}","type":"module","main":"src/index.ts","overrides":{{"ws":"^8.21.0"}}}}"#
            ),
        )
        .expect("write package");
        std::fs::write(root.join("bun.lockb"), "").expect("write lockb");
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(
            root.join("src/index.ts"),
            "export const used = 1;\nconsole.log(used);\n",
        )
        .expect("write entry");

        let output = run_combined(&CombinedOptions {
            analysis: analysis_at(root),
            flags: CombinedFlags::ALL_DOMAINS
                .with_value(CombinedFlags::DEAD_CODE, dead_code)
                .with_value(CombinedFlags::DUPLICATION, duplication)
                .with(CombinedFlags::HEALTH),
            ..CombinedOptions::default()
        })
        .expect("combined output");
        assert_eq!(output.dead_code.is_some(), dead_code);

        let json = serialize_combined_programmatic_json(output).expect("combined json");
        let skips: Vec<&serde_json::Value> = json["workspace_diagnostics"]
            .as_array()
            .map_or_default(|diagnostics| {
                diagnostics
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic["kind"] == "bun-lockb-override-resolution-skipped"
                    })
                    .collect()
            });
        assert_eq!(
            skips.len(),
            1,
            "{name} carries the bun.lockb skip at the root: {}",
            json["workspace_diagnostics"]
        );
        assert_eq!(skips[0]["path"], "package.json");
    }
}

#[test]
fn derives_programmatic_health_execution_options_from_api_contracts() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let options = ComplexityOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(2),
            production_override: Some(true),
            explain: true,
            ..AnalysisOptions::default()
        },
        max_cyclomatic: Some(12),
        top: Some(5),
        flags: fallow_types::flag_set!(ComplexityFlags {
            COMPLEXITY_BREAKDOWN: true,
            COMPLEXITY: true,
            OWNERSHIP: true,
            SCORE: true,
        }),
        min_commits: Some(3),
        ..ComplexityOptions::default()
    };
    let resolved = resolve_programmatic_analysis_context(&options.analysis)
        .expect("programmatic context resolves");

    let execution = derive_programmatic_health_execution_options(&resolved, &options);

    assert_eq!(execution.root, canonical_root(root));
    assert!(matches!(execution.output, OutputFormat::Human));
    assert!(execution.flags.contains(HealthExecutionFlags::NO_CACHE));
    assert_eq!(execution.threads, 2);
    assert!(execution.flags.contains(HealthExecutionFlags::QUIET));
    assert!(
        execution
            .flags
            .contains(HealthExecutionFlags::COMPLEXITY_BREAKDOWN)
    );
    assert_eq!(execution.thresholds.max_cyclomatic, Some(12));
    assert_eq!(execution.top, Some(5));
    assert!(execution.flags.contains(HealthExecutionFlags::PRODUCTION));
    assert_eq!(execution.production_override, Some(true));
    assert!(execution.flags.contains(HealthExecutionFlags::COMPLEXITY));
    assert!(execution.flags.contains(HealthExecutionFlags::HOTSPOTS));
    assert!(execution.flags.contains(HealthExecutionFlags::OWNERSHIP));
    assert!(execution.flags.contains(HealthExecutionFlags::SCORE));
    assert_eq!(execution.min_commits, Some(3));
    assert!(execution.flags.contains(HealthExecutionFlags::EXPLAIN));
    assert!(
        execution
            .flags
            .contains(HealthExecutionFlags::ENFORCE_COVERAGE_GAP_GATE)
    );
    assert!(!execution.flags.contains(HealthExecutionFlags::PERFORMANCE));
    assert!(execution.runtime_coverage.is_none());
    assert!(execution.group_by.is_none());
}

#[test]
fn run_health_with_session_reuses_existing_discovery() {
    let project = tempfile::tempdir().expect("temp dir");
    let src = project.path().join("src");
    std::fs::create_dir(&src).expect("src dir");
    std::fs::write(
        src.join("index.ts"),
        "export function existing(value: boolean) { if (value) { return 1; } return 0; }\n",
    )
    .expect("source file");

    let options = ComplexityOptions {
        analysis: analysis_at(project.path()),
        max_cyclomatic: Some(1),
        flags: ComplexityFlags::COMPLEXITY,
        ..ComplexityOptions::default()
    };
    let resolved = resolve_programmatic_analysis_context(&options.analysis)
        .expect("programmatic context resolves");
    let session =
        crate::session::AnalysisSession::load(project.path(), None).expect("session loads");

    std::fs::write(
        src.join("late.ts"),
        "export function late(value: boolean) { if (value) { return 1; } return 0; }\n",
    )
    .expect("late source file");

    let output = resolved
        .install(|| run_health_with_session(&options, &resolved, &session, None))
        .expect("health succeeds");

    assert!(
        output
            .report
            .findings
            .iter()
            .any(|finding| finding.path.ends_with("src/index.ts"))
    );
    assert!(
        output
            .report
            .findings
            .iter()
            .all(|finding| !finding.path.ends_with("src/late.ts")),
        "session-backed health must not rediscover files added after session load"
    );
}

/// Standalone duplication must read the `duplication` entry of a per-analysis
/// `production` config, not the `deadCode` entry.
#[test]
fn run_duplication_follows_the_config_duplication_production_mode() {
    let sentinel = "export function copied(value: number) {\n  let result = value;\n  if (value > 0) result += 1;\n  if (value > 1) result += 2;\n  return result;\n}\n";
    for (dead_code, duplication) in [(true, false), (false, true)] {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"duplication-modes","type":"module","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(
            root.join(".fallowrc.json"),
            format!(
                r#"{{"duplication":{{"minTokens":10,"minLines":2,"ignoreDefaults":false,"tests":{{"ignore":false}}}},"production":{{"deadCode":{dead_code},"health":false,"duplication":{duplication}}}}}"#
            ),
        )
        .expect("write config");
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(root.join("src/index.ts"), "export const entry = true;\n")
            .expect("write entry");
        std::fs::write(root.join("src/copy-a.test.ts"), sentinel).expect("write copy a");
        std::fs::write(root.join("src/copy-b.test.ts"), sentinel).expect("write copy b");

        let output = run_duplication(&DuplicationOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            ..DuplicationOptions::default()
        })
        .expect("duplication output");

        assert_eq!(
            output.report().clone_groups.is_empty(),
            duplication,
            "deadCode={dead_code} duplication={duplication}: test-file clones must follow the duplication mode"
        );
    }
}

/// Combined analysis reads the per-section production modes from the config
/// file. A section may share the dead-code session only when its resolved
/// mode matches, so each section keeps the file scope of its own mode.
#[test]
fn combined_sections_follow_config_production_modes() {
    let sentinel = r"export function modeSentinel(value: number) {
  let result = value;
  if (value > 0) result += 1;
  if (value > 1) result += 2;
  if (value > 2) result += 3;
  if (value > 3) result += 4;
  return result;
}
";
    for mask in 0_u8..8 {
        let (dead_code, health, duplication) =
            (mask & 0b001 != 0, mask & 0b010 != 0, mask & 0b100 != 0);
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"combined-modes","type":"module","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(
            root.join(".fallowrc.json"),
            format!(
                r#"{{"duplication":{{"minTokens":10,"minLines":2,"ignoreDefaults":false,"tests":{{"ignore":false}}}},"health":{{"maxCyclomatic":2,"maxCognitive":2}},"production":{{"deadCode":{dead_code},"health":{health},"duplication":{duplication}}}}}"#
            ),
        )
        .expect("write config");
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(root.join("src/index.ts"), "export const entry = true;\n")
            .expect("write entry");
        std::fs::write(root.join("src/mode-sentinel.test.ts"), sentinel).expect("write sentinel");
        std::fs::write(root.join("src/mode-sentinel-copy.test.ts"), sentinel)
            .expect("write sentinel copy");

        let output = run_combined(&CombinedOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            flags: CombinedFlags::ALL_DOMAINS.with(CombinedFlags::INCLUDE_ENTRY_EXPORTS),
            health_options: ComplexityOptions {
                flags: ComplexityFlags::COMPLEXITY,
                ..ComplexityOptions::default()
            },
            ..CombinedOptions::default()
        })
        .unwrap_or_else(|error| panic!("combined mask {mask:03b} failed: {error}"));
        let json = serialize_combined_programmatic_json(output)
            .unwrap_or_else(|error| panic!("serialize mask {mask:03b}: {error}"));

        for (section, production) in [
            ("dead_code", dead_code),
            ("health", health),
            ("duplication", duplication),
        ] {
            let text = json[section].to_string();
            assert_eq!(
                text.contains("mode-sentinel.test.ts"),
                !production,
                "{section} scope mismatch for mask {mask:03b}: {text}"
            );
        }
    }
}

#[test]
fn run_health_with_session_reuses_styling_reference_surface() {
    let project = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"slidev-css"}"#,
    )
    .expect("package file");
    let stylesheet = project.path().join("style.css");
    std::fs::write(
        &stylesheet,
        ".cover-sub { color: red; }\n.really-dead-class{}\n",
    )
    .expect("style file");
    let slides = project.path().join("slides.md");
    std::fs::write(&slides, r#"<p class="cover-sub">Intro</p>"#).expect("slides file");

    let options = ComplexityOptions {
        analysis: analysis_at(project.path()),
        flags: ComplexityFlags::CSS.with(ComplexityFlags::CSS_DEEP),
        ..ComplexityOptions::default()
    };
    let resolved = resolve_programmatic_analysis_context(&options.analysis)
        .expect("programmatic context resolves");
    let session =
        crate::session::AnalysisSession::load(project.path(), None).expect("session loads");

    let first = resolved
        .install(|| run_health_with_session(&options, &resolved, &session, None))
        .expect("first health succeeds");
    assert_eq!(
        first
            .report
            .css_analytics
            .as_ref()
            .expect("css analytics")
            .unreferenced_css_classes
            .iter()
            .map(|item| item.class.as_str())
            .collect::<Vec<_>>(),
        vec!["really-dead-class"]
    );

    // `slides.md` is read for class references but is not a parsed source,
    // so its removal leaves the parsed modules as they are. A rebuilt
    // surface would report `cover-sub` as unreferenced. A changed stylesheet
    // is a parsed source, and the session parses it again, which also
    // rebuilds the styling surface, so this probe changes no stylesheet.
    std::fs::remove_file(slides).expect("remove slides after artifact cache");

    let second = resolved
        .install(|| run_health_with_session(&options, &resolved, &session, None))
        .expect("second health succeeds");
    assert_eq!(
        second
            .report
            .css_analytics
            .as_ref()
            .expect("css analytics")
            .unreferenced_css_classes
            .iter()
            .map(|item| item.class.as_str())
            .collect::<Vec<_>>(),
        vec!["really-dead-class"],
        "session-backed health should reuse the styling reference surface and CSS class inventory already built for the session"
    );
    assert!(
        second
            .report
            .css_analytics
            .as_ref()
            .expect("css analytics")
            .raw_style_values
            .iter()
            .any(|item| item.value == "red"),
        "session-backed health should reuse the parsed CSS walk already built for the session"
    );
}

#[test]
fn run_health_with_session_artifacts_accepts_retained_dead_code_analysis() {
    let project = tempfile::tempdir().expect("temp dir");
    let src = project.path().join("src");
    std::fs::create_dir(&src).expect("src dir");
    std::fs::write(
        src.join("index.ts"),
        "export function score(value: boolean) { if (value) { return 1; } return 0; }\n",
    )
    .expect("source file");

    let options = ComplexityOptions {
        analysis: analysis_at(project.path()),
        flags: ComplexityFlags::FILE_SCORES,
        ..ComplexityOptions::default()
    };
    let resolved = resolve_programmatic_analysis_context(&options.analysis)
        .expect("programmatic context resolves");
    let session =
        crate::session::AnalysisSession::load(project.path(), None).expect("session loads");
    let artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .expect("dead-code artifacts");
    assert!(artifacts.graph.is_some());

    let output = resolved
        .install(|| {
            run_health_with_session_artifacts(
                &options,
                &resolved,
                &session,
                None,
                HealthInputs {
                    dead_code: Some(artifacts),
                    duplication: None,
                    type_coupling: None,
                },
            )
        })
        .expect("health succeeds");

    assert!(!output.report.file_scores.is_empty());
}

#[test]
fn serialize_health_report_json_tags_meta_and_strips_paths() {
    let root = Path::new("/repo");
    let json = serialize_health_report_json(HealthJsonReportInput {
        gate_outcomes: None,
        request_outcomes: None,
        report: HealthReport::default(),
        root,
        elapsed: std::time::Duration::ZERO,
        explain: true,
        type_aware: None,
        grouped_by: None,
        groups: None,
        group_filter: None,
        workspace_diagnostics: vec![WorkspaceDiagnostic::new(
            Path::new("/repo"),
            PathBuf::from("/repo/package.json"),
            fallow_types::workspace::WorkspaceDiagnosticKind::UndeclaredWorkspace,
        )],
        next_steps: vec![NextStep {
            id: "inspect-health".to_string(),
            command: "fallow health --format json".to_string(),
            reason: "inspect health details".to_string(),
        }],
        telemetry_analysis_run_id: Some("run-api-health"),
    })
    .expect("health JSON serializes");

    assert_eq!(json["kind"], "health");
    assert_eq!(json["schema_version"], HEALTH_SCHEMA_VERSION);
    assert!(json["_meta"].is_object());
    assert_eq!(
        json["_meta"]["telemetry"]["analysis_run_id"],
        "run-api-health"
    );
    assert_eq!(json["workspace_diagnostics"][0]["path"], "package.json");
    assert_eq!(json["next_steps"][0]["id"], "inspect-health");
}

#[test]
fn programmatic_health_runner_serializes_api_owned_output() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path().to_path_buf();
    let json = health_json_with_runner(
        &ComplexityOptions {
            analysis: AnalysisOptions {
                explain: true,
                ..AnalysisOptions::default()
            },
            ..ComplexityOptions::default()
        },
        &FakeHealthRunner {
            root,
            telemetry_analysis_run_id: Some("run-123".to_string()),
        },
    )
    .expect("programmatic health should serialize");

    assert_eq!(json["kind"], "health");
    assert_eq!(json["workspace_diagnostics"][0]["path"], "package.json");
    assert_eq!(json["next_steps"][0]["id"], "impact-report");
    assert_eq!(
        json["_meta"]["telemetry"]["analysis_run_id"],
        serde_json::Value::from("run-123")
    );
}

#[test]
fn serialized_duplication_returns_duplication_envelope() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    let code = "export function repeated() {\n  return ['a', 'b', 'c'].join(',');\n}\n";
    std::fs::write(root.join("src/a.ts"), code).expect("file");
    std::fs::write(root.join("src/b.ts"), code).expect("file");

    let json = duplication_json(&DuplicationOptions {
        analysis: analysis_at(root),
        min_tokens: Some(1),
        min_lines: Some(1),
        ..DuplicationOptions::default()
    })
    .expect("duplication succeeds");

    assert_eq!(json["kind"], "duplication");
    assert!(json["findings"].is_array());
    assert!(json["stats"].is_object());
}

/// A monorepo whose `workspaces` glob matches a directory with no
/// `package.json` produces a `GlobMatchedNoPackageJson` workspace
/// diagnostic that the CLI surfaces on `workspace_diagnostics[]`, plus
/// unused exports + a clone that drive `next_steps[]`. The api / napi
/// surface must carry the same enrichment the CLI emits.
fn enriched_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    // `packages/empty` matches the glob but has no package.json -> diagnostic.
    std::fs::create_dir_all(root.join("packages/empty")).expect("empty pkg dir");
    std::fs::write(
        root.join("packages/empty/note.txt"),
        "no package.json here\n",
    )
    .expect("note");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-enriched","main":"src/index.ts","workspaces":["packages/*"]}"#,
    );
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("src/index.ts"),
        "import './a';\nimport './b';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .expect("entry");
    // Identical bodies so duplication detection (and the trace-clone next step)
    // has a clone to report, plus an unused export per file.
    let clone = "export function repeated() {\n  return ['x', 'y', 'z'].join(',');\n}\n";
    std::fs::write(root.join("src/a.ts"), clone).expect("a");
    std::fs::write(root.join("src/b.ts"), clone).expect("b");
    project
}

fn has_glob_no_package_json(diagnostics: &serde_json::Value) -> bool {
    diagnostics
        .as_array()
        .into_iter()
        .flatten()
        .any(|diag| diag["kind"] == "glob-matched-no-package-json")
}

/// Regression guard: the napi/api dead-code path must populate
/// `workspace_diagnostics` and `next_steps` exactly like the CLI's
/// `serialize_check_json` route does. The pre-fix code hardcoded both to
/// empty, silently dropping the enrichment for `fallow/types` embedders.
#[test]
fn serialized_dead_code_carries_workspace_diagnostics_and_next_steps() {
    let project = enriched_project();
    let root = project.path();

    let json = dead_code_json(&DeadCodeOptions {
        analysis: analysis_at(root),
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    // Findings exist, so the enrichment must be present (not the dropped
    // empties the crate-split regression produced).
    assert!(
        !json["findings"].as_array().expect("array").is_empty(),
        "fixture must produce unused exports to drive next_steps"
    );
    assert!(
        has_glob_no_package_json(&json["workspace_diagnostics"]),
        "workspace_diagnostics must carry the glob-no-package-json diagnostic, got {:?}",
        json["workspace_diagnostics"]
    );
    assert!(
        json["next_steps"]
            .as_array()
            .is_some_and(|steps| !steps.is_empty()),
        "next_steps must be populated for a run with findings, got {:?}",
        json["next_steps"]
    );
}

/// Companion regression guard for the duplication path: the napi/api duplication
/// JSON must carry `workspace_diagnostics`, `next_steps`, and (under
/// `explain`) the `_meta` block, matching the CLI's `build_duplication_json`
/// route. The pre-fix code hardcoded `meta: None` and both vecs empty.
#[test]
fn serialized_duplication_carries_meta_diagnostics_and_next_steps() {
    let project = enriched_project();
    let root = project.path();

    let json = duplication_json(&DuplicationOptions {
        analysis: AnalysisOptions {
            explain: true,
            ..analysis_at(root)
        },
        min_tokens: Some(1),
        min_lines: Some(1),
        ..DuplicationOptions::default()
    })
    .expect("duplication succeeds");

    assert!(
        !json["findings"].as_array().expect("array").is_empty(),
        "fixture must produce a clone to drive trace-clone next step"
    );
    assert!(
        json["_meta"].is_object(),
        "explain mode must emit the duplication _meta block, got {:?}",
        json["_meta"]
    );
    assert!(
        has_glob_no_package_json(&json["workspace_diagnostics"]),
        "workspace_diagnostics must carry the glob-no-package-json diagnostic, got {:?}",
        json["workspace_diagnostics"]
    );
    assert!(
        json["next_steps"]
            .as_array()
            .is_some_and(|steps| !steps.is_empty()),
        "next_steps must be populated for a run with clones, got {:?}",
        json["next_steps"]
    );
}

#[test]
fn run_duplication_returns_typed_output_before_json() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(root.join("src/a.ts"), "export const a = 1;\n").expect("file");

    let run = run_duplication(&DuplicationOptions {
        analysis: analysis_at(root),
        ..DuplicationOptions::default()
    })
    .expect("duplication succeeds");

    let _: &fallow_output::runtime_output::DuplicationOutput<EngineCloneMetadata> = &run.output;
    assert_eq!(
        run.output.schema_version.0,
        fallow_output::DUPLICATION_SCHEMA_VERSION
    );
    assert!(run.clone_groups().is_empty());
    assert!(run.clone_families().is_empty());
    assert!(run.groups().is_none());
    assert_eq!(run.report().stats.clone_groups, 0);
    assert_eq!(run.root, canonical_root(root));

    let json =
        serialize_duplication_programmatic_json(run).expect("typed duplication output serializes");
    assert_eq!(json["kind"], "duplication");
}

#[test]
fn run_feature_flags_returns_typed_output_before_json() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    write_json(
        root.join("package.json"),
        r#"{"name":"api-flags","main":"src/index.ts"}"#,
    );
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("src/index.ts"),
        "if (process.env.FEATURE_ALPHA) {\n  console.log('on');\n}\n",
    )
    .expect("source");

    let run = run_feature_flags(&FeatureFlagsOptions {
        analysis: AnalysisOptions {
            explain: true,
            ..analysis_at(root)
        },
        top: None,
        retirement: None,
    })
    .expect("feature flags succeeds");

    assert_eq!(
        run.output.schema_version.0,
        fallow_output::FEATURE_FLAGS_SCHEMA_VERSION
    );
    assert_eq!(run.output.total_flags, 1);
    assert_eq!(run.output.feature_flags[0].flag_name, "FEATURE_ALPHA");

    let json = serialize_feature_flags_programmatic_json(run)
        .expect("typed feature-flag output serializes");
    assert_eq!(json["kind"], "feature-flags");
    assert!(json["_meta"]["feature_flags"].is_object());
}

#[test]
fn serialized_feature_flags_returns_json_adapter_output() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    write_json(
        root.join("package.json"),
        r#"{"name":"api-flags-json","main":"src/index.ts"}"#,
    );
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("src/index.ts"),
        "if (process.env.FEATURE_ALPHA) {}\nif (process.env.FEATURE_BETA) {}\n",
    )
    .expect("source");

    let json = feature_flags_json(&FeatureFlagsOptions {
        analysis: analysis_at(root),
        top: Some(1),
        retirement: None,
    })
    .expect("feature flags succeeds");

    assert_eq!(json["kind"], "feature-flags");
    assert_eq!(json["feature_flags"].as_array().expect("flags").len(), 1);
}

#[test]
fn run_dead_code_returns_typed_output_before_json() {
    let project = dead_code_project();
    let root = project.path();

    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis_at(root),
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    let _: &fallow_output::runtime_output::DeadCodeOutput = &run.output;
    assert_eq!(run.output.schema_version.0, CHECK_SCHEMA_VERSION);
    assert_eq!(run.results().unused_exports.len(), 2);
    assert_eq!(run.root(), canonical_root(root));

    let json =
        serialize_dead_code_programmatic_json(run).expect("typed dead-code output serializes");
    assert_eq!(unused_export_names(&json), vec!["deadA", "deadB"]);
}

/// `src/dead.ts` is an unused file. `src/dead-user.ts`, also unused, imports
/// `deadUsed`, so the export analysis reports `deadUnused` and `deadUsed`.
fn cascade_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-cascade","main":"src/index.ts"}"#,
    );
    std::fs::write(root.join("src/index.ts"), "console.log(1);\n").expect("entry");
    std::fs::write(
        root.join("src/dead.ts"),
        "export const deadUsed = 1;\nexport const deadUnused = 2;\n",
    )
    .expect("dead");
    std::fs::write(
        root.join("src/dead-user.ts"),
        "import { deadUsed } from './dead';\nconsole.log(deadUsed);\n",
    )
    .expect("dead user");
    project
}

#[test]
fn run_dead_code_hides_cascade_findings_only_when_the_file_is_reported() {
    let project = cascade_project();
    let run = |selection: Selection<RuleSet>| {
        run_dead_code(&DeadCodeOptions {
            analysis: analysis_at(project.path()),
            selection,
            ..DeadCodeOptions::default()
        })
        .expect("dead-code succeeds")
    };

    let all = run(Selection::Default);
    assert!(all.results().unused_exports.is_empty());
    assert_eq!(all.results().cascade_hidden, 2);

    let exports_only = run(Selection::Only(Selector::UnusedExports.rules()));
    assert_eq!(exports_only.results().unused_exports.len(), 2);
    assert_eq!(exports_only.results().cascade_hidden, 0);
}

/// Without the hidden findings, a combined run reports fewer dead exports than
/// `health` for the same code (issue #7445).
#[test]
fn combined_health_counts_the_cascade_hidden_exports() {
    let project = cascade_project();
    let measure = |flags: CombinedFlags| {
        let output = run_combined(&CombinedOptions {
            analysis: analysis_at(project.path()),
            flags,
            ..CombinedOptions::default()
        })
        .expect("combined output");
        let json = serialize_combined_programmatic_json(output).expect("combined json");
        json["health"]["vital_signs"]["counts"]["dead_exports"].clone()
    };

    assert_eq!(measure(CombinedFlags::HEALTH), 2);
    assert_eq!(measure(CombinedFlags::ALL_DOMAINS), 2);
    assert_eq!(
        measure(CombinedFlags::ALL_DOMAINS.with(CombinedFlags::SHOW_CASCADE)),
        2
    );
}

fn assert_health_dead_code_counts_match_standalone(
    standalone_health: &serde_json::Value,
    combined: &serde_json::Value,
    case: &str,
) {
    let standalone_counts = &standalone_health["vital_signs"]["counts"];
    let combined_counts = &combined["health"]["vital_signs"]["counts"];
    for field in ["dead_files", "dead_exports"] {
        assert!(
            standalone_counts[field].is_u64(),
            "{case}: standalone health report misses vital_signs.counts.{field}"
        );
        assert!(
            combined_counts[field].is_u64(),
            "{case}: combined report misses health.vital_signs.counts.{field}"
        );
        assert_eq!(
            combined_counts[field], standalone_counts[field],
            "{case}: combined health vital_signs.counts.{field} must match standalone health"
        );
    }
}

/// Without retaining pre-filter results for health, a dead-code baseline
/// lowers the health metrics of a combined run (issue #7467).
#[test]
fn combined_health_metrics_ignore_dead_code_baseline() {
    let project = cascade_project();
    let root = project.path();
    let initial = run_dead_code(&DeadCodeOptions {
        analysis: analysis_at(root),
        ..DeadCodeOptions::default()
    })
    .expect("initial dead-code");
    let baseline = crate::baseline::BaselineData::from_results_with_identity(
        initial.results(),
        initial.root(),
        fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
    );
    let mut baseline_file = crate::baseline::BaselineFile::default();
    baseline_file.dead_code = Some(baseline);
    let baseline_path = root.join(".fallow-baseline.json");
    write_json(
        baseline_path,
        &serde_json::to_string_pretty(&baseline_file).expect("serialize baseline"),
    );
    write_json(
        root.join(".fallowrc.json"),
        r#"{"baselines":{"deadCode":".fallow-baseline.json"}}"#,
    );

    let standalone = serialize_health_programmatic_json(
        run_health(&ComplexityOptions {
            analysis: analysis_at(root),
            ..ComplexityOptions::default()
        })
        .expect("standalone health"),
    )
    .expect("standalone health json");
    assert_eq!(standalone["vital_signs"]["counts"]["dead_files"], 2);
    assert_eq!(standalone["vital_signs"]["counts"]["dead_exports"], 2);

    for (label, flags) in [
        ("baseline", CombinedFlags::ALL_DOMAINS),
        (
            "baseline+show-cascade",
            CombinedFlags::ALL_DOMAINS.with(CombinedFlags::SHOW_CASCADE),
        ),
    ] {
        let combined = serialize_combined_programmatic_json(
            run_combined(&CombinedOptions {
                analysis: analysis_at(root),
                flags,
                ..CombinedOptions::default()
            })
            .expect("combined output"),
        )
        .expect("combined json");
        assert_eq!(
            combined["dead_code"]["unused_files"]
                .as_array()
                .map_or(0, Vec::len),
            0,
            "{label}: baseline must still hide dead files from the dead-code report"
        );
        assert_health_dead_code_counts_match_standalone(&standalone, &combined, label);
    }
}

/// Without retaining pre-filter results for health, a per-file rule override
/// lowers the health metrics of a combined run (issue #7467).
#[test]
fn combined_health_metrics_ignore_rule_overrides() {
    let project = cascade_project();
    let root = project.path();
    write_json(
        root.join(".fallowrc.json"),
        r#"{"overrides":[{"files":["src/dead.ts"],"rules":{"unused-export":"off"}}]}"#,
    );

    let standalone = serialize_health_programmatic_json(
        run_health(&ComplexityOptions {
            analysis: analysis_at(root),
            ..ComplexityOptions::default()
        })
        .expect("standalone health"),
    )
    .expect("standalone health json");
    assert_eq!(standalone["vital_signs"]["counts"]["dead_files"], 2);
    assert_eq!(standalone["vital_signs"]["counts"]["dead_exports"], 2);

    for (label, flags) in [
        ("override", CombinedFlags::ALL_DOMAINS),
        (
            "override+show-cascade",
            CombinedFlags::ALL_DOMAINS.with(CombinedFlags::SHOW_CASCADE),
        ),
    ] {
        let combined = serialize_combined_programmatic_json(
            run_combined(&CombinedOptions {
                analysis: analysis_at(root),
                flags,
                ..CombinedOptions::default()
            })
            .expect("combined output"),
        )
        .expect("combined json");
        assert_eq!(
            combined["dead_code"]["unused_exports"]
                .as_array()
                .map_or(0, Vec::len),
            0,
            "{label}: override must still hide unused exports from the dead-code report"
        );
        assert_health_dead_code_counts_match_standalone(&standalone, &combined, label);
    }
}

struct RefiningExportHost {
    config: fallow_config::ResolvedConfig,
    drop_name: &'static str,
}

impl super::DeadCodeHost for RefiningExportHost {
    type Error = String;

    fn config(&self) -> &fallow_config::ResolvedConfig {
        &self.config
    }

    fn analysis_error(&self, error: &crate::EngineError) -> Self::Error {
        error.to_string()
    }

    fn needs_refinement(&self) -> bool {
        true
    }

    fn refine(
        &mut self,
        results: &mut fallow_types::results::AnalysisResults,
        _graph: Option<&crate::module_graph::RetainedModuleGraph>,
    ) -> Result<bool, Self::Error> {
        let before = results.unused_exports.len();
        results
            .unused_exports
            .retain(|item| item.export.export_name != self.drop_name);
        Ok(results.unused_exports.len() != before)
    }

    fn baseline(
        &mut self,
        _results: &mut fallow_types::results::AnalysisResults,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Type-aware refinement removes false-positive unused exports from the
/// retained health results so combined health `dead_exports` drops to match.
#[test]
fn combined_health_dead_exports_drop_after_type_aware_refinement() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("src dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"refine-health","main":"src/index.ts"}"#,
    );
    std::fs::write(
        src.join("index.ts"),
        "import { used } from './lib';\nconsole.log(used);\n",
    )
    .expect("index.ts");
    std::fs::write(
        src.join("lib.ts"),
        "export const used = 1;\nexport const refinedAway = 2;\nexport const stillUnused = 3;\n",
    )
    .expect("lib.ts");

    let options = ComplexityOptions {
        analysis: analysis_at(root),
        ..ComplexityOptions::default()
    };
    let resolved = resolve_programmatic_analysis_context(&options.analysis)
        .expect("programmatic context resolves");
    let session = crate::session::AnalysisSession::load(root, None).expect("session loads");
    let mut artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .expect("dead-code artifacts");
    assert_eq!(artifacts.results.unused_exports.len(), 2);

    let mut host = RefiningExportHost {
        config: session.config().clone(),
        drop_name: "refinedAway",
    };
    let selection = fallow_types::finding_filter_set::Selection::Default;
    let (_, evidence) = super::DeadCodePipeline {
        scope: crate::dead_code::DeadCodeScope {
            workspace_roots: None,
            changes: None,
            diff: None,
            files: None,
        },
        selection: &selection,
        architecture: crate::programmatic::ArchitectureSelection::All,
        finding_ids: None,
        strict: false,
        retain_for_health: true,
    }
    .run(super::SessionDeadCode::findings(&session), &mut host)
    .expect("dead-code pipeline succeeds");

    let health_results = evidence.health_results.expect("retained health results");
    assert_eq!(health_results.unused_exports.len(), 1);
    assert_eq!(
        health_results.unused_exports[0].export.export_name,
        "stillUnused"
    );
    artifacts.results = health_results;

    let health = serialize_health_programmatic_json(
        resolved
            .install(|| {
                run_health_with_session_artifacts(
                    &options,
                    &resolved,
                    &session,
                    None,
                    HealthInputs {
                        dead_code: Some(artifacts),
                        duplication: None,
                        type_coupling: None,
                    },
                )
            })
            .expect("health succeeds"),
    )
    .expect("health json");
    assert_eq!(health["vital_signs"]["counts"]["dead_exports"], 1);
}

struct WorkspaceScopeRecordingHost {
    config: fallow_config::ResolvedConfig,
    selected_paths: Vec<PathBuf>,
    refine_paths: Vec<PathBuf>,
    baseline_paths: Vec<PathBuf>,
}

impl WorkspaceScopeRecordingHost {
    fn movable_paths(results: &fallow_types::results::AnalysisResults) -> Vec<PathBuf> {
        results
            .unused_exports
            .iter()
            .map(|item| item.export.path.clone())
            .chain(
                results
                    .unused_types
                    .iter()
                    .map(|item| item.export.path.clone()),
            )
            .collect()
    }
}

impl super::DeadCodeHost for WorkspaceScopeRecordingHost {
    type Error = String;

    fn config(&self) -> &fallow_config::ResolvedConfig {
        &self.config
    }

    fn analysis_error(&self, error: &crate::EngineError) -> Self::Error {
        error.to_string()
    }

    fn selected(&mut self, results: &fallow_types::results::AnalysisResults) {
        self.selected_paths = Self::movable_paths(results);
    }

    fn needs_refinement(&self) -> bool {
        true
    }

    fn refine(
        &mut self,
        results: &mut fallow_types::results::AnalysisResults,
        _graph: Option<&crate::module_graph::RetainedModuleGraph>,
    ) -> Result<bool, Self::Error> {
        self.refine_paths = Self::movable_paths(results);
        Ok(true)
    }

    fn baseline(
        &mut self,
        results: &mut fallow_types::results::AnalysisResults,
    ) -> Result<(), Self::Error> {
        self.baseline_paths = Self::movable_paths(results);
        Ok(())
    }
}

/// Workspace scoping strips outside-workspace movable findings before
/// `selected`, `refine`, and `baseline` run, while keeping their keys in
/// `other_workspace_moves`.
#[test]
fn dead_code_pipeline_strips_outside_workspace_moves_before_refine_and_baseline() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    write_json(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    );
    write_json(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-export":"error","unused-type":"error"}}"#,
    );
    for name in ["a", "b"] {
        let pkg = root.join("packages").join(name);
        std::fs::create_dir_all(pkg.join("src")).expect("pkg src dir");
        write_json(
            pkg.join("package.json"),
            &format!(r#"{{"name":"@org/{name}","main":"src/index.ts","private":true}}"#),
        );
        std::fs::write(
            pkg.join("src/index.ts"),
            "import { used } from './lib';\nconsole.log(used);\n",
        )
        .expect("index.ts");
        std::fs::write(
            pkg.join("src/lib.ts"),
            "export const used = 1;\nexport const shared = 2;\nexport type SharedType = string;\n",
        )
        .expect("lib.ts");
    }

    let session = crate::session::AnalysisSession::load(root, None).expect("session loads");
    let pkg_a_root = session.root().join("packages/a");
    let workspace_scope = crate::workspace_scope::WorkspaceScope::from(vec![pkg_a_root.clone()]);
    let changed_files: rustc_hash::FxHashSet<PathBuf> = [
        session.root().join("packages/a/src/lib.ts"),
        session.root().join("packages/b/src/lib.ts"),
    ]
    .into_iter()
    .collect();
    let change_scope = crate::change_scope::ChangeScope::resolve(
        crate::change_scope::ChangeScopeRequest {
            owner: crate::change_scope::ChangeScopeOwner::CallerKeepingUnusedCode,
            global_ref: true,
            files: Some(&changed_files),
            cache: None,
            no_package_baselines: true,
        },
        session.config(),
        session.workspaces(),
    )
    .expect("change scope resolves");

    let mut host = WorkspaceScopeRecordingHost {
        config: session.config().clone(),
        selected_paths: Vec::new(),
        refine_paths: Vec::new(),
        baseline_paths: Vec::new(),
    };
    let selection = fallow_types::finding_filter_set::Selection::Default;
    let (artifacts, evidence) = super::DeadCodePipeline {
        scope: crate::dead_code::DeadCodeScope {
            workspace_roots: Some(&workspace_scope),
            changes: Some(&change_scope),
            diff: None,
            files: None,
        },
        selection: &selection,
        architecture: crate::programmatic::ArchitectureSelection::All,
        finding_ids: None,
        strict: false,
        retain_for_health: false,
    }
    .run(super::SessionDeadCode::findings(&session), &mut host)
    .expect("dead-code pipeline succeeds");

    for (stage, paths) in [
        ("selected", &host.selected_paths),
        ("refine", &host.refine_paths),
        ("baseline", &host.baseline_paths),
    ] {
        assert_eq!(paths.len(), 2, "{stage} must keep workspace a findings");
        assert!(
            paths.iter().all(|path| path.starts_with(&pkg_a_root)),
            "{stage} leaked outside-workspace paths: {paths:?}"
        );
    }

    let final_paths = WorkspaceScopeRecordingHost::movable_paths(&artifacts.results);
    assert_eq!(final_paths.len(), 2);
    assert!(
        final_paths.iter().all(|path| path.starts_with(&pkg_a_root)),
        "final results leaked outside-workspace paths: {final_paths:?}"
    );

    let outside_moves = evidence
        .unscoped_keys
        .expect("workspace move evidence")
        .other_workspace_moves;
    assert!(
        outside_moves.contains("unused-export:packages/b/src/lib.ts:shared"),
        "missing outside unused-export move key: {outside_moves:?}"
    );
    assert!(
        outside_moves.contains("unused-type:packages/b/src/lib.ts:SharedType"),
        "missing outside unused-type move key: {outside_moves:?}"
    );

    // Base capture (`capture: Some`) and diff filtering must also retain
    // outside-workspace move keys while keeping `selected`, `refine`, and
    // `baseline` strictly scoped to the selected workspace.
    let diff = fallow_output::DiffIndex::from_unified_diff(
        "diff --git a/packages/a/src/lib.ts b/packages/a/src/lib.ts\n\
         --- a/packages/a/src/lib.ts\n\
         +++ b/packages/a/src/lib.ts\n\
         @@ -1,2 +1,3 @@\n\
         \x20export const used = 1;\n\
         +export const shared = 2;\n\
         \x20export type SharedType = string;\n",
    );
    let mut base_host = WorkspaceScopeRecordingHost {
        config: session.config().clone(),
        selected_paths: Vec::new(),
        refine_paths: Vec::new(),
        baseline_paths: Vec::new(),
    };
    let (base_artifacts, base_evidence) = super::DeadCodePipeline {
        scope: crate::dead_code::DeadCodeScope {
            workspace_roots: Some(&workspace_scope),
            changes: Some(&change_scope),
            diff: Some((&diff, session.root())),
            files: None,
        },
        selection: &selection,
        architecture: crate::programmatic::ArchitectureSelection::All,
        finding_ids: None,
        strict: false,
        retain_for_health: false,
    }
    .run_session(
        super::SessionDeadCode::findings(&session),
        &mut base_host,
        super::dead_code::ResultFamily::All,
        Some(crate::programmatic::ArchitectureSelection::All),
    )
    .expect("base capture dead-code pipeline succeeds");

    for (stage, paths) in [
        ("capture selected", &base_host.selected_paths),
        ("capture refine", &base_host.refine_paths),
        ("capture baseline", &base_host.baseline_paths),
    ] {
        assert_eq!(
            paths.len(),
            1,
            "{stage} must keep only diff-added workspace a finding"
        );
        assert!(
            paths.iter().all(|path| path.starts_with(&pkg_a_root)),
            "{stage} leaked outside-workspace paths: {paths:?}"
        );
    }
    let base_final_paths = WorkspaceScopeRecordingHost::movable_paths(&base_artifacts.results);
    assert_eq!(base_final_paths.len(), 1);
    assert!(
        base_final_paths
            .iter()
            .all(|path| path.starts_with(&pkg_a_root)),
        "capture final results leaked outside-workspace paths: {base_final_paths:?}"
    );
    let base_outside_moves = base_evidence
        .unscoped_keys
        .expect("capture workspace move evidence")
        .other_workspace_moves;
    assert!(
        base_outside_moves.contains("unused-export:packages/b/src/lib.ts:shared"),
        "capture missing outside unused-export move key: {base_outside_moves:?}"
    );
    assert!(
        base_outside_moves.contains("unused-type:packages/b/src/lib.ts:SharedType"),
        "capture missing outside unused-type move key: {base_outside_moves:?}"
    );
}

#[test]
fn run_dead_code_honors_graph_preserving_finding_exclusions() {
    let project = finding_exclusion_project(&["src/hidden.ts"]);
    let root = project.path();

    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis_at(root),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");
    let unused_paths: Vec<&Path> = run
        .results()
        .unused_files
        .iter()
        .map(|finding| finding.file.path.as_path())
        .collect();

    assert!(
        unused_paths
            .iter()
            .any(|path| path.ends_with("src/visible.ts")),
        "control finding must remain visible: {unused_paths:?}"
    );
    assert!(
        unused_paths
            .iter()
            .all(|path| !path.ends_with("src/hidden.ts")),
        "programmatic API leaked an ignored source-owned finding: {unused_paths:?}"
    );
}

/// The programmatic route reads the rules after its filters started a
/// detector, like the CLI. A static entry would be false in the flag run.
#[test]
fn programmatic_dead_code_reports_ineffective_overrides_like_the_cli() {
    let project = finding_exclusion_project(&["src/hidden.ts"]);
    let root = project.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"overrides":[{"files":["src/**"],"rules":{
            "private-type-leak":"error","unused-dependency":"off"}}]}"#,
    )
    .expect("write config");
    let entries = |selection: Selection<RuleSet>| -> Vec<(String, String)> {
        let json = dead_code_json(&DeadCodeOptions {
            analysis: analysis_at(root),
            selection,
            ..DeadCodeOptions::default()
        })
        .expect("dead-code succeeds");
        json["workspace_diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["kind"] == "override-rule-ineffective")
            .map(|entry| {
                (
                    entry["rule"].as_str().unwrap_or_default().to_owned(),
                    entry["reason"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    };

    assert_eq!(
        entries(Selection::Default),
        vec![
            ("unused-dependency".to_owned(), "project-level".to_owned()),
            ("private-type-leak".to_owned(), "base-rule-off".to_owned()),
        ]
    );
    assert!(
        entries(Selection::Only(Selector::PrivateTypeLeaks.rules())).is_empty(),
        "the filter starts the detector and removes the dependency row"
    );
}

#[test]
fn programmatic_dead_code_reports_unmatched_config_patterns_like_the_cli() {
    let project = finding_exclusion_project(&["src/hidden.ts", "src/hiden.ts"]);
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"finding-exclusion-api","type":"module","main":"src/index.ts",
            "dependencies":{"@acme/lib":"1.0.0"}}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignoreFindings":["src/hidden.ts","src/hiden.ts"],
            "ignoreDependencies":["@acme/*","@acm/*"]}"#,
    )
    .expect("write config");
    let unmatched = |selection: Selection<RuleSet>| -> Vec<(String, String)> {
        let json = dead_code_json(&DeadCodeOptions {
            analysis: analysis_at(root),
            selection,
            ..DeadCodeOptions::default()
        })
        .expect("dead-code succeeds");
        json["workspace_diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| {
                entry["kind"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("ignore-"))
            })
            .map(|entry| {
                (
                    entry["kind"].as_str().unwrap_or_default().to_owned(),
                    entry["pattern"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    };

    assert_eq!(
        unmatched(Selection::Default),
        vec![
            (
                "ignore-findings-pattern-unmatched".to_owned(),
                "src/hiden.ts".to_owned()
            ),
            (
                "ignore-dependencies-glob-unmatched".to_owned(),
                "@acm/*".to_owned()
            ),
        ]
    );
    assert_eq!(
        unmatched(Selection::Only(Selector::UnusedFiles.rules())),
        vec![(
            "ignore-findings-pattern-unmatched".to_owned(),
            "src/hiden.ts".to_owned()
        )],
        "a run without dependency findings omits the dependency glob"
    );

    let combined = run_combined(&CombinedOptions {
        analysis: analysis_at(root),
        flags: CombinedFlags::ALL_DOMAINS
            .without(CombinedFlags::DUPLICATION)
            .without(CombinedFlags::HEALTH),
        ..CombinedOptions::default()
    })
    .expect("combined output");
    let combined = serialize_combined_programmatic_json(combined).expect("combined json");
    let combined_unmatched: Vec<(String, String)> = combined["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let kind = entry["kind"].as_str()?;
            kind.starts_with("ignore-").then(|| {
                (
                    kind.to_owned(),
                    entry["pattern"].as_str().unwrap_or_default().to_owned(),
                )
            })
        })
        .collect();
    assert_eq!(
        combined_unmatched,
        unmatched(Selection::Default),
        "the combined route reports the same entries as dead-code: {}",
        combined["workspace_diagnostics"]
    );
}

#[test]
fn run_dead_code_honors_negated_only_finding_exclusions() {
    let project = finding_exclusion_project(&["!src/visible.ts"]);
    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis_at(project.path()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");
    let unused_paths: Vec<&Path> = run
        .results()
        .unused_files
        .iter()
        .map(|finding| finding.file.path.as_path())
        .collect();

    assert!(
        unused_paths
            .iter()
            .any(|path| path.ends_with("src/visible.ts")),
        "negated exception must remain reportable: {unused_paths:?}"
    );
    assert!(
        unused_paths
            .iter()
            .all(|path| !path.ends_with("src/hidden.ts")),
        "negated-only patterns must hide paths outside the exception: {unused_paths:?}"
    );
}

#[test]
fn run_dead_code_family_helpers_return_typed_filtered_output() {
    let project = dead_code_project();
    let root = project.path();
    let options = DeadCodeOptions {
        analysis: analysis_at(root),
        ..DeadCodeOptions::default()
    };

    let circular = run_circular_dependencies(&options).expect("circular helper");
    let boundary = run_boundary_violations(&options).expect("boundary helper");

    let _: &fallow_output::runtime_output::CircularDependenciesOutput = &circular.output;
    let _: &fallow_output::runtime_output::BoundaryViolationsOutput = &boundary.output;
    assert!(circular.results().unused_exports.is_empty());
    assert!(boundary.results().unused_exports.is_empty());
    assert!(circular.circular_dependencies().is_empty());
    assert!(boundary.boundary_violations().is_empty());
    assert!(boundary.boundary_coverage_violations().is_empty());
    assert!(boundary.boundary_call_violations().is_empty());
    assert_eq!(circular.output.total_findings, 0);
    assert_eq!(boundary.output.total_findings, 0);
}

#[test]
fn serialized_dead_code_explain_includes_output_owned_meta() {
    let project = dead_code_project();
    let root = project.path();

    let json = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            explain: true,
            ..analysis_at(root)
        },
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    assert_eq!(json["kind"], "dead-code");
    assert_eq!(
        json["_meta"]["docs"].as_str(),
        Some(fallow_output::CHECK_DOCS)
    );
    assert!(json["_meta"]["rules"]["unused-export"].is_object());
}

#[test]
fn serialized_dead_code_marks_duplicate_export_config_action_fixable() {
    let project = duplicate_export_project();
    let root = project.path();

    let json = dead_code_json(&DeadCodeOptions {
        analysis: analysis_at(root),
        selection: Selection::Only(Selector::DuplicateExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    let action = &json["findings"][0]["actions"][0];
    assert_eq!(action["type"], "add-to-config");
    assert_eq!(action["auto_fixable"], true);
}

#[test]
fn serialized_combined_marks_duplicate_export_config_action_fixable() {
    let project = duplicate_export_project();
    let root = project.path();

    let output = run_combined(&CombinedOptions {
        analysis: analysis_at(root),
        flags: CombinedFlags::ALL_DOMAINS
            .without(CombinedFlags::DUPLICATION)
            .without(CombinedFlags::HEALTH),
        ..CombinedOptions::default()
    })
    .expect("combined succeeds");
    let json = serialize_combined_programmatic_json(output).expect("combined json");

    let action = &json["dead_code"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|row| row["rule"] == "duplicate-export")
        .expect("duplicate export")["actions"][0];
    assert_eq!(action["type"], "add-to-config");
    assert_eq!(action["auto_fixable"], true);
}

#[test]
fn serialized_dead_code_keeps_duplicate_export_config_action_blocked_in_subpackage() {
    let workspace = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        workspace.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\n",
    )
    .expect("workspace");
    let root = workspace.path().join("packages/app");
    duplicate_export_project_at(&root);

    let json = dead_code_json(&DeadCodeOptions {
        analysis: analysis_at(&root),
        selection: Selection::Only(Selector::DuplicateExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    let action = &json["findings"][0]["actions"][0];
    assert_eq!(action["type"], "add-to-config");
    assert_eq!(action["auto_fixable"], false);
}

#[test]
fn serialized_dead_code_file_filter_scopes_source_findings() {
    let project = dead_code_project();
    let root = project.path();

    let json = dead_code_json(&DeadCodeOptions {
        analysis: analysis_at(root),
        selection: Selection::Only(Selector::UnusedExports.rules()),
        files: vec![PathBuf::from("src/a.ts")],
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    assert_eq!(unused_export_names(&json), vec!["deadA"]);
}

#[test]
fn serialized_dead_code_diff_file_filters_source_findings() {
    let project = dead_code_project();
    let root = project.path();
    std::fs::write(
        root.join("a.diff"),
        "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -0,0 +1 @@\n+export const deadA = 1;\n",
    )
    .expect("diff");

    let json = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            diff_file: Some(PathBuf::from("a.diff")),
            ..analysis_at(root)
        },
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    assert_eq!(unused_export_names(&json), vec!["deadA"]);
}

/// A diff inherited from `FALLOW_DIFF_FILE` that cannot be read stands down
/// like the CLI: the call succeeds at full scope and the envelope says why,
/// with the CLI's label, reason token and sentence (issue #2799).
#[test]
fn an_unreadable_ambient_diff_stands_down_with_the_cli_outcome() {
    let project = dead_code_project();
    let root = project.path();
    // The context resolves the root to its canonical spelling, and the label
    // names the root-joined path, as the CLI label does.
    let missing = canonical_root(root).join("missing.diff");

    let json = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            ambient_diff_file: Some(PathBuf::from("missing.diff")),
            ..analysis_at(root)
        },
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("an inherited bad diff must not fail the call");

    let label = format!("$FALLOW_DIFF_FILE {}", missing.display());
    let expected =
        crate::diff_source::read_diff_file(&missing, &label).expect_err("the file is missing");
    let entry = &json["request_outcomes"]["diff-filter"];
    assert_eq!(entry["status"], "not-applied", "{entry}");
    assert_eq!(entry["affects"], "scope", "{entry}");
    assert_eq!(entry["reason"], "unreadable", "{entry}");
    assert_eq!(entry["requested"], label.as_str(), "{entry}");
    assert_eq!(entry["message"], expected.message(), "{entry}");
    assert!(entry.get("scope_size").is_none(), "{entry}");
    assert_eq!(
        unused_export_names(&json),
        vec!["deadA", "deadB"],
        "a diff that stood down narrows nothing"
    );
}

/// An ambient diff over a file that exceeds the cap stands down with the
/// `oversize` token, the second case the issue names.
#[test]
fn an_oversize_ambient_diff_stands_down_as_oversize() {
    let project = dead_code_project();
    let root = project.path();
    let file = std::fs::File::create(root.join("huge.diff")).expect("create");
    file.set_len(fallow_output::MAX_DIFF_BYTES + 1)
        .expect("grow past the cap");

    let json = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            ambient_diff_file: Some(root.join("huge.diff")),
            ..analysis_at(root)
        },
        ..DeadCodeOptions::default()
    })
    .expect("an inherited oversize diff must not fail the call");
    let entry = &json["request_outcomes"]["diff-filter"];
    assert_eq!(entry["status"], "not-applied", "{entry}");
    assert_eq!(entry["reason"], "oversize", "{entry}");
}

/// A readable ambient diff applies, is placed like the CLI places it, and
/// states the added lines it left in scope.
#[test]
fn a_readable_ambient_diff_applies_and_states_its_scope() {
    let project = dead_code_project();
    let root = project.path();
    std::fs::write(
        root.join("a.diff"),
        "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -0,0 +1 @@\n+export const deadA = 1;\n",
    )
    .expect("diff");

    let json = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            ambient_diff_file: Some(PathBuf::from("a.diff")),
            ..analysis_at(root)
        },
        selection: Selection::Only(Selector::UnusedExports.rules()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");

    let entry = &json["request_outcomes"]["diff-filter"];
    assert_eq!(entry["status"], "applied", "{entry}");
    assert_eq!(entry["scope_size"], 1, "{entry}");
    assert!(entry.get("reason").is_none(), "{entry}");
    assert_eq!(unused_export_names(&json), vec!["deadA"]);
}

/// The caller's own `diff_file` keeps the hard error: a caller can fix its
/// own argument, and an error is the direct way to tell it.
#[test]
fn an_explicit_bad_diff_file_still_fails_the_call() {
    let project = dead_code_project();
    let root = project.path();
    let err = dead_code_json(&DeadCodeOptions {
        analysis: AnalysisOptions {
            diff_file: Some(PathBuf::from("missing.diff")),
            ambient_diff_file: Some(PathBuf::from("also-missing.diff")),
            ..analysis_at(root)
        },
        ..DeadCodeOptions::default()
    })
    .expect_err("an explicit bad diff is the caller's mistake");
    assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_DIFF_FILE"));
}

/// The object reaches every typed envelope that carries it: the combined root,
/// health and duplication.
#[test]
fn every_typed_envelope_publishes_the_ambient_diff_outcome() {
    let project = dead_code_project();
    let root = project.path();
    let analysis = || AnalysisOptions {
        ambient_diff_file: Some(PathBuf::from("missing.diff")),
        ..analysis_at(root)
    };

    let combined = serialize_combined_programmatic_json(
        run_combined(&CombinedOptions {
            analysis: analysis(),
            ..CombinedOptions::default()
        })
        .expect("combined succeeds"),
    )
    .expect("combined JSON");
    let health = health_json_with_runner(
        &ComplexityOptions {
            analysis: analysis(),
            ..ComplexityOptions::default()
        },
        &EngineHealthRunner,
    )
    .expect("health succeeds");
    let duplication = duplication_json(&DuplicationOptions {
        analysis: analysis(),
        ..DuplicationOptions::default()
    })
    .expect("duplication succeeds");

    for (name, json) in [
        ("combined", combined),
        ("health", health),
        ("duplication", duplication),
    ] {
        assert_eq!(
            json["request_outcomes"]["diff-filter"]["reason"], "unreadable",
            "`{name}` must publish the outcome: {}",
            json["request_outcomes"]
        );
    }
}

#[test]
fn serialized_circular_dependencies_keeps_dead_code_envelope_but_filters_other_findings() {
    let project = dead_code_project();
    let root = project.path();

    let json = circular_dependencies_json(&DeadCodeOptions {
        analysis: analysis_at(root),
        ..DeadCodeOptions::default()
    })
    .expect("circular helper succeeds");

    assert_eq!(json["kind"], "dead-code");
    assert_eq!(json["total_findings"], 0);
    assert!(json.get("circular_dependencies").is_none());
    assert!(
        !json["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|row| row["rule"] == "unused-export")
    );
}

#[test]
fn serialized_boundary_violations_keeps_only_boundary_family() {
    let project = dead_code_project();
    let root = project.path();

    let json = boundary_violations_json(&DeadCodeOptions {
        analysis: analysis_at(root),
        ..DeadCodeOptions::default()
    })
    .expect("boundary helper succeeds");

    assert_eq!(json["kind"], "dead-code");
    assert_eq!(json["total_findings"], 0);
    assert!(json.get("boundary_violations").is_none());
    assert!(
        !json["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|row| row["rule"] == "unused-export")
    );
}

#[test]
fn diff_file_filters_clone_groups() {
    let root = PathBuf::from("/repo");
    let mut report = DuplicationReport {
        clone_groups: vec![
            group(vec![
                instance("/repo/src/a.ts", 1, 3),
                instance("/repo/src/b.ts", 1, 3),
            ]),
            group(vec![
                instance("/repo/src/c.ts", 10, 12),
                instance("/repo/src/d.ts", 1, 3),
            ]),
        ],
        stats: DuplicationStats {
            total_files: 4,
            total_lines: 100,
            total_tokens: 100,
            clone_groups: 2,
            clone_instances: 4,
            ..DuplicationStats::default()
        },
        ..DuplicationReport::default()
    };
    let diff = DiffIndex::from_unified_diff(
        "diff --git a/src/a.ts b/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n+added\n context\n",
    );

    crate::diff_scope::filter_duplication_by_diff(&mut report, &diff, &root);

    assert_eq!(report.clone_groups.len(), 1);
    assert_eq!(
        report.clone_groups[0].instances[0].file,
        root.join("src/a.ts")
    );
}

#[test]
fn workspace_scope_keeps_a_clone_group_whole_when_one_instance_is_in_scope() {
    let root = PathBuf::from("/repo");
    let mut report = DuplicationReport {
        clone_groups: vec![
            group(vec![
                instance("/repo/packages/app/a.ts", 1, 3),
                instance("/repo/packages/shared/b.ts", 1, 3),
            ]),
            group(vec![
                instance("/repo/packages/docs/c.ts", 1, 3),
                instance("/repo/packages/docs/d.ts", 1, 3),
            ]),
        ],
        stats: DuplicationStats {
            total_files: 4,
            total_lines: 100,
            total_tokens: 100,
            clone_groups: 2,
            clone_instances: 4,
            ..DuplicationStats::default()
        },
        ..DuplicationReport::default()
    };

    crate::duplication::filter_to_workspaces(
        &mut report,
        &vec![root.join("packages/app")].into(),
        &root,
    );

    assert_eq!(report.clone_groups.len(), 1);
    let files = report.clone_groups[0]
        .instances
        .iter()
        .map(|instance| instance.file.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        files,
        vec![
            root.join("packages/app/a.ts"),
            root.join("packages/shared/b.ts")
        ],
        "the instance in packages/shared stays: a group is in scope when one \
         of its instances is"
    );
}

fn instance(path: &str, start_line: usize, end_line: usize) -> CloneInstance {
    CloneInstance {
        is_symlink: false,
        file: PathBuf::from(path),
        start_line,
        end_line,
        start_col: 0,
        end_col: 0,
        fragment: String::new(),
        added: None,
        token_end: None,
    }
}

fn group(instances: Vec<CloneInstance>) -> fallow_types::duplication::CloneGroup {
    fallow_types::duplication::CloneGroup {
        instances,
        token_count: 10,
        line_count: 3,
        similarity: None,
        ..Default::default()
    }
}

pub(super) fn dead_code_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-dead-code","main":"src/index.ts"}"#,
    );
    std::fs::write(
        root.join("src/index.ts"),
        "import './a';\nimport './b';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .expect("entry");
    std::fs::write(root.join("src/a.ts"), "export const deadA = 1;\n").expect("a");
    std::fs::write(root.join("src/b.ts"), "export const deadB = 1;\n").expect("b");
    project
}

fn duplicate_export_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    duplicate_export_project_at(project.path());
    project
}

fn duplicate_export_project_at(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-duplicate-export","main":"src/index.ts"}"#,
    );
    std::fs::write(root.join("src/index.ts"), "import './a';\nimport './b';\n").expect("entry");
    std::fs::write(root.join("src/a.ts"), "export const Button = 1;\n").expect("a");
    std::fs::write(root.join("src/b.ts"), "export const Button = 2;\n").expect("b");
}

fn unused_export_names(json: &serde_json::Value) -> Vec<&str> {
    json["findings"]
        .as_array()
        .expect("unused exports array")
        .iter()
        .filter(|row| row["rule"] == "unused-export")
        .map(|row| &row["details"])
        .map(|item| {
            item["name"]
                .as_str()
                .or_else(|| item["export_name"].as_str())
                .expect("unused export name")
        })
        .collect()
}

fn write_json(path: PathBuf, json: &str) {
    std::fs::write(path, json).expect("json file");
}

/// Project with one unused export under `src/ui` and one under `src/lib`,
/// optionally scoping `unused-export` off for `src/ui/**`.
fn rule_override_project(with_override: bool) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir_all(root.join("src/ui")).expect("ui dir");
    std::fs::create_dir_all(root.join("src/lib")).expect("lib dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-rule-overrides","main":"src/index.ts"}"#,
    );
    std::fs::write(
        root.join("src/index.ts"),
        "import './ui/kit';\nimport './lib/util';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .expect("entry");
    std::fs::write(root.join("src/ui/kit.ts"), "export const uiDead = 1;\n").expect("kit");
    std::fs::write(root.join("src/lib/util.ts"), "export const libDead = 1;\n").expect("util");

    let mut config = serde_json::json!({ "rules": { "unused-export": "warn" } });
    if with_override {
        config["overrides"] = serde_json::json!([{
            "files": ["src/ui/**"],
            "rules": { "unused-export": "off" }
        }]);
    }
    write_json(
        root.join(".fallowrc.json"),
        &serde_json::to_string(&config).expect("serialize config"),
    );
    project
}

fn unused_export_paths(run: &DeadCodeProgrammaticOutput) -> Vec<PathBuf> {
    run.results()
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.clone())
        .collect()
}

#[test]
fn run_dead_code_honors_per_path_rule_overrides() {
    let project = rule_override_project(true);

    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis_at(project.path()),
        ..DeadCodeOptions::default()
    })
    .expect("dead-code succeeds");
    let paths = unused_export_paths(&run);

    assert!(
        paths.iter().any(|path| path.ends_with("lib/util.ts")),
        "the control finding outside the override must stay reported: {paths:?}"
    );
    assert!(
        paths.iter().all(|path| !path.ends_with("ui/kit.ts")),
        "a path whose override turns the rule off must not be reported: {paths:?}"
    );
}

/// The decision surface judges the base revision by the head configuration,
/// as the CLI's base worktree pass does, so the severity pass must take the
/// configuration it is handed over the one the base session loaded from disk.
#[test]
fn decision_analysis_resolves_severity_against_the_given_config() {
    let project = rule_override_project(true);
    let analysis = analysis_at(project.path());
    let resolved = resolve_programmatic_analysis_context(&analysis).expect("context resolves");

    let own = super::decision_surface::run_decision_analysis(&resolved, &analysis, None, None)
        .expect("analysis with the session's own config");
    let own_paths: Vec<PathBuf> = own
        .results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.clone())
        .collect();
    assert!(
        own_paths.iter().all(|path| !path.ends_with("ui/kit.ts")),
        "the session's own override turns the rule off for ui/: {own_paths:?}"
    );

    let mut head_config = own.config;
    head_config.overrides.clear();
    let judged = super::decision_surface::run_decision_analysis(
        &resolved,
        &analysis,
        None,
        Some(&head_config),
    )
    .expect("analysis judged by another config");
    let judged_paths: Vec<PathBuf> = judged
        .results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.clone())
        .collect();
    assert!(
        judged_paths.iter().any(|path| path.ends_with("ui/kit.ts")),
        "the configuration handed in must win over the session's own: {judged_paths:?}"
    );
}

#[path = "selector_tests.rs"]
mod selectors;
