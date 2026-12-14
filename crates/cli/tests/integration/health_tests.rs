#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{
    canonical_report_without_gate_outcomes, fixture_path, git, parse_json, redact_all, run_fallow,
    run_fallow_combined, run_fallow_in_root, run_fallow_raw, run_fallow_raw_with_env,
};
use std::fmt::Write as _;
use std::path::Path;
use tempfile::tempdir;

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent directories");
    }
    std::fs::write(path, contents).expect("write file");
}

#[test]
fn module_scope_cyclomatic_population_explains_aggregate_without_function_findings() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"module-population","main":"index.ts"}"#,
    );
    let mut source = String::from("const mode = process.env.MODE; let level = 0;\n");
    for index in 0..30 {
        writeln!(source, "if (mode === 'k{index}') {{ level = {index}; }}").unwrap();
    }
    source.push_str("export function tiny(a: number): number { return a; }\n");
    write_file(&dir.path().join("index.ts"), &source);

    for args in [
        vec!["--format", "json", "--quiet", "--no-cache"],
        vec!["--format", "json", "--quiet"],
        vec!["--format", "json", "--quiet"],
    ] {
        let output = run_fallow_in_root("health", dir.path(), &args);
        let json = crate::common::parse_analysis(&output);
        assert_eq!(json["summary"]["functions_analyzed"], 1);
        assert_eq!(json["vital_signs"]["avg_cyclomatic"], 16.0);
        assert_eq!(json["vital_signs"]["p90_cyclomatic"], 31);
        assert_eq!(
            json["vital_signs"]["cyclomatic_population"],
            serde_json::json!({
                "functions": {"count": 1, "sum": 1, "max": 1},
                "modules": {"count": 1, "sum": 31, "max": 31},
                "templates": {"count": 0, "sum": 0, "max": null}
            })
        );
        assert_eq!(json["findings"], serde_json::json!([]));
    }
    let human = run_fallow_in_root("health", dir.path(), &["--no-cache"]);
    assert!(
        human
            .stdout
            .contains("Cyclomatic units: functions 1, module scopes 1, templates 0"),
        "{}",
        human.stdout
    );
    assert!(
        human.stdout.contains("Module scope: max cyclomatic 31"),
        "{}",
        human.stdout
    );

    let compact = run_fallow_in_root("health", dir.path(), &["--format", "compact", "--no-cache"]);
    assert_eq!(
        compact
            .stdout
            .lines()
            .filter(|line| line.starts_with("cyclomatic-population:"))
            .collect::<Vec<_>>(),
        [
            "cyclomatic-population:functions:count=1,sum=1,max=1",
            "cyclomatic-population:modules:count=1,sum=31,max=31",
            "cyclomatic-population:templates:count=0,sum=0,max=null",
        ]
    );

    let markdown = run_fallow_in_root("health", dir.path(), &["--format", "markdown"]);
    assert!(
        markdown
            .stdout
            .contains("Functions: 1, module scopes: 1, templates: 0")
    );
    assert!(
        markdown
            .stdout
            .contains("Module-scope max cyclomatic (aggregate only) | 31")
    );
    let explained = run_fallow_in_root("health", dir.path(), &["--format", "json", "--explain"]);
    let explained = crate::common::parse_analysis(&explained);
    assert!(
        explained["_meta"]["metrics"]["cyclomatic_population.count"]["description"]
            .as_str()
            .unwrap()
            .contains("disjoint")
    );
}

#[test]
fn module_only_and_grouped_cyclomatic_populations_keep_separate_denominators() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"module-population","main":"index.ts"}"#,
    );
    write_file(
        &dir.path().join("index.ts"),
        "if (process.env.MODE) { console.log('on'); }\n",
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--format", "json", "--quiet", "--no-cache"],
    );
    let json = parse_json(&output);
    assert_eq!(json["summary"]["functions_analyzed"], 0);
    assert_eq!(json["vital_signs"]["avg_cyclomatic"], 2.0);
    assert_eq!(
        json["vital_signs"]["cyclomatic_population"]["modules"]["count"],
        1
    );
    assert_eq!(
        json["vital_signs"]["cyclomatic_population"]["functions"]["max"],
        serde_json::Value::Null
    );

    write_file(
        &dir.path().join("helpers/tiny.ts"),
        "export function tiny() { return 1; }\n",
    );
    let grouped = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--group-by",
            "directory",
        ],
    );
    let grouped = parse_json(&grouped);
    let groups = grouped["groups"].as_array().unwrap();
    let helper = groups
        .iter()
        .find(|group| group["key"] == "helpers")
        .unwrap();
    assert_eq!(
        helper["vital_signs"]["cyclomatic_population"]["functions"]["count"],
        1
    );
    assert_eq!(
        helper["vital_signs"]["cyclomatic_population"]["modules"]["count"],
        0
    );
    let module = groups
        .iter()
        .find(|group| group["key"] == "index.ts")
        .unwrap();
    assert_eq!(
        module["vital_signs"]["cyclomatic_population"]["functions"]["count"],
        0
    );
    assert_eq!(
        module["vital_signs"]["cyclomatic_population"]["modules"]["max"],
        2
    );
}

#[test]
fn health_min_score_zero_exits_zero_with_findings() {
    let plain = run_fallow("health", "complexity-project", &["--quiet"]);
    assert_eq!(plain.code, 1, "plain health should still fail on findings");

    let gated = run_fallow(
        "health",
        "complexity-project",
        &["--min-score", "0", "--quiet"],
    );
    assert_eq!(
        gated.code, 0,
        "--min-score 0 must exit 0. stderr: {}",
        gated.stderr
    );
}

#[test]
fn health_min_score_below_threshold_fails() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--min-score", "100", "--quiet"],
    );
    assert_eq!(
        output.code, 1,
        "--min-score 100 should fail the score gate. stderr: {}",
        output.stderr
    );
}

#[test]
fn health_min_score_demotes_rendered_findings_with_informational_note() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--complexity", "--min-score", "0"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        output
            .stderr
            .contains("Findings above are informational: --min-score gates on the score"),
        "expected informational note in stderr, got: {}",
        output.stderr
    );
}

#[test]
fn health_report_only_never_fails() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--report-only", "--quiet"],
    );
    assert_eq!(
        output.code, 0,
        "--report-only must exit 0 even with findings. stderr: {}",
        output.stderr
    );
}

#[test]
fn health_report_only_rejects_gate_flags() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &[
            "--report-only",
            "--min-score",
            "80",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 2,
        "--report-only with --min-score should be rejected. stderr: {}",
        output.stderr
    );
    let json = parse_json(&output);
    assert_eq!(json["error"], serde_json::json!(true));
    let message = json["message"].as_str().expect("message should be present");
    assert!(
        message.contains("--report-only cannot be combined with"),
        "unexpected error message: {message}"
    );
}

#[test]
fn health_rejects_relative_coverage_root() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--coverage-root", "src", "--format", "json", "--quiet"],
    );
    assert_eq!(
        output.code, 2,
        "relative --coverage-root should be rejected before health runs. stderr: {}",
        output.stderr
    );
    let json = parse_json(&output);
    assert_eq!(json["error"], serde_json::json!(true));
    let message = json["message"].as_str().expect("message should be present");
    assert!(
        message.contains("--coverage-root expects an absolute path")
            && message.contains("got 'src'"),
        "unexpected error message: {message}"
    );
}

fn write_threshold_override_fixture(root: &Path, config: &str, source: &str) {
    write_file(
        &root.join("package.json"),
        r#"{"name":"threshold-override-fixture","type":"module","main":"src/legacy.ts"}"#,
    );
    write_file(&root.join(".fallowrc.json"), config);
    write_file(&root.join("src/legacy.ts"), source);
}

fn complex_threshold_override_source() -> &'static str {
    r"export function legacyFlow(input: number): number {
  let score = 0;
  if (input > 0) score += 1;
  if (input > 1) score += 1;
  if (input > 2) score += 1;
  if (input > 3) score += 1;
  if (input > 4) score += 1;
  if (input > 5) score += 1;
  return score;
}
"
}

#[test]
fn health_threshold_override_uses_local_ceiling() {
    let dir = tempdir().expect("create temp dir");
    write_threshold_override_fixture(
        dir.path(),
        r#"{
  "health": {
    "thresholdOverrides": [
      {
        "files": ["src/legacy.ts"],
        "functions": ["legacyFlow"],
        "maxCyclomatic": 20,
        "maxCognitive": 20,
        "reason": "legacy migration"
      }
    ]
  }
}
"#,
        complex_threshold_override_source(),
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert!(
        json["findings"].as_array().is_none_or(Vec::is_empty),
        "override should suppress local finding: {}",
        output.stdout
    );
    let states = json["threshold_overrides"]
        .as_array()
        .expect("threshold_overrides array");
    let state = states.first().expect("active override state");
    assert_eq!(state["status"].as_str(), Some("active"));
    assert_eq!(state["function"].as_str(), Some("legacyFlow"));
    assert_eq!(state["reason"].as_str(), Some("legacy migration"));
    assert!(
        state["metrics"]["line_count"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "complexity rows must carry the measured span: {state:#?}"
    );
}

fn untested_complexity_pair_source() -> &'static str {
    r"export const legacyA = (v: number): number => {
  if (v === 1) return 1;
  if (v === 2) return 2;
  if (v === 3) return 3;
  if (v === 4) return 4;
  if (v === 5) return 5;
  if (v === 6) return 6;
  if (v === 7) return 7;
  if (v === 8) return 8;
  if (v === 9) return 9;
  return 0;
};
export const legacyB = (v: number): number => {
  if (v === 1) return 10;
  if (v === 2) return 20;
  if (v === 3) return 30;
  if (v === 4) return 40;
  if (v === 5) return 50;
  if (v === 6) return 60;
  if (v === 7) return 70;
  if (v === 8) return 80;
  if (v === 9) return 90;
  return 0;
};
"
}

fn write_crap_exemption_fixture(root: &Path, config: Option<&str>) {
    write_file(
        &root.join("package.json"),
        r#"{"name":"crap-exemption-fixture","type":"module","main":"src/main.ts"}"#,
    );
    if let Some(config) = config {
        write_file(&root.join(".fallowrc.json"), config);
    }
    write_file(
        &root.join("src/legacy.ts"),
        untested_complexity_pair_source(),
    );
    write_file(
        &root.join("src/main.ts"),
        "import { legacyA, legacyB } from './legacy';\n\nexport const run = (): number => legacyA(1) + legacyB(2);\n",
    );
}

fn legacy_file_score(json: &serde_json::Value) -> &serde_json::Value {
    json["file_scores"]
        .as_array()
        .expect("file_scores array")
        .iter()
        .find(|row| {
            row["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("legacy.ts"))
        })
        .expect("legacy.ts file score row")
}

fn write_crap_suppression_fixture(
    root: &Path,
    functions: &[(&str, usize, Option<&str>)],
    file_prefix: &str,
) {
    write_crap_exemption_fixture(root, None);
    let mut source = file_prefix.to_string();
    let mut fn_map = serde_json::Map::new();
    let mut hits = serde_json::Map::new();
    let mut statements = serde_json::Map::new();
    let mut statement_hits = serde_json::Map::new();
    for (id, (name, branches, suppression)) in functions.iter().enumerate() {
        if let Some(kind) = suppression {
            writeln!(source, "// fallow-ignore-next-line {kind}").expect("suppression source");
        }
        let start = source.lines().count() + 1;
        let header = format!("export function {name}(v: number): number {{");
        source.push_str(&header);
        source.push('\n');
        for branch in 1..=*branches {
            writeln!(source, "  if (v === {branch}) return {branch};").expect("branch source");
        }
        source.push_str("  return 0;\n}\n");
        let end = source.lines().count();
        fn_map.insert(id.to_string(), serde_json::json!({
            "name": name,
            "decl": {"start": {"line": start, "column": 16}, "end": {"line": start, "column": 16 + name.len()}},
            "loc": {"start": {"line": start, "column": header.len() - 1}, "end": {"line": end, "column": 1}}
        }));
        hits.insert(id.to_string(), serde_json::json!(0));
        for (offset, line) in source.lines().enumerate().take(end - 1).skip(start) {
            let key = statements.len().to_string();
            statements.insert(key.clone(), serde_json::json!({
                "start": {"line": offset + 1, "column": 2}, "end": {"line": offset + 1, "column": line.len()}
            }));
            statement_hits.insert(key, serde_json::json!(0));
        }
    }
    let file = root.join("src/legacy.ts");
    write_file(&file, &source);
    let names = functions
        .iter()
        .map(|(name, _, _)| *name)
        .collect::<Vec<_>>()
        .join(", ");
    let calls = functions
        .iter()
        .map(|(name, _, _)| format!("{name}(1)"))
        .collect::<Vec<_>>()
        .join(", ");
    write_file(
        &root.join("src/main.ts"),
        &format!("import {{ {names} }} from './legacy';\nconsole.log({calls});\n"),
    );
    let coverage = serde_json::json!({file.to_str().expect("fixture path"): {
        "path": file, "fnMap": fn_map, "f": hits, "statementMap": statements,
        "s": statement_hits, "branchMap": {}, "b": {}
    }});
    write_file(
        &root.join("coverage.json"),
        &serde_json::to_string(&coverage).expect("coverage JSON"),
    );
}

fn crap_finding_names(report: &serde_json::Value) -> Vec<&str> {
    report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| finding["name"].as_str().expect("name"))
        .collect()
}

fn crap_suppression_report(root: &Path, measured: bool) -> serde_json::Value {
    let coverage = root.join("coverage.json");
    let mut args = vec![
        "--complexity",
        "--file-scores",
        "--targets",
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ];
    if measured {
        args.extend(["--coverage", coverage.to_str().expect("coverage path")]);
    }
    let output = run_fallow_in_root("health", root, &args);
    assert!(matches!(output.code, 0 | 1), "{}", output.stderr);
    crate::common::parse_analysis(&output)
}

#[test]
fn health_crap_suppression_uses_remaining_risk_and_evidence() {
    for measured in [false, true] {
        let dir = tempdir().expect("create temp dir");
        write_crap_suppression_fixture(
            dir.path(),
            &[
                ("suppressedHigh", 13, Some("complexity")),
                ("legacyB", 5, None),
                ("legacyC", 5, None),
            ],
            "",
        );
        let json = crap_suppression_report(dir.path(), measured);
        let findings = json["findings"].as_array().expect("findings");
        let names = crap_finding_names(&json);
        assert_eq!(names, ["legacyB", "legacyC"]);
        if measured {
            assert_eq!(json["summary"]["istanbul_matched"], 3);
            assert_eq!(json["summary"]["istanbul_total"], 3);
            for finding in findings {
                assert_eq!(finding["coverage_source"], "istanbul");
                assert_eq!(finding["coverage_pct"], 0.0);
            }
        }
        let target = json["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .find(|target| target["category"] == "add_test_coverage")
            .expect("coverage target");
        let factor = target["factors"]
            .as_array()
            .expect("factors")
            .iter()
            .find(|factor| {
                factor["metric"]
                    .as_str()
                    .is_some_and(|metric| metric.starts_with("crap_"))
            })
            .expect("CRAP factor");
        assert_eq!(
            factor["value"], 42.0,
            "suppressed raw maximum must not supply risk: {factor:#?}"
        );
        assert_eq!(factor["metric"], "crap_unsuppressed_max");
        assert_eq!(factor["threshold"], 30.0);
        let evidence = target["evidence"]["complex_functions"]
            .as_array()
            .expect("evidence")
            .iter()
            .map(|function| function["name"].as_str().expect("name"))
            .collect::<Vec<_>>();
        assert_eq!(evidence, ["legacyB", "legacyC"]);
        let row = legacy_file_score(&json);
        assert_eq!(row["crap_max"], 210.0);
        assert_eq!(row["crap_above_threshold"], 2);
        assert_eq!(row["crap_suppressed"], 1);
        assert_eq!(row["crap_unsuppressed_max"], 42.0);
        assert_eq!(row["crap_unsuppressed_effective_threshold"], 30.0);
    }
}

#[test]
fn health_crap_suppression_human_discloses_remaining_risk() {
    let dir = tempdir().expect("create temp dir");
    write_crap_suppression_fixture(
        dir.path(),
        &[
            ("suppressedHigh", 13, Some("complexity")),
            ("legacyB", 5, None),
        ],
        "",
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--file-scores", "--no-cache", "--quiet"],
    );
    assert!(
        !output.stdout.contains('\u{1b}'),
        "NO_COLOR must be preserved"
    );
    let risk_line = output
        .stdout
        .lines()
        .find(|line| line.contains("risk") && line.contains("42.0"));
    assert!(
        risk_line.is_some(),
        "the human row must show remaining CRAP risk: {}",
        output.stdout
    );
    assert!(
        output.stdout.contains("complexity suppression"),
        "{}",
        output.stdout
    );

    write_crap_suppression_fixture(
        dir.path(),
        &[
            ("suppressedHigh", 13, Some("complexity")),
            ("legacyB", 5, Some("complexity")),
        ],
        "",
    );
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--file-scores", "--targets", "--no-cache", "--quiet"],
    );
    let path_line = output
        .stdout
        .lines()
        .find(|line| line.contains("legacy.ts"))
        .expect("file score row");
    assert!(path_line.trim_end().ends_with("structure"), "{path_line}");
    assert!(
        output.stdout.contains("complexity suppression"),
        "{}",
        output.stdout
    );
    assert!(!output.stdout.contains("210.0 risk"), "{}", output.stdout);
    assert!(
        !output.stdout.contains("exempt (raised threshold)"),
        "{}",
        output.stdout
    );
}

#[test]
fn health_crap_suppression_markdown_uses_remaining_risk() {
    let dir = tempdir().expect("create temp dir");
    let args = [
        "--file-scores",
        "--format",
        "markdown",
        "--no-cache",
        "--quiet",
    ];
    write_crap_suppression_fixture(
        dir.path(),
        &[("high", 13, None), ("remaining", 5, None)],
        "",
    );
    let before = run_fallow_in_root("health", dir.path(), &args);
    assert!(before.stdout.contains("| 210.0 |"), "{}", before.stdout);
    for (remaining_suppression, risk) in [(None, 42.0), (Some("complexity"), 0.0)] {
        write_crap_suppression_fixture(
            dir.path(),
            &[
                ("high", 13, Some("complexity")),
                ("remaining", 5, remaining_suppression),
            ],
            "",
        );
        let output = run_fallow_in_root("health", dir.path(), &args);
        assert!(matches!(output.code, 0 | 1), "{}", output.stderr);
        let row = output
            .stdout
            .lines()
            .find(|line| line.starts_with("| `src/legacy.ts`"))
            .expect("Markdown file score row");
        assert!(
            row.contains(&format!("| {risk:.1}")),
            "Markdown must show remaining risk: {row}"
        );
        assert!(!row.contains("210.0"), "{row}");
        assert!(row.contains("complexity suppression"), "{row}");
    }
}

/// An override that exempts every breaching function must reach the scoring
/// surfaces too: no above-threshold count, no `add_test_coverage` target, and
/// the exemption disclosed on the row (issue #2228).
#[test]
fn health_threshold_override_exempts_file_scores_and_targets() {
    let dir = tempdir().expect("create temp dir");
    write_crap_exemption_fixture(
        dir.path(),
        Some(
            r#"{
  "health": {
    "thresholdOverrides": [
      {
        "files": ["src/legacy.ts"],
        "maxCyclomatic": 500,
        "maxCognitive": 500,
        "maxCrap": 500,
        "reason": "legacy module, exempt until rewrite"
      }
    ]
  }
}
"#,
        ),
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--file-scores", "--targets", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);

    let row = legacy_file_score(&json);
    assert_eq!(row["crap_above_threshold"].as_u64(), Some(0), "{row:#?}");
    assert!((row["crap_max"].as_f64().expect("crap_max") - 110.0).abs() < f64::EPSILON);
    assert_eq!(row["crap_exempted"].as_u64(), Some(2), "{row:#?}");
    assert!(
        (row["crap_effective_threshold"]
            .as_f64()
            .expect("crap_effective_threshold")
            - 500.0)
            .abs()
            < f64::EPSILON
    );

    let empty_targets = Vec::new();
    let targets = json["targets"].as_array().unwrap_or(&empty_targets);
    assert!(
        targets
            .iter()
            .all(|t| { !t["path"].as_str().is_some_and(|p| p.ends_with("legacy.ts")) }),
        "exempted file must not surface as a refactoring target: {targets:#?}"
    );
    assert!(
        json["threshold_overrides"]
            .as_array()
            .expect("threshold_overrides array")
            .iter()
            .any(|state| state["status"].as_str() == Some("active")
                && state["dimension"].as_str() == Some("crap")),
        "override rows must still read active"
    );
}

/// A single low-complexity function whose body spans `body_lines` lines, so it
/// trips the unit-size (large-function) check but not the complexity check.
fn large_unit_source(body_lines: usize) -> String {
    let mut src = String::from("export function bigUnit(): number {\n  let total = 0;\n");
    for i in 0..body_lines {
        src.push_str("  total += ");
        src.push_str(&i.to_string());
        src.push_str(";\n");
    }
    src.push_str("  return total;\n}\n");
    src
}

#[test]
fn health_max_unit_size_override_filters_large_function_list() {
    let dir = tempdir().expect("create temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"unit-size-fixture","type":"module","main":"src/big.ts"}"#,
    );
    write_file(&root.join("src/big.ts"), &large_unit_source(80));

    // Baseline: the oversized function is reported in the large-functions list.
    let baseline = parse_json(&run_fallow_in_root(
        "health",
        root,
        &["--format", "json", "--quiet"],
    ));
    let base_count = baseline["large_functions"].as_array().map_or(0, Vec::len);
    assert!(
        base_count >= 1,
        "expected the oversized function listed by default: {base_count}"
    );

    // With a maxUnitSize override for the file, it drops out of the list while
    // the descriptive very-high-risk profile is unchanged (list-only).
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"health":{"thresholdOverrides":[{"files":["src/big.ts"],"maxUnitSize":500}]}}"#,
    );
    let _ = std::fs::remove_dir_all(root.join(".fallow"));
    let overridden = parse_json(&run_fallow_in_root(
        "health",
        root,
        &["--format", "json", "--quiet"],
    ));
    let over_count = overridden["large_functions"].as_array().map_or(0, Vec::len);
    assert_eq!(
        over_count, 0,
        "maxUnitSize override should remove the oversized function from the list"
    );

    // List-only contract: suppressing the finding must NOT change the health
    // score or the unit-size penalty, which reflect raw sizes regardless of the
    // override. Locks the design at the end-to-end level.
    assert!(
        !baseline["health_score"].is_null(),
        "baseline health run should carry a health score"
    );
    assert_eq!(
        baseline["health_score"], overridden["health_score"],
        "maxUnitSize override must not change the health score (list-only)"
    );
}

/// The JSON summary exposes the effective global unit-size ceiling alongside the
/// other three `max_*_threshold` siblings (#1750). It defaults to 60 and echoes
/// a config-raised `health.maxUnitSize`. Reverting the config-source wiring
/// (`build.config.health.max_unit_size`) to a hardcoded default fails the second
/// assertion.
#[test]
fn health_summary_exposes_max_unit_size_threshold() {
    let dir = tempdir().expect("create temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"unit-size-summary-fixture","type":"module","main":"src/big.ts"}"#,
    );
    write_file(&root.join("src/big.ts"), &large_unit_source(80));

    let default_run = parse_json(&run_fallow_in_root(
        "health",
        root,
        &["--format", "json", "--quiet"],
    ));
    assert_eq!(
        default_run["summary"]["max_unit_size_threshold"].as_u64(),
        Some(60),
        "summary should default max_unit_size_threshold to 60"
    );

    write_file(
        &root.join(".fallowrc.json"),
        r#"{"health":{"maxUnitSize":200}}"#,
    );
    let _ = std::fs::remove_dir_all(root.join(".fallow"));
    let raised = parse_json(&run_fallow_in_root(
        "health",
        root,
        &["--format", "json", "--quiet"],
    ));
    assert_eq!(
        raised["summary"]["max_unit_size_threshold"].as_u64(),
        Some(200),
        "summary must echo the configured global health.maxUnitSize"
    );
}

