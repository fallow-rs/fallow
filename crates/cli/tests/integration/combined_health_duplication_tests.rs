#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! The bare `fallow` command and `fallow_engine::programmatic::run_combined` compute health
//! from the same duplication data. Health must be identical on both paths.

use fallow_engine::programmatic::ComplexityFlags;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::common::{parse_json, run_fallow_raw};
use tempfile::{TempDir, tempdir};

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent directories");
    }
    fs::write(path, contents).expect("write file");
}

/// A function body long enough to pass the default clone thresholds.
fn duplicated_function(name: &str) -> String {
    let mut body = format!("export function {name}(items: number[]): number {{\n");
    body.push_str("  let total = 0;\n");
    for index in 0..12 {
        writeln!(
            body,
            "  if (items[{index}] > {index}) {{ total += items[{index}] * {index}; }}"
        )
        .unwrap();
    }
    body.push_str("  return total;\n}\n");
    body
}

/// Two source files share a clone. A third file has many lines, and the
/// `duplication.ignore` config excludes it from duplicate detection. Health
/// must compute the duplication percentage the same way as a detection over
/// its own files, where the ignored file does not count.
fn create_project() -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"combined-health-duplication","type":"module","main":"src/index.ts"}"#,
    );
    write_file(
        &root.join("src/index.ts"),
        "export { first } from './first';\nexport { second } from './second';\nexport { table } from '../generated/table';\n",
    );
    write_file(&root.join("src/first.ts"), &duplicated_function("first"));
    write_file(&root.join("src/second.ts"), &duplicated_function("second"));
    let mut table = String::from("export const table = [\n");
    for index in 0..400 {
        writeln!(table, "  {{ id: {index}, label: 'row {index}' }},").unwrap();
    }
    table.push_str("];\n");
    write_file(&root.join("generated/table.ts"), &table);
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"duplication":{"ignore":["generated/**"]}}"#,
    );
    dir
}

/// Remove the fields that change between two runs of the same analysis.
fn without_volatile_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("elapsed_ms");
            map.remove("analysis_run_id");
            map.values_mut().for_each(without_volatile_fields);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(without_volatile_fields),
        _ => {}
    }
}

fn health_section(mut envelope: serde_json::Value) -> serde_json::Value {
    let mut health = envelope
        .get_mut("health")
        .map(serde_json::Value::take)
        .expect("combined output has a health section");
    without_volatile_fields(&mut health);
    health
}

fn combined_health(root: &Path, score: bool) -> serde_json::Value {
    let api =
        fallow_engine::programmatic::run_combined(&fallow_engine::programmatic::CombinedOptions {
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                ..fallow_engine::programmatic::AnalysisOptions::default()
            },
            health_options: fallow_engine::programmatic::ComplexityOptions {
                flags: fallow_types::flag_set!(ComplexityFlags {
                    COMPLEXITY: true,
                    FILE_SCORES: true,
                    HOTSPOTS: true,
                    TARGETS: true,
                    SCORE: score,
                }),
                ..fallow_engine::programmatic::ComplexityOptions::default()
            },
            ..fallow_engine::programmatic::CombinedOptions::default()
        })
        .expect("api combined run");
    health_section(
        fallow_engine::programmatic::serialize_combined_programmatic_json(api).expect("serialize"),
    )
}

#[test]
fn bare_command_and_api_combined_runner_report_the_same_health() {
    let project = create_project();
    check_combined_health(project.path());
}

#[test]
fn hidden_clone_groups_still_contribute_to_health_and_trace() {
    let project = create_project();
    let root = project.path();
    for pattern in ["src/first.ts", "src/**"] {
        let config = serde_json::json!({
            "duplication":{"ignore":["generated/**"]},
            "overrides":[{"files":[pattern],"rules":{"code-duplication":"off"}}]
        });
        write_file(&root.join(".fallowrc.json"), &config.to_string());
        let report = check_combined_health(root);
        let groups = report["duplication"]["findings"].as_array().unwrap();
        assert_eq!(groups.is_empty(), pattern == "src/**");
    }
    let trace = parse_json(&run_fallow_raw(&[
        "duplication",
        "--trace",
        "src/first.ts:3",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]));
    assert_eq!(trace["matched_instance"]["file"], "src/first.ts");
    assert!(!trace["clone_groups"].as_array().unwrap().is_empty());
}

/// A function complex enough for a refactoring target.
fn complex_function(name: &str) -> String {
    let mut body = format!("export function {name}(items: number[]): number {{\n");
    body.push_str("  let total = 0;\n");
    for index in 0..8 {
        writeln!(
            body,
            "  for (const item of items) {{\n    if (item > {index}) {{\n      if (item % 2 === 0) {{\n        total += item * {index};\n      }}\n    }}\n  }}"
        )
        .unwrap();
    }
    body.push_str("  return total;\n}\n");
    body
}

