//! Differential tests comparing the streaming wire JSON writers against the
//! `serde_json::Value` oracle on the same inputs (compact, pretty, and lean).

use std::path::Path;
use std::time::Duration;

use fallow_types::duplication::{
    CloneFamily, CloneGroup, CloneInstance, CloneLocation, DuplicationReport, DuplicationStats,
    RangeMarkerFinding,
};
use fallow_types::envelope::{BaselineMatch, RegressionResult, RegressionStatus};
use fallow_types::output_dead_code::{
    ConfidenceReason, EffectiveSeverity, FindingConfidence, PropDrillingChainFinding,
    ReachabilityCaveat, TestImporters, UnusedExportFinding, UnusedFileFinding,
};
use fallow_types::results::{
    AnalysisResults, PropDrillHop, PropDrillingChain, StaleSuppression, SuppressionOrigin,
    UnusedExport, UnusedFile,
};
use fallow_types::suppress::{RangeMarkerProblem, RangeMarkerProblemKind};

use crate::baseline_staleness::{BaselineScopeReasons, BaselineStalenessAdvisory};
use crate::combined_output::{
    CombinedCheckJsonSection, CombinedJsonOutputInput, combined_render_model,
};
use crate::duplication_output::{DuplicationReportPayload, TestMetadata};
use crate::json_output::{CheckJsonExtraOutputs, CheckJsonOutputInput, check_render_model};
use crate::wire_stream::{write_check_wire_json, write_combined_wire_json};
use crate::{
    BaselineStaleness, CheckEnvelope, ComplexityViolation, ExceededThreshold, FindingSeverity,
    HealthFinding, HealthReport, StylingFinding, StylingFindingSeverity,
};

fn sample_staleness() -> BaselineStaleness {
    BaselineStaleness {
        baseline_entries: 5,
        matched_entries: 3,
        stale_entries: 2,
        tightenable_entries: None,
        current_findings: 4,
        remaining_findings: None,
        change_scoped: false,
        stale: false,
        warning: BaselineStalenessAdvisory::None,
        gate_trips: false,
        moved_entries: 0,
        unrecognised_format: false,
        saved_by: None,
        format: None,
        scope_reasons: BaselineScopeReasons::empty(),
        source: None,
    }
}

fn sample_results_with_f1_tail(root: &Path) -> AnalysisResults {
    let mut export = UnusedExportFinding::with_actions(UnusedExport {
        path: root.join("src/lib.ts"),
        export_name: "onlyTests".to_owned(),
        is_type_only: false,
        line: 2,
        col: 13,
        span_start: 20,
        is_re_export: false,
        deprecated: false,
        deprecated_reason: None,
    });
    // Three tail fields after `actions`: reproduces F1 when `Map::remove` swap-removes.
    export.effective_severity = Some(EffectiveSeverity::Error);
    export.reachability_caveats = vec![ReachabilityCaveat::IncompleteFileAnalysis];
    export.test_importers = Some(TestImporters {
        files: vec![root.join("src/lib.test.ts")],
        remaining: 0,
    });

    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: root.join("src/orphan.ts"),
        }));
    let mut low = UnusedFileFinding::with_actions(UnusedFile {
        path: root.join("fixtures/__generated__/client.ts"),
    });
    low.confidence_reasons = vec![
        ConfidenceReason::GeneratedFile,
        ConfidenceReason::OffGraphConsumerDir,
    ];
    low.confidence = FindingConfidence::from_reasons(&low.confidence_reasons);
    results.unused_files.push(low);
    results.unused_exports.push(export);
    results.stale_suppressions.push(StaleSuppression {
        path: root.join("src/lib.ts"),
        line: 1,
        col: 0,
        origin: SuppressionOrigin::JsdocTag {
            export_name: "a".to_owned(),
            reason: None,
        },
        missing_reason: true,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        finding_id: None,
        effective_severity: Some(EffectiveSeverity::Warn),
        actions: Vec::new(),
    });
    let mut drilling = PropDrillingChainFinding::with_actions(PropDrillingChain {
        prop: "theme".to_owned(),
        hops: vec![
            PropDrillHop {
                file: root.join("src/App.tsx"),
                component: "App".to_owned(),
                line: 5,
            },
            PropDrillHop {
                file: root.join("src/Page.tsx"),
                component: "Page".to_owned(),
                line: 8,
            },
        ],
        depth: 2,
    });
    drilling.effective_severity = Some(EffectiveSeverity::Warn);
    results.prop_drilling_chains.push(drilling);
    results
}