#[test]
fn health_complexity_breakdown_gates_and_reconstructs_contributions() {
    // Without the flag, no `contributions` key is emitted on any finding.
    let without = crate::common::parse_analysis(&run_fallow(
        "health",
        "complexity-project",
        &[
            "--complexity",
            "--max-cyclomatic",
            "1",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let findings = without
        .get("findings")
        .and_then(serde_json::Value::as_array)
        .expect("findings array");
    assert!(!findings.is_empty(), "fixture should produce findings");
    for f in findings {
        assert!(
            f.get("contributions").is_none(),
            "contributions must be omitted without --complexity-breakdown"
        );
    }

    // With the flag, each finding carries a breakdown that reconstructs the
    // aggregate metrics exactly (sum of weights, +1 for cyclomatic).
    let with = crate::common::parse_analysis(&run_fallow(
        "health",
        "complexity-project",
        &[
            "--complexity",
            "--complexity-breakdown",
            "--max-cyclomatic",
            "1",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let findings = with
        .get("findings")
        .and_then(serde_json::Value::as_array)
        .expect("findings array");
    let mut saw_contributions = false;
    for f in findings {
        let Some(contribs) = f.get("contributions").and_then(serde_json::Value::as_array) else {
            continue;
        };
        saw_contributions = true;
        let sum = |metric: &str| -> u64 {
            contribs
                .iter()
                .filter(|c| c["metric"] == metric)
                .map(|c| c["weight"].as_u64().unwrap_or(0))
                .sum()
        };
        assert_eq!(
            sum("cyclomatic") + 1,
            f["cyclomatic"].as_u64().unwrap(),
            "cyclomatic contributions reconstruct the aggregate"
        );
        assert_eq!(
            sum("cognitive"),
            f["cognitive"].as_u64().unwrap(),
            "cognitive contributions reconstruct the aggregate"
        );
    }
    assert!(
        saw_contributions,
        "at least one finding should carry contributions with the flag"
    );
}

#[test]
fn health_svelte_await_then_shorthand_counts_both_states() {
    let dir = tempdir().expect("create temp dir");
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"svelte-await-shorthand-complexity","dependencies":{"svelte":"latest"}}"#,
    );
    write_file(
        &dir.path().join("src/App.svelte"),
        "{#await load() then value}\n<p>{value}</p>\n{/await}\n",
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--complexity-breakdown",
            "--max-cyclomatic",
            "1",
            "--max-cognitive",
            "1",
            "--report-only",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);

    let json = crate::common::parse_analysis(&output);
    let template = json["findings"]
        .as_array()
        .and_then(|findings| {
            findings
                .iter()
                .find(|finding| finding["name"] == "<template>")
        })
        .expect("Svelte template complexity finding");
    let kinds: Vec<&str> = template["contributions"]
        .as_array()
        .expect("complexity contributions")
        .iter()
        .filter_map(|contribution| contribution["kind"].as_str())
        .collect();

    assert_eq!(kinds, vec!["await", "await", "then", "then"]);
    assert_eq!(template["cyclomatic"], 3);
    assert_eq!(template["cognitive"], 2);

    let suppress = template["actions"]
        .as_array()
        .and_then(|actions| {
            actions
                .iter()
                .find(|action| action["type"] == "suppress-line")
        })
        .expect("standalone Svelte template suppress action");
    assert_eq!(
        suppress["comment"],
        "<!-- fallow-ignore-next-line complexity -->"
    );
    assert_eq!(suppress["placement"], "above-template-anchor-line");

    write_file(
        &dir.path().join("src/App.svelte"),
        "<!-- fallow-ignore-next-line complexity -->\n{#await load() then value}\n<p>{value}</p>\n{/await}\n",
    );
    let suppressed = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "1",
            "--max-cognitive",
            "1",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(suppressed.code, 0, "stderr: {}", suppressed.stderr);
    let suppressed_json = crate::common::parse_analysis(&suppressed);
    assert!(
        suppressed_json["findings"]
            .as_array()
            .is_none_or(|findings| findings
                .iter()
                .all(|finding| finding["name"] != "<template>")),
        "suppressed Svelte template should not emit a finding: {suppressed_json:#?}"
    );
}

#[test]
fn health_reports_angular_template_complexity() {
    let output = run_fallow(
        "health",
        "angular-template-complexity",
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    let template = findings
        .iter()
        .find(|finding| {
            finding["name"] == "<template>"
                && finding["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("permissions.component.html"))
        })
        .unwrap_or_else(|| panic!("expected template complexity finding, got: {findings:#?}"));

    assert!(
        template["cyclomatic"].as_u64().unwrap_or_default() > 3,
        "template should exceed cyclomatic threshold: {template:#?}"
    );
    assert!(
        template["cognitive"].as_u64().unwrap_or_default() > 3,
        "template should exceed cognitive threshold: {template:#?}"
    );
    let actions = template["actions"].as_array().expect("actions array");
    let suppress = actions
        .iter()
        .find(|action| action["type"] == "suppress-file")
        .unwrap_or_else(|| panic!("expected HTML suppress action, got: {actions:#?}"));
    assert_eq!(
        suppress["comment"],
        "<!-- fallow-ignore-file complexity -->"
    );
}

#[test]
fn health_emits_component_rollup_for_angular_component() {
    let output = run_fallow(
        "health",
        "angular-component-rollup",
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");

    let class_fn = findings
        .iter()
        .find(|finding| {
            finding["name"] == "handleClick"
                && finding["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("host-game.component.ts"))
        })
        .unwrap_or_else(|| panic!("expected class function finding, got: {findings:#?}"));
    let class_cyc = class_fn["cyclomatic"].as_u64().expect("class cyclomatic");
    let class_cog = class_fn["cognitive"].as_u64().expect("class cognitive");

    let template = findings
        .iter()
        .find(|finding| {
            finding["name"] == "<template>"
                && finding["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("host-game.component.html"))
        })
        .unwrap_or_else(|| panic!("expected template finding, got: {findings:#?}"));
    let template_cyc = template["cyclomatic"]
        .as_u64()
        .expect("template cyclomatic");
    let template_cog = template["cognitive"].as_u64().expect("template cognitive");

    let rollup = findings
        .iter()
        .find(|finding| {
            finding["name"] == "<component>"
                && finding["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("host-game.component.ts"))
        })
        .unwrap_or_else(|| panic!("expected <component> rollup, got: {findings:#?}"));
    assert_eq!(
        rollup["cyclomatic"].as_u64().unwrap(),
        class_cyc + template_cyc,
        "rollup cyclomatic must equal worst class cyc + template cyc"
    );
    assert_eq!(
        rollup["cognitive"].as_u64().unwrap(),
        class_cog + template_cog,
        "rollup cognitive must equal worst class cog + template cog"
    );

    let breakdown = rollup["component_rollup"]
        .as_object()
        .unwrap_or_else(|| panic!("expected component_rollup payload, got: {rollup:#?}"));
    assert_eq!(
        breakdown["class_worst_function"].as_str().unwrap(),
        "handleClick"
    );
    assert_eq!(breakdown["class_cyclomatic"].as_u64().unwrap(), class_cyc);
    assert_eq!(
        breakdown["template_cyclomatic"].as_u64().unwrap(),
        template_cyc
    );
    let template_path = breakdown["template_path"]
        .as_str()
        .expect("template_path field");
    assert!(
        template_path.ends_with("host-game.component.html"),
        "template_path must point at the .html template, got: {template_path:?}"
    );
    assert!(
        !template_path.starts_with('/') && !template_path.contains("/var/folders/"),
        "template_path must be project-relative (no absolute prefix), got: {template_path:?}"
    );

    let actions = rollup["actions"].as_array().expect("rollup actions array");
    let suppress = actions
        .iter()
        .find(|a| a["type"] == "suppress-line")
        .unwrap_or_else(|| panic!("expected suppress-line on rollup, got: {actions:#?}"));
    assert_eq!(
        suppress["placement"].as_str().unwrap(),
        "above-component-worst-method",
        "rollup suppression must declare its placement so consumers can render the right hint"
    );
}

/// Template units left the CRAP dimension (issue #2235): even with Istanbul
/// coverage loaded and a tested owning component, an Angular `.html` template
/// finding fires on complexity only and carries none of the coverage fields.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_angular_template_carries_no_crap_dimension() {
    let dir = tempdir().unwrap();
    let fixture = fixture_path("angular-template-complexity");
    super::common::copy_fixture_tree(&fixture, dir.path());

    write_file(
        &dir.path().join("package.json"),
        r#"{
            "name": "issue-2235-template-no-crap",
            "main": "src/main.ts",
            "dependencies": {
                "@angular/core": "^19.0.0",
                "@angular/platform-browser": "^19.0.0"
            },
            "devDependencies": {
                "jest": "^29.0.0"
            }
        }"#,
    );

    write_file(
        &dir.path().join("src/permissions.component.spec.ts"),
        "import { PermissionsComponent } from './permissions.component';\n\
         describe('PermissionsComponent', () => {\n  \
           it('exists', () => { expect(PermissionsComponent).toBeDefined(); });\n\
         });\n",
    );

    let component_ts = dir.path().join("src/permissions.component.ts");
    let coverage_path = dir.path().join("coverage/coverage-final.json");
    let mut coverage = serde_json::Map::new();
    coverage.insert(
        component_ts.to_string_lossy().into_owned(),
        serde_json::json!({
            "path": component_ts.to_string_lossy().into_owned(),
            "statementMap": {},
            "fnMap": {},
            "branchMap": {},
            "s": {},
            "f": {},
            "b": {}
        }),
    );
    write_file(
        &coverage_path,
        &serde_json::to_string(&coverage).expect("serialize coverage"),
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--file-scores",
            "--coverage",
            "coverage/coverage-final.json",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "30",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    let template = findings
        .iter()
        .find(|finding| {
            finding["name"] == "<template>"
                && finding["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("permissions.component.html"))
        })
        .unwrap_or_else(|| panic!("expected <template> finding, got: {findings:#?}"));

    let exceeded = template["exceeded"].as_str().expect("exceeded field");
    assert!(
        !exceeded.contains("crap"),
        "a template finding never fires on the CRAP dimension: {template:#?}"
    );
    for field in [
        "crap",
        "coverage_pct",
        "coverage_tier",
        "coverage_source",
        "inherited_from",
    ] {
        assert!(
            template[field].is_null(),
            "{field} must be absent on a template finding: {template:#?}"
        );
    }
    let actions = template["actions"]
        .as_array()
        .expect("actions array present on health finding");
    assert!(
        actions
            .iter()
            .all(|action| action["type"] != "increase-coverage" && action["type"] != "add-tests"),
        "coverage-leaning actions are meaningless on a unit with no CRAP dimension: {actions:#?}"
    );

    let html_score = json["file_scores"]
        .as_array()
        .expect("file_scores array")
        .iter()
        .find(|score| {
            score["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("permissions.component.html"))
        })
        .unwrap_or_else(|| panic!("expected a .html file score: {json:#?}"));
    assert!(
        (html_score["crap_max"].as_f64().unwrap_or(-1.0)).abs() < f64::EPSILON,
        "a module whose only unit is the template reports crap_max 0.0: {html_score:#?}"
    );
    assert_eq!(
        html_score["crap_above_threshold"].as_u64(),
        Some(0),
        "{html_score:#?}"
    );
}

#[test]
fn health_reports_angular_inline_template_complexity() {
    let output = run_fallow(
        "health",
        "angular-inline-template-complexity",
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    let template = findings
        .iter()
        .find(|finding| {
            finding["name"] == "<template>"
                && finding["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("host-game.component.ts"))
        })
        .unwrap_or_else(|| {
            panic!("expected inline template complexity finding, got: {findings:#?}")
        });

    assert!(
        template["cyclomatic"].as_u64().unwrap_or_default() > 3,
        "inline template should exceed cyclomatic threshold: {template:#?}"
    );
    assert!(
        template["cognitive"].as_u64().unwrap_or_default() > 3,
        "inline template should exceed cognitive threshold: {template:#?}"
    );
    assert_eq!(
        template["line"].as_u64(),
        Some(16),
        "inline template finding should anchor at the @Component decorator: {template:#?}"
    );
    let actions = template["actions"].as_array().expect("actions array");
    assert!(
        actions
            .iter()
            .any(|action| action["type"] == "suppress-line"),
        "inline template finding should expose a suppress-line action: {actions:#?}"
    );
    let suppress_line = actions
        .iter()
        .find(|action| action["type"] == "suppress-line")
        .expect("suppress-line action");
    assert_eq!(
        suppress_line["placement"].as_str(),
        Some("above-angular-decorator"),
        "inline template suppress-line should point at the decorator: {actions:#?}"
    );
    assert!(
        actions
            .iter()
            .all(|action| action["type"] != "suppress-file"),
        "inline template finding should not emit the HTML suppress-file action: {actions:#?}"
    );
}

#[test]
fn health_inline_template_complexity_can_be_suppressed() {
    let dir = tempdir().unwrap();
    let fixture = fixture_path("angular-inline-template-complexity");
    super::common::copy_fixture_tree(&fixture, dir.path());

    let component_path = dir.path().join("src/host-game.component.ts");
    let original = std::fs::read_to_string(&component_path).expect("read component");
    let prefixed = original.replacen(
        "@Component({",
        "// fallow-ignore-next-line complexity\n@Component({",
        1,
    );
    assert_ne!(
        original, prefixed,
        "fixture should contain a @Component decorator"
    );
    std::fs::write(&component_path, prefixed).expect("write suppressed component");

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "suppressed inline template should not fail health"
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array();
    assert!(
        findings.is_none_or(|arr| arr.iter().all(|f| f["name"] != "<template>")),
        "suppressed inline template should not emit a <template> finding: {json:#?}"
    );
}

#[test]
fn health_html_template_complexity_can_be_suppressed() {
    let dir = tempdir().unwrap();
    let fixture = fixture_path("angular-template-complexity");
    super::common::copy_fixture_tree(&fixture, dir.path());

    let template_path = dir.path().join("src/permissions.component.html");
    let original = std::fs::read_to_string(&template_path).expect("read template");
    std::fs::write(
        &template_path,
        format!("<!-- fallow-ignore-file complexity -->\n{original}"),
    )
    .expect("write suppressed template");

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "suppressed template should not fail health");
    let json = crate::common::parse_analysis(&output);
    assert!(
        json["findings"].as_array().is_none_or(Vec::is_empty),
        "suppressed template should not emit findings: {json:#?}"
    );
}

#[test]
fn health_save_baseline_creates_parent_directory() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"health-save","version":"1.0.0"}"#,
    );
    write_file(
        &dir.path().join("src/index.ts"),
        r"export function alpha(value: number): number {
  if (value > 10) return value * 2;
  return value + 1;
}
",
    );

    let baseline_path = dir.path().join("fallow-baselines/health.json");
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--targets",
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
    );
    let rendered = redact_all(&format!("{}\n{}", output.stdout, output.stderr), dir.path());
    assert_eq!(
        output.code, 0,
        "health save baseline should succeed: {rendered}"
    );
    assert!(
        baseline_path.exists(),
        "health save baseline should create nested file: {rendered}"
    );
}

/// Body of a single hotspot function, parameterized by name so a replacement
/// keeps the exact same metrics and finding category.
fn hotspot_source(name: &str) -> String {
    format!(
        "export const {name} = (values: number[]): number => {{
  let total = 0;
  for (const value of values) {{
    if (value > 10) {{
      if (value % 2 === 0) {{
        total += value;
      }} else if (value % 3 === 0) {{
        total -= value;
      }} else {{
        total += 1;
      }}
    }} else if (value < 0) {{
      total -= 1;
    }}
  }}
  return total;
}};
"
    )
}

fn hotspot_project(name: &str) -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"health-identity","version":"1.0.0"}"#,
    );
    write_file(&dir.path().join("src/index.ts"), &hotspot_source(name));
    dir
}

fn run_health_with_baseline(root: &Path, extra: &[&str]) -> crate::common::CommandOutput {
    let mut args = vec![
        "--complexity",
        "--max-cyclomatic",
        "3",
        "--max-crap",
        "10000",
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(extra);
    run_fallow_in_root("health", root, &args)
}

/// A project with `count` complexity findings whose health baseline was saved
/// while all of them existed, and whose source then keeps only `remaining` of
/// them, so `count - remaining` baseline entries match nothing on the next run.
fn rotted_health_baseline_project(count: usize, remaining: usize) -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"health-baseline-staleness","version":"1.0.0"}"#,
    );
    let sources = |n: usize| -> String {
        (0..n)
            .map(|index| hotspot_source(&format!("hotspot{index}")))
            .collect()
    };
    write_file(&dir.path().join("src/index.ts"), &sources(count));
    let baseline_path = dir.path().join("health-baseline.json");
    let saved = run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    assert_eq!(
        crate::common::parse_analysis(&saved)["findings"]
            .as_array()
            .map_or(0, Vec::len),
        count,
        "the saved baseline must hold exactly {count} findings: {}",
        redact_all(&saved.stdout, dir.path())
    );
    write_file(&dir.path().join("src/index.ts"), &sources(remaining));
    dir
}

/// Run `health --baseline` on a prepared fixture with human output, so the
/// advisory staleness warning is visible on stderr.
fn run_health_baseline_human(root: &Path, extra: &[&str]) -> crate::common::CommandOutput {
    let baseline_path = root.join("health-baseline.json");
    let mut args = vec![
        "--complexity",
        "--max-cyclomatic",
        "3",
        "--max-crap",
        "10000",
        "--baseline",
        baseline_path.to_str().unwrap(),
        "--baseline-mode",
        "identity",
    ];
    args.extend_from_slice(extra);
    run_fallow_in_root("health", root, &args)
}

#[test]
fn fail_on_stale_baseline_exits_one_on_a_stale_health_baseline() {
    let project = rotted_health_baseline_project(5, 4);
    let output = run_health_baseline_human(project.path(), &["--fail-on-stale-baseline"]);
    assert!(
        output
            .stderr
            .contains("Baseline gate failed: 1 of 5 entries"),
        "the gate names the stale share: {}",
        redact_all(&output.stderr, project.path())
    );
    assert!(
        output.stderr.contains("matched no current finding"),
        "the gate uses the health noun: {}",
        redact_all(&output.stderr, project.path())
    );
    assert!(
        !output.stderr.contains("partially stale"),
        "one stale entry out of five stays below the advisory threshold: {}",
        redact_all(&output.stderr, project.path())
    );
    assert_eq!(
        output.code,
        1,
        "the opt-in gate fails the run: {}",
        redact_all(&output.stderr, project.path())
    );
}

/// `--report-only` short-circuits every health gate, and the stale-baseline
/// gate is not an exception to that one rule.
/// `--report-only` is an explicit request never to fail, so the gate stands
/// down. It says so: a job that passes both flags and then goes green forever
/// has the same problem the gate exists to solve.
#[test]
fn health_stale_baseline_gate_says_why_it_stood_down_under_report_only() {
    let project = rotted_health_baseline_project(5, 4);
    let output = run_health_baseline_human(
        project.path(),
        &["--fail-on-stale-baseline", "--report-only"],
    );
    assert!(
        !output.stderr.contains("Baseline gate failed"),
        "--report-only never fails the run: {}",
        redact_all(&output.stderr, project.path())
    );
    assert!(
        output
            .stderr
            .contains("--fail-on-stale-baseline did not run"),
        "the run must name the reason the gate stood down: {}",
        redact_all(&output.stderr, project.path())
    );
    assert!(
        output.stderr.contains("--report-only"),
        "the reason must be --report-only: {}",
        redact_all(&output.stderr, project.path())
    );
    assert_eq!(
        output.code,
        0,
        "--report-only always exits 0: {}",
        redact_all(&output.stderr, project.path())
    );
    // Control: the same baseline fails the same run without --report-only, so
    // the stand-down above is a suppression and not a fresh baseline.
    let gated = run_health_baseline_human(project.path(), &["--fail-on-stale-baseline"]);
    assert_eq!(
        gated.code,
        1,
        "the baseline really is stale: {}",
        redact_all(&gated.stderr, project.path())
    );
}

/// A project whose complexity hotspots are split between a production source
/// file and a test file, with a health baseline saved from a full run, so the
/// baseline is fresh and only `--production` narrowing can make it look stale.
fn production_narrowed_health_baseline_project() -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"health-baseline-production","version":"1.0.0"}"#,
    );
    write_file(
        &dir.path().join("src/index.ts"),
        &format!(
            "{}{}",
            hotspot_source("shipped"),
            hotspot_source("alsoShipped")
        ),
    );
    write_file(
        &dir.path().join("src/index.test.ts"),
        &format!(
            "{}{}",
            hotspot_source("tested"),
            hotspot_source("alsoTested")
        ),
    );
    let baseline_path = dir.path().join("health-baseline.json");
    let saved = run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    assert_eq!(
        crate::common::parse_analysis(&saved)["findings"]
            .as_array()
            .map_or(0, Vec::len),
        4,
        "the saved baseline must hold every hotspot: {}",
        redact_all(&saved.stdout, dir.path())
    );
    dir
}

/// Production mode drops test, story and dev files before analysis, so a
/// whole-project baseline matches less of the run for a reason that is not
/// rot. `dead-code` and `dupes` already stand down there; health must too, or
/// the flag fails an unchanged project and advises a re-save that would delete
/// every entry production mode never looked at.
#[test]
fn health_stale_baseline_gate_says_why_it_stood_down_in_production_mode() {
    let project = production_narrowed_health_baseline_project();
    let full = run_health_baseline_human(project.path(), &["--fail-on-stale-baseline"]);
    assert_eq!(
        full.code,
        0,
        "the baseline is fresh on a whole-project run: {}",
        redact_all(&full.stderr, project.path())
    );

    let output = run_health_baseline_human(
        project.path(),
        &["--production", "--fail-on-stale-baseline"],
    );
    assert!(
        !output.stderr.contains("Baseline gate failed"),
        "a production run cannot judge a whole-project baseline: {}",
        redact_all(&output.stderr, project.path())
    );
    assert!(
        output
            .stderr
            .contains("--fail-on-stale-baseline did not run"),
        "the run must name the reason the gate stood down: {}",
        redact_all(&output.stderr, project.path())
    );
    assert_eq!(
        output.code,
        0,
        "an unchanged project must not fail its own gate: {}",
        redact_all(&output.stderr, project.path())
    );
}

/// CI reads `--format json`, so the gate has to reach the machine renderer
/// without touching the envelope it renders.
#[test]
fn health_stale_baseline_gate_leaves_json_output_unchanged() {
    let project = rotted_health_baseline_project(5, 4);
    let baseline_path = project.path().join("health-baseline.json");
    let run = |extra: &[&str]| -> crate::common::CommandOutput {
        let mut args = vec![
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ];
        args.extend_from_slice(extra);
        run_health_with_baseline(project.path(), &args)
    };
    let without = run(&[]);
    let with = run(&["--fail-on-stale-baseline"]);
    assert!(
        with.stderr.contains("Baseline gate failed: 1 of 5 entries"),
        "the JSON run names the stale share on stderr: {}",
        redact_all(&with.stderr, project.path())
    );
    assert_eq!(
        without.code,
        0,
        "the JSON run is green without the flag: {}",
        redact_all(&without.stderr, project.path())
    );
    assert_eq!(
        with.code,
        1,
        "the opt-in gate fails the JSON run: {}",
        redact_all(&with.stderr, project.path())
    );
    assert_eq!(
        canonical_report_without_gate_outcomes(&without),
        canonical_report_without_gate_outcomes(&with),
        "the gate moves nothing in the health envelope but its own armed-ness"
    );
    assert_eq!(
        parse_json(&without)["baseline_staleness"],
        parse_json(&with)["baseline_staleness"],
        "the staleness object stays flag-independent"
    );
}

/// A hotspot that replaces another hotspot in the same file and category is
/// invisible to the count baseline but reported in identity mode (#2010).
#[test]
fn health_identity_baseline_reports_replacement_hotspot() {
    let dir = hotspot_project("firstHotspot");
    let baseline_path = dir.path().join("health-baseline.json");
    let saved = run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    assert!(
        baseline_path.exists(),
        "saving a health baseline should write the file: {}",
        redact_all(&saved.stderr, dir.path())
    );

    write_file(
        &dir.path().join("src/index.ts"),
        &hotspot_source("replacementHotspot"),
    );

    let count_mode = run_health_with_baseline(
        dir.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--fail-on-issues",
        ],
    );
    assert_eq!(
        count_mode.code,
        0,
        "count mode keeps the per-file allowance: {}",
        redact_all(&count_mode.stdout, dir.path())
    );

    let identity_mode = run_health_with_baseline(
        dir.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
            "--fail-on-issues",
        ],
    );
    let json = crate::common::parse_analysis(&identity_mode);
    let findings = json["findings"].as_array().expect("findings array");
    assert_eq!(
        findings.len(),
        1,
        "identity mode should report the replacement: {json:#?}"
    );
    assert_eq!(findings[0]["name"], "replacementHotspot");
    assert_eq!(identity_mode.code, 1, "identity mode should fail the gate");
}

/// The mode chosen at save time decides which buckets land on disk: an identity
/// save writes count and identity buckets, a count save writes count buckets
/// only (#2010).
#[test]
fn health_baseline_save_mode_controls_written_buckets() {
    let dir = hotspot_project("firstHotspot");
    let count_path = dir.path().join("count-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &["--save-baseline", count_path.to_str().unwrap()],
    );
    let count_baseline: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&count_path).unwrap()).unwrap();
    assert!(
        !count_baseline["finding_counts"]
            .as_object()
            .expect("count baseline should carry count buckets")
            .is_empty(),
        "count save should record count buckets: {count_baseline:#?}"
    );
    assert!(
        count_baseline.get("identity_finding_counts").is_none(),
        "count save must not record identity buckets: {count_baseline:#?}"
    );

    let identity_path = dir.path().join("identity-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            identity_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    let identity_baseline: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&identity_path).unwrap()).unwrap();
    assert!(
        !identity_baseline["finding_counts"]
            .as_object()
            .expect("identity baseline should also carry count buckets")
            .is_empty(),
        "identity save should stay readable in count mode: {identity_baseline:#?}"
    );
    assert!(
        !identity_baseline["identity_finding_counts"]
            .as_object()
            .expect("identity baseline should carry identity buckets")
            .is_empty(),
        "identity save should record identity buckets: {identity_baseline:#?}"
    );
}

/// A file another command saved carries no identity buckets either. Without the
/// recognition check, `--baseline-mode identity` rejects it and asks for a re-save
/// in identity mode, which is the wrong remedy. Its own baseline without those
/// buckets still exits 2, because there the remedy is right.
#[test]
fn identity_mode_names_another_commands_baseline_instead_of_the_missing_buckets() {
    let dir = hotspot_project("firstHotspot");
    // A real count-mode health baseline with a rewritten `kind`, which is the
    // shape the exception exists for. The file carries count buckets, so the
    // missing-identities rule holds on it, and `kind` names another command. A
    // baseline from a later release arrives the same way.
    let own_count_mode = dir.path().join("own-count-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &["--save-baseline", own_count_mode.to_str().unwrap()],
    );
    let foreign = dir.path().join("foreign-kind-baseline.json");
    let mut body: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&own_count_mode).unwrap()).unwrap();
    assert!(
        !body["finding_counts"]
            .as_object()
            .expect("a count-mode save records count buckets")
            .is_empty(),
        "the fixture has to carry count buckets, or the identity rule never applies: {body}"
    );
    body["kind"] = serde_json::Value::String("dupes".to_owned());
    write_file(&foreign, &serde_json::to_string(&body).unwrap());

    let output = run_health_with_baseline(
        dir.path(),
        &[
            "--baseline",
            foreign.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    let rendered = redact_all(&format!("{}\n{}", output.stdout, output.stderr), dir.path());
    // Exit 1 is the default findings gate on a baseline that suppressed nothing.
    // Exit 2 would be the identity rejection, which is what must not happen.
    assert_ne!(
        output.code, 2,
        "a file this command never wrote is reported, not fatal: {rendered}"
    );
    let envelope = parse_json(&output);
    assert_eq!(
        envelope["baseline_staleness"]["unrecognised_format"],
        serde_json::Value::Bool(true),
        "{envelope}"
    );
    assert!(
        !rendered.contains("carries no finding identities"),
        "the identity advice is the wrong remedy for another command's file: {rendered}"
    );
    assert!(
        output
            .stderr
            .contains("`fallow dupes` saved the baseline at"),
        "the note names the command that wrote it: {}",
        output.stderr
    );

    let rejected = run_health_with_baseline(
        dir.path(),
        &[
            "--baseline",
            own_count_mode.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    let rejected_text = redact_all(
        &format!("{}\n{}", rejected.stdout, rejected.stderr),
        dir.path(),
    );
    assert_eq!(
        rejected.code, 2,
        "its own baseline without identities still cannot be compared: {rejected_text}"
    );
    assert!(
        rejected_text.contains("carries no finding identities"),
        "and there the re-save advice is the right remedy: {rejected_text}"
    );
}

/// A defaulted count save must not clobber a baseline that carries identity
/// buckets: forgetting `--baseline-mode identity` on a re-save would silently
/// drop them and only fail later, in CI, on the next identity comparison
/// (#2062).
#[test]
fn health_count_save_refuses_to_overwrite_identity_baseline() {
    let dir = hotspot_project("firstHotspot");
    let baseline_path = dir.path().join("health-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    let saved_bytes = std::fs::read_to_string(&baseline_path).unwrap();

    let refused = run_health_with_baseline(
        dir.path(),
        &["--save-baseline", baseline_path.to_str().unwrap()],
    );
    let rendered = redact_all(
        &format!("{}\n{}", refused.stdout, refused.stderr),
        dir.path(),
    );
    assert_eq!(refused.code, 2, "defaulted count save should refuse");
    assert!(
        rendered.contains("refusing to overwrite health baseline"),
        "error should name the refusal: {rendered}"
    );
    assert!(
        rendered.contains("--baseline-mode count"),
        "error should document the explicit downgrade override: {rendered}"
    );
    assert_eq!(
        std::fs::read_to_string(&baseline_path).unwrap(),
        saved_bytes,
        "a refused save must leave the identity baseline untouched"
    );

    let identity_resave = run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    assert_ne!(
        identity_resave.code,
        2,
        "an identity re-save over an identity baseline stays allowed: {}",
        redact_all(&identity_resave.stderr, dir.path())
    );
}

/// Passing `--baseline-mode count` explicitly expresses intent to downgrade,
/// so the overwrite guard steps aside (#2062).
#[test]
fn health_explicit_count_save_downgrades_identity_baseline() {
    let dir = hotspot_project("firstHotspot");
    let baseline_path = dir.path().join("health-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );

    let downgraded = run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "count",
        ],
    );
    assert_ne!(
        downgraded.code,
        2,
        "explicit count mode should overwrite: {}",
        redact_all(&downgraded.stderr, dir.path())
    );
    let baseline: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&baseline_path).unwrap()).unwrap();
    assert!(
        baseline.get("identity_finding_counts").is_none(),
        "explicit count save should drop identity buckets: {baseline:#?}"
    );
}

/// Identity mode must stay quiet when the same hotspot only moves down the file.
#[test]
fn health_identity_baseline_survives_line_shifts() {
    let dir = hotspot_project("firstHotspot");
    let baseline_path = dir.path().join("health-baseline.json");
    run_health_with_baseline(
        dir.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );

    write_file(
        &dir.path().join("src/index.ts"),
        &format!(
            "export const untouched = 1;\nexport const alsoUntouched = 2;\n\n{}",
            hotspot_source("firstHotspot")
        ),
    );

    let output = run_health_with_baseline(
        dir.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
            "--fail-on-issues",
        ],
    );
    assert_eq!(
        output.code,
        0,
        "a line shift must not reopen a baselined hotspot: {}",
        redact_all(&output.stdout, dir.path())
    );
}

