//! The unified v4 scope of the health findings gates (#6730, porting #6712).
//!
//! Section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`,
//! `--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`,
//! `--type-coupling`), `--top`, and `--format` (including `--format badge`)
//! select output only. They never scope the gate:
//!
//! - The default `health-findings` gate judges every blocking finding after the
//!   baseline in every run, regardless of displayed sections, `--top`, or
//!   output format (unless `--min-severity` replaces it). `--min-score` adds
//!   `health-min-score` without disabling `health-findings`.
//! - `--report-only` is the single advisory opt-out across every section and
//!   format, preserving verdicts with `enforced: false`.
//! - `--only-rules` / `--skip-rules` and written-`off` rules control which
//!   findings enter the gate, and `--fail-on-findings` / `--ci` promote
//!   configured `warn` rules (including `untested-file` / `untested-export`)
//!   while never enabling a rule that is `off`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{CommandOutput, parse_analysis, parse_json, run_fallow_raw};
use serde_json::Value;
use std::fmt::Write as _;
use tempfile::TempDir;

fn project(config: Option<&str>, files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"gate-scope-fx","version":"1.0.0","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    if let Some(config) = config {
        std::fs::write(root.join(".fallowrc.json"), config).expect("config");
    }
    for (name, source) in files {
        std::fs::write(root.join("src").join(name), source).expect("source file");
    }
    dir
}

/// A switch with 30 cases: above the cyclomatic and CRAP thresholds, far
/// below the cognitive threshold.
fn flat_function() -> String {
    let mut body = String::from("export function flat(k: number): number {\n  switch (k) {\n");
    for case in 0..30 {
        let _ = writeln!(body, "    case {case}: return {};", case * 2);
    }
    body.push_str("    default: return -1;\n  }\n}\n");
    body
}

/// Cognitive complexity 23 with cyclomatic complexity 8: above the cognitive
/// threshold only, in the `high` severity band.
const NESTED_FUNCTION: &str = "export function nested(a: number, b: number): number {\n  let r = 0;\n  if (a > 1) { for (let i = 0; i < a; i++) { if (b > i) { while (r < 10) { if (r % 2) { if (a > b) { r += 2; } else { r += 1; } } else { r += 3; } } } } }\n  return r;\n}\n";

const INDEX: &str = "import { flat, nested } from './lib';\nconsole.log(flat(1), nested(1, 2));\n";

/// `flat` sorts first and only warns (on both cyclomatic and CRAP). `nested`
/// sorts second and blocks (on cognitive, `high` severity band).
fn warn_first_project() -> TempDir {
    project(
        Some(
            r#"{"rules":{"high-cyclomatic-complexity":"warn","high-cognitive-complexity":"error","high-crap-score":"warn"}}"#,
        ),
        &[
            ("lib.ts", &format!("{}\n{NESTED_FUNCTION}", flat_function())),
            ("index.ts", INDEX),
        ],
    )
}

fn health(dir: &TempDir, args: &[&str]) -> CommandOutput {
    let root = dir.path().to_str().expect("temp path is UTF-8");
    let mut full = vec!["health", "--root", root, "--quiet"];
    full.extend_from_slice(args);
    run_fallow_raw(&full)
}

fn health_json(dir: &TempDir, args: &[&str]) -> (CommandOutput, Value) {
    let mut full = vec!["--format", "json"];
    full.extend_from_slice(args);
    let output = health(dir, &full);
    let envelope = parse_analysis(&output);
    (output, envelope)
}

/// Section flags that omit the complexity listing.
const VIEWS: [&[&str]; 12] = [
    &["--score"],
    &["--trend"],
    &["--file-scores"],
    &["--hotspots"],
    &["--hotspots", "--ownership"],
    &["--targets"],
    &["--effort", "low"],
    &["--coverage-gaps"],
    &["--shallow-directories"],
    &["--type-aware", "--type-coupling"],
    &["--score", "--css"],
    &["--score", "--hotspots", "--targets"],
];