#[test]
fn a_disabled_clone_rule_keeps_the_clone_siblings_of_a_target() {
    let project = create_project();
    let root = project.path();
    write_file(&root.join("src/first.ts"), &complex_function("first"));
    write_file(&root.join("src/second.ts"), &complex_function("second"));
    let cases = [
        ("rule on", serde_json::json!({}), true),
        (
            "rule off",
            serde_json::json!({"rules":{"code-duplication":"off"}}),
            false,
        ),
        (
            "override off",
            serde_json::json!({
                "overrides":[{"files":["src/**"],"rules":{"code-duplication":"off"}}]
            }),
            false,
        ),
    ];
    let mut with_rule_on = Vec::new();
    for (case, config, reports_clones) in cases {
        write_file(&root.join(".fallowrc.json"), &config.to_string());
        let report = parse_json(&run_fallow_raw(&[
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ]));
        let findings = report["duplication"]["findings"].as_array().unwrap();
        assert_eq!(!findings.is_empty(), reports_clones, "{case}: {findings:?}");

        let targets = report["health"]["targets"].as_array().unwrap();
        let mut evidence = Vec::new();
        for (path, sibling) in [
            ("src/first.ts", "src/second.ts"),
            ("src/second.ts", "src/first.ts"),
        ] {
            let target = targets
                .iter()
                .find(|target| target["path"] == path)
                .unwrap_or_else(|| panic!("{case}: no target for {path}: {targets:?}"));
            let siblings = target["evidence"]["clone_siblings"]
                .as_array()
                .unwrap_or_else(|| panic!("{case}: no clone siblings for {path}: {target}"));
            let paths: Vec<_> = siblings.iter().map(|entry| &entry["path"]).collect();
            assert_eq!(paths, [sibling], "{case}: siblings of {path}");
            evidence.push(siblings.clone());
        }
        if with_rule_on.is_empty() {
            with_rule_on = evidence;
        } else {
            assert_eq!(
                evidence, with_rule_on,
                "{case}: the rule changed the evidence"
            );
        }
    }
}

fn check_combined_health(root: &Path) -> serde_json::Value {
    let cli = run_fallow_raw(&[
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    let report = parse_json(&cli);
    let cli_health = health_section(report.clone());

    let api_health = combined_health(root, false);
    assert_eq!(
        serde_json::to_string_pretty(&cli_health).unwrap(),
        serde_json::to_string_pretty(&api_health).unwrap(),
        "bare fallow and the API combined runner must report the same health"
    );

    // Only the API can request a score for a combined run.
    let scored = combined_health(root, true);
    let duplication = &scored["vital_signs"]["duplication_pct"];
    assert!(
        duplication.as_f64().is_some_and(|pct| pct > 0.0),
        "the fixture must have duplication, got {duplication}"
    );
    // Standalone `fallow health` runs its own duplicate detection. The shared
    // report must give the same duplication penalty and score.
    let standalone = parse_json(&run_fallow_raw(&[
        "health",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--score",
    ]));
    for field in ["/score", "/penalties/duplication"] {
        assert_eq!(
            scored["health_score"].pointer(field),
            standalone["health_score"].pointer(field),
            "health_score{field} of the combined API must match standalone fallow health"
        );
    }
    report
}

/// Three files share one clone and `duplication.minOccurrences` is 3. The
/// `health.ignore` config removes one of the three from the health scope. The
/// duplication of the combined API over that scope must match the detection of
/// standalone `fallow health` over the same files.
#[test]
fn combined_api_scoped_health_matches_standalone_duplication() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"combined-health-scoped-duplication","type":"module","main":"src/index.ts"}"#,
    );
    write_file(
        &root.join("src/index.ts"),
        "export { first } from './first';\nexport { second } from './second';\nexport { third } from '../legacy/third';\n",
    );
    write_file(&root.join("src/first.ts"), &duplicated_function("first"));
    write_file(&root.join("src/second.ts"), &duplicated_function("second"));
    write_file(&root.join("legacy/third.ts"), &duplicated_function("third"));
    write_file(
        &root.join(".fallowrc.json"),
        r#"{"duplication":{"minOccurrences":3},"health":{"ignore":["legacy/**"]}}"#,
    );
    let root_arg = root.to_str().unwrap();
    let common = [
        "--root",
        root_arg,
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ];

    let combined = combined_health(root, true);
    // The default sections of standalone `fallow health` carry the vital
    // signs, which `--score` alone leaves out.
    let mut standalone_args = vec!["health"];
    standalone_args.extend(common);
    let standalone = parse_json(&run_fallow_raw(&standalone_args));

    let duplication = &standalone["vital_signs"]["duplication_pct"];
    assert!(
        duplication.as_f64().is_some_and(|pct| pct > 0.0),
        "the fixture must have duplication, got {duplication}"
    );
    assert_eq!(
        combined["vital_signs"]["duplication_pct"], *duplication,
        "the combined API must measure the scoped duplication like standalone fallow health"
    );
    assert_eq!(
        combined["vital_signs"]["counts"]["duplicated_lines"],
        standalone["vital_signs"]["counts"]["duplicated_lines"]
    );
}