#[test]
fn health_exits_1_when_threshold_exceeded() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &[
            "--max-cyclomatic",
            "3",
            "--complexity",
            "--fail-on-issues",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 1,
        "health should exit 1 when complexity exceeds threshold"
    );
}

/// With a high `--max-crap`, no function should trigger a CRAP finding and the
/// summary's `max_crap_threshold` must reflect the CLI override.
#[test]
fn health_exits_0_when_crap_below_threshold() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &[
            "--max-cyclomatic",
            "99",
            "--max-crap",
            "10000",
            "--complexity",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "health should exit 0 when CRAP stays below a very high threshold"
    );
    let json: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(
        json["summary"]["max_crap_threshold"].as_f64(),
        Some(10_000.0),
        "summary should echo the CLI-supplied threshold"
    );
}

/// With a very low `--max-crap`, every nontrivial function should become a
/// finding and the command must exit 1.
#[test]
fn health_exits_1_when_crap_threshold_exceeded() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &[
            "--max-cyclomatic",
            "9999",
            "--max-cognitive",
            "9999",
            "--max-crap",
            "1",
            "--complexity",
            "--fail-on-issues",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 1,
        "health should exit 1 when any function has CRAP >= 1"
    );
    let json: serde_json::Value = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    assert!(
        !findings.is_empty(),
        "crap-triggered run should emit at least one finding"
    );
    let any_crap = findings
        .iter()
        .any(|f| f.get("crap").and_then(|v| v.as_f64()).is_some());
    assert!(
        any_crap,
        "at least one finding should carry a populated `crap` score when --max-crap triggered"
    );
}

#[test]
fn health_score_flag_shows_score() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--score", "--format", "json", "--quiet"],
    );
    let json = parse_json(&output);
    assert!(
        json.get("score").is_some() || json.get("health_score").is_some(),
        "health --score should include score data"
    );
    let penalties = json["health_score"]["penalties"]
        .as_object()
        .expect("health --score should include penalty breakdown");
    assert!(
        !penalties.contains_key("hotspots"),
        "health --score should not run churn-backed hotspot analysis unless --hotspots is requested"
    );
    assert!(
        json.get("file_scores").is_none(),
        "health --score should not render file_scores"
    );
    assert!(
        json.get("coverage_gaps").is_none(),
        "health --score should not render coverage_gaps"
    );
    assert!(
        json.get("hotspot_summary").is_none(),
        "health --score should not render hotspot summaries"
    );
    assert!(
        json.get("vital_signs").is_none(),
        "health --score should not render vital signs"
    );
}

#[test]
fn health_vital_signs_carry_render_fan_in_on_react_project() {
    // Descriptive component render fan-in (the component-graph analogue of module
    // fan-in) is computed whenever React is declared and surfaced under the
    // existing `vital_signs` block (no flag, no rule).
    let output = run_fallow("health", "render-fan-in", &["--format", "json", "--quiet"]);
    let json = parse_json(&output);
    let vital = json
        .get("vital_signs")
        .expect("health renders vital_signs by default");
    assert_eq!(
        vital
            .get("max_render_fan_in")
            .and_then(serde_json::Value::as_u64),
        Some(3),
        "the headline is the honest DISTINCT-PARENTS count (Button = 3 parents), \
         not the inflated render-site count (6): {vital}"
    );
    // The located top-N is sorted by distinct_parents descending: Button (3) leads.
    let top = vital
        .get("top_render_fan_in")
        .and_then(serde_json::Value::as_array)
        .expect("top_render_fan_in present on a React project");
    let first = &top[0];
    assert_eq!(
        first.get("component").and_then(serde_json::Value::as_str),
        Some("Button"),
        "the top entry is sorted by distinct_parents desc (Button leads): {vital}"
    );
    assert_eq!(
        first
            .get("distinct_parents")
            .and_then(serde_json::Value::as_u64),
        Some(3),
        "Button's headline axis is distinct_parents = 3: {vital}"
    );
    assert_eq!(
        first
            .get("render_sites")
            .and_then(serde_json::Value::as_u64),
        Some(6),
        "render_sites is kept as secondary 'incl. repeats' context (6): {vital}"
    );
    // No test-file component (the fixture's __tests__/Button.test.tsx Page) leaks
    // into the located list.
    assert!(
        !top.iter()
            .any(|c| c.get("component").and_then(serde_json::Value::as_str) == Some("Page")),
        "a component defined in a test file must not appear in top_render_fan_in: {vital}"
    );
    assert!(
        vital.get("p95_render_fan_in").is_some(),
        "p95_render_fan_in is present on a React project: {vital}"
    );
    let high_pct = vital
        .get("render_fan_in_high_pct")
        .and_then(serde_json::Value::as_f64)
        .expect("render_fan_in_high_pct present on a React project");
    assert!(
        high_pct.is_finite() && (0.0..=100.0).contains(&high_pct),
        "render_fan_in_high_pct is a finite percentage: {high_pct}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_score_save_snapshot_keeps_hotspot_vital_signs() {
    let temp = tempdir().expect("create temp dir");
    let root = temp.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"health-score-snapshot","version":"1.0.0","type":"module"}"#,
    );
    write_file(
        &root.join("src/index.ts"),
        "export function risky(x: number) { if (x > 1) { if (x > 2) { if (x > 3) { if (x > 4) { if (x > 5) { return x; } } } } } return 0; }\n",
    );
    git(root, &["init"]);
    git(root, &["config", "user.email", "review@example.test"]);
    git(root, &["config", "user.name", "Review"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    write_file(
        &root.join("src/index.ts"),
        "export function risky(x: number) { if (x > 1) { if (x > 2) { if (x > 3) { if (x > 4) { if (x > 5) { if (x > 6) { return x; } } } } } } return 0; }\n",
    );
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "increase churn"]);

    let score_only = run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--min-commits",
            "1",
            "--since",
            "10y",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let score_json = parse_json(&score_only);
    assert!(
        !score_json["health_score"]["penalties"]
            .as_object()
            .expect("score penalties")
            .contains_key("hotspots"),
        "plain --score should not compute churn-backed hotspot penalties"
    );

    let snapshot = run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--save-snapshot",
            "--min-commits",
            "1",
            "--since",
            "10y",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let snapshot_json = parse_json(&snapshot);
    assert!(
        snapshot_json["health_score"]["penalties"]
            .as_object()
            .expect("snapshot score penalties")
            .contains_key("hotspots"),
        "snapshot score should include the hotspot penalty when hotspot vitals were computed"
    );

    let snapshot_dir = root.join(".fallow/snapshots");
    let snapshot_path = std::fs::read_dir(&snapshot_dir)
        .expect("read snapshot dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .expect("snapshot json should be saved");
    let saved_snapshot: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(snapshot_path).expect("read snapshot"))
            .expect("parse snapshot json");
    assert_eq!(
        saved_snapshot["vital_signs"]["hotspot_count"].as_u64(),
        Some(1),
        "--score --save-snapshot should still save hotspot vital signs"
    );

    let trend = run_fallow_in_root(
        "health",
        root,
        &[
            "--trend",
            "--min-commits",
            "1",
            "--since",
            "10y",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let trend_json = parse_json(&trend);
    let trend_metrics = trend_json["health_trend"]["metrics"]
        .as_array()
        .expect("trend metrics");
    assert!(
        trend_metrics
            .iter()
            .any(|metric| metric["name"] == "hotspot_count"),
        "--trend should compare hotspot counts from complete snapshot data"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_baseline_partial_overflow_does_not_emit_stale_baseline_warning() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"baseline-health-repro","type":"module"}"#,
    );
    write_file(
        &dir.path().join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2020","module":"ES2020","strict":true},"include":["src"]}"#,
    );
    write_file(
        &dir.path().join("src/index.ts"),
        r#"export function alpha(items: number[]): string {
  let result = "";
  for (let i = 0; i < items.length; i++) {
    if (items[i] % 2 === 0) {
      if (items[i] % 3 === 0) {
        if (items[i] % 5 === 0) { result += "fizzbuzz"; }
        else { result += "fizz"; }
      } else if (items[i] % 5 === 0) { result += "buzz"; }
      else { result += String(items[i]); }
    } else {
      if (items[i] % 7 === 0) { result += "lucky"; }
      else if (items[i] > 50) {
        if (items[i] < 75) { result += "mid"; }
        else { result += "high"; }
      } else { result += "low"; }
    }
  }
  return result;
}"#,
    );

    let baseline_path = dir.path().join("health-baseline.json");
    let baseline_path_str = baseline_path
        .to_str()
        .expect("baseline path should be valid UTF-8");

    let save = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--save-baseline",
            baseline_path_str,
        ],
    );
    let save_output = redact_all(&format!("{}\n{}", save.stdout, save.stderr), dir.path());
    assert!(
        save.code == 0 || save.code == 1,
        "save baseline should not crash: {save_output}"
    );
    assert!(
        baseline_path.exists(),
        "save baseline should create the baseline file: {save_output}"
    );
    assert!(
        save_output.contains("Saved health baseline to"),
        "save baseline should confirm the write: {save_output}"
    );

    write_file(
        &dir.path().join("src/index.ts"),
        r#"export function alpha(items: number[]): string {
  let result = "";
  for (let i = 0; i < items.length; i++) {
    if (items[i] % 2 === 0) {
      if (items[i] % 3 === 0) {
        if (items[i] % 5 === 0) { result += "fizzbuzz"; }
        else { result += "fizz"; }
      } else if (items[i] % 5 === 0) { result += "buzz"; }
      else { result += String(items[i]); }
    } else {
      if (items[i] % 7 === 0) { result += "lucky"; }
      else if (items[i] > 50) {
        if (items[i] < 75) { result += "mid"; }
        else { result += "high"; }
      } else { result += "low"; }
    }
  }
  return result;
}

export function beta(items: number[]): string {
  let result = "";
  for (let i = 0; i < items.length; i++) {
    if (items[i] % 2 === 0) {
      if (items[i] % 3 === 0) {
        if (items[i] % 5 === 0) { result += "fizzbuzz"; }
        else { result += "fizz"; }
      } else if (items[i] % 5 === 0) { result += "buzz"; }
      else { result += String(items[i]); }
    } else {
      if (items[i] % 7 === 0) { result += "lucky"; }
      else if (items[i] > 50) {
        if (items[i] < 75) { result += "mid"; }
        else { result += "high"; }
      } else { result += "low"; }
    }
  }
  return result;
}"#,
    );

    let load = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--complexity",
            "--max-cyclomatic",
            "3",
            "--max-cognitive",
            "3",
            "--baseline",
            baseline_path_str,
        ],
    );
    let combined = redact_all(&format!("{}\n{}", load.stdout, load.stderr), dir.path());
    assert_eq!(
        load.code, 1,
        "baseline load should still report the overflowing findings: {combined}"
    );
    assert!(
        combined.contains("alpha") && combined.contains("beta"),
        "expected overflow run to still report both functions: {combined}"
    );
    assert!(
        !combined.contains("Warning: health baseline has"),
        "partial-overflow baseline should not look stale: {combined}"
    );
}

#[test]
fn health_score_flag_with_config_error_fails_without_rendering_coverage_gaps() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_path = dir.path().join("fallow.json");
    write_file(
        &config_path,
        r#"{
  "rules": {
    "coverage-gaps": "error"
  }
}
"#,
    );

    let root = fixture_path("production-mode");
    let output = crate::common::run_fallow_in_root(
        "health",
        &root,
        &[
            "--config",
            config_path.to_str().expect("config path should be utf-8"),
            "--score",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 1,
        "coverage-gaps=error should still fail score-only health runs"
    );

    let json = parse_json(&output);
    assert!(
        json.get("coverage_gaps").is_none(),
        "gate-only coverage gaps should not be rendered in score-only output"
    );
}

#[test]
fn health_file_scores_include_vue_sfc_files() {
    let output = run_fallow(
        "health",
        "vue-split-type-value-export",
        &["--file-scores", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "health should score Vue SFC files");

    let json = parse_json(&output);
    let file_scores = json["file_scores"]
        .as_array()
        .expect("health --file-scores should include file_scores");

    assert!(
        file_scores.iter().any(|score| {
            score.get("path").and_then(serde_json::Value::as_str) == Some("src/App.vue")
        }),
        "Vue SFC files should be included in file_scores: {file_scores:?}"
    );
}

#[test]
fn health_complexity_reports_vue_sfc_functions() {
    let output = run_fallow(
        "health",
        "vue-split-type-value-export",
        &[
            "--complexity",
            "--max-cyclomatic",
            "0",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 1,
        "health should report Vue SFC complexity findings"
    );

    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"]
        .as_array()
        .expect("health --complexity should include findings");

    assert!(
        findings.iter().any(|finding| {
            finding.get("path").and_then(serde_json::Value::as_str) == Some("src/App.vue")
                && finding.get("name").and_then(serde_json::Value::as_str) == Some("isStatus")
        }),
        "Vue SFC functions should surface as health findings: {findings:?}"
    );
}

#[test]
fn health_coverage_gaps_flag_reports_runtime_gaps() {
    let output = run_fallow(
        "health",
        "coverage-gaps",
        &["--coverage-gaps", "--format", "json", "--quiet"],
    );
    assert_eq!(
        output.code, 0,
        "health --coverage-gaps defaults to warn severity (exit 0)"
    );

    let json = parse_json(&output);
    let coverage = json
        .get("coverage_gaps")
        .expect("health --coverage-gaps should include coverage_gaps");
    let files = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array");
    let exports = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array");

    let file_names: Vec<String> = files
        .iter()
        .filter_map(|item| item.get("path").and_then(serde_json::Value::as_str))
        .map(|p| p.replace('\\', "/"))
        .collect();
    assert!(
        file_names
            .iter()
            .any(|path| path.ends_with("src/setup-only.ts")),
        "setup-only.ts should remain untested even when referenced by test setup: {file_names:?}"
    );
    assert!(
        file_names
            .iter()
            .any(|path| path.ends_with("src/fixture-only.ts")),
        "fixture-only.ts should remain untested even when referenced by a fixture: {file_names:?}"
    );
    assert!(
        !file_names
            .iter()
            .any(|path| path.ends_with("src/covered.ts")),
        "covered.ts should not be reported as an untested file: {file_names:?}"
    );

    let export_names: Vec<_> = exports
        .iter()
        .filter_map(|item| item.get("export_name").and_then(serde_json::Value::as_str))
        .collect();
    assert!(
        !export_names.contains(&"covered"),
        "covered should not be reported as an untested export: {export_names:?}"
    );
    assert!(
        !export_names.contains(&"indirectlyCovered"),
        "exports already reported as dead code should be excluded from coverage gaps: {export_names:?}"
    );
}

#[test]
fn health_coverage_gaps_exclude_vitest_replacement_targets() {
    let output = run_fallow(
        "health",
        "issue-2031-mocked-test-reachability",
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 0,
        "coverage gaps default to warn severity: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("coverage_gaps should be an object");
    let summary = coverage["summary"]
        .as_object()
        .expect("coverage_gaps.summary should be an object");
    assert_eq!(summary["runtime_files"].as_u64(), Some(3));
    assert_eq!(
        summary["covered_files"].as_u64(),
        Some(1),
        "only the real wrapper executes through the test root"
    );

    let file_names: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    assert!(
        file_names
            .iter()
            .any(|path| path.ends_with("src/dependency.ts")),
        "the replaced dependency should remain an untested runtime file: {file_names:?}"
    );
    assert!(
        !file_names
            .iter()
            .any(|path| path.ends_with("src/wrapper.ts")),
        "the wrapper itself should remain test-covered: {file_names:?}"
    );

    let export_names: Vec<_> = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .filter_map(|item| item["export_name"].as_str())
        .collect();
    assert!(
        export_names.contains(&"renderDependency"),
        "the replacement must not cover the real dependency export: {export_names:?}"
    );
    assert!(
        !export_names.contains(&"renderWrapper"),
        "the directly tested wrapper export should remain covered: {export_names:?}"
    );
}

#[test]
fn health_coverage_gaps_keep_top_level_runtime_statements_on_cold_and_warm_runs() {
    let dir = tempdir().expect("create temp dir");
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"type-only-runtime-statements","private":true,"type":"module","main":"src/entry.ts"}"#,
    );
    write_file(
        &dir.path().join("src/entry.ts"),
        "import './expressions'; import './await'; import './local'; import './class';\n\
         import './control'; import './types'; import './ambient';\n\
         import './reexport-inline'; import './reexport-all';\n\
         export const entry = 1;\n",
    );
    for (name, source) in [
        (
            "expressions",
            "globalThis.foo = 1; console.log('init'); export type A = string;",
        ),
        ("await", "await Promise.resolve(); export type A = string;"),
        (
            "local",
            "const initialized = Date.now(); export type A = string;",
        ),
        (
            "class",
            "class Setup { static { console.log('init'); } } export type A = string;",
        ),
        ("control", "export const value = 1;"),
        (
            "types",
            "namespace Shapes { export interface Shape {} } export type A = string;",
        ),
        (
            "ambient",
            "declare const value: string; declare class Shape {} export type A = string;",
        ),
        ("reexport-inline", "export { type A } from './types';"),
        ("reexport-all", "export type * from './types';"),
    ] {
        write_file(&dir.path().join(format!("src/{name}.ts")), source);
    }

    for args in [
        vec![
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
        vec!["--coverage-gaps", "--format", "json", "--quiet"],
        vec!["--coverage-gaps", "--format", "json", "--quiet"],
    ] {
        let output = run_fallow_in_root("health", dir.path(), &args);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let json = parse_json(&output);
        let coverage = &json["coverage_gaps"];
        let mut files: Vec<_> = coverage["files"]
            .as_array()
            .expect("coverage files")
            .iter()
            .map(|item| item["path"].as_str().expect("file path").replace('\\', "/"))
            .collect();
        files.sort_unstable();
        assert_eq!(
            files,
            [
                "src/await.ts",
                "src/class.ts",
                "src/control.ts",
                "src/entry.ts",
                "src/expressions.ts",
                "src/local.ts"
            ],
            "runtime statements must keep type-exporting modules in coverage; erased declarations must stay excluded"
        );
        assert_eq!(coverage["summary"]["runtime_files"], 6);
        assert_eq!(coverage["summary"]["covered_files"], 0);
    }
    assert!(dir.path().join(".fallow").exists());
}

/// The coverage gaps of the `type-only-test-reach` fixture.
///
/// `typed.ts` has only an `import type` from the test, so the test does not
/// reach it and does not reach its value import `format.ts`. `shapes.ts`
/// declares only types, so it is not a runtime file.
fn assert_type_only_test_reach_gaps(coverage: &serde_json::Value) {
    assert_eq!(coverage["summary"]["runtime_files"].as_u64(), Some(5));
    assert_eq!(coverage["summary"]["covered_files"].as_u64(), Some(2));

    let mut file_paths: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    file_paths.sort_unstable();
    assert_eq!(
        file_paths,
        ["src/entry.ts", "src/format.ts", "src/typed.ts"],
        "an import type gives no file test reach, and a type-only file is never untested"
    );

    let mut export_names: Vec<_> = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .filter_map(|item| item["export_name"].as_str())
        .collect();
    export_names.sort_unstable();
    assert_eq!(
        export_names,
        ["format", "renderEntry", "shaped", "typed"],
        "a test reference used only as a type does not cover the export"
    );
}

#[test]
fn health_coverage_gaps_type_only_re_exports_are_stable_on_a_warm_cache() {
    let dir = tempdir().expect("create temp dir");
    super::common::copy_fixture_tree(&fixture_path("type-only-re-export-gaps"), dir.path());
    let args = ["--coverage-gaps", "--format", "json", "--quiet"];

    let cold = run_fallow_in_root("health", dir.path(), &args);
    let warm = run_fallow_in_root("health", dir.path(), &args);
    assert!(
        dir.path().join(".fallow").exists(),
        "the cold run should write a cache"
    );

    for output in [&cold, &warm] {
        assert_eq!(
            output.code, 0,
            "coverage gaps default to warn: {}",
            output.stderr
        );
        assert_type_only_re_export_gaps(&parse_json(output)["coverage_gaps"]);
    }
}

/// The coverage gaps of the `type-only-re-export-gaps` fixture.
///
/// `src/index.ts` re-exports types without the `type` keyword: directly, through
/// `chain.ts`, as a local forward of an import, as a default interface, and as
/// a class that `hidden-class.ts` re-exports with `export type`. None of these
/// is a runtime export, and `chain.ts` declares only types. A class, an enum,
/// a `const` with a type of the same name, a function, and a re-export from an
/// unresolved package stay runtime exports. `external-only.ts` has only such a
/// re-export, so it stays a runtime file.
fn assert_type_only_re_export_gaps(coverage: &serde_json::Value) {
    let mut exports: Vec<_> = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .map(|item| {
            format!(
                "{}:{}",
                item["path"].as_str().unwrap_or_default().replace('\\', "/"),
                item["export_name"].as_str().unwrap_or_default()
            )
        })
        .collect();
    exports.sort_unstable();
    assert_eq!(
        exports,
        [
            "src/both.ts:Both",
            "src/enum.ts:Mode",
            "src/external-only.ts:other",
            "src/index.ts:Both",
            "src/index.ts:Klass",
            "src/index.ts:Mode",
            "src/index.ts:external",
            "src/index.ts:other",
            "src/index.ts:plainValue",
            "src/klass.ts:Klass",
            "src/mixed.ts:runMixed",
            "src/value.ts:plainValue",
        ],
        "a re-export that resolves only to a type is not a runtime export"
    );

    let mut files: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .map(|item| {
            (
                item["path"].as_str().unwrap_or_default().replace('\\', "/"),
                item["value_export_count"].as_u64(),
            )
        })
        .collect();
    files.sort_unstable();
    let expected: Vec<_> = [
        ("src/both.ts", 1),
        ("src/enum.ts", 1),
        ("src/external-only.ts", 1),
        ("src/index.ts", 6),
        ("src/klass.ts", 1),
        ("src/mixed.ts", 1),
        ("src/value.ts", 1),
    ]
    .into_iter()
    .map(|(path, count)| (path.to_string(), Some(count)))
    .collect();
    assert_eq!(
        files, expected,
        "a file that re-exports only types is not a runtime file"
    );
}

#[test]
fn health_coverage_gaps_type_only_test_reach_is_stable_on_a_warm_cache() {
    let dir = tempdir().expect("create temp dir");
    super::common::copy_fixture_tree(&fixture_path("type-only-test-reach"), dir.path());
    let args = ["--coverage-gaps", "--format", "json", "--quiet"];

    let cold = run_fallow_in_root("health", dir.path(), &args);
    let warm = run_fallow_in_root("health", dir.path(), &args);
    assert!(
        dir.path().join(".fallow").exists(),
        "the cold run should write a cache"
    );

    for output in [&cold, &warm] {
        assert_eq!(
            output.code, 0,
            "coverage gaps default to warn: {}",
            output.stderr
        );
        assert_type_only_test_reach_gaps(&parse_json(output)["coverage_gaps"]);
    }
}

#[test]
fn health_crap_estimation_ignores_type_only_test_references() {
    let output = run_fallow(
        "health",
        "type-only-test-reach",
        &[
            "--max-crap",
            "1",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 1,
        "the low CRAP threshold should surface findings: {}",
        output.stderr
    );

    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    let crap_for = |path: &str, name: &str| {
        findings
            .iter()
            .find(|finding| {
                finding["name"] == name
                    && finding["path"]
                        .as_str()
                        .is_some_and(|candidate| candidate.replace('\\', "/") == path)
            })
            .unwrap_or_else(|| panic!("expected {path}:{name} finding, got: {findings:#?}"))
    };
    let called = crap_for("src/called.ts", "called");
    let typed = crap_for("src/typed.ts", "typed");
    let format = crap_for("src/format.ts", "format");
    let shaped = crap_for("src/shaped.ts", "shaped");

    assert_eq!(called["coverage_tier"], "high");
    assert_eq!(called["crap"].as_f64(), Some(1.0));
    assert_eq!(
        typed["coverage_tier"], "none",
        "an import type must not make the file test-reachable: {typed:#?}"
    );
    assert_eq!(typed["crap"].as_f64(), Some(2.0));
    assert_eq!(
        format["coverage_tier"], "none",
        "test reach must not pass on through an import type: {format:#?}"
    );
    assert_eq!(format["crap"].as_f64(), Some(2.0));
    assert_eq!(
        shaped["coverage_tier"], "partial",
        "a plain import used only as a type must not give the direct test estimate: {shaped:#?}"
    );
    assert_eq!(shaped["crap"].as_f64(), Some(1.2));
}

#[test]
fn health_coverage_gaps_keep_do_mock_targets_covered() {
    // Pinned decision for issue #2082: `vi.doMock` never masks test
    // reachability (unhoisted, order-sensitive, may run conditionally inside a
    // test callback), so the dependency keeps its coverage credit even though
    // the doMock factory is provably closed.
    let output = run_fallow(
        "health",
        "issue-2082-domock-test-reachability",
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 0,
        "coverage gaps default to warn severity: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("coverage_gaps should be an object");
    let summary = coverage["summary"]
        .as_object()
        .expect("coverage_gaps.summary should be an object");
    assert_eq!(summary["runtime_files"].as_u64(), Some(3));
    assert_eq!(
        summary["covered_files"].as_u64(),
        Some(2),
        "both the wrapper and the doMock'd dependency stay test-covered"
    );

    let file_names: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    assert!(
        !file_names
            .iter()
            .any(|path| path.ends_with("src/dependency.ts")),
        "a doMock'd dependency must keep coverage credit (doMock never masks): {file_names:?}"
    );
    assert!(
        !file_names
            .iter()
            .any(|path| path.ends_with("src/wrapper.ts")),
        "the dynamically imported wrapper should be test-covered: {file_names:?}"
    );
}

#[test]
fn health_vitest_unmock_restores_coverage_and_crap_credit() {
    let coverage_output = run_fallow(
        "health",
        "issue-2031-unmocked-test-reachability",
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        coverage_output.code, 0,
        "coverage gaps default to warn severity: {}",
        coverage_output.stderr
    );

    let coverage_json = crate::common::parse_analysis(&coverage_output);
    let coverage = coverage_json["coverage_gaps"]
        .as_object()
        .expect("coverage_gaps should be an object");
    assert_eq!(coverage["summary"]["runtime_files"].as_u64(), Some(3));
    assert_eq!(
        coverage["summary"]["covered_files"].as_u64(),
        Some(2),
        "the final equivalent-specifier unmock should restore the real dependency path"
    );
    let uncovered_files: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|file| file["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    assert_eq!(
        uncovered_files,
        vec!["src/entry.ts"],
        "only the runtime-only entry should remain uncovered"
    );

    let crap_output = run_fallow(
        "health",
        "issue-2031-unmocked-test-reachability",
        &[
            "--max-crap",
            "1",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        crap_output.code, 1,
        "the low CRAP threshold should surface covered findings: {}",
        crap_output.stderr
    );
    let crap_json = crate::common::parse_analysis(&crap_output);
    let findings = crap_json["findings"].as_array().expect("findings array");
    for (path, name) in [
        ("src/dependency.ts", "renderDependency"),
        ("src/wrapper.ts", "renderWrapper"),
    ] {
        let finding = findings
            .iter()
            .find(|finding| {
                finding["name"] == name
                    && finding["path"]
                        .as_str()
                        .is_some_and(|candidate| candidate.replace('\\', "/") == path)
            })
            .unwrap_or_else(|| panic!("expected {path}:{name} finding, got: {findings:#?}"));
        assert_eq!(finding["coverage_source"], "estimated");
        assert_eq!(
            finding["crap"].as_f64(),
            Some(1.0),
            "the final equivalent-specifier unmock should retain covered CRAP: {finding:#?}"
        );
    }
}

#[test]
fn health_coverage_gaps_keep_targets_reached_by_an_unmasked_test_root() {
    let output = run_fallow(
        "health",
        "issue-2031-mixed-test-reachability",
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(
        output.code, 0,
        "coverage gaps default to warn severity: {}",
        output.stderr
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("coverage_gaps should be an object");
    let summary = coverage["summary"]
        .as_object()
        .expect("coverage_gaps.summary should be an object");
    assert_eq!(summary["runtime_files"].as_u64(), Some(3));
    assert_eq!(
        summary["covered_files"].as_u64(),
        Some(2),
        "the wrapper and the independently tested dependency should be covered"
    );

    let file_names: Vec<_> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    assert!(
        !file_names
            .iter()
            .any(|path| path.ends_with("src/dependency.ts")),
        "an unmasked root should cover the real dependency: {file_names:?}"
    );

    let export_names: Vec<_> = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .filter_map(|item| item["export_name"].as_str())
        .collect();
    assert!(
        !export_names.contains(&"renderDependency"),
        "an unmasked reference should cover the dependency export: {export_names:?}"
    );
}

#[test]
fn health_coverage_gaps_config_error_enforces_without_flag() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_path = dir.path().join("fallow.json");
    write_file(
        &config_path,
        r#"{
  "rules": {
    "coverage-gaps": "error"
  }
}
"#,
    );

    let root = fixture_path("production-mode");
    let output = crate::common::run_fallow_in_root(
        "health",
        &root,
        &[
            "--config",
            config_path.to_str().expect("config path should be utf-8"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 1,
        "coverage-gaps=error should fail health even without --coverage-gaps"
    );

    let json = parse_json(&output);
    assert!(
        json.get("coverage_gaps").is_some(),
        "config-enabled coverage gaps should be present in the report"
    );
}

#[test]
fn health_coverage_gaps_production_excludes_dead_test_helpers() {
    let output = run_fallow(
        "health",
        "production-mode",
        &[
            "--production",
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "runtime coverage gaps default to warn severity (exit 0)"
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("runtime coverage_gaps should be an object");

    let export_names: Vec<_> = coverage["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .filter_map(|item| item.get("export_name").and_then(serde_json::Value::as_str))
        .collect();
    assert!(
        !export_names.contains(&"testHelper"),
        "exports already reported as dead code should not also be reported as coverage gaps: {export_names:?}"
    );
    assert!(
        export_names.contains(&"app") && export_names.contains(&"helper"),
        "runtime coverage gaps should still report runtime exports lacking test reachability: {export_names:?}"
    );

    let summary = coverage["summary"]
        .as_object()
        .expect("coverage_gaps.summary should be an object");
    assert_eq!(
        summary["untested_exports"].as_u64(),
        Some(2),
        "runtime coverage gaps should exclude dead exports from the export count"
    );
}

#[test]
fn health_coverage_gaps_suppressed_file_excluded() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    super::common::copy_fixture_tree(&fixture_path("coverage-gaps"), root);

    write_file(
        &root.join("src/setup-only.ts"),
        r#"// fallow-ignore-file coverage-gaps
export function viaSetup(): string {
  return "setup";
}
"#,
    );

    let output = crate::common::run_fallow_in_root(
        "health",
        root,
        &["--coverage-gaps", "--format", "json", "--quiet"],
    );

    let json = parse_json(&output);
    let coverage = json
        .get("coverage_gaps")
        .expect("coverage_gaps should be present");
    let file_paths: Vec<String> = coverage["files"]
        .as_array()
        .expect("files array")
        .iter()
        .filter_map(|item| item.get("path").and_then(serde_json::Value::as_str))
        .map(|p| p.replace('\\', "/"))
        .collect();

    assert!(
        !file_paths
            .iter()
            .any(|path| path.ends_with("src/setup-only.ts")),
        "setup-only.ts should be excluded when suppressed with fallow-ignore-file: {file_paths:?}"
    );

    let export_names: Vec<_> = coverage["exports"]
        .as_array()
        .expect("exports array")
        .iter()
        .filter_map(|item| item.get("export_name").and_then(serde_json::Value::as_str))
        .collect();
    assert!(
        !export_names.contains(&"viaSetup"),
        "viaSetup export should be excluded when file is suppressed: {export_names:?}"
    );
}

#[test]
fn health_coverage_gaps_workspace_scope_limits_results() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "coverage-gaps-workspace",
  "private": true,
  "workspaces": ["packages/*"],
  "dependencies": {
    "vitest": "^3.2.4"
  }
}"#,
    );

    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "app",
  "main": "src/main.ts"
}"#,
    );
    write_file(
        &root.join("packages/app/src/main.ts"),
        r#"import { covered } from "./covered";
import { appGap } from "./app-gap";

export const app = `${covered()}:${appGap()}`;
"#,
    );
    write_file(
        &root.join("packages/app/src/covered.ts"),
        r#"export function covered(): string {
  return "covered";
}
"#,
    );
    write_file(
        &root.join("packages/app/src/app-gap.ts"),
        r#"export function appGap(): string {
  return "app-gap";
}
"#,
    );
    write_file(
        &root.join("packages/app/tests/covered.test.ts"),
        r#"import { describe, expect, it } from "vitest";
import { covered } from "../src/covered";

describe("covered", () => {
  it("covers app runtime code selectively", () => {
    expect(covered()).toBe("covered");
  });
});
"#,
    );

    write_file(
        &root.join("packages/shared/package.json"),
        r#"{
  "name": "shared",
  "main": "src/index.ts"
}"#,
    );
    write_file(
        &root.join("packages/shared/src/index.ts"),
        r#"import { sharedGap } from "./shared-gap";

export const shared = sharedGap();
"#,
    );
    write_file(
        &root.join("packages/shared/src/shared-gap.ts"),
        r#"export function sharedGap(): string {
  return "shared-gap";
}
"#,
    );

    let output = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--coverage-gaps",
            "--workspace",
            "app",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "workspace-scoped health --coverage-gaps defaults to warn severity (exit 0)"
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("workspace-scoped coverage_gaps should be an object");

    let file_paths: Vec<String> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item.get("path").and_then(serde_json::Value::as_str))
        .map(|p| p.replace('\\', "/"))
        .collect();
    assert!(
        file_paths.iter().all(|path| path.contains("packages/app/")),
        "workspace scope should only report app package files: {file_paths:?}"
    );
    assert!(
        file_paths
            .iter()
            .any(|path| path.ends_with("packages/app/src/app-gap.ts")),
        "app gap should be reported in workspace scope: {file_paths:?}"
    );
    assert!(
        !file_paths
            .iter()
            .any(|path| path.contains("packages/shared")),
        "shared package gaps should be excluded from app workspace scope: {file_paths:?}"
    );
}