fn sample_duplication_report(root: &Path) -> DuplicationReport {
    let group = CloneGroup {
        handle: None,
        instances: vec![
            CloneInstance {
                file: root.join("src/a.ts"),
                start_line: 1,
                end_line: 10,
                start_col: 0,
                end_col: 1,
                fragment: "const x = 1;".to_owned(),
                is_symlink: false,
                added: None,
                token_end: None,
            },
            CloneInstance {
                file: root.join("src/b.ts"),
                start_line: 1,
                end_line: 10,
                start_col: 0,
                end_col: 1,
                fragment: "const x = 1;".to_owned(),
                is_symlink: false,
                added: None,
                token_end: None,
            },
        ],
        token_count: 50,
        line_count: 10,
        similarity: None,
        drifted: false,
        drift_score: None,
        location: CloneLocation::Source,
        effective_severity: Some(EffectiveSeverity::Warn),
    };
    DuplicationReport {
        clone_groups: vec![group.clone()],
        near_clone_groups: Vec::new(),
        clone_families: vec![CloneFamily {
            files: vec![root.join("src/a.ts"), root.join("src/b.ts")],
            groups: vec![group],
            total_duplicated_lines: 10,
            total_duplicated_tokens: 50,
            suggestions: Vec::new(),
        }],
        mirrored_directories: Vec::new(),
        test_harness_profile: None,
        range_marker_problems: vec![RangeMarkerFinding {
            introduced: None,
            path: root.join("src/a.ts"),
            problem: RangeMarkerProblem {
                line: 2,
                kind: RangeMarkerProblemKind::UnclosedStart,
                token: None,
            },
            effective_severity: Some(EffectiveSeverity::Warn),
        }],
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 2,
            files_with_clones: 2,
            total_lines: 40,
            duplicated_lines: 20,
            total_tokens: 100,
            duplicated_tokens: 100,
            clone_groups: 1,
            clone_families: 1,
            clone_instances: 2,
            duplication_percentage: 50.0,
            near_candidates_skipped: 0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
        },
    }
}

fn sample_health_report(root: &Path) -> HealthReport {
    let mut health = HealthReport {
        findings: vec![HealthFinding::new(
            ComplexityViolation {
                path: root.join("src/lib.ts"),
                name: "compute".to_owned(),
                line: 2,
                col: 0,
                cyclomatic: 22,
                standard_cyclomatic: None,
                cognitive: 18,
                line_count: 40,
                param_count: 2,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: ExceededThreshold::Both,
                effective_severity: Some(EffectiveSeverity::Error),
                severity: FindingSeverity::High,
                crap: None,
                mutation: None,
                coverage_pct: None,
                coverage_tier: None,
                coverage_source: None,
                inherited_from: None,
                component_rollup: None,
                contributions: Vec::new(),
                effective_thresholds: None,
                threshold_source: None,
                override_comment_line: None,
                max_file_lines: None,
            },
            Vec::new(),
            None,
        )],
        styling_findings: vec![StylingFinding {
            code: "css-token-drift".to_owned(),
            sub_kind: "tailwind-arbitrary-value".to_owned(),
            path: "src/app.css".to_owned(),
            line: 3,
            value: "w-[13px]".to_owned(),
            effective_severity: StylingFindingSeverity::Warn,
            blast_radius: None,
            confidence: None,
            agent_disposition: None,
            nearest_token: None,
            fix_hint: None,
            actions: Vec::new(),
            internal: crate::StylingFindingInternal::default(),
        }],
        ..HealthReport::default()
    };
    health.summary.baseline_staleness = Some(sample_staleness());
    health
}

fn render_check_value_oracle(input: CheckJsonOutputInput<'_>, pretty: bool, lean: bool) -> String {
    let mut doc = check_render_model(input).expect("value oracle");
    if lean {
        crate::lean_pass::apply_lean_profile(&mut doc, None);
    }
    let doc = crate::wire::into_report(doc);
    if pretty {
        serde_json::to_string_pretty(&doc).expect("pretty json")
    } else {
        serde_json::to_string(&doc).expect("compact json")
    }
}