/// Every section selection and every output format produces the same exit code
/// and the same `gate_outcomes["health-findings"]` verdict and `observed` count.
#[test]
fn sections_and_formats_share_the_same_verdict_and_observed_count() {
    let dir = warn_first_project();
    let (_, baseline_env) = health_json(&dir, &[]);
    let expected_gate = baseline_env["gate_outcomes"]["health-findings"].clone();
    assert_eq!(expected_gate["status"], "fail");
    assert_eq!(expected_gate["enforced"], true);
    assert_eq!(expected_gate["observed"], 1.0);

    let all_sections: Vec<&[&str]> = std::iter::once(&[][..])
        .chain([
            &["--complexity"][..],
            &["--css"][..],
            &["--score", "--complexity"][..],
        ])
        .chain(VIEWS)
        .collect();

    for section in &all_sections {
        for format in [
            "json",
            "human",
            "badge",
            "sarif",
            "compact",
            "markdown",
            "codeclimate",
        ] {
            let mut args = vec!["--format", format];
            args.extend_from_slice(section);
            let output = health(&dir, &args);
            assert_eq!(
                output.code, 1,
                "section={section:?} format={format}: {}",
                output.stderr
            );
            if format == "json" {
                let envelope = parse_analysis(&output);
                assert_eq!(
                    envelope["gate_outcomes"]["health-findings"], expected_gate,
                    "section={section:?} gate_outcomes diverged"
                );
            } else if format == "badge" {
                assert!(output.stdout.contains("<svg"), "{section:?}: a badge");
                assert!(
                    output.stderr.contains("health-findings")
                        && output.stderr.contains("fallow health --complexity"),
                    "badge stderr should name gate and how to list: {}",
                    output.stderr
                );
            }
        }
    }
}

#[test]
fn a_gate_flag_judges_the_findings_that_the_run_does_not_list() {
    let dir = warn_first_project();
    for view in VIEWS {
        for (flags, gate, observed) in [
            (&["--min-severity", "high"][..], "health-min-severity", 1.0),
            (
                &["--min-score", "0", "--min-severity", "high"],
                "health-min-severity",
                1.0,
            ),
            // `--fail-on-findings` raises all warn rules (`flat` cyclomatic +
            // CRAP and `nested` CRAP) alongside `nested` cognitive: 4 rows.
            (&["--fail-on-findings"], "health-findings", 4.0),
            (&["--ci"], "health-findings", 4.0),
        ] {
            let args = [view, flags].concat();
            let (output, envelope) = health_json(&dir, &args);
            assert!(
                envelope["findings"].as_array().is_none_or(Vec::is_empty),
                "{args:?} lists no finding"
            );
            let entry = &envelope["gate_outcomes"][gate];
            assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
            assert_eq!(entry["enforced"], true, "{args:?}: {entry}");
            assert_eq!(entry["observed"], observed, "{args:?}: {entry}");
            assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
        }
    }
}

#[test]
fn a_view_without_a_gate_flag_enforces_the_default_findings_gate() {
    let dir = warn_first_project();
    for view in VIEWS {
        let (output, envelope) = health_json(&dir, view);
        assert!(
            envelope["findings"].as_array().is_none_or(Vec::is_empty),
            "{view:?} lists no finding"
        );
        let entry = &envelope["gate_outcomes"]["health-findings"];
        assert_eq!(entry["status"], "fail", "{view:?}: {entry}");
        assert_eq!(entry["enforced"], true, "{view:?}: {entry}");
        assert_eq!(entry["observed"], 1.0, "{view:?}: {entry}");
        assert_eq!(output.code, 1, "{view:?}: {}", output.stderr);
    }

    for args in [&[][..], &["--complexity"], &["--score", "--complexity"]] {
        let (output, envelope) = health_json(&dir, args);
        let entry = &envelope["gate_outcomes"]["health-findings"];
        assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
        assert_eq!(entry["enforced"], true, "{args:?}: {entry}");
        assert_eq!(entry["observed"], 1.0, "{args:?}: {entry}");
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }
}