#[test]
fn health_workspace_scopes_vital_signs_and_health_score() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "ws-health-scope",
  "private": true,
  "workspaces": ["packages/*"]
}"#,
    );
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"duplicates":{"minTokens":10,"minLines":3}}"#,
    );
    write_file(
        &root.join("packages/app/package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        r"export const greet = (name: string): string => `hello ${name}`;
",
    );
    write_file(
        &root.join("packages/lib/package.json"),
        r#"{ "name": "lib", "main": "src/index.ts" }"#,
    );
    for i in 0..5 {
        write_file(
            &root.join(format!("packages/lib/src/util_{i}.ts")),
            &format!("export const fn_{i} = (a: number, b: number): number => a + b + {i};\n"),
        );
    }
    write_file(
        &root.join("packages/lib/src/index.ts"),
        r#"export * from "./util_0";
export * from "./util_1";
export * from "./util_2";
export * from "./util_3";
export * from "./util_4";
"#,
    );
    let duplicated_lib_function = r"export function duplicated(input: number): number {
  const first = input + 1;
  const second = first * 2;
  const third = second - 3;
  const fourth = third / 4;
  const fifth = fourth + 5;
  return fifth;
}
";
    write_file(
        &root.join("packages/lib/src/dup_a.ts"),
        duplicated_lib_function,
    );
    write_file(
        &root.join("packages/lib/src/dup_b.ts"),
        duplicated_lib_function,
    );

    git(root, &["init"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    let monorepo = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--complexity",
            "--file-scores",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(monorepo.code, 0, "monorepo health run should succeed");
    let monorepo_json = parse_json(&monorepo);

    let snapshot_path = root.join(".fallow/app-snapshot.json");
    let snapshot_arg = snapshot_path.to_string_lossy().to_string();
    let scoped = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--complexity",
            "--file-scores",
            "--workspace",
            "app",
            "--save-snapshot",
            &snapshot_arg,
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(scoped.code, 0, "workspace-scoped health run should succeed");
    let scoped_json = parse_json(&scoped);

    let monorepo_files = monorepo_json["summary"]["files_analyzed"]
        .as_u64()
        .expect("monorepo summary.files_analyzed");
    let scoped_files = scoped_json["summary"]["files_analyzed"]
        .as_u64()
        .expect("scoped summary.files_analyzed");
    assert!(
        scoped_files < monorepo_files,
        "summary.files_analyzed must scope to workspace (monorepo: {monorepo_files}, scoped: {scoped_files})"
    );

    let monorepo_loc = monorepo_json["vital_signs"]["total_loc"]
        .as_u64()
        .expect("monorepo vital_signs.total_loc");
    let scoped_loc = scoped_json["vital_signs"]["total_loc"]
        .as_u64()
        .expect("scoped vital_signs.total_loc");
    assert!(
        scoped_loc < monorepo_loc,
        "vital_signs.total_loc must scope to workspace (monorepo: {monorepo_loc}, scoped: {scoped_loc})"
    );

    let monorepo_duplication = monorepo_json["vital_signs"]["duplication_pct"]
        .as_f64()
        .expect("monorepo vital_signs.duplication_pct");
    let scoped_duplication = scoped_json["vital_signs"]["duplication_pct"]
        .as_f64()
        .expect("scoped vital_signs.duplication_pct");
    assert!(
        monorepo_duplication > scoped_duplication,
        "workspace score must not inherit duplication from another workspace (monorepo: {monorepo_duplication}, scoped: {scoped_duplication})"
    );
    assert!(
        scoped_duplication.abs() < f64::EPSILON,
        "app workspace has no duplicates, so scoped duplication should be zero"
    );
    assert_eq!(
        scoped_json["health_score"]["penalties"]["duplication"].as_f64(),
        Some(0.0),
        "app health score should not carry lib's duplication penalty"
    );

    let snapshot: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&snapshot_path).expect("read saved app snapshot"),
    )
    .expect("parse saved app snapshot");
    assert_eq!(
        snapshot["counts"]["total_lines"], scoped_json["vital_signs"]["counts"]["total_lines"],
        "snapshot count totals must use the same workspace scope as JSON vital signs"
    );
}

#[test]
fn health_group_by_package_emits_per_workspace_envelope() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "ws-grouped",
  "private": true,
  "workspaces": ["packages/*"]
}"#,
    );
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"duplicates":{"minTokens":10,"minLines":3}}"#,
    );
    write_file(
        &root.join("packages/alpha/package.json"),
        r#"{ "name": "alpha", "main": "src/index.ts" }"#,
    );
    write_file(
        &root.join("packages/alpha/src/index.ts"),
        "export const a = (n: number): number => n * 2;\n",
    );
    write_file(
        &root.join("packages/beta/package.json"),
        r#"{ "name": "beta", "main": "src/index.ts" }"#,
    );
    write_file(
        &root.join("packages/beta/src/index.ts"),
        "export const b = (n: number): number => n + 1;\n",
    );
    let duplicated_beta_function = r"export function duplicated(input: number): number {
  const first = input + 1;
  const second = first * 2;
  const third = second - 3;
  const fourth = third / 4;
  const fifth = fourth + 5;
  return fifth;
}
";
    write_file(
        &root.join("packages/alpha/src/cross_group_dup.ts"),
        duplicated_beta_function,
    );
    write_file(
        &root.join("packages/beta/src/dup_a.ts"),
        duplicated_beta_function,
    );
    write_file(
        &root.join("packages/beta/src/dup_b.ts"),
        duplicated_beta_function,
    );

    git(root, &["init"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    let output = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--complexity",
            "--file-scores",
            "--group-by",
            "package",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "grouped health run should succeed");
    let json = parse_json(&output);

    assert_eq!(
        json["grouped_by"].as_str(),
        Some("package"),
        "grouped_by should be 'package'"
    );
    let groups = json["groups"]
        .as_array()
        .expect("groups should be an array");
    let keys: Vec<&str> = groups.iter().filter_map(|g| g["key"].as_str()).collect();
    assert!(
        keys.contains(&"alpha"),
        "groups must include alpha workspace: {keys:?}"
    );
    assert!(
        keys.contains(&"beta"),
        "groups must include beta workspace: {keys:?}"
    );

    for group in groups {
        let key = group["key"].as_str().unwrap_or("?");
        assert!(
            group.get("vital_signs").is_some(),
            "group {key} must carry per-group vital_signs"
        );
        assert!(
            group.get("health_score").is_some(),
            "group {key} must carry per-group health_score"
        );
        assert!(
            group["files_analyzed"].as_u64().is_some(),
            "group {key} must report files_analyzed"
        );
    }
    let alpha = groups
        .iter()
        .find(|g| g["key"] == "alpha")
        .expect("alpha group");
    let beta = groups
        .iter()
        .find(|g| g["key"] == "beta")
        .expect("beta group");
    // The clone has one instance in alpha and two in beta. Each group counts
    // only the lines of its own instances.
    let dup_lines = |scope: &serde_json::Value| -> u64 {
        scope["vital_signs"]["counts"]["duplicated_lines"]
            .as_u64()
            .expect("duplicated_lines")
    };
    assert!(
        dup_lines(alpha) > 0,
        "alpha should count its own instance of the cross-group clone"
    );
    assert_eq!(
        dup_lines(beta),
        dup_lines(alpha) * 2,
        "beta should count only the lines of its two instances"
    );
    assert_eq!(
        dup_lines(alpha) + dup_lines(beta),
        dup_lines(&json),
        "group duplicated lines should sum to the project value"
    );
    assert!(
        alpha["health_score"]["penalties"]["duplication"]
            .as_f64()
            .unwrap_or(0.0)
            > 0.0,
        "alpha health score should include the cross-group clone penalty"
    );
    assert!(
        beta["health_score"]["penalties"]["duplication"]
            .as_f64()
            .unwrap_or(0.0)
            > 0.0,
        "beta health score should include its duplicate-code penalty"
    );

    assert!(
        json["vital_signs"].is_object(),
        "top-level vital_signs must remain populated alongside groups"
    );
    assert!(
        json["health_score"].is_object(),
        "top-level health_score must remain populated alongside groups"
    );
}

#[test]
fn health_group_by_package_tags_sarif_results_with_group() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "ws-grouped-sarif",
  "private": true,
  "workspaces": ["packages/*"]
}"#,
    );
    write_file(
        &root.join("packages/alpha/package.json"),
        r#"{ "name": "alpha", "main": "src/index.ts" }"#,
    );
    write_file(
        &root.join("packages/alpha/src/index.ts"),
        r"export const branchy = (n: number): number => {
  if (n > 0) return 1;
  if (n < 0) return -1;
  if (n === 42) return 42;
  return 0;
};
",
    );
    write_file(
        &root.join("packages/beta/package.json"),
        r#"{ "name": "beta", "main": "src/index.ts" }"#,
    );
    write_file(
        &root.join("packages/beta/src/index.ts"),
        r"export const branchy = (n: number): number => {
  if (n > 0) return 1;
  if (n < 0) return -1;
  if (n === 42) return 42;
  return 0;
};
",
    );

    let sarif = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--complexity",
            "--max-cyclomatic",
            "1",
            "--group-by",
            "package",
            "--format",
            "sarif",
            "--quiet",
        ],
    );
    let sarif_json = parse_json(&sarif);
    let runs = sarif_json["runs"]
        .as_array()
        .expect("SARIF runs should be an array");
    let mut sarif_groups: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut sarif_results = 0usize;
    for run in runs {
        if let Some(results) = run["results"].as_array() {
            for r in results {
                sarif_results += 1;
                if let Some(g) = r["properties"]["group"].as_str() {
                    sarif_groups.insert(g.to_owned());
                }
            }
        }
    }
    assert!(
        sarif_results > 0,
        "SARIF should contain at least one result"
    );
    assert!(
        sarif_groups.contains("alpha") && sarif_groups.contains("beta"),
        "SARIF results should tag alpha and beta groups: {sarif_groups:?}"
    );

    let cc = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--complexity",
            "--max-cyclomatic",
            "1",
            "--group-by",
            "package",
            "--format",
            "codeclimate",
            "--quiet",
        ],
    );
    let cc_json = parse_json(&cc);
    let issues = cc_json
        .as_array()
        .expect("CodeClimate output should be an array");
    let mut cc_groups: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    for issue in issues {
        if let Some(g) = issue["group"].as_str() {
            cc_groups.insert(g.to_owned());
        }
    }
    assert!(
        !issues.is_empty(),
        "CodeClimate should emit at least one issue"
    );
    assert!(
        cc_groups.contains("alpha") && cc_groups.contains("beta"),
        "CodeClimate issues should tag alpha and beta groups: {cc_groups:?}"
    );
}

#[test]
fn health_group_by_non_monorepo_emits_single_json_error() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();

    write_file(
        &root.join("package.json"),
        r#"{ "name": "single", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");

    let output = crate::common::run_fallow_in_root(
        "health",
        root,
        &["--group-by", "package", "--format", "json", "--quiet"],
    );
    assert_ne!(
        output.code, 0,
        "non-monorepo --group-by package should fail"
    );

    let parsed: serde_json::Value =
        serde_json::from_str(&output.stdout).expect("stdout should be a single valid JSON object");
    assert_eq!(parsed["error"], serde_json::json!(true));
    let msg = parsed["message"]
        .as_str()
        .expect("error message should be a string");
    assert!(
        msg.contains("monorepo"),
        "error message should mention 'monorepo': {msg}"
    );
}

#[test]
fn health_coverage_gaps_changed_since_scopes_results() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    super::common::copy_fixture_tree(&fixture_path("coverage-gaps"), root);

    git(root, &["init"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    write_file(
        &root.join("src/fixture-only.ts"),
        r#"export function viaFixture(): string {
  return "fixture-only-updated";
}
"#,
    );
    git(root, &["add", "src/fixture-only.ts"]);
    git(root, &["commit", "-m", "update fixture gap"]);

    let output = crate::common::run_fallow_in_root(
        "health",
        root,
        &[
            "--coverage-gaps",
            "--changed-since",
            "HEAD~1",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 0,
        "changed-since coverage gaps defaults to warn severity (exit 0)"
    );

    let json = parse_json(&output);
    let coverage = json["coverage_gaps"]
        .as_object()
        .expect("changed-since coverage_gaps should be an object");

    let file_paths: Vec<String> = coverage["files"]
        .as_array()
        .expect("coverage_gaps.files should be an array")
        .iter()
        .filter_map(|item| item.get("path").and_then(serde_json::Value::as_str))
        .map(|p| p.replace('\\', "/"))
        .collect();
    assert_eq!(
        file_paths.len(),
        1,
        "changed-since should limit file gaps to changed files: {file_paths:?}"
    );
    assert!(
        file_paths[0].ends_with("src/fixture-only.ts"),
        "changed-since should report the changed fixture-only file, got: {file_paths:?}"
    );

    let summary = coverage["summary"]
        .as_object()
        .expect("coverage_gaps.summary should be an object");
    assert_eq!(
        summary["runtime_files"].as_u64(),
        Some(1),
        "changed-since should recompute runtime scope summary for changed files only"
    );
}

#[test]
fn health_human_output_snapshot() {
    let output = run_fallow(
        "health",
        "complexity-project",
        &["--complexity", "--max-cyclomatic", "10", "--quiet"],
    );
    let root = fixture_path("complexity-project");
    let redacted = redact_all(&output.stdout, &root);
    insta::assert_snapshot!("health_human_complexity", redacted);
}

#[test]
fn health_file_scores_include_plugin_scoped_hidden_dirs_for_react_router() {
    let output = run_fallow(
        "health",
        "react-router-conventions",
        &["--file-scores", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "stderr was: {}", output.stderr);

    let json = parse_json(&output);
    let files_analyzed = json["summary"]["files_analyzed"]
        .as_u64()
        .expect("files_analyzed is a number");
    assert!(
        files_analyzed >= 5,
        "expected files_analyzed >= 5 (root + routes + .client + .server), got {files_analyzed}"
    );

    let scored_paths: Vec<&str> = json["file_scores"]
        .as_array()
        .expect("file_scores array")
        .iter()
        .filter_map(|fs| fs["path"].as_str())
        .collect();
    assert!(
        scored_paths.contains(&"app/.client/analytics.ts"),
        "expected app/.client/analytics.ts in file_scores: {scored_paths:?}"
    );
}

/// Count occurrences of a literal substring in `haystack`.
fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0;
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        count += 1;
        start += pos + needle.len();
    }
    count
}

/// Regression test for issue #557: `fallow --score` (bare combined mode) must
/// render the health score in human output, and must render it EXACTLY ONCE.
/// The "exactly once" assertion matters because the Complexity section's own
/// `print_health_human` call also renders the score, so an extra render in
/// the orientation header would show the line twice.
#[test]
fn combined_score_renders_health_score_exactly_once() {
    let output = run_fallow_combined("complexity-project", &["--score"]);
    assert!(
        output.code == 0 || output.code == 1,
        "combined --score should not crash: stdout={}\nstderr={}",
        output.stdout,
        output.stderr
    );
    let count = count_occurrences(&output.stderr, "Health score:");
    assert_eq!(
        count, 1,
        "combined --score must render the Health score line exactly once \
         (no duplicate from the downstream Complexity section), got {count}:\n{}",
        output.stderr
    );
}

/// Standalone `fallow health --score` must keep rendering the score inline:
/// it has no upstream orientation header to absorb the responsibility. Pins
/// the second half of the `skip_score_and_trend` contract (combined skips,
/// standalone does not).
#[test]
fn standalone_health_score_still_renders_inline() {
    let output = run_fallow("health", "complexity-project", &["--score"]);
    assert!(
        output.code == 0 || output.code == 1,
        "fallow health --score should not crash: stdout={}\nstderr={}",
        output.stdout,
        output.stderr
    );
    let combined = format!("{}{}", output.stdout, output.stderr);
    let count = count_occurrences(&combined, "Health score:");
    assert_eq!(
        count, 1,
        "fallow health --score must render the Health score line exactly once, got {count}:\nstdout={}\nstderr={}",
        output.stdout, output.stderr
    );
}

/// Churn recency weighting and ownership staleness are measured against one
/// instant, and whether that instant is reproducible decides whether the
/// numbers mean anything across two runs. The human report says so in a warning
/// that `--quiet` removes; a JSON consumer never sees stderr at all, so the
/// answer has to be on the wire.
///
/// Imported churn on a directory with no git history is the case the warning
/// exists for: nothing supplies a commit timestamp, so the run falls back to
/// the wall clock and says so.
#[test]
fn health_hotspot_summary_reports_the_clock_the_numbers_were_measured_against() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"clock-provenance","type":"module"}"#,
    );
    write_file(
        &dir.path().join("src/hot.ts"),
        r#"export function classify(n: number, mode: string): string {
  let out = "";
  if (mode === "a") { if (n > 10) out = "big"; else if (n > 5) out = "mid"; else out = "small"; }
  else if (mode === "b") { for (let i = 0; i < n; i++) { if (i % 2 === 0) out += "x"; else out += "y"; } }
  else { out = n > 0 ? (n > 100 ? "huge" : "pos") : "neg"; }
  return out;
}
"#,
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let churn = serde_json::json!({
        "schema": "fallow-churn/v1",
        "events": [
            { "path": "src/hot.ts", "timestamp": now - day, "author": "alice@corp", "added": 40, "deleted": 12 },
            { "path": "src/hot.ts", "timestamp": now - 2 * day, "author": "alice@corp", "added": 20, "deleted": 5 },
            { "path": "src/hot.ts", "timestamp": now - 4 * day, "author": "bob@corp", "added": 10, "deleted": 3 }
        ]
    });
    write_file(
        &dir.path().join("churn.json"),
        &serde_json::to_string(&churn).unwrap(),
    );

    let root = dir.path().to_str().expect("temp path is UTF-8");
    let args = [
        "--root",
        root,
        "health",
        "--hotspots",
        "--churn-file",
        "churn.json",
        "--format",
        "json",
        "--quiet",
    ];

    let drifting = run_fallow_raw_with_env(&args, &[("FALLOW_CLOCK_EPOCH", "")]);
    assert_eq!(drifting.code, 0, "stderr: {}", drifting.stderr);
    let clock = parse_json(&drifting)["hotspot_summary"]["clock"].clone();
    assert_eq!(
        clock["source"].as_str(),
        Some("wall_clock"),
        "no commit timestamp is reachable here: {clock}"
    );
    assert_eq!(
        clock["reproducible"].as_bool(),
        Some(false),
        "a wall-clock run drifts between runs: {clock}"
    );
    assert!(
        clock["epoch_secs"].as_u64().unwrap_or(0) > 0,
        "the epoch itself is reported so a consumer can pin it: {clock}"
    );

    let pinned = run_fallow_raw_with_env(&args, &[("FALLOW_CLOCK_EPOCH", "1788782400")]);
    assert_eq!(pinned.code, 0, "stderr: {}", pinned.stderr);
    let clock = parse_json(&pinned)["hotspot_summary"]["clock"].clone();
    assert_eq!(
        clock["source"].as_str(),
        Some("environment"),
        "the pinned epoch is reported as such: {clock}"
    );
    assert_eq!(clock["epoch_secs"].as_u64(), Some(1_788_782_400));
    assert_eq!(clock["reproducible"].as_bool(), Some(true));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_churn_file_powers_hotspots_and_ownership_without_git() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"churn-import","type":"module"}"#,
    );
    // A genuinely complex function so the file can rank as a hotspot.
    write_file(
        &dir.path().join("src/hot.ts"),
        r#"export function classify(n: number, mode: string): string {
  let out = "";
  if (mode === "a") { if (n > 10) out = "big"; else if (n > 5) out = "mid"; else out = "small"; }
  else if (mode === "b") { for (let i = 0; i < n; i++) { if (i % 2 === 0) out += "x"; else out += "y"; } }
  else if (mode === "c") { switch (n) { case 1: out = "one"; break; case 2: out = "two"; break; default: out = "z"; } }
  else { out = n > 0 ? (n > 100 ? "huge" : "pos") : "neg"; }
  return out;
}
"#,
    );

    // Timestamps relative to now so the recency window stays valid as the
    // calendar moves (no hardcoded absolute dates).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let churn = serde_json::json!({
        "schema": "fallow-churn/v1",
        "events": [
            { "path": "src/hot.ts", "timestamp": now - day, "author": "alice@corp", "added": 40, "deleted": 12 },
            { "path": "src/hot.ts", "timestamp": now - 2 * day, "author": "alice@corp", "added": 20, "deleted": 5 },
            { "path": "src/hot.ts", "timestamp": now - 4 * day, "author": "alice@corp", "added": 10, "deleted": 3 },
            { "path": "src/hot.ts", "timestamp": now - 3 * day, "author": "bob@corp", "added": 15, "deleted": 8 }
        ]
    });
    write_file(
        &dir.path().join("churn.json"),
        &serde_json::to_string(&churn).unwrap(),
    );

    // Imported churn powers hotspots on a directory with NO .git.
    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--hotspots",
            "--ownership",
            "--churn-file",
            "churn.json",
            "--format",
            "json",
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let hotspots = json["hotspots"].as_array().expect("hotspots array");
    assert!(
        !hotspots.is_empty(),
        "imported churn should produce hotspots: {}",
        output.stdout
    );
    assert!(
        hotspots[0]["path"]
            .as_str()
            .unwrap()
            .replace('\\', "/")
            .ends_with("src/hot.ts"),
        "top hotspot should be hot.ts: {}",
        output.stdout
    );
    // Header reflects the imported window, not a git "--since" duration.
    assert_eq!(
        json["hotspot_summary"]["since"].as_str(),
        Some("imported churn")
    );
    // Ownership / bus-factor derives from the imported authors.
    let ownership = &hotspots[0]["ownership"];
    assert_eq!(ownership["bus_factor"].as_u64(), Some(1));
    assert_eq!(ownership["contributor_count"].as_u64(), Some(2));

    // Neuter check: WITHOUT --churn-file the same non-git dir skips hotspots,
    // proving the imported data (not git) is what lit them up.
    let no_churn = run_fallow_in_root(
        "health",
        dir.path(),
        &["--hotspots", "--ownership", "--format", "json"],
    );
    assert_eq!(no_churn.code, 0, "stderr: {}", no_churn.stderr);
    let no_churn_json = parse_json(&no_churn);
    let absent_or_empty = no_churn_json
        .get("hotspots")
        .and_then(|v| v.as_array())
        .is_none_or(|a| a.is_empty());
    assert!(
        absent_or_empty,
        "no git + no churn-file should skip hotspots: {}",
        no_churn.stdout
    );

    // A malformed churn file is a hard error (exit 2), not a silent skip.
    write_file(
        &dir.path().join("bad.json"),
        r#"{ "schema": "nope", "events": [] }"#,
    );
    let bad = run_fallow_in_root(
        "health",
        dir.path(),
        &["--hotspots", "--churn-file", "bad.json", "--format", "json"],
    );
    assert_eq!(
        bad.code, 2,
        "malformed churn file should exit 2: stdout={} stderr={}",
        bad.stdout, bad.stderr
    );
    assert_eq!(parse_json(&bad)["error"].as_bool(), Some(true));

    // Imported line totals that exceed the public u32 contract are rejected as
    // one structured input error. The old aggregation path panicked in debug
    // builds and wrapped in release builds.
    write_file(
        &dir.path().join("overflow.json"),
        r#"{ "schema": "fallow-churn/v1", "events": [
          { "path": "src/hot.ts", "timestamp": 1700000000, "added": 4294967295, "deleted": 0 },
          { "path": "src/hot.ts", "timestamp": 1700000001, "added": 1, "deleted": 0 }
        ] }"#,
    );
    let overflow = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--hotspots",
            "--churn-file",
            "overflow.json",
            "--format",
            "json",
        ],
    );
    assert_eq!(
        overflow.code, 2,
        "overflowing churn file should exit 2: stdout={} stderr={}",
        overflow.stdout, overflow.stderr
    );
    let overflow_json = parse_json(&overflow);
    assert_eq!(overflow_json["error"].as_bool(), Some(true));
    assert!(overflow_json.get("hotspots").is_none());
    assert!(
        !overflow.stderr.contains("panicked"),
        "overflow must not panic: {}",
        overflow.stderr
    );

    // Inert: with no churn-consuming section (--score only), the same malformed
    // file is never validated, so it does not fail the run. The gate is
    // validate-iff-consume.
    let inert = run_fallow_in_root(
        "health",
        dir.path(),
        &["--score", "--churn-file", "bad.json", "--format", "json"],
    );
    assert_eq!(
        inert.code, 0,
        "churn-file is inert without a churn-consuming section: stdout={} stderr={}",
        inert.stdout, inert.stderr
    );
}