fn render_combined_value_oracle(
    input: CombinedJsonOutputInput<'_, TestMetadata>,
    duplication_baseline: Option<&BaselineStaleness>,
    pretty: bool,
) -> String {
    let mut doc = combined_render_model(input).expect("combined value oracle");
    if let Some(section) = doc.get_mut("duplication") {
        let _ = crate::wire::insert_baseline_staleness(section, duplication_baseline);
    }
    let doc = crate::wire::into_report(doc);
    if pretty {
        serde_json::to_string_pretty(&doc).expect("pretty json")
    } else {
        serde_json::to_string(&doc).expect("compact json")
    }
}

fn assert_compact_pretty_same_order(compact: &str, pretty: &str) {
    let parsed_pretty: serde_json::Value = serde_json::from_str(pretty).expect("valid pretty json");
    let recompacted = serde_json::to_string(&parsed_pretty).expect("recompact");
    assert_eq!(
        recompacted, compact,
        "pretty and compact outputs must have identical key order"
    );
}

#[test]
fn f1_stream_check_matches_value_oracle_with_production_tail_fields() {
    let root = Path::new("/project");
    let results = sample_results_with_f1_tail(root);
    let mut compact_out = String::new();
    let mut pretty_out = String::new();
    for (pretty, lean) in [(false, false), (true, false), (false, true)] {
        let make_input = || CheckJsonOutputInput {
            envelope: CheckEnvelope::DeadCode,
            results: &results,
            root,
            elapsed: Duration::from_millis(12),
            config_fixable: true,
            meta: Some(crate::check_meta()),
            extras: CheckJsonExtraOutputs::default(),
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: Some("run-123"),
        };
        let expected = render_check_value_oracle(make_input(), pretty, lean);
        let mut actual = Vec::new();
        write_check_wire_json(&mut actual, make_input(), pretty, lean).expect("stream check");
        let actual = String::from_utf8(actual).expect("utf8");
        assert_eq!(
            actual, expected,
            "check stream vs value mismatch (pretty={pretty}, lean={lean})"
        );
        if !lean {
            if pretty {
                pretty_out = actual;
            } else {
                compact_out = actual;
            }
        }
    }
    assert_compact_pretty_same_order(&compact_out, &pretty_out);
}

/// A zero count for a rule of the other command reads as a check that passed.
#[test]
fn each_check_report_counts_only_its_own_rules() {
    let root = Path::new("/project");
    let results = AnalysisResults::default();
    for envelope in [CheckEnvelope::DeadCode, CheckEnvelope::Architecture] {
        let make_input = || CheckJsonOutputInput {
            envelope,
            results: &results,
            root,
            elapsed: Duration::ZERO,
            config_fixable: false,
            meta: None,
            extras: CheckJsonExtraOutputs::default(),
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
        };
        let mut streamed = Vec::new();
        write_check_wire_json(&mut streamed, make_input(), false, false).expect("stream check");
        let streamed: serde_json::Value = serde_json::from_slice(&streamed).expect("valid JSON");
        let value = render_check_value_oracle(make_input(), false, false);
        let value: serde_json::Value = serde_json::from_str(&value).expect("valid JSON");
        assert_eq!(streamed, value, "{envelope:?}");

        let architecture = envelope == CheckEnvelope::Architecture;
        let summary = streamed["summary"].as_object().expect("summary");
        for key in crate::ARCHITECTURE_RESULT_KEYS {
            assert_eq!(
                summary.contains_key(*key),
                architecture,
                "{envelope:?} {key}"
            );
        }
        assert_eq!(summary.contains_key("unused_files"), !architecture);
        assert_eq!(summary["total_findings"], 0);
    }
}

