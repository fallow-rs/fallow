//! The scope of the health findings gates.
//!
//! A gate that a flag armed (`--min-severity`, `--fail-on-issues`, `--ci`)
//! judges every finding, whatever sections or format the run shows (issue
//! #6689). `--top` limits the listed rows and never the gate (issue #6690).
//! A run without a gate flag that lists no findings, for example `--score`
//! or `--format badge`, shows a view: it exits 0, and its `health-findings`
//! entry is `skipped`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{CommandOutput, parse_json, run_fallow_raw};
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

/// `flat` sorts first and only warns. `nested` sorts second and blocks.
fn warn_first_project() -> TempDir {
    project(
        Some(r#"{"rules":{"complexity-cyclomatic":"warn","complexity-crap":"warn"}}"#),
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
    let envelope = parse_json(&output);
    (output, envelope)
}

/// The section flags of a run that lists no complexity finding.
const VIEWS: [&[&str]; 8] = [
    &["--score"],
    &["--trend"],
    &["--file-scores"],
    &["--hotspots"],
    &["--hotspots", "--ownership"],
    &["--targets"],
    &["--coverage-gaps"],
    &["--score", "--hotspots", "--targets"],
];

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
            // `--fail-on-issues` raises the warning, so both findings block.
            (&["--fail-on-issues"], "health-findings", 2.0),
            (&["--ci"], "health-findings", 2.0),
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
fn a_view_without_a_gate_flag_does_not_judge_the_findings() {
    let dir = warn_first_project();
    for view in VIEWS {
        let (output, envelope) = health_json(&dir, view);
        assert!(
            envelope["findings"].as_array().is_none_or(Vec::is_empty),
            "{view:?} lists no finding"
        );
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"],
            serde_json::json!({ "status": "skipped", "enforced": false }),
            "{view:?}"
        );
        assert_eq!(output.code, 0, "{view:?}: {}", output.stderr);
    }

    // A run that lists the complexity section next to another section
    // judges the findings, as the plain run does.
    for args in [&[][..], &["--complexity"], &["--score", "--complexity"]] {
        let (output, envelope) = health_json(&dir, args);
        let entry = &envelope["gate_outcomes"]["health-findings"];
        assert_eq!(entry["status"], "fail", "{args:?}: {entry}");
        assert_eq!(entry["enforced"], true, "{args:?}: {entry}");
        assert_eq!(output.code, 1, "{args:?}: {}", output.stderr);
    }
}

/// `--min-score` alone makes the findings informational, as its help says.
#[test]
fn min_score_alone_still_ignores_the_findings() {
    let dir = warn_first_project();
    let (output, envelope) = health_json(&dir, &["--min-score", "0"]);
    assert_eq!(
        envelope["gate_outcomes"]["health-findings"]["status"],
        "skipped"
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
}

/// The badge format lists no finding, so only a gate flag makes it fail.
#[test]
fn the_badge_format_fails_only_with_a_gate_flag() {
    let dir = warn_first_project();
    for (args, code) in [
        (&[][..], 0),
        (&["--top", "0"], 0),
        (&["--fail-on-issues"], 1),
        (&["--ci"], 1),
        (&["--min-severity", "high"], 1),
        (&["--min-score", "0", "--min-severity", "high"], 1),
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
        (&["--top", "1"][..], "health-findings", 1.0, 1),
        (&["--top", "0"], "health-findings", 1.0, 0),
        (
            &["--top", "1", "--min-severity", "high"],
            "health-min-severity",
            1.0,
            1,
        ),
        // `--fail-on-issues` raises the warning, so both findings block.
        (
            &["--top", "1", "--fail-on-issues"],
            "health-findings",
            2.0,
            1,
        ),
        (
            &["--top", "1", "--group-by", "directory"],
            "health-findings",
            1.0,
            1,
        ),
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

    // `--top` does not arm a gate either: a view stays a view.
    for args in [
        &["--score", "--top", "0"][..],
        &["--hotspots", "--top", "1"],
    ] {
        let (output, envelope) = health_json(&dir, args);
        assert_eq!(
            envelope["gate_outcomes"]["health-findings"]["status"], "skipped",
            "{args:?}"
        );
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);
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
        &["--score", "--fail-on-issues"][..],
        &["--top", "0"],
        &["--min-severity", "high"],
        &["--hotspots", "--min-severity", "high"],
    ] {
        let mut with_baseline = vec!["--baseline", baseline];
        with_baseline.extend_from_slice(args);
        let (output, envelope) = health_json(&dir, &with_baseline);
        assert_eq!(output.code, 0, "{args:?}: {}", envelope["gate_outcomes"]);
    }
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
/// output still gives the count of the functions above a threshold. Without
/// a gate flag the run exits 0, and with one it fails on them.
#[test]
fn a_human_run_with_no_row_to_list_does_not_call_the_project_clean() {
    let dir = warn_first_project();
    let root = dir.path().to_str().expect("temp path is UTF-8");
    for (flags, code) in [(&[][..], 0), (&["--min-severity", "high"], 1)] {
        let mut args = vec!["health", "--root", root, "--hotspots"];
        args.extend_from_slice(flags);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, code, "{flags:?}: {}", output.stderr);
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
    }
}

#[test]
fn fail_on_issues_raises_a_coverage_gap_warning() {
    let files = [
        ("a.ts", "export const a = (): number => 1;\n"),
        ("index.ts", "import { a } from './a';\nconsole.log(a());\n"),
    ];
    let warn = project(Some(r#"{"rules":{"coverage-gaps":"warn"}}"#), &files);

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

    let (output, envelope) = health_json(&warn, &["--coverage-gaps", "--fail-on-issues"]);
    let entry = &envelope["gate_outcomes"]["health-coverage-gaps"];
    assert_eq!(entry["status"], "fail", "{entry}");
    assert_eq!(entry["enforced"], true, "{entry}");
    assert_eq!(output.code, 1, "{}", output.stderr);

    // The flag alone reports the gaps of a rule that is `off`, and `off`
    // never gates.
    let off = project(None, &files);
    let (output, envelope) = health_json(&off, &["--coverage-gaps", "--fail-on-issues"]);
    assert!(envelope["gate_outcomes"]["health-coverage-gaps"].is_null());
    assert_eq!(output.code, 0, "{}", output.stderr);
}