#[test]
fn health_hotspots_invalid_since_emits_single_document() {
    // Malformed `--since` must not put a churn error document on stdout.
    // The health report remains the only JSON document, and the run exits 0.
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"hotspots-invalid-since","type":"module"}"#,
    );
    write_file(
        &dir.path().join("src/index.ts"),
        "export const a = 1;\nexport function foo() { return a; }\n",
    );
    // A git repo is required so the churn fetch reaches the `--since` parse
    // (the no-git branch returns earlier); no commit is needed.
    git(dir.path(), &["init"]);

    let out = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--hotspots",
            "--since",
            "not-a-duration",
            "--format",
            "json",
        ],
    );

    assert_eq!(
        out.code, 0,
        "invalid --since should degrade to no-churn, not fail: stdout={} stderr={}",
        out.stdout, out.stderr
    );
    // `parse_json` uses `serde_json::from_str`, which rejects trailing data, so
    // a successful parse proves stdout carries exactly ONE JSON document.
    let json = parse_json(&out);
    assert_eq!(
        json["kind"], "health",
        "the single document must be the health report: {}",
        out.stdout
    );
    assert!(
        json.get("error").is_none(),
        "no error document should be emitted on stdout: {}",
        out.stdout
    );
}

#[test]
fn health_baseline_load_missing_file_emits_fatal_error_document() {
    // The baseline_io fatal family (load/save failures) now flows through the
    // typed HealthError and is rendered at the CLI boundary: a missing
    // `--baseline` file is a loud exit-2 SINGLE JSON error document, byte-shape
    // identical to the other fatal health inputs.
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"baseline-load-missing","type":"module"}"#,
    );
    write_file(
        &dir.path().join("src/index.ts"),
        "export const a = 1;\nexport function foo() { return a; }\n",
    );
    let missing = dir.path().join("missing-baseline.json");

    let out = run_fallow_in_root(
        "health",
        dir.path(),
        &["--baseline", missing.to_str().unwrap(), "--format", "json"],
    );

    assert_eq!(
        out.code, 2,
        "a missing baseline file should be a fatal exit 2: stdout={} stderr={}",
        out.stdout, out.stderr
    );
    let json = parse_json(&out);
    assert_eq!(json["error"], serde_json::json!(true));
    assert_eq!(json["exit_code"], serde_json::json!(2));
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|m| m.contains("failed to read health baseline")),
        "error message should name the baseline read failure: {}",
        out.stdout
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn health_css_flag_surfaces_css_analytics() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-fixture","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // An id selector (specificity a=1) and an over-complex compound selector are
    // both structurally notable; a plain class rule is not.
    write_file(
        &root.join("src/styles.css"),
        ":root { --brand: 4px; --unused-token: 0; }\n\
         #main { color: red; z-index: 5; }\n\
         .a.b.c.d.e { color: blue; font-size: 12px; }\n\
         .themed { width: var(--brand); }\n\
         @keyframes spin { from {} to {} }\n\
         @keyframes dead-anim { from {} }\n\
         .spinner { animation-name: spin; }\n\
         .plain { color: green; }\n",
    );

    // Without --css the section is absent (default output unchanged).
    let plain = run_fallow_in_root(
        "health",
        root,
        &["--max-crap", "10000", "--format", "json", "--quiet"],
    );
    let plain_json = crate::common::parse_analysis(&plain);
    assert!(
        plain_json.get("css_analytics").is_none(),
        "css_analytics must be absent without --css: {}",
        plain.stdout
    );

    // With --css the section reports the stylesheet and its notable rules.
    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    assert_eq!(css["summary"]["files_analyzed"], 1);
    let files = css["files"].as_array().expect("files array");
    assert!(!files.is_empty(), "notable rules surface the stylesheet");
    let notable: Vec<_> = files
        .iter()
        .flat_map(|f| f["analytics"]["notable_rules"].as_array().unwrap().iter())
        .collect();
    assert!(
        notable.iter().any(|r| r["specificity_a"] == 1),
        "the #main id selector contributes specificity a=1"
    );
    assert!(
        notable
            .iter()
            .any(|r| r["complexity"].as_u64().unwrap() > 4),
        "the five-class compound selector is over-complex"
    );

    // Design-token sprawl: three distinct colors, one font size, one z-index.
    let summary = &css["summary"];
    assert_eq!(summary["unique_colors"], 3, "summary: {summary}");
    assert_eq!(summary["unique_font_sizes"], 1, "summary: {summary}");
    assert_eq!(summary["unique_z_indexes"], 1, "summary: {summary}");

    // Deadness candidates: --unused-token and @keyframes dead-anim are defined
    // but never referenced in CSS.
    assert_eq!(
        summary["custom_properties_defined"], 2,
        "summary: {summary}"
    );
    assert_eq!(
        summary["custom_properties_unreferenced"], 1,
        "summary: {summary}"
    );
    assert_eq!(summary["keyframes_defined"], 2, "summary: {summary}");
    assert_eq!(summary["keyframes_unreferenced"], 1, "summary: {summary}");
    assert_eq!(summary["notable_truncated_files"], 0, "summary: {summary}");

    // The unreferenced @keyframes is LOCATED (name + path), not just counted.
    let keyframes = css["unreferenced_keyframes"]
        .as_array()
        .expect("unreferenced_keyframes located list");
    assert_eq!(keyframes.len(), 1);
    assert_eq!(keyframes[0]["name"], "dead-anim");
    assert_eq!(keyframes[0]["path"], "src/styles.css");

    // Located cleanup candidates carry a read-only verify action so agents have
    // a machine-readable next step (parity with every other health finding).
    let kf_actions = keyframes[0]["actions"]
        .as_array()
        .expect("keyframe actions array");
    assert_eq!(kf_actions[0]["type"], "verify-unused");
    assert_eq!(kf_actions[0]["auto_fixable"], false);
    assert!(
        kf_actions[0]["command"]
            .as_str()
            .is_some_and(|c| c.contains("dead-anim")),
        "keyframe verify action should carry a read-only search for the name: {kf_actions:#?}"
    );

    // No false positives on a healthy fixture: every var() and animation-name
    // resolves to a definition, so both undefined directions are zero and the
    // located undefined list is omitted.
    assert_eq!(
        summary["custom_properties_undefined"], 0,
        "summary: {summary}"
    );
    assert_eq!(summary["keyframes_undefined"], 0, "summary: {summary}");
    assert!(
        css.get("undefined_keyframes").is_none(),
        "undefined_keyframes omitted when every animation resolves: {}",
        out.stdout
    );
}

/// Assert the styling-health confidence marker shape: a `high`/`low` enum, with
/// the prose reason present iff `low` and omitted iff `high`.
fn assert_styling_confidence_shape(styling: &serde_json::Value) {
    let confidence = styling["confidence"].as_str();
    assert!(
        matches!(confidence, Some("high" | "low")),
        "styling_health carries a confidence marker: {styling}"
    );
    if confidence == Some("low") {
        assert!(
            styling
                .get("confidence_reason")
                .and_then(|r| r.as_str())
                .is_some_and(|r| r.contains("declaration")),
            "a low-confidence grade names the declaration count: {styling}"
        );
    } else {
        assert!(
            styling.get("confidence_reason").is_none(),
            "a high-confidence grade omits the reason: {styling}"
        );
    }
}

#[test]
fn health_css_flag_surfaces_styling_health_axis() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"styling-axis","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // A stylesheet with a dead @font-face and an unreferenced custom property:
    // the styling-health axis should dock points for the dead styling surface.
    write_file(
        &root.join("src/styles.css"),
        ":root { --brand: 4px; --unused-token: 0; }\n\
         .themed { width: var(--brand); }\n\
         @font-face { font-family: \"DeadFont\"; src: url(dead.woff2); }\n\
         .plain { color: green; }\n",
    );

    // Without --css the styling-health axis is absent (default output unchanged).
    let plain = run_fallow_in_root(
        "health",
        root,
        &[
            "--score",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let plain_json = parse_json(&plain);
    assert!(
        plain_json.get("styling_health").is_none(),
        "styling_health must be absent without --css: {}",
        plain.stdout
    );
    let code_score_without_css = plain_json
        .get("health_score")
        .expect("code health_score present with --score")
        .clone();

    // With --css the styling-health axis is a separate score + grade object.
    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--score",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let styling = json
        .get("styling_health")
        .expect("styling_health present with --css");
    assert!(
        styling.get("formula_version").is_some(),
        "styling_health carries a formula_version: {styling}"
    );
    assert!(
        styling["score"]
            .as_f64()
            .is_some_and(|s| (0.0..=100.0).contains(&s)),
        "styling_health score is in [0, 100]: {styling}"
    );
    assert!(
        matches!(styling["grade"].as_str(), Some("A" | "B" | "C" | "D" | "F")),
        "styling_health carries a letter grade: {styling}"
    );
    assert!(
        styling
            .get("penalties")
            .and_then(|p| p.get("dead_surface"))
            .is_some(),
        "styling_health carries the per-category penalty breakdown: {styling}"
    );
    // The dead @font-face docks the dead-surface category, so the styling score
    // is below a clean 100.
    assert!(
        styling["score"].as_f64().is_some_and(|s| s < 100.0),
        "a dead @font-face should dock the styling score: {styling}"
    );
    assert_styling_confidence_shape(styling);

    // The CODE health_score is byte-identical with and without --css: the styling
    // axis is additive and never folds into the code score.
    let code_score_with_css = json
        .get("health_score")
        .expect("code health_score present with --score");
    assert_eq!(
        code_score_with_css, &code_score_without_css,
        "code health_score must be unchanged by the styling axis"
    );
}

/// The HUMAN render of a low-confidence styling grade: the grade is prefixed
/// with `~` and a plain-text `Low confidence:` caveat (naming the declaration
/// count) sits before the `Deductions:` line. The JSON tests assert the
/// `confidence` shape; this guards the two human-render branches in
/// `report/human/health.rs` (the `~` prefix and the caveat line), which would
/// otherwise regress silently while the JSON tests stay green.
#[test]
fn health_css_low_confidence_renders_human_caveat() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"sparse-css","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // A handful of declarations: well below the 50-declaration confidence floor.
    write_file(
        &root.join("src/styles.css"),
        ".a { color: green; }\n.b { width: 4px; }\n",
    );
    let out = run_fallow_in_root("health", root, &["--css", "--score", "--quiet"]);
    assert!(
        out.stdout.contains("Low confidence:"),
        "low-confidence grade shows the caveat label: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("graded from only") && out.stdout.contains("declaration"),
        "the caveat names the declaration count: {}",
        out.stdout
    );
    // The grade itself is prefixed with `~` to signal an approximate sample. The
    // `~` sits on the styling line (the only `~` fallow emits in this output), so
    // assert it follows the styling label rather than just appearing somewhere.
    let styling_line = out
        .stdout
        .lines()
        .find(|l| l.contains("Styling health:"))
        .unwrap_or_else(|| panic!("a Styling health line is rendered: {}", out.stdout));
    assert!(
        styling_line.contains('~'),
        "a low-confidence grade is prefixed with ~: {styling_line}"
    );
}

#[test]
fn health_css_flags_undefined_keyframe_and_var() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-undef","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // `wobble` references a @keyframes defined nowhere (undefined). `spin` is
    // defined in a DIFFERENT stylesheet, so cross-file resolution must NOT flag
    // it. `--ghost` has no definition (undefined); `--brand` is defined in b.css.
    write_file(
        &root.join("src/a.css"),
        ".x { animation-name: wobble; color: var(--ghost); }\n\
         .y { animation-name: spin; color: var(--brand); }\n",
    );
    write_file(
        &root.join("src/b.css"),
        ":root { --brand: red; }\n@keyframes spin { from {} to {} }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    let summary = &css["summary"];

    // `spin` and `--brand` resolve across the two stylesheets, so only `wobble`
    // and `--ghost` are undefined (used-but-defined-nowhere).
    assert_eq!(summary["keyframes_undefined"], 1, "summary: {summary}");
    assert_eq!(
        summary["custom_properties_undefined"], 1,
        "summary: {summary}"
    );

    // The undefined @keyframes is LOCATED (name + first referencing file).
    let undefined = css["undefined_keyframes"]
        .as_array()
        .expect("undefined_keyframes located list");
    assert_eq!(undefined.len(), 1);
    assert_eq!(undefined[0]["name"], "wobble");
    assert_eq!(undefined[0]["path"], "src/a.css");
    assert!(
        !undefined.iter().any(|kf| kf["name"] == "spin"),
        "spin resolves cross-file and must not be undefined: {undefined:#?}"
    );

    // It carries a distinct verify-undefined action (a CSS-in-JS @keyframes the
    // parser cannot see is the residual non-typo case).
    let actions = undefined[0]["actions"]
        .as_array()
        .expect("undefined keyframe actions array");
    assert_eq!(actions[0]["type"], "verify-undefined");
    assert_eq!(actions[0]["auto_fixable"], false);
    assert!(
        actions[0]["command"]
            .as_str()
            .is_some_and(|c| c.contains("wobble")),
        "verify action carries a read-only token search: {actions:#?}"
    );

    // Undefined custom properties are COUNT-ONLY (per panel review): no located
    // list, because a var() with no CSS definition is dominated by JS-set tokens.
    assert!(
        css.get("undefined_custom_properties").is_none(),
        "undefined custom properties are count-only, never located"
    );
}

#[test]
fn health_css_undefined_keyframe_renders_in_human() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-undef-human","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(
        &root.join("src/styles.css"),
        ".x { animation-name: wobble; }\n",
    );

    let out = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        out.stdout.contains("undefined @keyframes")
            && out.stdout.contains("wobble")
            && out.stdout.contains("CSS-in-JS"),
        "human output renders the located undefined keyframe with CSS-in-JS framing: stdout={:?}",
        out.stdout
    );
}

/// Helper: run `fallow health --css --format json` and return the parsed
/// `css_analytics.unreferenced_css_classes` array (empty when absent).
fn unreferenced_classes(root: &std::path::Path) -> Vec<serde_json::Value> {
    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    json.get("css_analytics")
        .and_then(|c| c.get("unreferenced_css_classes"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

/// Names in a `css_analytics` list field for a `fallow health --css` run.
fn css_list_names(root: &std::path::Path, field: &str, name_key: &str) -> Vec<String> {
    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let mut names: Vec<String> = parse_json(&out)
        .get("css_analytics")
        .and_then(|c| c.get(field))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get(name_key).and_then(|s| s.as_str()).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn health_css_keyframe_credited_by_tailwind_animate_and_js() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"kf"}"#);
    // `arb` applied via an `animate-[arb_...]` arbitrary value, `util` via an
    // `animate-util` named utility, `jsanim` via a JS inline-style `animation:`
    // string. Only `dead` (referenced by nothing) is flagged.
    write_file(
        &root.join("src/anim.css"),
        "@keyframes arb{from{opacity:0}to{opacity:1}}\n@keyframes util{from{}to{}}\n@keyframes jsanim{from{}to{}}\n@keyframes dead{from{}to{}}\n",
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const A = () => (<div className=\"animate-[arb_0.5s_ease] animate-util\" style={{ animation: 'jsanim 1s linear' }} />);\n",
    );

    assert_eq!(
        css_list_names(root, "unreferenced_keyframes", "name"),
        vec!["dead".to_string()],
        "only the genuinely-dead keyframe is flagged"
    );
}

#[test]
fn health_css_unreferenced_class_credits_markdown_class_attributes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"slidev-css"}"#);
    write_file(
        &root.join("style.css"),
        ".cover-sub{}\n.prompt-card{}\n.really-dead-class{}\n",
    );
    write_file(
        &root.join("slides.md"),
        r#"<p class="cover-sub">vibe coding to validate</p>

<div class="prompt-card">
  <p>Prompt</p>
</div>
"#,
    );

    assert_eq!(
        css_list_names(root, "unreferenced_css_classes", "class"),
        vec!["really-dead-class".to_string()],
        "Markdown and Slidev class attributes must credit CSS reachability"
    );
}

#[test]
fn health_css_font_face_credited_by_custom_property_value() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"ff"}"#);
    // `LiveFont` is referenced only via a `--font-display` custom property inside
    // a `@theme` block (which lightningcss skips); `GhostFont` is referenced by
    // nothing. Only `GhostFont` is flagged. The fonts' own `@font-face` blocks are
    // masked so they do not self-credit.
    write_file(
        &root.join("src/fonts.css"),
        "@font-face{font-family:\"LiveFont\";src:url(/l.woff2)}\n@font-face{font-family:\"GhostFont\";src:url(/g.woff2)}\n@theme{--font-display:\"LiveFont\",sans-serif}\n.x{font-family:var(--font-display)}\n",
    );
    write_file(&root.join("src/App.tsx"), "export const A = () => null;\n");

    assert_eq!(
        css_list_names(root, "unused_font_faces", "family"),
        vec!["GhostFont".to_string()],
        "a font referenced via a --font-* custom property is not flagged"
    );
}

#[test]
fn health_css_unreferenced_classes_include_sass_and_less_when_not_dominant() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"sass-less-classes","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/base.css"), ".base-used { color: black; }\n");
    write_file(
        &root.join("src/extra.css"),
        ".extra-used { color: gray; }\n",
    );
    write_file(
        &root.join("src/theme.less"),
        ".used-less { color: red; }\n.dead-less { color: blue; }\n",
    );
    write_file(
        &root.join("src/theme.sass"),
        ".used-sass\n  color: red\n.dead-sass\n  color: blue\n",
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const App = () => <div className=\"base-used extra-used used-less used-sass\" />;\n",
    );

    assert_eq!(
        css_list_names(root, "unreferenced_css_classes", "class"),
        vec!["dead-less".to_string(), "dead-sass".to_string()],
        "Sass and Less stylesheet classes should join the located unreferenced-class pass"
    );
}

#[test]
fn health_css_flags_unreferenced_global_class() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"unref","version":"1.0.0"}"#,
    );
    // The sheet is locally consumed (3 of 4 classes used in markup), so it is not
    // a published surface; `.legacy-promo-banner` is referenced nowhere.
    write_file(
        &root.join("src/app.css"),
        ".app-header { color: red; }\n.profile-card { padding: 1rem; }\n.nav-link { color: blue; }\n.legacy-promo-banner { display: none; }\n",
    );
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => (<div className=\"app-header\"><span className=\"profile-card\"><a className=\"nav-link\">x</a></span></div>);\n",
    );

    let refs = unreferenced_classes(root);
    assert_eq!(refs.len(), 1, "only the dead class is flagged: {refs:#?}");
    assert_eq!(refs[0]["class"], "legacy-promo-banner");
    assert_eq!(refs[0]["path"], "src/app.css");
    assert_eq!(refs[0]["line"], 4);
    let action = &refs[0]["actions"][0];
    assert_eq!(action["type"], "verify-unused");
    assert!(
        action["description"]
            .as_str()
            .is_some_and(|d| d.contains("CMS") && d.contains("server")),
        "verify action names the unscanned surfaces: {action:#?}"
    );
}

#[test]
fn health_css_unreferenced_abstains_on_preprocessor_dominant() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"scssheavy"}"#);
    write_file(&root.join("src/app.css"), ".used { color: red; }\n");
    write_file(&root.join("src/a.scss"), ".dead-banner { color: blue; }\n");
    write_file(&root.join("src/b.scss"), ".other-dead { color: green; }\n");
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => <div className=\"used\">x</div>;\n",
    );
    // 2 scss vs 1 css -> preprocessor-dominant -> abstain entirely.
    let css = css_analytics(root);
    assert!(unreferenced_classes(root).is_empty());
    assert_eq!(css["summary"]["preprocessor_stylesheets"].as_u64(), Some(2));
    assert_eq!(
        css["summary"]["preprocessor_reachability_abstained"].as_bool(),
        Some(true)
    );
    let out = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        out.stdout.contains("Sass/Less reachability skipped"),
        "human CSS output should explain preprocessor abstain: {}",
        out.stdout
    );
}

#[test]
fn health_css_unreferenced_abstains_published_and_dynamic() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    // `dist/lib.css` is a published entry (package.json `style`), so its classes
    // are consumed externally and must not be flagged.
    write_file(
        &root.join("package.json"),
        r#"{"name":"pub","style":"dist/lib.css"}"#,
    );
    write_file(
        &root.join("dist/lib.css"),
        ".lib-button { color: red; }\n.lib-unused-public { color: blue; }\n",
    );
    // `app.css` is locally consumed; `.feature-modal` is only ever assembled
    // dynamically (substring of a clsx call), so it must NOT be flagged.
    write_file(
        &root.join("src/app.css"),
        ".sidebar { color: red; }\n.feature-modal { color: blue; }\n",
    );
    write_file(
        &root.join("src/App.jsx"),
        "export const C = ({on}) => <div className={clsx(\"sidebar\", on && \"feature-modal\")}>x</div>;\n",
    );
    let refs = unreferenced_classes(root);
    assert!(
        !refs.iter().any(|r| r["class"] == "lib-unused-public"),
        "published-surface class must not be flagged: {refs:#?}"
    );
    assert!(
        !refs.iter().any(|r| r["class"] == "feature-modal"),
        "dynamically-assembled class (substring of clsx arg) must not be flagged: {refs:#?}"
    );
}

#[test]
fn health_css_unreferenced_renders_in_human() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"unrefhuman"}"#);
    write_file(
        &root.join("src/app.css"),
        ".header-bar { color: red; }\n.orphaned-widget { display: none; }\n",
    );
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => <div className=\"header-bar\">x</div>;\n",
    );
    let out = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        out.stdout.contains("referenced by no in-project markup")
            && out.stdout.contains("orphaned-widget")
            && out.stdout.contains("CMS"),
        "human output renders the unreferenced class with the unscanned-surface disclosure: stdout={:?}",
        out.stdout
    );
}

#[test]
fn health_css_flags_unused_font_face() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"deadfont"}"#);
    // `DeadFont` is declared + downloaded but applied by nothing; `LiveFont` is
    // declared AND applied via `.title`.
    write_file(
        &root.join("src/fonts.css"),
        "@font-face { font-family: \"DeadFont\"; src: url(./dead.woff2); }\n@font-face { font-family: \"LiveFont\"; src: url(./live.woff2); }\n.title { font-family: LiveFont, sans-serif; }\n",
    );
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => <h1 className=\"title\">x</h1>;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    assert_eq!(css["summary"]["unused_font_faces"], 1);
    let ff = css["unused_font_faces"]
        .as_array()
        .expect("unused_font_faces located list");
    assert_eq!(ff.len(), 1, "only the dead font is flagged: {ff:#?}");
    assert_eq!(ff[0]["family"], "DeadFont");
    assert_eq!(ff[0]["path"], "src/fonts.css");
    assert!(
        !ff.iter().any(|f| f["family"] == "LiveFont"),
        "an applied @font-face must not be flagged: {ff:#?}"
    );
    assert_eq!(ff[0]["actions"][0]["type"], "verify-unused");
}

#[test]
fn health_css_unused_font_face_abstains_when_used_outside_css() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"jsfont"}"#);
    // `CanvasFont` is declared in CSS but applied only from JavaScript (a canvas
    // `fontFamily` assignment), which the CSS-only scan cannot see. The source
    // substring check must keep it out of the dead set.
    write_file(
        &root.join("src/fonts.css"),
        "@font-face { font-family: \"CanvasFont\"; src: url(./c.woff2); }\n.x { color: red; }\n",
    );
    write_file(
        &root.join("src/canvas.ts"),
        "export const setup = (ctx: CanvasRenderingContext2D) => { ctx.font = '16px CanvasFont'; };\n",
    );
    write_file(&root.join("src/App.jsx"), "export const C = () => null;\n");

    let css = parse_json(&run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let count = css
        .get("css_analytics")
        .and_then(|c| c.get("summary"))
        .and_then(|s| s.get("unused_font_faces"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    assert_eq!(
        count, 0,
        "a font applied from JS must not be flagged: {css}"
    );
}

/// Run `fallow health --css` and return the `css_analytics` node (or `Null`).
fn css_analytics(root: &std::path::Path) -> serde_json::Value {
    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    parse_json(&out)
        .get("css_analytics")
        .cloned()
        .unwrap_or(serde_json::Value::Null)
}

/// The flagged `unused_theme_tokens` token strings, sorted.
fn flagged_theme_tokens(css: &serde_json::Value) -> Vec<String> {
    css.get("unused_theme_tokens")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            let mut v: Vec<String> = a
                .iter()
                .filter_map(|t| t["token"].as_str().map(str::to_owned))
                .collect();
            v.sort();
            v
        })
        .unwrap_or_default()
}