#[test]
fn f1_stream_check_abstain_and_baseline_match_value_oracle() {
    let root = Path::new("/project");
    let mut results = sample_results_with_f1_tail(root);
    results.unused_load_data_keys_global_abstain = true;
    let extras = CheckJsonExtraOutputs {
        production: true,
        baseline: Some(BaselineMatch {
            matched: 3,
            entries: 5,
        }),
        baseline_staleness: Some(sample_staleness()),
        ..CheckJsonExtraOutputs::default()
    };
    let mut compact_out = String::new();
    let mut pretty_out = String::new();
    for pretty in [false, true] {
        let make_input = || CheckJsonOutputInput {
            envelope: CheckEnvelope::DeadCode,
            results: &results,
            root,
            elapsed: Duration::from_millis(12),
            config_fixable: false,
            meta: None,
            extras: extras.clone(),
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
        };
        let expected = render_check_value_oracle(make_input(), pretty, false);
        let mut actual = Vec::new();
        write_check_wire_json(&mut actual, make_input(), pretty, false).expect("stream check");
        let actual = String::from_utf8(actual).expect("utf8");
        assert_eq!(actual, expected, "check abstain mismatch (pretty={pretty})");
        if pretty {
            pretty_out = actual;
        } else {
            compact_out = actual;
        }
    }
    assert_compact_pretty_same_order(&compact_out, &pretty_out);
}

#[test]
fn f2_stream_combined_matches_value_oracle_with_duplication_baseline() {
    let root = Path::new("/project");
    let mut results = sample_results_with_f1_tail(root);
    let dup_report = sample_duplication_report(root);
    let dup_payload = DuplicationReportPayload::<TestMetadata>::from_report(&dup_report);
    let dup_baseline = sample_staleness();
    // The health report repeats the chain of the dead-code results. The second
    // chain is only in the health report.
    results.prop_drilling_chains[0].finding_id = Some("dc1:shared".to_owned());
    let shared = results.prop_drilling_chains[0].clone();
    let mut health_only = shared.clone();
    health_only.finding_id = Some("dc1:health-only".to_owned());
    let mut health = sample_health_report(root);
    health.prop_drilling_chains = vec![shared, health_only];

    let mut compact_out = String::new();
    let mut pretty_out = String::new();
    for pretty in [false, true] {
        let make_input = |with_payload: bool| CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            grouped_by: None,
            gate_outcomes: None,
            request_outcomes: None,
            check: Some(CombinedCheckJsonSection {
                results: &results,
                root,
                elapsed: Duration::from_millis(5),
                config_fixable: true,
                extras: CheckJsonExtraOutputs::default(),
            }),
            duplication: with_payload.then_some(&dup_payload),
            health: Some(&health),
            health_grouping: None,
            root,
            elapsed: Duration::from_millis(15),
            explain: true,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: Some("run-456"),
            skipped: Vec::new(),
        };
        let expected = render_combined_value_oracle(make_input(true), Some(&dup_baseline), pretty);
        let mut actual = Vec::new();
        write_combined_wire_json(
            &mut actual,
            make_input(false),
            Some(&dup_report),
            Some(&dup_baseline),
            pretty,
        )
        .expect("stream combined");
        let actual = String::from_utf8(actual).expect("utf8");
        assert_eq!(
            actual, expected,
            "combined duplication baseline mismatch (pretty={pretty})"
        );
        if pretty {
            pretty_out = actual;
        } else {
            compact_out = actual;
        }
    }
    assert_compact_pretty_same_order(&compact_out, &pretty_out);

    let report: serde_json::Value = serde_json::from_str(&compact_out).expect("json");
    let chains = |section: &str| -> Vec<&str> {
        report[section]["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .filter(|row| row["rule"] == "prop-drilling")
            .filter_map(|row| row["finding_id"].as_str())
            .collect()
    };
    assert_eq!(chains("dead_code"), ["dc1:shared"]);
    assert_eq!(chains("health"), ["dc1:health-only"]);
    assert_eq!(report["health"]["summary"]["by_rule"]["prop-drilling"], 1);
    assert_eq!(report["summary"]["by_rule"]["prop-drilling"], 2);
}