/// `--report-only` is the single advisory opt-out across every section and
/// format: it exits 0 while preserving the measured failure with `enforced: false`.
#[test]
fn report_only_makes_every_section_and_format_advisory() {
    let dir = warn_first_project();
    for view in std::iter::once(&[][..]).chain(VIEWS) {
        let mut args = vec!["--report-only"];
        args.extend_from_slice(view);
        let (output, envelope) = health_json(&dir, &args);
        let entry = &envelope["gate_outcomes"]["health-findings"];
        assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
        assert_eq!(entry["enforced"], false, "{args:?}: {entry}");
        assert_eq!(entry["observed"], 1.0, "{args:?}: {entry}");
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);
    }

    let badge = health(&dir, &["--format", "badge", "--report-only"]);
    assert!(badge.stdout.contains("<svg"), "badge SVG expected");
    assert_eq!(badge.code, 0, "{}", badge.stderr);
}

/// `--min-score` only adds `health-min-score`; `health-findings` still fails on
/// blocking findings across views and formats.
#[test]
fn min_score_adds_the_score_gate_without_disabling_findings() {
    let dir = warn_first_project();
    for args in [
        &["--min-score", "0"][..],
        &["--score", "--min-score", "0"],
        &["--hotspots", "--min-score", "0"],
    ] {
        let (output, envelope) = health_json(&dir, args);
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["status"], "fail",
            "{args:?}"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["enforced"], true,
            "{args:?}"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["observed"], 1.0,
            "{args:?}"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-min-score"]["status"], "pass",
            "{args:?}"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-min-score"]["enforced"], true,
            "{args:?}"
        );
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }

    let badge = health(&dir, &["--format", "badge", "--min-score", "0"]);
    assert!(badge.stdout.contains("<svg"));
    assert_eq!(badge.code, 1, "{}", badge.stderr);

    // `--no-findings-gate` stands down `health-findings` while keeping
    // `health-min-score` enforced.
    let (pass_out, pass_env) = health_json(&dir, &["--min-score", "0", "--no-findings-gate"]);
    assert_eq!(pass_out.code, 0, "{}", pass_out.stderr);
    assert_eq!(
        pass_env["gate_outcomes"]["health-findings"]["status"],
        "fail"
    );
    assert_eq!(
        pass_env["gate_outcomes"]["health-findings"]["enforced"],
        false
    );
    assert_eq!(
        pass_env["gate_outcomes"]["health-min-score"]["status"],
        "pass"
    );
    assert_eq!(
        pass_env["gate_outcomes"]["health-min-score"]["enforced"],
        true
    );

    std::fs::write(
        dir.path().join("src/unused.ts"),
        "export const unused = 1;\n",
    )
    .expect("unused");
    let (fail_out, fail_env) = health_json(&dir, &["--min-score", "100", "--no-findings-gate"]);
    assert_eq!(fail_out.code, 1, "{}", fail_out.stderr);
    assert_eq!(
        fail_env["gate_outcomes"]["health-min-score"]["status"],
        "fail"
    );
    assert_eq!(
        fail_env["gate_outcomes"]["health-min-score"]["enforced"],
        true
    );

    // Combining `--no-findings-gate` with `--fail-on-findings` is an input error.
    let conflict = health(
        &dir,
        &[
            "--min-score",
            "0",
            "--no-findings-gate",
            "--fail-on-findings",
        ],
    );
    assert_eq!(conflict.code, 2, "{}", conflict.stderr);
}

/// `--format badge` enforces the same gates as every other format.
#[test]
fn the_badge_format_enforces_the_same_gates_as_json() {
    let dir = warn_first_project();
    for (args, code) in [
        (&[][..], 1),
        (&["--top", "0"], 1),
        (&["--score"], 1),
        (&["--fail-on-findings"], 1),
        (&["--ci"], 1),
        (&["--min-severity", "high"], 1),
        (&["--min-score", "0", "--min-severity", "high"], 1),
        (&["--min-score", "0"], 1),
        (&["--report-only"], 0),
    ] {
        let mut badge = vec!["--format", "badge"];
        badge.extend_from_slice(args);
        let output = health(&dir, &badge);
        assert!(output.stdout.contains("<svg"), "{args:?}: a badge");
        assert_eq!(output.code, code, "{args:?}: {}", output.stderr);
    }
}