/// A v4 `package.json` declaring the `tailwindcss` dependency (the v4 gate).
const TW_PKG: &str = r#"{"name":"twtheme","devDependencies":{"tailwindcss":"^4.0.0"}}"#;

#[test]
fn health_css_flags_unused_theme_token() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), TW_PKG);
    // `--color-brand` generates `bg-brand` (used); `--shadow-glow` generates
    // `shadow-glow` (used by nothing): only the latter is a dead design token.
    write_file(
        &root.join("src/theme.css"),
        "@theme {\n  --color-brand: #f05a28;\n  --shadow-glow: 0 0 8px red;\n}\n",
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const C = () => <div className=\"bg-brand p-4\" />;\n",
    );

    let css = css_analytics(root);
    assert_eq!(css["summary"]["unused_theme_tokens"], 1, "{css:#?}");
    let tokens = css["unused_theme_tokens"]
        .as_array()
        .expect("unused_theme_tokens located list");
    assert_eq!(
        tokens.len(),
        1,
        "only the dead token is flagged: {tokens:#?}"
    );
    assert_eq!(tokens[0]["token"], "--shadow-glow");
    assert_eq!(tokens[0]["namespace"], "shadow");
    assert_eq!(tokens[0]["path"], "src/theme.css");
    assert_eq!(tokens[0]["line"], 3);
    assert_eq!(tokens[0]["actions"][0]["type"], "verify-unused");
    assert_eq!(tokens[0]["actions"][0]["auto_fixable"], false);
    // The verify command embeds the LITERAL qualified search terms.
    let command = tokens[0]["actions"][0]["command"]
        .as_str()
        .expect("verify command");
    assert!(command.contains("-glow"), "command: {command}");
    assert!(command.contains("--shadow-glow"), "command: {command}");
}

#[test]
fn health_css_theme_token_dictionary_word_not_credited_by_bare_word() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), TW_PKG);
    // The make-or-break: a token named `brand` / `card` must NOT be credited
    // merely because the WORD appears in source (branding, discard, cardboard).
    // Only a real `-<name>` utility suffix credits it.
    write_file(
        &root.join("src/theme.css"),
        "@theme {\n  --color-brand: #f05a28;\n  --radius-card: 8px;\n}\n",
    );
    write_file(
        &root.join("src/App.tsx"),
        "// brand card branding discard cardboard rebrand\nexport const brand = 'brand';\nconst card = { cardboard: true };\nexport const cls = 'flex p-4 unrelated-thing';\n",
    );

    let css = css_analytics(root);
    assert_eq!(
        flagged_theme_tokens(&css),
        vec!["--color-brand".to_string(), "--radius-card".to_string()],
        "bare dictionary words must NOT credit a theme token: {css:#?}"
    );
}

#[test]
fn health_css_unused_theme_token_renders_in_human() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), TW_PKG);
    write_file(
        &root.join("src/theme.css"),
        "@theme {\n  --shadow-glow: 0 0 8px red;\n}\n",
    );
    write_file(&root.join("src/App.tsx"), "export const C = () => null;\n");

    let out = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        out.stdout.contains("@theme token") && out.stdout.contains("--shadow-glow"),
        "human output should list the unused @theme token: {}",
        out.stdout
    );
}

#[test]
fn health_css_flags_font_size_unit_mix_above_floor() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("package.json"), r#"{"name":"unitmix"}"#);
    // A type scale split across px and rem, above the floor (>= 6 distinct sizes,
    // 2 units): the unit-mix candidate fires with a per-unit breakdown.
    write_file(
        &root.join("src/type.css"),
        ".a{font-size:12px}.b{font-size:14px}.c{font-size:16px}.d{font-size:1rem}.e{font-size:1.25rem}.f{font-size:1.5rem}\n",
    );
    write_file(&root.join("src/App.jsx"), "export const C = () => null;\n");

    let css = parse_json(&run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let analytics = css
        .get("css_analytics")
        .expect("css_analytics present with --css");
    assert_eq!(analytics["summary"]["font_size_units_used"], 2);
    let mix = analytics
        .get("font_size_unit_mix")
        .expect("font_size_unit_mix candidate present above the floor");
    let notations = mix["notations"].as_array().expect("notations array");
    assert_eq!(notations.len(), 2, "px + rem: {mix:#?}");
    let units: Vec<&str> = notations
        .iter()
        .filter_map(|n| n["notation"].as_str())
        .collect();
    assert!(units.contains(&"px") && units.contains(&"rem"), "{units:?}");
    assert_eq!(mix["actions"][0]["type"], "standardize");
}

#[test]
fn health_css_flags_unresolved_class_typo() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-class-typo","version":"1.0.0"}"#,
    );
    // `card-title` and `btn-primary` are authored CSS classes.
    write_file(
        &root.join("src/styles.css"),
        ".card-title { color: red; }\n.btn-primary { color: blue; }\n",
    );
    // `card-tite` is a one-edit typo of `card-title` (flag + suggest).
    // `btn-primary` matches a definition (NOT flagged).
    // `flex` is a Tailwind utility, not one edit from any class (NOT flagged).
    // `xy` is too short to typo-check (NOT flagged).
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => (\n  <div className=\"card-tite flex\">\n    <span className=\"btn-primary xy\">ok</span>\n  </div>\n);\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    assert_eq!(css["summary"]["unresolved_class_references"], 1);

    let refs = css["unresolved_class_references"]
        .as_array()
        .expect("unresolved_class_references located list");
    assert_eq!(refs.len(), 1, "only the typo is flagged: {refs:#?}");
    assert_eq!(refs[0]["class"], "card-tite");
    assert_eq!(refs[0]["suggestion"], "card-title");
    assert_eq!(refs[0]["path"], "src/App.jsx");
    assert!(
        !refs.iter().any(|r| r["class"] == "btn-primary"),
        "a correctly-spelled class must not be flagged: {refs:#?}"
    );
    assert!(
        !refs
            .iter()
            .any(|r| r["class"] == "flex" || r["class"] == "xy"),
        "Tailwind utilities and short tokens must not be flagged: {refs:#?}"
    );

    let actions = refs[0]["actions"]
        .as_array()
        .expect("unresolved class actions array");
    assert_eq!(actions[0]["type"], "verify-undefined");
    assert_eq!(actions[0]["auto_fixable"], false);
    assert!(
        actions[0]["command"]
            .as_str()
            .is_some_and(|c| c.contains("card-tite")),
        "verify action carries a read-only token search: {actions:#?}"
    );
}

#[test]
fn health_css_unreferenced_class_not_credited_by_custom_property_substring() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-custom-property-substring","dependencies":{"tailwindcss":"^4.0.0"}}"#,
    );
    write_file(
        &root.join("src/app.css"),
        r#"@import "tailwindcss";
:root {
  --btn-primary-bg: var(--color-teal-900);
  --btn-primary-shadow: var(--color-teal-900);
}

@layer components {
  .btn-primary {
    @apply bg-teal-900 shadow-[var(--btn-primary-shadow)]/20;
  }

  .btn-primary-bg {
    @apply bg-teal-800;
  }

  .btn-secondary {
    @apply bg-gold-400;
  }

  .btn-ghost {
    @apply bg-white/60;
  }

  .used-card {
    @apply rounded-xl;
  }
}
"#,
    );
    write_file(
        &root.join("src/Button.tsx"),
        r#"const cn = (...parts: Array<string | false>) => parts.filter(Boolean).join(" ");

export const Button = () => (
  <button className={cn("used-card", "bg-[var(--btn-primary-bg)]", "shadow-[var(--btn-primary-shadow)]/20")}>
    Pay
  </button>
);
"#,
    );

    assert_eq!(
        css_list_names(root, "unreferenced_css_classes", "class"),
        vec![
            "btn-ghost".to_string(),
            "btn-primary".to_string(),
            "btn-primary-bg".to_string(),
            "btn-secondary".to_string()
        ],
        "custom property names inside arbitrary values must not credit similarly named CSS classes"
    );
}

#[test]
fn health_css_important_reset_findings_are_verify_first() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-important-reset","dependencies":{"tailwindcss":"^4.0.0"}}"#,
    );
    write_file(
        &root.join("src/app.css"),
        r#"@import "tailwindcss";

@media (prefers-reduced-motion: reduce) {
  *,
  *::before,
  *::after {
    animation-duration: 0.01ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0.01ms !important;
    scroll-behavior: auto !important;
  }
}
"#,
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const App = () => null;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--report-only",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = crate::common::parse_analysis(&out);
    let findings = json["styling_findings"]
        .as_array()
        .expect("styling findings");
    assert!(
        findings.iter().any(|finding| {
            finding["code"] == "css-selector-complexity"
                && finding["sub_kind"] == "important-density"
                && finding["confidence"] == "low"
                && finding["agent_disposition"] == "verify-first"
        }),
        "accessibility reset important usage should be verify-first: {findings:#?}"
    );
}

#[test]
fn health_css_third_party_important_overrides_are_verify_first() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-third-party-important","dependencies":{"tailwindcss":"^4.0.0"}}"#,
    );
    write_file(
        &root.join("src/app.css"),
        r#"@import "tailwindcss";

[data-sonner-toast].app-toast {
  background: rgb(255 255 255 / 0.6) !important;
  border: 1px solid rgb(231 229 228) !important;
  font-family: var(--font-sans) !important;
}
"#,
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const App = () => null;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--report-only",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = crate::common::parse_analysis(&out);
    let findings = json["styling_findings"]
        .as_array()
        .expect("styling findings");
    assert!(
        findings.iter().any(|finding| {
            finding["code"] == "css-selector-complexity"
                && finding["sub_kind"] == "important-density"
                && finding["confidence"] == "low"
                && finding["agent_disposition"] == "verify-first"
                && finding["fix_hint"]
                    .as_str()
                    .is_some_and(|hint| hint.contains("cleanup is not proven"))
        }),
        "third-party widget important usage should be verify-first: {findings:#?}"
    );
}

#[test]
fn health_css_keeps_tokenless_raw_values_out_of_styling_findings() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-tokenless-raw-style","version":"1.0.0"}"#,
    );
    write_file(
        &root.join("src/app.css"),
        ".card { color: #123456; font-size: 17px; }\n",
    );
    write_file(
        &root.join("src/App.tsx"),
        "export const App = () => null;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--report-only",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = crate::common::parse_analysis(&out);
    assert!(
        json["css_analytics"]["raw_style_values"]
            .as_array()
            .is_some_and(|raw| !raw.is_empty()),
        "raw style values should stay available in css analytics: {}",
        out.stdout
    );
    let findings = json["styling_findings"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    assert!(
        !findings
            .iter()
            .any(|finding| finding["sub_kind"] == "raw-style-value"),
        "tokenless raw values should not be promoted to styling findings: {findings:#?}"
    );
}

#[test]
fn health_css_unresolved_class_renders_in_human() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-class-typo-human","version":"1.0.0"}"#,
    );
    write_file(
        &root.join("src/styles.css"),
        ".sidebar-nav { color: red; }\n",
    );
    write_file(
        &root.join("src/App.jsx"),
        "export const C = () => <nav className=\"sidebar-nev\">x</nav>;\n",
    );

    let out = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        out.stdout.contains("likely class typo")
            && out.stdout.contains("sidebar-nev")
            && out.stdout.contains("did you mean")
            && out.stdout.contains("sidebar-nav"),
        "human output renders the typo with a suggestion: stdout={:?}",
        out.stdout
    );
}

#[test]
fn health_css_flags_duplicate_declaration_blocks() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-dup","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // `.card` and `.panel` share an identical 4-declaration block in a different
    // order (one group). `.small` / `.other` share a 3-declaration block (below
    // the 4-floor, not reported). `.unique` is a 4-declaration block appearing
    // once (not reported).
    write_file(
        &root.join("src/a.css"),
        ".card { padding: 8px; margin: 4px; border-radius: 4px; color: red; }\n\
         .small { gap: 1px; width: 2px; height: 3px; }\n",
    );
    write_file(
        &root.join("src/b.css"),
        ".panel { color: red; border-radius: 4px; padding: 8px; margin: 4px; }\n\
         .other { gap: 1px; width: 2px; height: 3px; }\n\
         .unique { top: 1px; left: 2px; right: 3px; bottom: 4px; }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    let summary = &css["summary"];

    // Only the 4-declaration `.card`/`.panel` block is a group (order-insensitive).
    assert_eq!(
        summary["duplicate_declaration_blocks"], 1,
        "summary: {summary}"
    );
    // savings = (2 occurrences - 1) * 4 declarations = 4.
    assert_eq!(
        summary["duplicate_declarations_total"], 4,
        "summary: {summary}"
    );

    let groups = css["duplicate_declaration_blocks"]
        .as_array()
        .expect("duplicate_declaration_blocks array");
    assert_eq!(groups.len(), 1);
    let g = &groups[0];
    assert_eq!(g["declaration_count"], 4);
    assert_eq!(g["occurrence_count"], 2);
    assert_eq!(g["estimated_savings"], 4);
    let occ = g["occurrences"].as_array().expect("occurrences array");
    assert_eq!(occ.len(), 2);
    // Sorted by (path, line): a.css before b.css.
    assert_eq!(occ[0]["path"], "src/a.css");
    assert_eq!(occ[1]["path"], "src/b.css");

    // Agent parity: a consolidate action (guidance-only, no command).
    let actions = g["actions"].as_array().expect("actions array");
    assert_eq!(actions[0]["type"], "consolidate");
    assert_eq!(actions[0]["auto_fixable"], false);
    assert!(
        actions[0].get("command").is_none(),
        "consolidate is guidance-only, no command: {actions:#?}"
    );

    // Human output renders the located group with savings + occurrences.
    let human = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        human.stdout.contains("duplicate declaration blocks")
            && human.stdout.contains("4 declarations in 2 rules")
            && human.stdout.contains("src/a.css:1"),
        "human output renders the duplicate-block group: stdout={:?}",
        human.stdout
    );
}

#[test]
fn health_css_preprocessor_virtual_stylesheets_feed_structural_analytics() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"preprocessor-analytics","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(
        &root.join("src/a.scss"),
        "$brand: #f00;\n\
         .card {\n\
           .body {\n\
             .title {\n\
               &:hover {\n\
                 color: $brand;\n\
                 padding: 8px;\n\
                 margin: 4px;\n\
                 border-radius: 4px;\n\
               }\n\
             }\n\
           }\n\
         }\n",
    );
    write_file(
        &root.join("src/b.less"),
        "@brand: #f00;\n\
         .panel {\n\
           color: @brand;\n\
           border-radius: 4px;\n\
           padding: 8px;\n\
           margin: 4px;\n\
         }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    let summary = &css["summary"];
    assert_eq!(summary["files_analyzed"], 2, "summary: {summary}");
    assert_eq!(summary["preprocessor_stylesheets"], 2, "summary: {summary}");
    assert!(
        summary["max_nesting_depth"].as_u64().unwrap_or(0) >= 3,
        "nested SCSS should feed structural nesting metrics: {summary}"
    );
    assert_eq!(
        summary["duplicate_declaration_blocks"], 1,
        "SCSS and Less matching declaration blocks should be grouped: {summary}"
    );

    let groups = css["duplicate_declaration_blocks"]
        .as_array()
        .expect("duplicate_declaration_blocks array");
    let paths: Vec<_> = groups[0]["occurrences"]
        .as_array()
        .expect("occurrences array")
        .iter()
        .map(|occ| occ["path"].as_str().unwrap_or_default())
        .collect();
    assert!(
        paths.contains(&"src/a.scss") && paths.contains(&"src/b.less"),
        "duplicate block should point back to preprocessor sources: {groups:?}"
    );
}

fn keyframes_health(files: &[(&str, &str)], format: &str) -> crate::common::CommandOutput {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"scss-keyframes-refs","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    for (path, source) in files {
        write_file(&root.join(path), source);
    }
    run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            format,
            "--quiet",
        ],
    )
}

fn keyframes_health_json(files: &[(&str, &str)]) -> serde_json::Value {
    parse_json(&keyframes_health(files, "json"))["css_analytics"].clone()
}

fn scss_keyframes_health(scss: &str) -> serde_json::Value {
    keyframes_health_json(&[("src/styles.scss", scss)])
}

fn unreferenced_keyframe_names(css: &serde_json::Value) -> Vec<String> {
    css["unreferenced_keyframes"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|kf| kf["name"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn health_css_scss_mixin_parameter_and_literal_variable_reference_keyframes() {
    let css = scss_keyframes_health(
        "@mixin animate($name) {\n  animation: $name 1s;\n}\n\
         $fade: fade-in;\n\
         .a {\n  @include animate(spin);\n}\n\
         .b {\n  animation: $fade 2s;\n}\n\
         @keyframes spin {\n  to { transform: rotate(360deg); }\n}\n\
         @keyframes fade-in {\n  from { opacity: 0; }\n}\n\
         @keyframes dead {\n  to { opacity: 1; }\n}\n",
    );
    let summary = &css["summary"];
    assert_eq!(summary["keyframes_defined"], 3, "summary: {summary}");
    assert_eq!(summary["keyframes_unreferenced"], 1, "summary: {summary}");
    assert_eq!(summary["keyframes_unchecked"], 0, "summary: {summary}");
    assert_eq!(unreferenced_keyframe_names(&css), vec!["dead"]);
}

#[test]
fn health_css_unresolved_scss_variable_skips_only_preprocessor_keyframes() {
    let css = keyframes_health_json(&[
        (
            "src/a.scss",
            "$name: get-name();\n.a { animation: $name 1s; }\n\
             @keyframes scss-only { to { opacity: 1; } }\n",
        ),
        (
            "src/b.css",
            "@keyframes plain-dead { to { opacity: 1; } }\n",
        ),
    ]);
    let summary = &css["summary"];
    assert_eq!(summary["keyframes_defined"], 2, "summary: {summary}");
    assert_eq!(summary["keyframes_unchecked"], 1, "summary: {summary}");
    assert_eq!(summary["keyframes_unreferenced"], 1, "summary: {summary}");
    assert_eq!(unreferenced_keyframe_names(&css), vec!["plain-dead"]);
}

#[test]
fn health_css_unchecked_keyframes_show_in_human_and_markdown_output() {
    let files = [(
        "src/a.scss",
        ".a { animation: #{$prefix}-in 1s; }\n\
         @keyframes fade-in { to { opacity: 1; } }\n",
    )];
    let human = keyframes_health(&files, "human");
    assert!(
        human.stdout.contains(
            "1 not checked (a Sass/Less animation value uses a variable or an interpolation)"
        ),
        "stdout: {}",
        human.stdout
    );
    let markdown = keyframes_health(&files, "markdown");
    assert!(
        markdown.stdout.contains(
            "0 unreferenced + 0 undefined @keyframes, 1 not checked (a Sass/Less animation value uses a variable or an interpolation)"
        ),
        "stdout: {}",
        markdown.stdout
    );
}

#[test]
fn health_css_preprocessor_findings_report_source_lines() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"preprocessor-lines","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(
        &root.join("src/a.scss"),
        "// comment one\n\
         \n\
         // comment two\n\
         \n\
         .card {\n\
         \n\
           .body .title .icon .x .y {\n\
             color: red;\n\
           }\n\
         }\n",
    );
    write_file(
        &root.join("src/B.vue"),
        "<template>\n\
         <div class=\"b\"><span /></div>\n\
         </template>\n\
         \n\
         <script setup lang=\"ts\">\n\
         const x = 1\n\
         </script>\n\
         \n\
         <style lang=\"scss\" scoped>\n\
         // note\n\
         \n\
         .b {\n\
           .p .q .r .s .t {\n\
             color: blue;\n\
           }\n\
         \n\
           @media (min-width: 600px) {\n\
             .u .v .w .x .y {\n\
               color: green;\n\
             }\n\
           }\n\
         }\n\
         </style>\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let files = json["css_analytics"]["files"]
        .as_array()
        .expect("css_analytics.files array");
    let lines_for = |path: &str| -> Vec<u64> {
        let file = files
            .iter()
            .find(|file| file["path"] == path)
            .unwrap_or_else(|| panic!("{path} listed in css_analytics.files: {files:?}"));
        let mut lines: Vec<u64> = file["analytics"]["notable_rules"]
            .as_array()
            .expect("notable_rules array")
            .iter()
            .map(|rule| rule["line"].as_u64().expect("rule line"))
            .collect();
        lines.sort_unstable();
        lines
    };
    assert_eq!(lines_for("src/a.scss"), vec![7]);
    assert_eq!(lines_for("src/B.vue"), vec![13, 18]);
}

#[test]
fn health_css_counts_shadow_radius_lineheight_sprawl() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-sprawl","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // Distinct shadows {0 1px 2px #000, 0 2px 4px #111} = 2; radii {4px, 8px} = 2;
    // line-heights {1.5, 2} = 2. Each rule has 3 declarations (below the
    // duplicate-block floor, so no interference).
    write_file(
        &root.join("src/styles.css"),
        ".a { box-shadow: 0 1px 2px #000; border-radius: 4px; line-height: 1.5; }\n\
         .b { box-shadow: 0 2px 4px #111; border-radius: 4px; line-height: 1.5; }\n\
         .c { box-shadow: 0 1px 2px #000; border-radius: 8px; line-height: 2; }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let s = &json["css_analytics"]["summary"];
    assert_eq!(s["unique_box_shadows"], 2, "summary: {s}");
    assert_eq!(s["unique_border_radii"], 2, "summary: {s}");
    assert_eq!(s["unique_line_heights"], 2, "summary: {s}");

    // The human "(cont.)" line surfaces them only when present.
    let human = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        human.stdout.contains("value sprawl (cont.)") && human.stdout.contains("shadow"),
        "human renders shadow/radius/line-height sprawl: stdout={:?}",
        human.stdout
    );
}

#[test]
fn health_css_flags_tailwind_arbitrary_values() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    // The tailwindcss dependency gates the arbitrary-value markup scan on.
    write_file(
        &root.join("package.json"),
        r#"{"name":"tw","version":"1.0.0","devDependencies":{"tailwindcss":"^3.4.0"}}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(&root.join("src/app.css"), ".x { color: red; }\n");
    write_file(
        &root.join("src/Button.tsx"),
        "export const B = () => <div className=\"w-[13px] bg-[#abc] w-[13px]\">x</div>;\n",
    );
    write_file(
        &root.join("src/Card.tsx"),
        "export const C = () => <div className=\"top-[7px]\">y</div>;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    let s = &css["summary"];
    // Distinct tokens: w-[13px], bg-[#abc], top-[7px] = 3; total uses = 4.
    assert_eq!(s["tailwind_arbitrary_values"], 3, "summary: {s}");
    assert_eq!(s["tailwind_arbitrary_value_uses"], 4, "summary: {s}");

    let arb = css["tailwind_arbitrary_values"]
        .as_array()
        .expect("tailwind_arbitrary_values array");
    // Sorted by use count descending: w-[13px] (2x) first, located at its first file.
    assert_eq!(arb[0]["value"], "w-[13px]");
    assert_eq!(arb[0]["count"], 2);
    assert_eq!(arb[0]["path"], "src/Button.tsx");

    // Each entry carries a replace-with-token action with a find-all search.
    let actions = arb[0]["actions"].as_array().expect("actions array");
    assert_eq!(actions[0]["type"], "replace-with-token");
    assert_eq!(actions[0]["auto_fixable"], false);
    assert!(
        actions[0]["command"]
            .as_str()
            .is_some_and(|c| c.contains("grep -rnF 'w-[13px]'")),
        "action carries a fixed-string search for the token: {actions:#?}"
    );

    // Human output surfaces the bypass section.
    let human = run_fallow_in_root("health", root, &["--css", "--max-crap", "10000", "--quiet"]);
    assert!(
        human.stdout.contains("Tailwind arbitrary values")
            && human.stdout.contains("w-[13px] (2x)"),
        "human renders the Tailwind arbitrary-value section: stdout={:?}",
        human.stdout
    );
}

#[test]
fn health_css_tailwind_ignore_patterns_filter_findings_and_analytics() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"tailwind-exclusions","devDependencies":{"tailwindcss":"^4.0.0"}}"#,
    );
    write_file(&root.join("src/app.css"), ".x { color: red; }\n");
    write_file(
        &root.join("src/index.tsx"),
        r#"export const B = () => <div className="icon-[lucide--eye] hover:icon-[mdi--account]
w-[13px] hover:bg-[#abc] w-[13px]">x</div>;"#,
    );

    for (patterns, expected, uses) in [
        (
            "[]",
            vec![
                "bg-[#abc]",
                "icon-[lucide--eye]",
                "icon-[mdi--account]",
                "w-[13px]",
            ],
            5,
        ),
        (r#"["^icon-\\["]"#, vec!["bg-[#abc]", "w-[13px]"], 3),
        (
            r#"["^bg-\\["]"#,
            vec!["icon-[lucide--eye]", "icon-[mdi--account]", "w-[13px]"],
            4,
        ),
        (
            r#"["^icon-\\[lucide--eye\\]$"]"#,
            vec!["bg-[#abc]", "icon-[mdi--account]", "w-[13px]"],
            4,
        ),
        (r#"["^icon-\\[", "^bg-\\["]"#, vec!["w-[13px]"], 2),
    ] {
        write_file(
            &root.join(".fallowrc.json"),
            &format!(r#"{{"health":{{"tailwindIgnorePatterns":{patterns}}}}}"#),
        );
        let out = run_fallow_in_root(
            "health",
            root,
            &["--css", "--format", "json", "--quiet", "--no-cache"],
        );
        let json = crate::common::parse_analysis(&out);
        let css = &json["css_analytics"];
        let mut values: Vec<_> = css["tailwind_arbitrary_values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["value"].as_str().unwrap())
            .collect();
        values.sort_unstable();
        assert_eq!(values, expected, "patterns: {patterns}");
        assert_eq!(css["summary"]["tailwind_arbitrary_values"], expected.len());
        assert_eq!(css["summary"]["tailwind_arbitrary_value_uses"], uses);
        let mut findings: Vec<_> = json["styling_findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["sub_kind"] == "tailwind-arbitrary-value")
            .map(|finding| finding["value"].as_str().unwrap())
            .collect();
        findings.sort_unstable();
        assert_eq!(findings, expected, "patterns: {patterns}");
        let width = css["tailwind_arbitrary_values"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["value"] == "w-[13px]")
            .unwrap();
        assert_eq!(width["line"], 2);
    }
}

#[test]
fn health_css_emits_selector_and_dead_surface_styling_findings() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        root.join("package.json").as_path(),
        r#"{"name":"css-findings"}"#,
    );
    write_file(root.join("src/index.ts").as_path(), "export const x = 1;\n");
    write_file(
        root.join("src/styles.css").as_path(),
        "#app .card .title { color: red; }\n",
    );
    write_file(
        root.join("src/Card.vue").as_path(),
        "<template><div class=\"used\">x</div></template>\n\
         <style scoped>\n\
         .used { color: green; }\n\
         .dead { color: red; }\n\
         </style>\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = crate::common::parse_analysis(&out);
    let findings = json["styling_findings"]
        .as_array()
        .expect("styling findings array");
    assert!(
        findings
            .iter()
            .all(|finding| finding.get("introduced").is_none()),
        "standalone health must omit audit-only attribution: {findings:#?}"
    );
    assert!(
        findings.iter().any(|finding| {
            finding["code"] == "css-selector-complexity"
                && finding["sub_kind"] == "high-specificity"
                && finding["path"] == "src/styles.css"
        }),
        "selector-complexity finding present: {findings:#?}"
    );
    assert!(
        findings.iter().any(|finding| {
            finding["code"] == "css-dead-surface"
                && finding["sub_kind"] == "scoped-unused-class"
                && finding["path"] == "src/Card.vue"
        }),
        "dead-surface finding present: {findings:#?}"
    );
}

#[test]
fn health_css_flags_unused_at_rules() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"atrules","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // `--used` is registered AND referenced; `--orphan` is registered but never
    // var()'d -> unused @property. `base` is declared and populated; `utilities`
    // is declared but never populated -> unused @layer.
    write_file(
        &root.join("src/styles.css"),
        "@property --used { syntax: \"<color>\"; inherits: false; initial-value: red; }\n\
         @property --orphan { syntax: \"<length>\"; inherits: false; initial-value: 0px; }\n\
         @layer base, utilities;\n\
         @layer base { .a { color: var(--used); } }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css");
    let s = &css["summary"];
    assert_eq!(s["unused_property_registrations"], 1, "summary: {s}");
    assert_eq!(s["unused_layers"], 1, "summary: {s}");

    let entries = css["unused_at_rules"]
        .as_array()
        .expect("unused_at_rules array");
    assert_eq!(entries.len(), 2);
    let prop = entries
        .iter()
        .find(|e| e["type"] == "property-registration")
        .expect("property-registration entry");
    assert_eq!(prop["name"], "--orphan");
    assert_eq!(prop["path"], "src/styles.css");
    assert_eq!(prop["actions"][0]["type"], "verify-unused");
    let layer = entries
        .iter()
        .find(|e| e["type"] == "layer")
        .expect("layer entry");
    assert_eq!(layer["name"], "utilities");
}

#[test]
fn health_css_markdown_section_present() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"md","version":"1.0.0"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(
        &root.join("src/styles.css"),
        "#main { color: red; }\n.spinner { animation-name: ghost; }\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "markdown",
            "--quiet",
        ],
    );
    assert!(
        out.stdout.contains("## CSS Health")
            && out.stdout.contains("Value sprawl")
            && out.stdout.contains("Candidates")
            && out.stdout.contains("ghost"),
        "markdown CSS Health section renders summary + undefined keyframe: stdout={:?}",
        out.stdout
    );
}

#[test]
fn health_css_flags_unused_scoped_vue_class() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"vue-fixture","version":"1.0.0","dependencies":{"vue":"^3.4.0"}}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    // `.used` is referenced in the template; `.dead` is referenced nowhere.
    write_file(
        &root.join("src/App.vue"),
        "<template><div class=\"used\"></div></template>\n\
         <style scoped>.used { color: red; } .dead { color: blue; }</style>\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);
    let css = json
        .get("css_analytics")
        .expect("css_analytics present with --css and a scoped-dead class");
    assert_eq!(
        css["summary"]["scoped_unused_classes"], 1,
        "stdout: {}",
        out.stdout
    );
    let scoped = css["scoped_unused"]
        .as_array()
        .expect("scoped_unused array");
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0]["classes"][0], "dead");

    // The scoped candidate also carries a verify action, but with no command:
    // the component-scoped scan already covers static uses, so the residual
    // check (dynamic string bindings) is manual.
    let scoped_actions = scoped[0]["actions"]
        .as_array()
        .expect("scoped_unused actions array");
    assert_eq!(scoped_actions[0]["type"], "verify-unused");
    assert!(
        scoped_actions[0].get("command").is_none(),
        "scoped verify action omits a command: {scoped_actions:#?}"
    );

    // The SFC `<style>` block is folded into the metric path, so the component's
    // styles are analyzed (red + blue), not silently excluded.
    assert_eq!(
        css["summary"]["files_analyzed"], 1,
        "stdout: {}",
        out.stdout
    );
    assert!(
        css["summary"]["unique_colors"].as_u64().unwrap() >= 2,
        "the SFC <style> colors are counted: {}",
        out.stdout
    );
}