#[test]
fn f3_stream_combined_matches_value_oracle_with_baseline_regression_and_abstain() {
    let root = Path::new("/project");
    for abstain in [false, true] {
        let mut results = sample_results_with_f1_tail(root);
        results.unused_load_data_keys_global_abstain = abstain;
        let extras = CheckJsonExtraOutputs {
            production: true,
            baseline: Some(BaselineMatch {
                matched: 3,
                entries: 5,
            }),
            baseline_staleness: Some(sample_staleness()),
            regression: Some(RegressionResult {
                status: RegressionStatus::Exceeded,
                baseline_total: Some(10),
                current_total: Some(12),
                delta: Some(2),
                tolerance: Some(0.0),
                tolerance_kind: None,
                exceeded: true,
                reason: None,
            }),
            ..CheckJsonExtraOutputs::default()
        };

        for pretty in [false, true] {
            let make_input = || CombinedJsonOutputInput::<TestMetadata> {
                package_baselines: Vec::new(),
                grouped_by: None,
                gate_outcomes: None,
                request_outcomes: None,
                check: Some(CombinedCheckJsonSection {
                    results: &results,
                    root,
                    elapsed: Duration::from_millis(5),
                    config_fixable: false,
                    extras: extras.clone(),
                }),
                duplication: None,
                health: None,
                health_grouping: None,
                root,
                elapsed: Duration::from_millis(10),
                explain: false,
                type_aware: None,
                health_type_aware: None,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                telemetry_analysis_run_id: None,
                skipped: Vec::new(),
            };
            let expected = render_combined_value_oracle(make_input(), None, pretty);
            let mut actual = Vec::new();
            write_combined_wire_json(&mut actual, make_input(), None, None, pretty)
                .expect("stream combined");
            let actual = String::from_utf8(actual).expect("utf8");
            assert_eq!(
                actual, expected,
                "combined dead_code section order mismatch (abstain={abstain}, pretty={pretty})"
            );
        }
    }
}

/// The streaming writer and the render model omit the same section. The section
/// that stays holds the baseline and regression data of the shared analysis.
#[test]
fn stream_combined_omits_the_section_that_skipped_names() {
    use crate::{SkipReasonName, SkippedAnalysis, SkippedAnalysisName};
    let root = Path::new("/project");
    for (name, present, absent) in [
        (SkippedAnalysisName::DeadCode, "architecture", "dead_code"),
        (
            SkippedAnalysisName::Architecture,
            "dead_code",
            "architecture",
        ),
    ] {
        let mut results = sample_results_with_f1_tail(root);
        if name == SkippedAnalysisName::Architecture {
            results.exclude_architecture();
        } else {
            results = AnalysisResults::default();
        }
        let extras = CheckJsonExtraOutputs {
            production: true,
            baseline: Some(BaselineMatch {
                matched: 3,
                entries: 5,
            }),
            baseline_staleness: Some(sample_staleness()),
            ..CheckJsonExtraOutputs::default()
        };
        for explain in [false, true] {
            let make_input = || CombinedJsonOutputInput::<TestMetadata> {
                package_baselines: Vec::new(),
                grouped_by: None,
                gate_outcomes: None,
                request_outcomes: None,
                check: Some(CombinedCheckJsonSection {
                    results: &results,
                    root,
                    elapsed: Duration::from_millis(5),
                    config_fixable: false,
                    extras: extras.clone(),
                }),
                duplication: None,
                health: None,
                health_grouping: None,
                root,
                elapsed: Duration::from_millis(10),
                explain,
                type_aware: None,
                health_type_aware: None,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                telemetry_analysis_run_id: None,
                skipped: vec![SkippedAnalysis {
                    analysis: name,
                    reason: SkipReasonName::NotRequested,
                    config_key: None,
                }],
            };
            let expected = render_combined_value_oracle(make_input(), None, false);
            let mut actual = Vec::new();
            write_combined_wire_json(&mut actual, make_input(), None, None, false)
                .expect("stream combined");
            let actual = String::from_utf8(actual).expect("utf8");
            assert_eq!(actual, expected, "{absent} (explain={explain})");
            let report: serde_json::Value = serde_json::from_str(&actual).expect("json");
            assert!(report.get(absent).is_none(), "{report}");
            assert_eq!(report[present]["baseline"]["matched"], 3, "{report}");
            assert!(report["baseline_staleness"][present].is_object());
            assert_eq!(report["_meta"].get(present).is_some(), explain, "{report}");
            assert!(report["_meta"].get(absent).is_none(), "{report}");
        }
    }
}

/// Takes a number of bytes and then fails, as a pipe with a closed reader.
struct ClosingPipe {
    left: usize,
}