#[test]
fn top_limits_the_listed_findings_and_not_the_gate() {
    let dir = warn_first_project();
    let (_, full) = health_json(&dir, &[]);
    assert_eq!(
        full["findings"][0]["name"], "flat",
        "the first finding only warns, so the cut keeps no blocking finding"
    );

    for (args, gate, observed, listed) in [
        (&["--top", "1"][..], "health-findings", 1.0, 2),
        (&["--top", "0"], "health-findings", 1.0, 0),
        (
            &["--top", "1", "--min-severity", "high"],
            "health-min-severity",
            1.0,
            2,
        ),
        // `--fail-on-findings` raises all 4 split findings (`flat` cyclomatic +
        // CRAP, `nested` cognitive + CRAP).
        (
            &["--top", "1", "--fail-on-findings"],
            "health-findings",
            4.0,
            2,
        ),
        (
            &["--top", "1", "--group-by", "directory"],
            "health-findings",
            1.0,
            2,
        ),
        (&["--score", "--top", "0"], "health-findings", 1.0, 0),
        (&["--hotspots", "--top", "1"], "health-findings", 1.0, 0),
    ] {
        let (output, envelope) = health_json(&dir, args);
        assert_eq!(
            envelope["findings"].as_array().map(Vec::len),
            Some(listed),
            "{args:?} cuts the list"
        );
        let entry = &envelope["gate_outcomes"][gate];
        assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
        assert_eq!(entry["observed"], observed, "{args:?}: {entry}");
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }
}

/// The count that the gates read comes after the baseline filter.
#[test]
fn a_baseline_that_accepts_every_finding_passes_a_run_that_lists_none() {
    let dir = warn_first_project();
    let baseline = dir.path().join("health-baseline.json");
    let baseline = baseline.to_str().expect("temp path is UTF-8");
    let saved = health(&dir, &["--format", "json", "--save-baseline", baseline]);
    assert_eq!(
        saved.code, 1,
        "the saving run still fails: {}",
        saved.stderr
    );

    for args in [
        &["--score"][..],
        &["--score", "--fail-on-findings"],
        &["--top", "0"],
        &["--min-severity", "high"],
        &["--hotspots", "--min-severity", "high"],
    ] {
        let mut with_baseline = vec!["--baseline", baseline];
        with_baseline.extend_from_slice(args);
        let (output, envelope) = health_json(&dir, &with_baseline);
        assert_eq!(output.code, 0, "{args:?}: {}", envelope["gate_outcomes"]);
    }

    let badge = health(&dir, &["--baseline", baseline, "--format", "badge"]);
    assert_eq!(badge.code, 0, "{}", badge.stderr);
}

/// The job summary of a run that `--top 0` cut to an empty list gives the
/// count. It does not call the project clean next to a failed gate.
#[test]
fn the_job_summary_of_a_list_cut_to_nothing_gives_the_count() {
    let dir = warn_first_project();
    let output = health(&dir, &["--format", "github-summary", "--top", "0"]);
    assert_eq!(output.code, 1, "{}", output.stderr);
    assert!(
        !output.stdout.contains("No functions exceed"),
        "{}",
        output.stdout
    );
    assert!(
        output.stdout.contains("2 functions exceed thresholds"),
        "{}",
        output.stdout
    );
}