#[test]
fn health_css_human_section_survives_empty_complexity_section() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-human","version":"1.0.0"}"#,
    );
    // Trivial code: no complexity finding, so the `--complexity` section is empty.
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_file(&root.join("src/styles.css"), "#main { color: red; }\n");

    // `--complexity` selects an (empty) section without forcing a score. Without
    // including css_analytics in the empty-report early-return, the human
    // renderer would print the green "no findings" line and drop the CSS
    // section. This is the human-output path the JSON tests do not cover.
    let out = run_fallow_in_root(
        "health",
        root,
        &["--css", "--complexity", "--max-crap", "10000", "--quiet"],
    );
    assert!(
        out.stdout.contains("CSS health"),
        "human output must keep the CSS health section: stdout={:?} stderr={:?}",
        out.stdout,
        out.stderr
    );
}

/// CSS-in-JS first-class, Phase 3b: `fallow health --css` lifts styled-components
/// / emotion tagged-template CSS into the styling analytics so a CSS-in-JS app
/// gets non-null `css_analytics` + `styling_health` instead of `null`, with
/// cross-file duplicate styled blocks surfaced and notable-rule line numbers
/// mapped back to the styled template. Also pins the dep gate: a project with no
/// CSS-in-JS library never analyzes its JS/TS files (no `files_analyzed`
/// inflation).
#[test]
fn health_css_lifts_css_in_js_tagged_templates() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-in-js-health-fixture","version":"1.0.0","dependencies":{"styled-components":"^6.1.0"}}"#,
    );
    // Two files share an identical 4-declaration styled block (cross-file
    // design-system erosion); a third file has a notable `!important` rule and an
    // interpolation-heavy template.
    write_file(
        &root.join("src/CardA.tsx"),
        "import styled from 'styled-components';\n\
         export const CardA = styled.div`\n\
         display: flex;\n\
         align-items: center;\n\
         justify-content: space-between;\n\
         padding: 16px;\n\
         `;\n",
    );
    write_file(
        &root.join("src/CardB.tsx"),
        "import styled from 'styled-components';\n\
         export const CardB = styled.section`\n\
         display: flex;\n\
         align-items: center;\n\
         justify-content: space-between;\n\
         padding: 16px;\n\
         `;\n",
    );
    write_file(
        &root.join("src/Misc.tsx"),
        "import styled from 'styled-components';\n\
         export const Danger = styled.button`\n\
         color: red !important;\n\
         `;\n\
         export const Interp = styled.div`\n\
         color: ${theme.primary};\n\
         margin: ${x}px ${y}px;\n\
         `;\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &[
            "--css",
            "--max-crap",
            "10000",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&out);

    // (criterion 6) css_analytics is non-null and analyzed the styled files.
    let css = json
        .get("css_analytics")
        .expect("css_analytics present for a CSS-in-JS project");
    let files_analyzed = css["summary"]["files_analyzed"].as_u64().unwrap();
    assert!(
        files_analyzed >= 3,
        "the three styled files should be analyzed: {css}"
    );

    // (criterion 7) styling_health is non-null (score + grade + confidence).
    let sh = json
        .get("styling_health")
        .expect("styling_health present for a CSS-in-JS project");
    assert!(
        sh.get("grade").is_some(),
        "styling_health has a grade: {sh}"
    );
    assert!(
        sh.get("confidence").is_some(),
        "styling_health has confidence: {sh}"
    );

    // (criterion 8) the duplicated 4-declaration styled block surfaces across the
    // two files.
    let dups = css["duplicate_declaration_blocks"].as_array().unwrap();
    assert!(
        dups.iter()
            .any(|d| d["occurrence_count"].as_u64().unwrap() >= 2
                && d["declaration_count"].as_u64().unwrap() >= 4),
        "the cross-file duplicate styled block should surface: {css}"
    );

    // (criterion 9) the authored `!important` rule is notable and its line maps
    // back onto the styled template in the source (not line 1).
    let files = css["files"].as_array().unwrap();
    let notable: Vec<_> = files
        .iter()
        .flat_map(|f| f["analytics"]["notable_rules"].as_array().unwrap().iter())
        .collect();
    assert!(
        notable
            .iter()
            .any(|r| r["important_count"].as_u64().unwrap_or(0) >= 1),
        "the authored !important declaration is a notable rule: {css}"
    );
    assert!(
        notable.iter().all(|r| r["line"].as_u64().unwrap_or(0) >= 2),
        "lifted rule line numbers map onto the styled template, not line 1: {css}"
    );

    // (criterion 11) the interpolation-heavy template did not invent !important
    // beyond the one authored, and did not blow up the parse (css_analytics is
    // present, asserted above). Exactly one authored !important across the corpus.
    assert_eq!(
        css["summary"]["important_declarations"].as_u64().unwrap(),
        1,
        "only the one authored !important is counted, masking invents none: {css}"
    );
}

/// Insert `line` immediately above the 1-based `anchor` line of `path`, which is
/// where the SFC `suppress-line` action tells the user to put the comment.
fn insert_line_above(path: &Path, anchor: u64, line: &str) {
    let original = std::fs::read_to_string(path).expect("read source");
    let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
    let index = usize::try_from(anchor).expect("anchor fits usize") - 1;
    lines.insert(index, line.to_string());
    std::fs::write(path, format!("{}\n", lines.join("\n"))).expect("write source");
}

fn sfc_template_finding(json: &serde_json::Value, file: &str) -> serde_json::Value {
    let findings = json["findings"].as_array().expect("findings array");
    findings
        .iter()
        .find(|finding| {
            finding["name"] == "<template>"
                && finding["path"].as_str().is_some_and(|p| p.ends_with(file))
        })
        .unwrap_or_else(|| panic!("expected a <template> finding for {file}: {findings:#?}"))
        .clone()
}

const SFC_COMPLEXITY_ARGS: [&str; 10] = [
    "--complexity",
    "--max-cyclomatic",
    "3",
    "--max-cognitive",
    "3",
    "--max-crap",
    "10000",
    "--format",
    "json",
    "--quiet",
];

fn run_sfc_health(root: &Path) -> serde_json::Value {
    crate::common::parse_analysis(&run_fallow_in_root("health", root, &SFC_COMPLEXITY_ARGS))
}

#[test]
fn health_sfc_template_findings_recommend_a_markup_suppression_comment() {
    let json = crate::common::parse_analysis(&run_fallow(
        "health",
        "issue-2163-sfc-template-complexity",
        &SFC_COMPLEXITY_ARGS,
    ));
    for file in ["Widget.svelte", "Panel.vue", "Board.astro"] {
        let finding = sfc_template_finding(&json, file);
        let actions = finding["actions"].as_array().expect("actions array");
        let suppress = actions
            .iter()
            .find(|action| action["type"] == "suppress-line")
            .unwrap_or_else(|| panic!("suppress-line action for {file}: {actions:#?}"));
        assert_eq!(
            suppress["comment"].as_str(),
            Some("<!-- fallow-ignore-next-line complexity -->"),
            "{file} must get a markup comment, not the `//` form: {actions:#?}"
        );
        assert_eq!(
            suppress["placement"].as_str(),
            Some("above-template-anchor-line"),
            "{file} must not be told to use the Angular decorator placement: {actions:#?}"
        );
        assert!(
            actions.iter().all(|action| action["type"] != "add-tests"),
            "a template carries no direct coverage, so add-tests is never actionable: {actions:#?}"
        );
    }
}

#[test]
fn health_sfc_suppression_comment_works_on_the_reported_line() {
    for file in ["Widget.svelte", "Panel.vue", "Board.astro"] {
        let dir = tempdir().unwrap();
        super::common::copy_fixture_tree(
            &fixture_path("issue-2163-sfc-template-complexity"),
            dir.path(),
        );
        let source = dir.path().join("src").join(file);
        let anchor = sfc_template_finding(&run_sfc_health(dir.path()), file)["line"]
            .as_u64()
            .expect("anchor line");
        insert_line_above(
            &source,
            anchor,
            "<!-- fallow-ignore-next-line complexity -->",
        );

        let json = run_sfc_health(dir.path());
        let findings = json["findings"].as_array();
        assert!(
            findings.is_none_or(|arr| arr.iter().all(|f| f["name"] != "<template>"
                || !f["path"].as_str().is_some_and(|p| p.ends_with(file)))),
            "the recommended comment must actually suppress {file}: {json:#?}"
        );
    }
}

fn issue_2163_override_config(max_crap: Option<&str>) -> String {
    let crap = max_crap.map_or(String::new(), |value| {
        format!(",\n        \"maxCrap\": {value}")
    });
    format!(
        r#"{{
  "health": {{
    "thresholdOverrides": [
      {{
        "files": ["src/Widget.svelte"],
        "maxCyclomatic": 500,
        "maxCognitive": 500{crap},
        "reason": "should exempt this file"
      }}
    ]
  }}
}}
"#
    )
}

fn write_issue_2163_fixture(root: &Path, config: &str) {
    super::common::copy_fixture_tree(&fixture_path("issue-2163-sfc-template-complexity"), root);
    std::fs::remove_file(root.join("src/Panel.vue")).expect("drop vue sibling");
    std::fs::remove_file(root.join("src/Board.astro")).expect("drop astro sibling");
    write_file(
        &root.join("src/main.ts"),
        "import Widget from './Widget.svelte';\n\nexport const registry = { Widget };\n",
    );
    write_file(&root.join(".fallowrc.json"), config);
}

/// Rewritten for issue #2235: template units left the CRAP dimension, so an
/// override that raises only the complexity ceilings now clears the template
/// finding entirely. The row must still be disclosed as a matched `active`
/// entry (never `no_match`), and `outstanding` can never contain `crap` for a
/// template unit.
#[test]
fn health_override_raising_complexity_ceilings_clears_a_template_finding() {
    let dir = tempdir().expect("create temp dir");
    write_issue_2163_fixture(dir.path(), &issue_2163_override_config(None));

    let json = crate::common::parse_analysis(&run_fallow_in_root(
        "health",
        dir.path(),
        &["--complexity", "--format", "json", "--quiet"],
    ));
    assert!(
        json["findings"]
            .as_array()
            .is_none_or(|findings| findings.is_empty()),
        "no CRAP dimension is left to keep the template finding alive: {json:#?}"
    );

    let states = json["threshold_overrides"]
        .as_array()
        .expect("threshold_overrides array");
    assert!(
        states
            .iter()
            .all(|state| state["override_index"].as_u64() == Some(0)),
        "one configured override must not look like several: {states:#?}"
    );
    let complexity_row = states
        .iter()
        .find(|state| state["dimension"] == "complexity")
        .unwrap_or_else(|| panic!("a complexity-dimension row: {states:#?}"));
    assert_eq!(
        complexity_row["status"].as_str(),
        Some("active"),
        "the entry clears the finding, so the row reads active: {complexity_row:#?}"
    );
    assert!(
        states.iter().all(|state| {
            state["outstanding"]
                .as_array()
                .is_none_or(|outstanding| !outstanding.contains(&serde_json::json!("crap")))
        }),
        "outstanding can never contain crap for a template unit: {states:#?}"
    );

    let human = run_fallow_in_root("health", dir.path(), &["--complexity", "--quiet"]);
    assert!(
        human.stdout.contains("#0 complexity active"),
        "the override row is still disclosed: {}",
        human.stdout
    );
    assert!(
        !human.stdout.contains("no_match"),
        "a matched entry must never read as a typo warning: {}",
        human.stdout
    );
}

/// A `maxCrap` value on a template unit no longer has anything to clear or
/// fail to clear: the unit is not scored on CRAP. The row must read as a
/// matched, removable entry with `metrics.crap` absent (issue #2235), never
/// as `insufficient` against a score that was never computed.
#[test]
fn health_max_crap_on_a_template_reports_a_removable_row() {
    let dir = tempdir().expect("create temp dir");
    write_issue_2163_fixture(dir.path(), &issue_2163_override_config(Some("40")));

    let json = crate::common::parse_analysis(&run_fallow_in_root(
        "health",
        dir.path(),
        &["--complexity", "--format", "json", "--quiet"],
    ));
    assert!(
        json["findings"]
            .as_array()
            .is_none_or(|findings| findings.is_empty()),
        "the raised complexity ceilings clear the template finding: {json:#?}"
    );
    let states = json["threshold_overrides"]
        .as_array()
        .expect("threshold_overrides array");
    let crap_row = states
        .iter()
        .find(|state| state["dimension"] == "crap")
        .unwrap_or_else(|| panic!("a crap-dimension row: {states:#?}"));
    assert_eq!(
        crap_row["status"].as_str(),
        Some("stale"),
        "not scored on CRAP means the ceiling buys nothing: {crap_row:#?}"
    );
    assert_eq!(
        crap_row["function"].as_str(),
        Some("<template>"),
        "{crap_row:#?}"
    );
    assert!(
        crap_row["metrics"]["crap"].is_null(),
        "no CRAP score exists for the unit, so none may be asserted: {crap_row:#?}"
    );

    let human = run_fallow_in_root("health", dir.path(), &["--complexity", "--quiet"]);
    assert!(
        human
            .stdout
            .contains("template units are not scored on CRAP; this entry can be removed"),
        "the human row must explain why the entry is removable: {}",
        human.stdout
    );
}

/// Two overrides on two different files: the Widget entry is too small to
/// clear its finding (non-empty `outstanding`), the Board entry configures
/// `maxCrap` on a template unit and is therefore inert (stale, empty
/// `outstanding`) since template units left the CRAP dimension (issue #2235).
fn write_two_override_fixture(root: &Path) {
    super::common::copy_fixture_tree(&fixture_path("issue-2163-sfc-template-complexity"), root);
    write_file(
        &root.join(".fallowrc.json"),
        r#"{
  "health": {
    "thresholdOverrides": [
      { "files": ["src/Widget.svelte"], "maxCognitive": 20 },
      { "files": ["src/Board.astro"], "maxCrap": 100 }
    ]
  }
}
"#,
    );
}

fn outstanding_by_override_index(json: &serde_json::Value) -> Vec<(u64, usize)> {
    json["threshold_overrides"]
        .as_array()
        .expect("threshold_overrides array")
        .iter()
        .map(|state| {
            (
                state["override_index"].as_u64().expect("override_index"),
                state["outstanding"]
                    .as_array()
                    .map_or(0, |dimensions| dimensions.len()),
            )
        })
        .collect()
}

/// `--diff-file` is the CI path: the GitHub Action and GitLab CI both scope the
/// report to a merge request. It narrows the DISPLAYED findings only, so an
/// override row whose finding sits outside the diff must still report the
/// dimensions it failed to clear.
#[test]
fn health_override_outstanding_survives_a_diff_filter() {
    let dir = tempdir().expect("create temp dir");
    write_two_override_fixture(dir.path());
    let diff_path = dir.path().join("pr.diff");
    write_file(
        &diff_path,
        "diff --git a/src/Panel.vue b/src/Panel.vue\n\
         --- a/src/Panel.vue\n\
         +++ b/src/Panel.vue\n\
         @@ -2,0 +3,1 @@\n\
         +    <span />\n",
    );

    let args = ["--complexity", "--format", "json", "--quiet"];
    let full = crate::common::parse_analysis(&run_fallow_in_root("health", dir.path(), &args));
    let mut diff_args = args.to_vec();
    diff_args.extend_from_slice(&["--diff-file", diff_path.to_str().expect("utf8 path")]);
    let scoped =
        crate::common::parse_analysis(&run_fallow_in_root("health", dir.path(), &diff_args));

    let scoped_paths: Vec<&str> = scoped["findings"]
        .as_array()
        .map(|findings| {
            findings
                .iter()
                .filter_map(|finding| finding["path"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        scoped_paths,
        vec!["src/Panel.vue"],
        "only the diffed file may survive for this to exercise the filter: {scoped:#?}"
    );
    assert_eq!(
        outstanding_by_override_index(&scoped),
        outstanding_by_override_index(&full),
        "a diff-scoped run still reports which dimension each override failed to clear: {scoped:#?}"
    );
    assert!(
        outstanding_by_override_index(&scoped)
            .iter()
            .any(|(index, count)| *index == 0 && *count > 0),
        "the too-small Widget override still reports its surviving dimension: {scoped:#?}"
    );

    let mut human_args = vec!["--complexity", "--quiet"];
    human_args.extend_from_slice(&["--diff-file", diff_path.to_str().expect("utf8 path")]);
    let human = run_fallow_in_root("health", dir.path(), &human_args);
    assert!(
        human.stdout.contains("(still breaches: complexity)"),
        "an insufficient row must never render without the dimensions it failed to clear: {}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("template units are not scored on CRAP; this entry can be removed"),
        "the inert maxCrap entry on the Astro template must read as removable: {}",
        human.stdout
    );
}

#[test]
fn health_no_match_row_names_the_dimension_the_entry_configures() {
    let dir = tempdir().expect("create temp dir");
    write_threshold_override_fixture(
        dir.path(),
        r#"{
  "health": {
    "thresholdOverrides": [
      { "files": ["src/typo.ts"], "maxCrap": 500 }
    ]
  }
}
"#,
        complex_threshold_override_source(),
    );

    let json = crate::common::parse_analysis(&run_fallow_in_root(
        "health",
        dir.path(),
        &["--complexity", "--format", "json", "--quiet"],
    ));
    let states = json["threshold_overrides"]
        .as_array()
        .expect("threshold_overrides array");
    let dimensions: Vec<&str> = states
        .iter()
        .filter(|state| state["status"] == "no_match")
        .filter_map(|state| state["dimension"].as_str())
        .collect();
    assert_eq!(
        dimensions,
        vec!["crap"],
        "a crap-only entry that matches nothing is not a complexity row: {states:#?}"
    );

    let human = run_fallow_in_root("health", dir.path(), &["--complexity", "--quiet"]);
    assert!(
        human.stdout.contains("#0 crap no_match"),
        "the human row must carry the same dimension the JSON row does: {}",
        human.stdout
    );
}

#[test]
fn health_compact_output_names_the_breaching_dimension() {
    let dir = tempdir().expect("create temp dir");
    write_issue_2163_fixture(
        dir.path(),
        r#"{
  "health": {
    "thresholdOverrides": [
      { "files": ["src/Widget.svelte"], "maxCognitive": 20 }
    ]
  }
}
"#,
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &["--complexity", "--format", "compact", "--quiet"],
    );
    let row = output
        .stdout
        .lines()
        .find(|line| line.starts_with("high-complexity:"))
        .unwrap_or_else(|| panic!("a high-complexity compact row: {}", output.stdout));
    assert!(
        row.contains(",exceeded=cognitive"),
        "compact must carry the dimension: {row}"
    );
    assert!(
        output
            .stdout
            .lines()
            .any(|line| line.starts_with("threshold-override:0:complexity:")),
        "compact override rows must be distinguishable by dimension: {}",
        output.stdout
    );
}

fn widget_svelte_override_root(root: &Path) {
    super::common::copy_fixture_tree(&fixture_path("issue-2163-sfc-template-complexity"), root);
    write_file(
        &root.join(".fallowrc.json"),
        r#"{
  "health": {
    "thresholdOverrides": [
      { "files": ["src/Widget.svelte"], "maxCognitive": 20 }
    ]
  }
}
"#,
    );
}

fn widget_svelte_codeclimate_description(text: &str) -> String {
    let issues: Vec<serde_json::Value> =
        serde_json::from_str(text).unwrap_or_else(|error| panic!("codeclimate JSON: {error}"));
    issues
        .iter()
        .find(|issue| {
            issue["location"]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("Widget.svelte"))
        })
        .and_then(|issue| issue["description"].as_str())
        .unwrap_or_else(|| panic!("a Widget.svelte codeclimate issue: {text}"))
        .to_owned()
}

fn widget_svelte_sarif_message(text: &str) -> String {
    let sarif: serde_json::Value =
        serde_json::from_str(text).unwrap_or_else(|error| panic!("sarif JSON: {error}"));
    sarif["runs"][0]["results"]
        .as_array()
        .expect("sarif results")
        .iter()
        .find(|result| {
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("Widget.svelte"))
        })
        .and_then(|result| result["message"]["text"].as_str())
        .unwrap_or_else(|| panic!("a Widget.svelte sarif result: {text}"))
        .to_owned()
}

fn widget_svelte_comment_row(text: &str) -> String {
    text.lines()
        .find(|line| line.contains("Widget.svelte") && line.contains("cognitive complexity"))
        .unwrap_or_else(|| panic!("a Widget.svelte comment row: {text}"))
        .to_owned()
}

/// Direct output and `report --from` must show the ceiling the rule applied
/// to the finding, in every supported format under test.
#[test]
fn health_formats_agree_on_an_override_affected_ceiling() {
    let dir = tempdir().expect("create temp dir");
    let root = dir.path();
    widget_svelte_override_root(root);

    let json = run_fallow_in_root(
        "health",
        root,
        &["--complexity", "--quiet", "--format", "json"],
    );
    let saved = root.join("health.json");
    write_file(&saved, &json.stdout);

    let direct_sarif = run_fallow_in_root(
        "health",
        root,
        &["--complexity", "--quiet", "--format", "sarif"],
    );
    let saved_sarif = run_fallow_raw(&[
        "report",
        "--from",
        saved.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--quiet",
        "--format",
        "sarif",
    ]);
    let codeclimate = run_fallow_in_root(
        "health",
        root,
        &["--complexity", "--quiet", "--format", "codeclimate"],
    );
    let comment = run_fallow_in_root(
        "health",
        root,
        &["--complexity", "--quiet", "--format", "pr-comment-github"],
    );

    for (label, row) in [
        (
            "direct sarif",
            widget_svelte_sarif_message(&direct_sarif.stdout),
        ),
        (
            "saved sarif",
            widget_svelte_sarif_message(&saved_sarif.stdout),
        ),
        (
            "codeclimate",
            widget_svelte_codeclimate_description(&codeclimate.stdout),
        ),
        (
            "pr-comment-github",
            widget_svelte_comment_row(&comment.stdout),
        ),
    ] {
        assert!(
            row.contains("threshold: 20"),
            "{label} must quote the override ceiling: {row}"
        );
        assert!(
            !row.contains("threshold: 15"),
            "{label} must not quote the global ceiling: {row}"
        );
    }
}

// ---------------------------------------------------------------------------
// Issue #2227: top-level Svelte `{#snippet}` blocks as their own units.
// ---------------------------------------------------------------------------

const SNIPPET_FIXTURE: &str = "issue-2227-svelte-snippets";

const SNIPPET_ARGS: [&str; 8] = [
    "--complexity",
    "--max-cyclomatic",
    "1",
    "--max-cognitive",
    "1",
    "--format",
    "json",
    "--quiet",
];

fn finding_for<'a>(
    json: &'a serde_json::Value,
    file: &str,
    name: &str,
) -> Option<&'a serde_json::Value> {
    json["findings"].as_array().and_then(|findings| {
        findings.iter().find(|finding| {
            finding["name"] == name && finding["path"].as_str().is_some_and(|p| p.ends_with(file))
        })
    })
}