impl std::io::Write for ClosingPipe {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        let taken = data.len().min(self.left);
        self.left -= taken;
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `--sarif-file` reports a write failure or a serialization failure by the
/// class of this error.
#[test]
fn a_closed_sink_is_an_io_error_in_each_writer() {
    let root = Path::new("/project");
    let mut results = sample_results_with_f1_tail(root);
    let file = results.unused_files[0].clone();
    results.unused_files.resize(600, file);
    let check = || CheckJsonOutputInput {
        envelope: CheckEnvelope::DeadCode,
        results: &results,
        root,
        elapsed: Duration::ZERO,
        config_fixable: false,
        meta: None,
        extras: CheckJsonExtraOutputs::default(),
        workspace_diagnostics: Vec::new(),
        next_steps: Vec::new(),
        telemetry_analysis_run_id: None,
    };
    let combined = || CombinedJsonOutputInput::<TestMetadata> {
        package_baselines: Vec::new(),
        grouped_by: None,
        gate_outcomes: None,
        request_outcomes: None,
        check: Some(CombinedCheckJsonSection {
            results: &results,
            root,
            elapsed: Duration::ZERO,
            config_fixable: false,
            extras: CheckJsonExtraOutputs::default(),
        }),
        duplication: None,
        health: None,
        health_grouping: None,
        root,
        elapsed: Duration::ZERO,
        explain: false,
        type_aware: None,
        health_type_aware: None,
        workspace_diagnostics: Vec::new(),
        next_steps: Vec::new(),
        telemetry_analysis_run_id: None,
        skipped: Vec::new(),
    };
    let document = vec!["finding"; 16_000];

    type Report<'a> = &'a dyn Fn(&mut dyn std::io::Write, bool) -> serde_json::Result<()>;
    let reports: [(&str, Report<'_>); 4] = [
        ("check", &|out, pretty| {
            write_check_wire_json(out, check(), pretty, false)
        }),
        ("lean check", &|out, pretty| {
            write_check_wire_json(out, check(), pretty, true)
        }),
        ("combined", &|out, pretty| {
            write_combined_wire_json(out, combined(), None, None, pretty)
        }),
        ("document", &|out, pretty| {
            crate::write_json(out, &document, pretty)
        }),
    ];
    for (name, report) in reports {
        for pretty in [false, true] {
            let mut complete = Vec::new();
            report(&mut complete, pretty).expect("write to memory");
            for left in [0, complete.len() / 2, complete.len() - 1] {
                let error = report(&mut ClosingPipe { left }, pretty)
                    .expect_err("the sink closes before the end");
                assert!(
                    error.is_io(),
                    "{name}, pretty={pretty}, left={left}: {error}"
                );
            }
        }
    }
}

#[test]
fn stream_combined_matches_value_oracle_with_grouped_by_and_health_grouping() {
    let root = Path::new("/repo");
    let results = sample_results_with_f1_tail(root);
    let health = sample_health_report(root);
    let health_grouping = crate::HealthGrouping {
        mode: "directory",
        groups: Vec::new(),
        filter: Some(vec!["src/*".to_owned()]),
        unmatched_filters: Vec::new(),
    };

    for pretty in [false, true] {
        let make_input = || CombinedJsonOutputInput::<TestMetadata> {
            package_baselines: Vec::new(),
            grouped_by: Some(crate::GroupByMode::Directory),
            gate_outcomes: None,
            request_outcomes: None,
            check: Some(CombinedCheckJsonSection {
                results: &results,
                root,
                elapsed: Duration::from_millis(5),
                config_fixable: false,
                extras: CheckJsonExtraOutputs::default(),
            }),
            duplication: None,
            health: Some(&health),
            health_grouping: Some(&health_grouping),
            root,
            elapsed: Duration::from_millis(12),
            explain: false,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            skipped: Vec::new(),
        };
        let expected = render_combined_value_oracle(make_input(), None, pretty);
        let mut actual = Vec::new();
        write_combined_wire_json(&mut actual, make_input(), None, None, pretty)
            .expect("stream grouped combined");
        let actual = String::from_utf8(actual).expect("utf8");
        assert_eq!(
            actual, expected,
            "grouped combined stream mismatch (pretty={pretty})"
        );
    }
}