/// Outside a Git repository `--hotspots` has no row to print. The human
/// output still gives the count of the functions above a threshold, names the
/// failed gate and blocking count, and tells how to list the findings.
#[test]
fn a_human_run_with_no_row_to_list_names_the_gate_and_how_to_list() {
    let dir = warn_first_project();
    let root = dir.path().to_str().expect("temp path is UTF-8");
    for (flags, gate) in [
        (&["--hotspots"][..], "health-findings"),
        (&["--score"], "health-findings"),
        (&["--top", "0"], "health-findings"),
        (
            &["--hotspots", "--min-severity", "high"],
            "health-min-severity",
        ),
    ] {
        let mut args = vec!["health", "--root", root];
        args.extend_from_slice(flags);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 1, "{flags:?}: {}", output.stderr);
        assert!(
            !output.stderr.contains("No functions exceed"),
            "{flags:?}: {}",
            output.stderr
        );
        assert!(
            output.stderr.contains("2 above threshold"),
            "{flags:?}: {}",
            output.stderr
        );
        assert!(
            output.stderr.contains(gate),
            "{flags:?} should name failed gate {gate}: {}",
            output.stderr
        );
        assert!(
            output.stderr.contains("1 blocking finding"),
            "{flags:?} should name blocking count: {}",
            output.stderr
        );
        assert!(
            output.stderr.contains("fallow health --complexity"),
            "{flags:?} should tell how to list findings: {}",
            output.stderr
        );
    }

    let advisory = run_fallow_raw(&["health", "--root", root, "--hotspots", "--report-only"]);
    assert_eq!(advisory.code, 0, "{}", advisory.stderr);
    assert!(!advisory.stderr.contains("No functions exceed"));
    assert!(advisory.stderr.contains("2 above threshold"));
}

/// `--only-rules`, `--skip-rules`, and written-`off` rules control the unified
/// gate across plain runs, views, and badge output.
#[test]
fn rule_selection_and_written_off_control_the_unified_gate() {
    let dir = warn_first_project();

    // Selecting only a `warn` rule leaves 0 blocking findings in every view.
    for view in [&[][..], &["--score"], &["--hotspots"]] {
        let mut args = vec!["--only-rules", "high-cyclomatic-complexity"];
        args.extend_from_slice(view);
        let (output, envelope) = health_json(&dir, &args);
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["status"], "pass",
            "{args:?}"
        );
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);

        // Promoting warnings raises that 1 selected rule into the gate.
        args.push("--fail-on-findings");
        let (output, envelope) = health_json(&dir, &args);
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["status"], "fail",
            "{args:?}"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["observed"], 1.0,
            "{args:?}"
        );
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }

    // Skipping the only blocking rule passes every view and badge.
    for args in [
        &["--skip-rules", "high-cognitive-complexity"][..],
        &["--score", "--skip-rules", "high-cognitive-complexity"],
    ] {
        let (output, envelope) = health_json(&dir, args);
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["status"], "pass",
            "{args:?}"
        );
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);
    }
    let badge = health(
        &dir,
        &[
            "--format",
            "badge",
            "--skip-rules",
            "high-cognitive-complexity",
        ],
    );
    assert_eq!(badge.code, 0, "{}", badge.stderr);

    // Written `"off"` in config stays off even when explicitly selected with
    // `--only-rules` and `--fail-on-findings`.
    let written_off = project(
        Some(
            r#"{"rules":{"high-cyclomatic-complexity":"off","high-cognitive-complexity":"off","high-crap-score":"off"}}"#,
        ),
        &[
            ("lib.ts", &format!("{}\n{NESTED_FUNCTION}", flat_function())),
            ("index.ts", INDEX),
        ],
    );
    let (output, envelope) = health_json(
        &written_off,
        &[
            "--score",
            "--only-rules",
            "high-cognitive-complexity",
            "--fail-on-findings",
        ],
    );
    assert_eq!(
        envelope["gate_outcomes"]["health-findings"]["status"],
        "pass"
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
}