/// The issue's three-variant shape, with a byte-identical row body: the
/// snippet variant's units equal the file split's units, and the monolithic
/// variant pays the nesting surcharge the snippet extraction removes.
#[test]
fn health_svelte_snippet_units_match_the_file_split() {
    let json = crate::common::parse_analysis(&run_fallow("health", SNIPPET_FIXTURE, &SNIPPET_ARGS));

    let snippet = finding_for(&json, "Snip.svelte", "<snippet:rowBody>")
        .unwrap_or_else(|| panic!("a <snippet:rowBody> finding: {json:#?}"));
    let split_body = finding_for(&json, "Body.svelte", "<template>")
        .unwrap_or_else(|| panic!("the file-split body template finding: {json:#?}"));
    assert_eq!(snippet["cyclomatic"].as_u64(), Some(6), "{snippet:#?}");
    assert_eq!(snippet["cognitive"].as_u64(), Some(10), "{snippet:#?}");
    assert_eq!(
        snippet["cyclomatic"], split_body["cyclomatic"],
        "the snippet unit scores like the file split: {snippet:#?} vs {split_body:#?}"
    );
    assert_eq!(snippet["cognitive"], split_body["cognitive"]);

    let mono = finding_for(&json, "Mono.svelte", "<template>")
        .unwrap_or_else(|| panic!("the monolithic template finding: {json:#?}"));
    assert_eq!(mono["cyclomatic"].as_u64(), Some(7), "{mono:#?}");
    assert_eq!(
        mono["cognitive"].as_u64(),
        Some(14),
        "the inlined body pays nesting weight the snippet variant does not: {mono:#?}"
    );

    // A snippet declared as a component-tag child sits at logic-block
    // nesting 0 and is its own unit (the dominant Svelte 5 idiom).
    let child = finding_for(&json, "Card.svelte", "<snippet:row>")
        .unwrap_or_else(|| panic!("a component-child snippet finding: {json:#?}"));
    assert_eq!(child["cyclomatic"].as_u64(), Some(3), "{child:#?}");

    // Snippet units are template-family: never a CRAP dimension.
    for finding in json["findings"].as_array().expect("findings") {
        let name = finding["name"].as_str().unwrap_or_default();
        if name == "<template>" || name.starts_with("<snippet:") {
            assert!(
                finding["crap"].is_null() && finding["coverage_tier"].is_null(),
                "template-family units carry no CRAP dimension: {finding:#?}"
            );
            assert!(
                !finding["exceeded"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("crap"),
                "{finding:#?}"
            );
        }
    }
}

/// The SFC markup comment above the snippet's anchor line suppresses only the
/// snippet unit; the parent template finding survives (issue #2227, panel
/// amendment 6).
#[test]
fn health_svelte_snippet_suppression_hits_only_the_snippet() {
    let dir = tempdir().expect("create temp dir");
    super::common::copy_fixture_tree(&fixture_path(SNIPPET_FIXTURE), dir.path());

    let before =
        crate::common::parse_analysis(&run_fallow_in_root("health", dir.path(), &SNIPPET_ARGS));
    let snippet = finding_for(&before, "Snip.svelte", "<snippet:rowBody>")
        .unwrap_or_else(|| panic!("a snippet finding: {before:#?}"));
    let suppress = snippet["actions"]
        .as_array()
        .expect("actions array")
        .iter()
        .find(|action| action["type"] == "suppress-line")
        .unwrap_or_else(|| panic!("a suppress-line action: {snippet:#?}"));
    assert_eq!(
        suppress["comment"].as_str(),
        Some("<!-- fallow-ignore-next-line complexity -->"),
        "a // comment is rendered text in Svelte markup: {suppress:#?}"
    );
    assert_eq!(
        suppress["placement"].as_str(),
        Some("above-template-anchor-line"),
        "{suppress:#?}"
    );

    let anchor = snippet["line"].as_u64().expect("snippet anchor line");
    insert_line_above(
        &dir.path().join("src/Snip.svelte"),
        anchor,
        "<!-- fallow-ignore-next-line complexity -->",
    );
    let after =
        crate::common::parse_analysis(&run_fallow_in_root("health", dir.path(), &SNIPPET_ARGS));
    assert!(
        finding_for(&after, "Snip.svelte", "<snippet:rowBody>").is_none(),
        "the recommended comment must suppress the snippet unit: {after:#?}"
    );
    assert!(
        finding_for(&after, "Snip.svelte", "<template>").is_some(),
        "suppressing the snippet leaves the parent template finding intact: {after:#?}"
    );
}

/// Human output renders a distinct display name for snippet units, keeps the
/// synthetic-entries copy, offers the in-file `{#snippet}` lever in the
/// refactor action, and never prints the TypeScript suppression hint for a
/// template-family-only report.
#[test]
fn health_svelte_snippet_human_output_names_the_unit() {
    let human = run_fallow(
        "health",
        SNIPPET_FIXTURE,
        &[
            "--complexity",
            "--max-cyclomatic",
            "1",
            "--max-cognitive",
            "1",
            "--quiet",
        ],
    );
    assert!(
        human
            .stdout
            .contains("<snippet:rowBody> (snippet complexity)"),
        "snippet units get a labelled display name: {}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("Functions and synthetic template or component entries"),
        "snippet units count as synthetic entries in the footer copy: {}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("To suppress SFC templates: <!-- fallow-ignore-next-line complexity -->"),
        "the SFC suppression hint covers snippet findings: {}",
        human.stdout
    );
    assert!(
        !human.stdout.contains("To suppress: //"),
        "a template-family-only report must not print the TS comment hint: {}",
        human.stdout
    );

    let json = crate::common::parse_analysis(&run_fallow("health", SNIPPET_FIXTURE, &SNIPPET_ARGS));
    let mono = finding_for(&json, "Mono.svelte", "<template>")
        .unwrap_or_else(|| panic!("the monolithic template finding: {json:#?}"));
    let refactor = mono["actions"]
        .as_array()
        .expect("actions array")
        .iter()
        .find(|action| action["type"] == "refactor-function")
        .unwrap_or_else(|| panic!("a refactor action: {mono:#?}"));
    assert!(
        refactor["description"]
            .as_str()
            .unwrap_or_default()
            .contains("{#snippet}"),
        "the .svelte refactor copy names the in-file lever first: {refactor:#?}"
    );
}

#[test]
fn health_owned_sections_survive_file_score_selection_and_top() {
    let config_dir = tempdir().expect("config directory");
    let config_path = config_dir.path().join("fallow.json");
    write_file(
        &config_path,
        r#"{"rules":{"prop-drilling":"warn","coverage-gaps":"warn"}}"#,
    );
    let root = fixture_path("prop-drilling");
    let run = |sections: &[&str]| {
        let mut args = vec![
            "--config",
            config_path.to_str().expect("fixture config path is UTF-8"),
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ];
        args.extend_from_slice(sections);
        let output = run_fallow_in_root("health", &root, &args);
        assert_eq!(output.code, 0, "{}", output.stderr);
        crate::common::parse_analysis(&output)
    };
    let full = run(&["--coverage-gaps", "--file-scores"]);
    assert!(
        full["file_scores"]
            .as_array()
            .expect("requested file scores must be present")
            .len()
            > 1
    );
    assert!(
        !full["prop_drilling_chains"]
            .as_array()
            .expect("prop drilling chains must be present")
            .is_empty()
    );
    assert!(
        !full["coverage_gaps"]["files"]
            .as_array()
            .expect("requested coverage files must be present")
            .is_empty()
    );
    let limited = run(&["--coverage-gaps", "--file-scores", "--top", "1"]);
    assert_eq!(
        limited["file_scores"]
            .as_array()
            .expect("limited file scores must be present")
            .len(),
        1
    );
    assert_eq!(limited["file_scores"][0], full["file_scores"][0]);
    assert_eq!(limited["coverage_gaps"], full["coverage_gaps"]);
    assert_eq!(
        limited["prop_drilling_chains"],
        full["prop_drilling_chains"]
    );
    let gaps_only = run(&["--coverage-gaps"]);
    assert!(gaps_only.get("file_scores").is_none());
    assert_eq!(gaps_only["coverage_gaps"], full["coverage_gaps"]);
    assert_eq!(
        gaps_only["prop_drilling_chains"],
        full["prop_drilling_chains"]
    );
    let score_only = run(&["--score"]);
    assert!(score_only.get("file_scores").is_none());
    assert!(score_only.get("coverage_gaps").is_none());
    assert!(
        score_only["prop_drilling_chains"]
            .as_array()
            .expect("chains")
            .is_empty()
    );
}

/// Base `off` with an override that enables `prop-drilling` for one source
/// file. Health must report only the chain that starts in that file, and the
/// framework detector must show the rule as active.
#[test]
fn health_prop_drilling_respects_source_override_with_base_off() {
    let project = crate::common::copy_fixture("prop-drilling");
    let root = project.path();
    write_file(
        &root.join("src/OtherPage.tsx"),
        "import { Layout } from \"./Layout\";\n\nexport const OtherPage = ({ user }: { user: { name: string } }) => (\n  <Layout user={user} />\n);\n",
    );
    write_file(
        &root.join("src/main.tsx"),
        "import { Page } from \"./Page\";\nimport { OtherPage } from \"./OtherPage\";\n\nexport const App = () => {\n  const user = { name: \"Ada\" };\n  return (\n    <>\n      <Page user={user} />\n      <OtherPage user={user} />\n    </>\n  );\n};\n",
    );
    let run = |config: &str| {
        write_file(&root.join(".fallowrc.json"), config);
        let output = run_fallow_in_root(
            "health",
            root,
            &["--format", "json", "--quiet", "--no-cache"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        crate::common::parse_analysis(&output)
    };
    let sources = |report: &serde_json::Value| -> Vec<String> {
        report["prop_drilling_chains"]
            .as_array()
            .map(|chains| {
                chains
                    .iter()
                    .map(|chain| chain["hops"][0]["file"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };

    let both = run(r#"{"rules":{"prop-drilling":"warn"}}"#);
    assert_eq!(
        sources(&both).len(),
        2,
        "{:#?}",
        both["prop_drilling_chains"]
    );

    let report = run(
        r#"{"rules":{"prop-drilling":"off"},"overrides":[{"files":["src/Page.tsx"],"rules":{"prop-drilling":"error"}}]}"#,
    );
    let chains = sources(&report);
    assert_eq!(chains.len(), 1, "{:#?}", report["prop_drilling_chains"]);
    assert!(chains[0].ends_with("src/Page.tsx"), "{chains:?}");
    assert_eq!(report["vital_signs"]["prop_drilling_chain_count"], 1);
    let detector = report["framework_health"]["detectors"]
        .as_array()
        .and_then(|detectors| {
            detectors
                .iter()
                .find(|detector| detector["id"] == "prop-drilling")
        })
        .unwrap_or_else(|| panic!("{:#?}", report["framework_health"]));
    assert_eq!(detector["status"], "active", "{detector:#?}");
}

// --- `baseline_staleness` gains the gate verdict (issue #2673) ----
//
// Health has published the counts since 3.12.0 but never the verdict, so a
// CI integration still could not tell a rotting baseline from a healthy one
// without restating the rule.

#[test]
fn health_baseline_staleness_carries_the_gate_verdict() {
    let project = rotted_health_baseline_project(5, 4);
    let baseline_path = project.path().join("health-baseline.json");
    let output = run_health_with_baseline(
        project.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
        ],
    );
    let staleness = parse_json(&output)["baseline_staleness"].clone();
    assert_eq!(staleness["baseline_entries"], 5);
    assert_eq!(staleness["matched_entries"], 4);
    assert_eq!(staleness["stale_entries"], 1);
    assert_eq!(
        staleness["stale"], false,
        "one stale entry out of five stays below the advisory threshold: {}",
        output.stdout
    );
    assert_eq!(staleness["warning"], "none");
    assert_eq!(
        staleness["gate_trips"], true,
        "the opt-in gate is stricter than the advisory and must say so: {}",
        output.stdout
    );
    assert!(
        staleness["moved_entries"].is_number(),
        "health keeps its move counter: {}",
        output.stdout
    );
    assert!(
        staleness["current_findings"].is_number(),
        "current_findings explains why the advisory stayed silent: {}",
        output.stdout
    );
}

/// The grouped health envelope flattens the same report body, so `summary`
/// carries the object there too.
#[test]
fn the_grouped_health_envelope_carries_baseline_staleness() {
    let project = rotted_health_baseline_project(5, 4);
    let baseline_path = project.path().join("health-baseline.json");
    let output = run_health_with_baseline(
        project.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--baseline-mode",
            "identity",
            "--group-by",
            "directory",
        ],
    );
    let staleness = parse_json(&output)["baseline_staleness"].clone();
    assert_eq!(staleness["baseline_entries"], 5);
    assert_eq!(staleness["gate_trips"], true);
    assert!(staleness["moved_entries"].is_number());
}

/// Build one `NODE_V8_COVERAGE` dump entry for `source` at `path`. `extra`
/// holds block ranges of `pick` as `(start_needle, end_needle, count)`.
#[cfg(feature = "coverage")]
fn v8_script(
    path: &Path,
    source: &str,
    pick: &str,
    extra: &[(&str, &str, u32)],
) -> serde_json::Value {
    let offset = |needle: &str| source.find(needle).expect("needle in source");
    let body_start = offset(pick);
    let body_end = body_start + source[body_start..].find("\n}").expect("body end") + 2;
    let mut ranges = vec![serde_json::json!({
        "startOffset": body_start, "endOffset": body_end, "count": 1
    })];
    for (start, end, count) in extra {
        let end_offset = offset(end) + end.len();
        ranges.push(serde_json::json!({
            "startOffset": offset(start), "endOffset": end_offset, "count": count
        }));
    }
    let canonical = dunce::canonicalize(path).expect("canonical source path");
    serde_json::json!({
        "url": url::Url::from_file_path(&canonical).expect("file url").to_string(),
        "functions": [
            {
                "functionName": "",
                "isBlockCoverage": false,
                "ranges": [{ "startOffset": 0, "endOffset": source.len(), "count": 1 }]
            },
            { "functionName": "pick", "isBlockCoverage": true, "ranges": ranges },
            {
                "functionName": "unused",
                "isBlockCoverage": false,
                "ranges": [{
                    "startOffset": offset("export function unused"),
                    "endOffset": source.len() - 1,
                    "count": 0
                }]
            }
        ]
    })
}

#[test]
#[cfg(feature = "coverage")]
fn health_reads_raw_v8_coverage_and_sums_dumps() {
    let dir = tempdir().unwrap();
    let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n\nexport function unused(y) {\n  if (y) { return 3; }\n  return 4;\n}\n";
    let source_path = dir.path().join("src/index.js");
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"v8-input","main":"src/index.js"}"#,
    );
    write_file(&source_path, source);
    // Process one takes the early return; process two falls through.
    let truthy = v8_script(
        &source_path,
        source,
        "export function pick",
        &[("  return 2;", "  return 2;\n", 0)],
    );
    let falsy = v8_script(
        &source_path,
        source,
        "export function pick",
        &[("{ return 1; }", "{ return 1; }", 0)],
    );
    write_file(
        &dir.path().join("v8/coverage-1.json"),
        &serde_json::json!({ "result": [truthy] }).to_string(),
    );
    write_file(
        &dir.path().join("v8/coverage-2.json"),
        &serde_json::json!({ "result": [falsy] }).to_string(),
    );

    let run = |coverage: &str| {
        let output = run_fallow_in_root(
            "health",
            dir.path(),
            &[
                "--complexity",
                "--file-scores",
                "--coverage",
                coverage,
                "--max-crap",
                "1",
                "--format",
                "json",
                "--quiet",
            ],
        );
        crate::common::parse_analysis(&output)
    };
    let pct = |json: &serde_json::Value, name: &str| {
        json["findings"]
            .as_array()
            .expect("findings array")
            .iter()
            .find(|finding| finding["name"] == name)
            .unwrap_or_else(|| panic!("expected {name} finding: {json:#}"))["coverage_pct"]
            .as_f64()
    };

    let both = run("v8");
    assert_eq!(both["summary"]["coverage_model"], "istanbul");
    assert_eq!(both["summary"]["coverage_input_format"], "v8");
    assert_eq!(pct(&both, "pick"), Some(100.0));
    assert_eq!(pct(&both, "unused"), Some(0.0));

    let one = run("v8/coverage-1.json");
    assert_eq!(one["summary"]["coverage_input_format"], "v8");
    let partial = pct(&one, "pick").expect("measured pick");
    assert!(
        (partial - 200.0 / 3.0).abs() < 0.01,
        "one dump covers two of three statements, got {partial}"
    );
}

fn health_performance_git_log_bytes(root: &Path, extra: &[&str]) -> serde_json::Value {
    let mut args = vec![
        "health",
        "--hotspots",
        "--performance",
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root(args[0], root, &args[1..]);
    assert!(
        output.code == 0 || output.code == 1,
        "health --performance should not crash: stderr={}",
        output.stderr
    );
    output
        .stderr
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|value| value.get("git_churn_ms").is_some())
        .unwrap_or_else(|| panic!("no health timings on stderr: {}", output.stderr))["git_log_bytes"]
        .clone()
}

/// `git_log_bytes` counts the churn `git log` output that the run read. A
/// churn cache hit at the same HEAD runs no `git log`, so it reads zero bytes.
#[test]
fn health_performance_reports_the_git_log_bytes_read() {
    let project = tempdir().expect("create temp dir");
    let root = project.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "dev@example.com"]);
    git(root, &["config", "user.name", "Dev"]);
    write_file(
        &root.join("package.json"),
        r#"{"name":"churn","main":"src/index.ts"}"#,
    );
    write_file(&root.join("src/index.ts"), "export const a = 1;\n");
    crate::common::commit_all(root, "first");
    write_file(&root.join("src/index.ts"), "export const a = 2;\n");
    crate::common::commit_all(root, "second");

    let cold = health_performance_git_log_bytes(root, &[]);
    assert!(cold.as_u64().is_some_and(|bytes| bytes > 0), "cold: {cold}");

    let cached = health_performance_git_log_bytes(root, &[]);
    assert_eq!(cached, 0, "a churn cache hit runs no git log");

    let uncached = health_performance_git_log_bytes(root, &["--no-cache"]);
    assert_eq!(uncached, cold, "the same history gives the same byte count");
}

#[test]
fn health_css_credits_vue_transition_classes_in_scoped_styles() {
    // Issue #3350: Vue applies `<name>-enter-active` and the other transition
    // classes at runtime for a literal `name`.
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"css-repro-transition-literal","dependencies":{"vue":"^3.4.0"}}"#,
    );
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"entry":["src/main.ts"],"rules":{"css-dead-surface":"warn"}}"#,
    );
    write_file(
        &root.join("src/main.ts"),
        "import { createApp } from \"vue\";\nimport App from \"./App.vue\";\ncreateApp(App).mount(\"#app\");\n",
    );
    write_file(
        &root.join("src/App.vue"),
        "<template>\n  <button @click=\"visible = !visible\">Toggle</button>\n  \
         <Transition name=\"fade\"><div v-if=\"visible\" class=\"panel\">Panel</div></Transition>\n\
         </template>\n\
         <script setup lang=\"ts\">\nimport { ref } from \"vue\";\nconst visible = ref(true);\n</script>\n\
         <style scoped>\n.panel { color: red; }\n.fade-enter-active { transition: opacity 200ms ease; }\n\
         .fade-move { color: blue; }\n</style>\n",
    );

    let out = run_fallow_in_root(
        "health",
        root,
        &["--css", "--no-cache", "--format", "json", "--quiet"],
    );
    let json = parse_json(&out);
    let scoped = json["css_analytics"]["scoped_unused"]
        .as_array()
        .expect("scoped_unused array");
    let classes: Vec<&str> = scoped
        .iter()
        .flat_map(|entry| entry["classes"].as_array().unwrap().iter())
        .filter_map(|class| class.as_str())
        .collect();
    assert_eq!(
        classes,
        vec!["fade-move"],
        "`fade-enter-active` is credited; `fade-move` needs a TransitionGroup"
    );
}

#[test]
fn test_runner_directories_and_default_patterns_credit_imported_code() {
    let output = run_fallow(
        "health",
        "test-runner-directory-entries",
        &[
            "--complexity",
            "--max-cyclomatic",
            "9999",
            "--max-cognitive",
            "9999",
            "--max-crap",
            "1",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let findings = json["findings"].as_array().expect("findings array");
    let tier_of = |name: &str| -> String {
        findings
            .iter()
            .find(|finding| finding["name"] == name)
            .and_then(|finding| finding["coverage_tier"].as_str())
            .unwrap_or_else(|| panic!("expected a {name} finding, got: {findings:#?}"))
            .to_owned()
    };

    // `bun test src/` runs `src/total.test.mjs`.
    assert_ne!(tier_of("total"), "none", "{findings:#?}");
    // `cd deno && deno test` runs `deno/sum_test.ts` by the Deno defaults.
    assert_ne!(tier_of("sum"), "none", "{findings:#?}");
    // `node --test test/` runs every module in a directory named `test`.
    assert_ne!(tier_of("formatTotal"), "none", "{findings:#?}");
    // `deno test ci-checks` in a CI run line.
    assert_ne!(tier_of("span"), "none", "{findings:#?}");
    // Files in a test directory that match no test pattern are not tests.
    assert_eq!(tier_of("orphan"), "none", "{findings:#?}");
    assert_eq!(tier_of("notes"), "none", "{findings:#?}");
}

#[test]
fn test_runner_directories_do_not_make_non_test_files_entry_points() {
    let output = run_fallow(
        "dead-code",
        "test-runner-directory-entries",
        &[
            "--unused-files",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = crate::common::parse_analysis(&output);
    let mut unused: Vec<&str> = json["unused_files"]
        .as_array()
        .expect("unused_files array")
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    unused.sort_unstable();
    assert_eq!(unused, vec!["deno/notes.ts", "src/orphan.mjs"]);
}

#[test]
fn health_coverage_gaps_skip_type_only_namespace_exports() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"type-only-namespace-gaps","private":true,"main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
    );
    write_file(
        &dir.path().join("src/types.ts"),
        "export namespace JSX {\n  export interface Element { tag: string }\n}\n\
         export namespace Runtime {\n  export const version = '1';\n}\n",
    );
    write_file(
        &dir.path().join("src/index.ts"),
        "import type { JSX } from './types';\nimport { Runtime } from './types';\n\
         export const render = (element: JSX.Element): string => element.tag + Runtime.version;\n",
    );
    write_file(
        &dir.path().join("src/render.test.ts"),
        "import { test } from 'vitest';\nimport './types';\ntest('loads', () => {});\n",
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--coverage-gaps",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = parse_json(&output);
    let export_names: Vec<&str> = json["coverage_gaps"]["exports"]
        .as_array()
        .expect("coverage_gaps.exports should be an array")
        .iter()
        .filter_map(|item| item.get("export_name").and_then(serde_json::Value::as_str))
        .collect();
    assert!(
        !export_names.contains(&"JSX"),
        "a namespace with only types emits no runtime code and is not a coverage gap: {export_names:?}"
    );
    assert!(
        export_names.contains(&"Runtime"),
        "a namespace with a value member stays a coverage gap: {export_names:?}"
    );
}

/// Vitest `coverage-v8` writes a negative hit count for the implicit else of
/// an `if`. The map must still load, and an auto-detected map that fails to
/// load must not print a note that says it was used (issue #3564).
#[test]
fn health_accepts_a_negative_branch_count_and_reports_an_unreadable_auto_map() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"repro","version":"1.0.0","type":"module","main":"src/a.js"}"#,
    );
    let source_path = dir.path().join("src/a.js");
    write_file(
        &source_path,
        "export function f(a) {\n  if (a) {\n    return 1;\n  }\n  return 2;\n}\n",
    );
    let source = source_path.to_string_lossy().into_owned();
    let branch_loc = serde_json::json!({
        "start": { "line": 2, "column": 2 },
        "end": { "line": 4, "column": 3 }
    });
    let map = serde_json::json!({
        source.clone(): {
            "path": source,
            "statementMap": {
                "0": branch_loc,
                "1": { "start": { "line": 3, "column": 4 }, "end": { "line": 3, "column": 13 } },
                "2": { "start": { "line": 5, "column": 2 }, "end": { "line": 5, "column": 11 } }
            },
            "fnMap": {
                "0": {
                    "name": "f",
                    "line": 1,
                    "decl": { "start": { "line": 1, "column": 16 }, "end": { "line": 1, "column": 17 } },
                    "loc": { "start": { "line": 1, "column": 20 }, "end": { "line": 6, "column": 1 } }
                }
            },
            "branchMap": {
                "0": { "type": "if", "line": 2, "loc": branch_loc, "locations": [branch_loc, branch_loc] }
            },
            "s": { "0": 5, "1": 5, "2": 0 },
            "f": { "0": 5 },
            "b": { "0": [5, -1] }
        }
    });
    let coverage_path = dir.path().join("coverage/coverage-final.json");
    write_file(&coverage_path, &map.to_string());

    let explicit = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--coverage",
            "coverage/coverage-final.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(explicit.code, 0, "stderr: {}", explicit.stderr);
    assert_eq!(
        parse_json(&explicit)["summary"]["coverage_model"],
        "istanbul"
    );

    let auto = run_fallow_in_root("health", dir.path(), &["--format", "json"]);
    assert_eq!(auto.code, 0, "stderr: {}", auto.stderr);
    assert_eq!(parse_json(&auto)["summary"]["coverage_model"], "istanbul");
    assert!(
        auto.stderr.contains("note: using auto-detected coverage"),
        "stderr: {}",
        auto.stderr
    );

    write_file(&coverage_path, r#"{"broken": "#);
    let unreadable = run_fallow_in_root("health", dir.path(), &["--format", "json"]);
    assert_eq!(unreadable.code, 0, "stderr: {}", unreadable.stderr);
    assert_eq!(
        parse_json(&unreadable)["summary"]["coverage_model"],
        "static_estimated"
    );
    assert!(
        !unreadable
            .stderr
            .contains("note: using auto-detected coverage")
            && unreadable
                .stderr
                .contains("note: ignored auto-detected coverage"),
        "stderr: {}",
        unreadable.stderr
    );
}

#[test]
fn health_hotspot_ownership_reads_the_configured_codeowners_path() {
    let dir = tempdir().unwrap();
    write_file(
        &dir.path().join("package.json"),
        r#"{"name":"configured-owners","type":"module"}"#,
    );
    write_file(
        &dir.path().join(".fallowrc.json"),
        r#"{"codeowners":"config/OWNERS"}"#,
    );
    write_file(&dir.path().join("config/OWNERS"), "* @configured-team\n");
    write_file(
        &dir.path().join("src/hot.ts"),
        r#"export function classify(n: number, mode: string): string {
  let out = "";
  if (mode === "a") { if (n > 10) out = "big"; else if (n > 5) out = "mid"; else out = "small"; }
  else if (mode === "b") { for (let i = 0; i < n; i++) { if (i % 2 === 0) out += "x"; else out += "y"; } }
  else { out = n > 0 ? "pos" : "neg"; }
  return out;
}
"#,
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let churn = serde_json::json!({
        "schema": "fallow-churn/v1",
        "events": [
            { "path": "src/hot.ts", "timestamp": now - day, "author": "alice@corp", "added": 40, "deleted": 12 },
            { "path": "src/hot.ts", "timestamp": now - 2 * day, "author": "alice@corp", "added": 20, "deleted": 5 },
            { "path": "src/hot.ts", "timestamp": now - 3 * day, "author": "bob@corp", "added": 15, "deleted": 8 }
        ]
    });
    write_file(
        &dir.path().join("churn.json"),
        &serde_json::to_string(&churn).unwrap(),
    );

    let output = run_fallow_in_root(
        "health",
        dir.path(),
        &[
            "--hotspots",
            "--ownership",
            "--churn-file",
            "churn.json",
            "--format",
            "json",
        ],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let ownership = &json["hotspots"][0]["ownership"];
    assert_eq!(
        ownership["declared_owner"].as_str(),
        Some("@configured-team"),
        "stdout: {}",
        output.stdout
    );
    assert_eq!(ownership["unowned"].as_bool(), Some(false));
}