#[test]
fn fail_on_findings_and_ci_raise_a_coverage_gap_warning_while_written_off_stays_off() {
    let files = [
        ("a.ts", "export const a = (): number => 1;\n"),
        ("index.ts", "import { a } from './a';\nconsole.log(a());\n"),
    ];
    let warn = project(Some(r#"{"rules":{"untested-file":"warn"}}"#), &files);

    let (output, envelope) = health_json(&warn, &["--coverage-gaps"]);
    assert!(
        envelope["coverage_gaps"]["summary"]["untested_files"]
            .as_u64()
            .is_some_and(|count| count > 0),
        "the fixture has coverage gaps: {}",
        envelope["coverage_gaps"]
    );
    assert!(envelope["gate_outcomes"]["health-coverage-gaps"].is_null());
    assert_eq!(output.code, 0, "a warning does not fail: {}", output.stderr);

    for args in [
        &["--coverage-gaps", "--fail-on-findings"][..],
        &["--coverage-gaps", "--ci"],
        &["--score", "--fail-on-findings"],
    ] {
        let (output, envelope) = health_json(&warn, args);
        let entry = &envelope["gate_outcomes"]["health-coverage-gaps"];
        assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
        assert_eq!(entry["enforced"], true, "{args:?}: {entry}");
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }

    // Default-off rule: `--coverage-gaps` reports gaps at warn, and
    // `--fail-on-findings` never promotes a rule whose top-level severity is `off`.
    let default_off = project(None, &files);
    let (output, envelope) = health_json(&default_off, &["--coverage-gaps", "--fail-on-findings"]);
    assert!(envelope["gate_outcomes"]["health-coverage-gaps"].is_null());
    assert_eq!(output.code, 0, "{}", output.stderr);

    // Written `"off"` in config: neither reported nor gated, even with
    // `--coverage-gaps` and `--fail-on-findings`.
    let written_off = project(
        Some(r#"{"rules":{"untested-file":"off","untested-export":"off"}}"#),
        &files,
    );
    let (output, envelope) = health_json(&written_off, &["--coverage-gaps", "--fail-on-findings"]);
    assert!(envelope["coverage_gaps"].is_null());
    assert!(envelope["gate_outcomes"]["health-coverage-gaps"].is_null());
    assert_eq!(output.code, 0, "{}", output.stderr);
}

/// Programmatic `execute_health` produces the same gate outcomes as the CLI
/// across full runs, `--score`, `--top`, `--min-severity`, and `--report-only`.
#[test]
fn programmatic_execute_health_matches_cli_gate_outcomes() {
    use fallow_engine::programmatic::gates::health::{HealthReportOptions, HealthRequest as _};
    use fallow_engine::programmatic::{AnalysisOptions, ComplexityFlags, ComplexityOptions};
    use fallow_output::{FindingSeverity, GateName, GateStatus};

    let dir = warn_first_project();
    let run = |flags: ComplexityFlags,
               top: Option<usize>,
               min_severity: Option<FindingSeverity>,
               report_only: bool| {
        let mut analysis = AnalysisOptions {
            root: Some(dir.path().to_path_buf()),
            ..AnalysisOptions::default()
        };
        analysis.gates.report_only = report_only;
        HealthReportOptions {
            complexity: ComplexityOptions {
                analysis,
                flags,
                top,
                ..ComplexityOptions::default()
            },
            min_severity,
            ..HealthReportOptions::default()
        }
        .execute_health()
        .expect("programmatic health succeeds")
    };

    let plain = run(ComplexityFlags::empty(), None, None, false);
    let score_only = run(ComplexityFlags::SCORE, None, None, false);
    let top_zero = run(ComplexityFlags::empty(), Some(0), None, false);
    let score_min_sev = run(
        ComplexityFlags::SCORE,
        None,
        Some(FindingSeverity::High),
        false,
    );
    let advisory = run(ComplexityFlags::SCORE, None, None, true);

    for (label, output) in [
        ("plain", &plain),
        ("score_only", &score_only),
        ("top_zero", &top_zero),
    ] {
        let gate = output
            .gate_outcomes
            .as_ref()
            .and_then(|g| g.get(&GateName::HealthFindings))
            .expect("health-findings present");
        assert_eq!(gate.status, GateStatus::Fail, "{label}");
        assert!(gate.enforced, "{label}");
        assert_eq!(gate.observed, Some(1.0), "{label}");
    }

    let sev_gate = score_min_sev
        .gate_outcomes
        .as_ref()
        .and_then(|g| g.get(&GateName::HealthMinSeverity))
        .expect("health-min-severity present");
    assert_eq!(sev_gate.status, GateStatus::Fail);
    assert!(sev_gate.enforced);
    assert_eq!(sev_gate.observed, Some(1.0));

    let adv_gate = advisory
        .gate_outcomes
        .as_ref()
        .and_then(|g| g.get(&GateName::HealthFindings))
        .expect("health-findings present");
    assert_eq!(adv_gate.status, GateStatus::Fail);
    assert!(!adv_gate.enforced);
    assert_eq!(adv_gate.observed, Some(1.0));
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("git command starts");
    assert!(status.success(), "git {args:?} failed with {status}");
}

fn history_fixture_dirs() -> (
    TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let base = TempDir::new().expect("temp workspace");
    let full = base.path().join("full");
    let shallow = base.path().join("shallow");
    let plain = base.path().join("plain");
    let pkg =
        r#"{"name":"min-score-history","version":"1.0.0","private":true,"main":"src/index.ts"}"#;
    let source = |n: usize| {
        format!(
            "export function step(x: number): number {{\n  return x > {n} ? x + {n} : x;\n}}\nconsole.log(step(1));\n"
        )
    };

    std::fs::create_dir_all(full.join("src")).expect("full src");
    std::fs::write(full.join("package.json"), pkg).expect("full package.json");
    run_git(&full, &["init", "-q"]);
    for commit in 1..=5 {
        std::fs::write(full.join("src/index.ts"), source(commit)).expect("full source");
        run_git(&full, &["add", "."]);
        run_git(&full, &["commit", "-q", "-m", &format!("commit {commit}")]);
    }

    run_git(
        base.path(),
        &[
            "clone",
            "-q",
            "--no-local",
            "--depth",
            "1",
            full.to_str().expect("full path"),
            shallow.to_str().expect("shallow path"),
        ],
    );

    std::fs::create_dir_all(plain.join("src")).expect("plain src");
    std::fs::write(plain.join("package.json"), pkg).expect("plain package.json");
    std::fs::write(plain.join("src/index.ts"), source(5)).expect("plain source");
    (base, full, shallow, plain)
}

fn run_health_json_at(root: &std::path::Path, extra: &[&str]) -> (CommandOutput, Value) {
    let root_str = root.to_str().expect("utf-8 root");
    let mut args = vec![
        "health",
        "--root",
        root_str,
        "--no-cache",
        "--quiet",
        "--format",
        "json",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let envelope = parse_analysis(&output);
    (output, envelope)
}

fn assert_min_score_history_case(
    label: &str,
    root: &std::path::Path,
    limit: &str,
    expected_code: i32,
    expected_status: &str,
    expected_penalty: Option<f64>,
) {
    let (output, envelope) = run_health_json_at(root, &["--hotspots", "--min-score", limit]);
    assert_eq!(output.code, expected_code, "{label}: {}", output.stderr);
    assert_eq!(
        envelope["gate_outcomes"]["health-min-score"]["status"], expected_status,
        "{label}: {}",
        envelope["gate_outcomes"]
    );
    let penalties = envelope["health_score"]["penalties"]
        .as_object()
        .expect("penalties object");
    match expected_penalty {
        Some(expected) => {
            assert_eq!(
                penalties.get("hotspots").and_then(Value::as_f64),
                Some(expected),
                "{label}: {penalties:?}"
            );
        }
        None => {
            assert!(
                !penalties.contains_key("hotspots"),
                "{label} should omit penalties.hotspots: {penalties:?}"
            );
        }
    }
    if expected_code == 2 {
        assert_eq!(
            parse_json(&output)["exit_code"],
            2,
            "{label}: report exit_code should be 2"
        );
    }
}

#[test]
fn a_score_limit_that_needs_the_history_is_not_a_pass_without_it() {
    use fallow_engine::programmatic::gates::health::{HealthReportOptions, HealthRequest as _};
    use fallow_engine::programmatic::{AnalysisOptions, ComplexityFlags, ComplexityOptions};

    let (_base, full, shallow, plain) = history_fixture_dirs();

    for (label, root, limit, expected_code, expected_status, expected_penalty) in [
        ("full 95", full.as_path(), "95", 1, "fail", Some(10.0)),
        ("full 90", full.as_path(), "90", 0, "pass", Some(10.0)),
        (
            "shallow 95",
            shallow.as_path(),
            "95",
            2,
            "skipped",
            Some(0.0),
        ),
        ("shallow 90", shallow.as_path(), "90", 0, "pass", Some(0.0)),
        ("plain 95", plain.as_path(), "95", 2, "skipped", None),
        ("plain 90", plain.as_path(), "90", 0, "pass", None),
    ] {
        assert_min_score_history_case(
            label,
            root,
            limit,
            expected_code,
            expected_status,
            expected_penalty,
        );
    }

    let (report_only_out, report_only_env) = run_health_json_at(
        &plain,
        &["--hotspots", "--min-score", "95", "--report-only"],
    );
    assert_eq!(report_only_out.code, 2, "{}", report_only_out.stderr);
    assert_eq!(
        report_only_env["gate_outcomes"]["health-min-score"]["enforced"],
        false
    );

    let (no_hotspots_out, no_hotspots_env) = run_health_json_at(&plain, &["--min-score", "95"]);
    assert_eq!(no_hotspots_out.code, 0, "{}", no_hotspots_out.stderr);
    assert_eq!(
        no_hotspots_env["gate_outcomes"]["health-min-score"]["status"],
        "pass"
    );

    let human = run_fallow_raw(&[
        "health",
        "--root",
        plain.to_str().expect("plain path"),
        "--hotspots",
        "--no-cache",
        "--min-score",
        "95",
    ]);
    assert_eq!(human.code, 2, "{}", human.stderr);
    assert!(
        human.stderr.contains("--min-score 95"),
        "expected --min-score 95 in stderr: {}",
        human.stderr
    );

    let mut analysis = AnalysisOptions {
        root: Some(plain),
        no_cache: true,
        ..AnalysisOptions::default()
    };
    analysis.gates.report_only = false;
    let programmatic = HealthReportOptions {
        complexity: ComplexityOptions {
            analysis,
            flags: ComplexityFlags::SCORE.with(ComplexityFlags::HOTSPOTS),
            ..ComplexityOptions::default()
        },
        min_score: Some(95.0),
        ..HealthReportOptions::default()
    }
    .execute_health()
    .expect("programmatic health succeeds");
    assert_eq!(programmatic.exit_code, 2);
}

#[test]
fn an_empty_diff_on_a_shallow_clone_still_passes_min_score() {
    let (_base, _full, shallow, plain) = history_fixture_dirs();
    std::fs::write(shallow.join("README.md"), "# docs only\n").expect("readme");
    run_git(&shallow, &["add", "README.md"]);
    run_git(&shallow, &["commit", "-q", "-m", "docs only"]);

    let (output, envelope) = run_health_json_at(
        &shallow,
        &[
            "--hotspots",
            "--min-score",
            "95",
            "--changed-since",
            "HEAD~1",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(
        envelope["gate_outcomes"]["health-min-score"]["status"],
        "pass"
    );

    std::fs::write(plain.join("README.md"), "# docs only\n").expect("plain readme");
    let diff_path = plain.join("docs-only.patch");
    std::fs::write(
        &diff_path,
        "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -0,0 +1 @@\n+# docs only\n",
    )
    .expect("diff file");
    let diff_str = diff_path.to_str().expect("utf-8 diff path");

    for (label, root) in [("shallow", shallow.as_path()), ("plain", plain.as_path())] {
        let (diff_out, diff_env) = run_health_json_at(
            root,
            &["--hotspots", "--min-score", "95", "--diff-file", diff_str],
        );
        assert_eq!(diff_out.code, 0, "{label}: {}", diff_out.stderr);
        assert_eq!(
            diff_env["gate_outcomes"]["health-min-score"]["status"], "pass",
            "{label}: {}",
            diff_env["gate_outcomes"]
        );
    }
}
