//! `fallow architecture`: cycles, boundaries and rule-pack policy rules.

use std::path::Path;

use crate::common::{
    CommandOutput, commit_all, git, parse_json, run_fallow_in_root, run_fallow_raw,
};

/// `ARCHITECTURE_SCHEMA_VERSION` of the `architecture` envelope.
const ARCHITECTURE_SCHEMA_VERSION: u64 = 1;

const ARCHITECTURE_ARRAYS: [&str; 7] = [
    "circular_dependencies",
    "re_export_cycles",
    "package_cycles",
    "boundary_violations",
    "boundary_coverage_violations",
    "boundary_call_violations",
    "policy_violations",
];

const HINT: &str = "fallow architecture";

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    std::fs::write(path, body).expect("write file");
}

/// A project with one import cycle, one boundary violation, one rule-pack
/// violation and one unused export.
fn architecture_project(config_rules: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "arch-fixture", "main": "src/ui/App.ts", "dependencies": { "moment": "^2.30.0" } }"#,
    );
    write(
        root,
        ".fallowrc.json",
        &format!(
            r#"{{
  "entry": ["src/ui/App.ts"],
  "rules": {{ {config_rules} }},
  "rulePacks": ["packs/team.jsonc"],
  "boundaries": {{
    "zones": [
      {{ "name": "ui", "patterns": ["src/ui/**"] }},
      {{ "name": "db", "patterns": ["src/db/**"] }},
      {{ "name": "shared", "patterns": ["src/shared/**"] }}
    ],
    "rules": [
      {{ "from": "ui", "allow": ["shared"] }},
      {{ "from": "db", "allow": ["shared"] }}
    ]
  }}
}}"#
        ),
    );
    write(
        root,
        "packs/team.jsonc",
        r#"{
  "version": 1,
  "name": "team",
  "rules": [
    { "id": "no-moment", "kind": "banned-import", "specifiers": ["moment"], "message": "Use date-fns." }
  ]
}"#,
    );
    write(
        root,
        "src/ui/App.ts",
        "import { helper } from '../shared/utils';\n\
         import { query } from '../db/query';\n\
         import moment from 'moment';\n\
         import { first } from './cycle-a';\n\
         export const app = () => helper() + query() + first() + String(moment());\n",
    );
    write(
        root,
        "src/ui/cycle-a.ts",
        "import { second } from './cycle-b';\nexport const first = () => second();\n",
    );
    write(
        root,
        "src/ui/cycle-b.ts",
        "import { first } from './cycle-a';\nexport const second = () => (first ? 'b' : 'c');\n",
    );
    write(
        root,
        "src/db/query.ts",
        "import { helper } from '../shared/utils';\nexport const query = () => 'SELECT ' + helper();\n",
    );
    write(
        root,
        "src/shared/utils.ts",
        "export const helper = () => 'help';\nexport const neverUsed = 1;\n",
    );
    dir
}

fn run(command: &str, root: &Path, args: &[&str]) -> CommandOutput {
    let mut full = vec!["--no-cache"];
    full.extend_from_slice(args);
    run_fallow_in_root(command, root, &full)
}

fn array_len(json: &serde_json::Value, key: &str) -> usize {
    if let Some(rows) = json["findings"].as_array() {
        let rule = fallow_types::finding_meta::result_finding_metas()
            .find(|m| m.result_key == key)
            .expect("registered result")
            .code;
        return rows.iter().filter(|row| row["rule"] == rule).count();
    }
    json[key].as_array().map_or(0, Vec::len)
}

#[test]
fn combined_sections_match_standalone_findings_and_totals() {
    let dir = architecture_project("");
    let args = ["--format", "json", "--quiet", "--explain"];
    let bare = parse_json(&run_bare(dir.path(), &args));
    for (section, command) in [("dead_code", "dead-code"), ("architecture", "architecture")] {
        let standalone = parse_json(&run(command, dir.path(), &args));
        assert_eq!(bare[section]["findings"], standalone["findings"]);
        assert_eq!(
            bare[section]["total_findings"],
            standalone["total_findings"]
        );
        assert_eq!(
            bare[section]["summary"]["total_findings"],
            standalone["summary"]["total_findings"]
        );
        assert_eq!(
            bare[section]["summary"]["by_rule"],
            standalone["summary"]["by_rule"]
        );
        assert_eq!(
            bare["_meta"][section]["rules"],
            standalone["_meta"]["rules"]
        );
    }
    for key in ARCHITECTURE_ARRAYS {
        assert!(bare["dead_code"]["summary"].get(key).is_none());
    }
    let mut invalid = bare;
    invalid["dead_code"]["total_findings"] =
        (invalid["dead_code"]["total_findings"].as_u64().unwrap() + 1).into();
    invalid["architecture"]["total_findings"] =
        (invalid["architecture"]["total_findings"].as_u64().unwrap() - 1).into();
    assert!(fallow_output::wire::read_report(&mut invalid).is_err());
}

#[test]
fn architecture_findings_stay_out_of_dead_code_ci_formats() {
    let dir = architecture_project("");
    for format in ["sarif", "codeclimate"] {
        let args = ["--format", format, "--quiet"];
        let dead = parse_json(&run("dead-code", dir.path(), &args));
        let arch = parse_json(&run("architecture", dir.path(), &args));
        let ids = |report: &serde_json::Value| {
            let (rows, key) = if format == "sarif" {
                (&report["runs"][0]["results"], "ruleId")
            } else {
                (report, "check_name")
            };
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row[key].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let dead = ids(&dead);
        let arch = ids(&arch);
        assert!(!dead.is_empty() && !arch.is_empty());
        assert!(arch.iter().all(|rule| !dead.contains(rule)), "{format}");
    }
}

#[test]
fn architecture_save_baseline_keeps_the_dead_code_baseline_format() {
    let dir = architecture_project("");
    let baseline = dir.path().join("architecture-baseline.json");
    let baseline_arg = baseline.to_str().expect("utf-8 path");
    let save = run(
        "architecture",
        dir.path(),
        &[
            "--save-baseline",
            baseline_arg,
            "--format",
            "json",
            "--quiet",
        ],
    );
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&baseline)
            .unwrap_or_else(|err| panic!("baseline saved ({err}): {}", save.stderr)),
    )
    .expect("baseline is JSON");
    assert_eq!(saved["dead_code"]["identity"], "dc1");
    assert_eq!(parse_json(&save)["kind"], "architecture");
}

#[test]
fn architecture_recheck_baseline_step_names_architecture() {
    let dir = architecture_project("");
    let baseline = dir.path().join("baseline.json");
    let baseline_arg = baseline.to_str().expect("utf-8 path");
    let save = run(
        "architecture",
        dir.path(),
        &[
            "--save-baseline",
            baseline_arg,
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(baseline.exists(), "baseline saved: {}", save.stderr);

    // The positional path narrows the run, so the baseline matches less than
    // it carries and the envelope offers the unscoped recheck.
    let output = run(
        "architecture",
        dir.path(),
        &[
            "src/db/query.ts",
            "--baseline",
            baseline_arg,
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&output);
    let recheck = json["next_steps"]
        .as_array()
        .and_then(|steps| steps.iter().find(|step| step["id"] == "recheck-baseline"))
        .unwrap_or_else(|| panic!("expected a recheck-baseline entry, got {json}"));
    let command = recheck["command"].as_str().expect("command is a string");
    assert!(
        command.starts_with("fallow architecture --baseline "),
        "the step reruns the command that ran: {command}"
    );
}

#[test]
fn architecture_reports_only_architecture_findings() {
    let dir = architecture_project("");
    let output = run("architecture", dir.path(), &["--format", "json", "--quiet"]);
    let json = parse_json(&output);
    assert_eq!(json["kind"], "architecture");
    assert_eq!(json["schema_version"], ARCHITECTURE_SCHEMA_VERSION);
    assert_eq!(array_len(&json, "circular_dependencies"), 1);
    assert_eq!(array_len(&json, "boundary_violations"), 1);
    assert_eq!(array_len(&json, "policy_violations"), 1);
    assert_eq!(array_len(&json, "unused_exports"), 0);

    let dead_code = run("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    let dead_code = parse_json(&dead_code);
    assert_eq!(
        array_len(&dead_code, "unused_exports"),
        1,
        "dead-code still reports the unused export"
    );
    for key in ARCHITECTURE_ARRAYS {
        assert_eq!(array_len(&dead_code, key), 0, "{key}");
    }
}

#[test]
fn architecture_diff_scope_drops_policy_findings_outside_the_diff() {
    let dir = architecture_project("");
    write(
        dir.path(),
        "pr.diff",
        "diff --git a/src/shared/utils.ts b/src/shared/utils.ts\n\
         --- a/src/shared/utils.ts\n\
         +++ b/src/shared/utils.ts\n\
         @@ -1,1 +1,2 @@\n\
         \x20export const helper = () => 'help';\n\
         +export const neverUsed = 1;\n",
    );
    let diff = dir.path().join("pr.diff");
    let output = run(
        "architecture",
        dir.path(),
        &[
            "--diff-file",
            diff.to_str().expect("utf-8 path"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(array_len(&json, "policy_violations"), 0, "{json}");

    write(
        dir.path(),
        "app.diff",
        "diff --git a/src/ui/App.ts b/src/ui/App.ts\n\
         --- a/src/ui/App.ts\n\
         +++ b/src/ui/App.ts\n\
         @@ -2,1 +2,2 @@\n\
         \x20import { query } from '../db/query';\n\
         +import moment from 'moment';\n",
    );
    let diff = dir.path().join("app.diff");
    let output = run(
        "architecture",
        dir.path(),
        &[
            "--diff-file",
            diff.to_str().expect("utf-8 path"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&output);
    assert_eq!(
        array_len(&json, "policy_violations"),
        1,
        "a diff that adds the banned import keeps its violation: {json}"
    );
}

#[test]
fn architecture_filter_flags_select_one_kind() {
    let dir = architecture_project("");
    let cycles = parse_json(&run(
        "architecture",
        dir.path(),
        &["--only-rules=cycles", "--format", "json", "--quiet"],
    ));
    assert_eq!(array_len(&cycles, "circular_dependencies"), 1);
    assert_eq!(array_len(&cycles, "boundary_violations"), 0);
    assert_eq!(array_len(&cycles, "policy_violations"), 0);

    let boundaries = parse_json(&run(
        "architecture",
        dir.path(),
        &["--only-rules=boundaries", "--format", "json", "--quiet"],
    ));
    assert_eq!(array_len(&boundaries, "circular_dependencies"), 0);
    assert_eq!(array_len(&boundaries, "boundary_violations"), 1);
    assert_eq!(array_len(&boundaries, "policy_violations"), 0);

    let policy = parse_json(&run(
        "architecture",
        dir.path(),
        &[
            "--only-rules=policy-violation",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    assert_eq!(array_len(&policy, "circular_dependencies"), 0);
    assert_eq!(array_len(&policy, "boundary_violations"), 0);
    assert_eq!(array_len(&policy, "policy_violations"), 1);
}

#[test]
fn architecture_accepts_a_dead_code_baseline() {
    let dir = architecture_project("");
    let baseline = dir.path().join("dead-code-baseline.json");
    let baseline_arg = baseline.to_str().expect("utf-8 path");
    let save = run(
        "dead-code",
        dir.path(),
        &[
            "--save-baseline",
            baseline_arg,
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(baseline.exists(), "baseline saved: {}", save.stderr);

    let output = run(
        "architecture",
        dir.path(),
        &["--baseline", baseline_arg, "--format", "json", "--quiet"],
    );
    let json = parse_json(&output);
    assert_eq!(json["kind"], "architecture", "{}", output.stderr);
    for key in ARCHITECTURE_ARRAYS {
        assert_eq!(array_len(&json, key), 0, "{key} is in the baseline");
    }
}

#[test]
fn architecture_errors_fail_only_the_architecture_command() {
    let dir = architecture_project(
        r#""circular-dependency": "error", "boundary-violation": "warn", "unused-export": "warn""#,
    );
    let architecture = run("architecture", dir.path(), &["--format", "json", "--quiet"]);
    let dead_code = run("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert_eq!(architecture.code, 1, "{}", architecture.stderr);
    assert_eq!(dead_code.code, 0, "{}", dead_code.stderr);

    let all_warn = architecture_project(
        r#""circular-dependency": "warn", "boundary-violation": "warn", "unused-export": "warn""#,
    );
    let architecture = run(
        "architecture",
        all_warn.path(),
        &["--format", "json", "--quiet"],
    );
    let dead_code = run(
        "dead-code",
        all_warn.path(),
        &["--format", "json", "--quiet"],
    );
    assert_eq!(architecture.code, 0, "{}", architecture.stderr);
    assert_eq!(dead_code.code, 0, "{}", dead_code.stderr);
}

#[test]
fn architecture_human_output_has_one_architecture_category() {
    let dir = architecture_project("");
    let output = run("architecture", dir.path(), &[]);
    assert!(
        output.stdout.contains("Architecture"),
        "architecture category header: {}",
        output.stdout
    );
    assert!(output.stdout.contains("Circular dependencies"));
    assert!(output.stdout.contains("Boundary violations"));
    assert!(output.stdout.contains("Policy violations"));
    assert!(!output.stdout.contains("Unused Code"));
    assert!(!output.stdout.contains("Structure"));
    assert!(
        !output.stderr.contains(HINT),
        "no hint on the architecture command: {}",
        output.stderr
    );
}

#[test]
fn dead_code_human_omits_architecture_findings_and_hint() {
    let dir = architecture_project("");
    let output = run("dead-code", dir.path(), &[]);
    assert!(!output.stderr.contains(HINT));
    for label in [
        "Circular dependencies",
        "Boundary violations",
        "Policy violations",
    ] {
        assert!(!output.stdout.contains(label));
    }
}

#[test]
fn architecture_json_points_to_the_architecture_docs() {
    let dir = architecture_project("");
    let output = run(
        "architecture",
        dir.path(),
        &["--format", "json", "--quiet", "--explain"],
    );
    let json = parse_json(&output);
    assert_eq!(
        json["_meta"]["docs"], "https://fallow.tools/docs/cli/architecture/",
        "{}",
        output.stdout
    );
    let rules: Vec<&str> = json["_meta"]["rules"]
        .as_object()
        .expect("_meta.rules is an object")
        .keys()
        .map(String::as_str)
        .collect();
    // `--explain` lists only the rules of the reported findings, and the
    // fixture reports a boundary violation, a cycle and a policy violation.
    assert_eq!(
        rules,
        [
            "boundary-violation",
            "circular-dependency",
            "policy-violation",
        ],
        "_meta.rules lists only the architecture rules with findings"
    );
    let dead_code = run(
        "dead-code",
        dir.path(),
        &["--format", "json", "--quiet", "--explain"],
    );
    let dead_code = parse_json(&dead_code);
    assert_eq!(
        dead_code["_meta"]["docs"],
        "https://fallow.tools/docs/cli/dead-code/"
    );
}

fn run_bare(root: &Path, args: &[&str]) -> CommandOutput {
    let mut full = vec!["--root", root.to_str().expect("utf-8 path"), "--no-cache"];
    full.extend_from_slice(args);
    run_fallow_raw(&full)
}

/// A section with zero counts for a report that did not run reads as a passed
/// check, so `skipped` names each absent section and no other section.
#[test]
fn a_bare_run_omits_exactly_the_sections_that_skipped_names() {
    let dir = architecture_project("");
    let sections = ["dead-code", "architecture", "duplication", "health"];
    for (selector, value, expected) in [
        ("--only-analyses", "dead-code", &["dead-code"][..]),
        ("--only-analyses", "architecture", &["architecture"]),
        (
            "--only-analyses",
            "dead-code,architecture",
            &["dead-code", "architecture"],
        ),
        ("--only-analyses", "health", &["health"]),
        (
            "--skip-analyses",
            "dead-code",
            &["architecture", "duplication", "health"],
        ),
        (
            "--skip-analyses",
            "architecture",
            &["dead-code", "duplication", "health"],
        ),
        (
            "--skip-analyses",
            "dead-code,architecture",
            &["duplication", "health"],
        ),
    ] {
        for summary in [false, true] {
            let mut args = vec![selector, value, "--format", "json", "--quiet"];
            args.extend(summary.then_some("--summary"));
            let report = parse_json(&run_bare(dir.path(), &args));
            let skipped: Vec<&str> = report["skipped"]
                .as_array()
                .expect("skipped list")
                .iter()
                .map(|entry| entry["analysis"].as_str().expect("analysis name"))
                .collect();
            let mut total = 0;
            for section in sections {
                let present = report.get(section.replace('-', "_"));
                assert_eq!(
                    present.is_some(),
                    expected.contains(&section),
                    "{args:?}: {section}"
                );
                assert_eq!(
                    skipped.contains(&section),
                    present.is_none(),
                    "{args:?}: {section} in {skipped:?}"
                );
                total += present
                    .and_then(|section| section["summary"]["total_findings"].as_u64())
                    .unwrap_or_default();
            }
            assert_eq!(report["summary"]["total_findings"], total, "{args:?}");
            for (section, count) in [("dead_code", 1), ("architecture", 3)] {
                if let Some(section) = report.get(section) {
                    assert_eq!(section["total_findings"], count, "{args:?}");
                }
            }
        }
    }
}

#[test]
fn a_bare_run_keeps_the_section_of_a_report_without_findings() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        dir.path(),
        "package.json",
        r#"{ "name": "clean", "main": "src/index.ts" }"#,
    );
    write(dir.path(), "src/index.ts", "console.log(1);\n");
    for (name, key, other) in [
        ("dead-code", "dead_code", "architecture"),
        ("architecture", "architecture", "dead_code"),
    ] {
        let report = parse_json(&run_bare(
            dir.path(),
            &["--only-analyses", name, "--format", "json", "--quiet"],
        ));
        assert_eq!(report[key]["total_findings"], 0, "{report}");
        assert_eq!(report[key]["summary"]["total_findings"], 0, "{report}");
        assert!(report.get(other).is_none(), "{report}");
    }
}

/// The run evaluates one baseline and one regression gate for the shared
/// analysis. An architecture-only report must keep the results of both.
#[test]
fn a_bare_architecture_run_keeps_the_gates_of_the_shared_analysis() {
    let dir = architecture_project("");
    let counts = dir.path().join("counts.json");
    let baseline = dir.path().join("baseline.json");
    let (counts, baseline) = (counts.to_str().unwrap(), baseline.to_str().unwrap());
    let base = [
        "--only-analyses",
        "architecture",
        "--format",
        "json",
        "--quiet",
    ];
    run_bare(
        dir.path(),
        &[&base[..], &["--save-regression-baseline", counts]].concat(),
    );
    run_bare(
        dir.path(),
        &[&base[..], &["--save-baseline", baseline]].concat(),
    );
    write(
        dir.path(),
        "src/shared/utils.ts",
        "import '../ui/App';\nexport const helper = () => 'help';\nexport const neverUsed = 1;\n",
    );
    let output = run_bare(
        dir.path(),
        &[
            &base[..],
            &[
                "--fail-on-regression",
                "--regression-baseline",
                counts,
                "--baseline",
                baseline,
            ],
        ]
        .concat(),
    );
    let report = parse_json(&output);
    // A run with one of the two reports is a scoped run, so it cannot decide
    // the regression gate and exits 2.
    assert_eq!(output.code, 2, "{report}");
    assert!(report.get("dead_code").is_none(), "{report}");
    for (gate, status) in [
        ("error-severity-findings", "fail"),
        ("regression", "skipped"),
    ] {
        assert_eq!(report["gate_outcomes"][gate]["status"], status, "{gate}");
        assert_eq!(report["gate_outcomes"][gate]["enforced"], true, "{gate}");
    }
    let section = &report["architecture"];
    assert!(section["regression"].is_object(), "{section}");
    assert!(section["baseline"].is_object(), "{section}");
    assert!(
        report["baseline_staleness"]["architecture"].is_object(),
        "{report}"
    );
}

#[test]
fn an_audit_omits_exactly_the_sections_that_skipped_names() {
    let dir = architecture_project("");
    let root = dir.path();
    git(root, &["init", "-q"]);
    commit_all(root, "base");
    write(
        root,
        "src/ui/cycle-a.ts",
        "import { second } from './cycle-b';\nexport const first = () => second();\nexport const extra = 1;\n",
    );
    for (selector, value, sections) in [
        (
            "--skip-analyses",
            "health",
            &["dead-code", "architecture", "duplication"][..],
        ),
        ("--only-analyses", "architecture", &["architecture"]),
        (
            "--skip-analyses",
            "architecture",
            &["dead-code", "duplication", "health"],
        ),
        ("--skip-analyses", "dead-code", &["duplication", "health"]),
    ] {
        for summary in [false, true] {
            let mut args = vec![
                "--base", "HEAD", selector, value, "--format", "json", "--quiet",
            ];
            args.extend(summary.then_some("--summary"));
            let output = run("audit", root, &args);
            let report = parse_json(&output);
            assert_eq!(report["changed_files_count"], 1, "{report}");
            for name in ["dead-code", "architecture", "duplication", "health"] {
                let skipped = report["skipped"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["analysis"] == name));
                let present = report.get(name.replace('-', "_")).is_some();
                assert_eq!(present, sections.contains(&name), "{args:?}: {name}");
                assert_eq!(skipped, !present, "{args:?}: {name}");
            }
            if summary {
                continue;
            }
            let file = root.join("node_modules/saved.json");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, &output.stdout).unwrap();
            for format in ["sarif", "github-summary", "review-github"] {
                let saved = run_fallow_raw(&[
                    "report",
                    "--from",
                    file.to_str().unwrap(),
                    "--root",
                    root.to_str().unwrap(),
                    "--format",
                    format,
                ]);
                assert_ne!(saved.code, 2, "{args:?} {format}: {}", saved.stderr);
            }
            std::fs::remove_dir_all(root.join("node_modules")).unwrap();
        }
    }
}

/// Each saved report renders as the live run does. A report of an earlier v4
/// prerelease has a zero section for the report that did not run.
#[test]
fn a_saved_bare_report_renders_without_the_absent_section() {
    let dir = architecture_project("");
    for (name, absent, rule) in [
        ("architecture", "dead_code", "circular-dependency"),
        ("dead-code", "architecture", "unused-export"),
    ] {
        let live = run_bare(
            dir.path(),
            &["--only-analyses", name, "--format", "json", "--quiet"],
        );
        let report = parse_json(&live);
        let mut earlier = report.clone();
        let key = name.replace('-', "_");
        let mut empty = report[&key].clone();
        empty["findings"] = serde_json::json!([]);
        empty["total_findings"] = serde_json::json!(0);
        empty["summary"] = serde_json::json!({ "total_findings": 0, "by_rule": {} });
        earlier[absent] = empty;
        earlier["skipped"]
            .as_array_mut()
            .unwrap()
            .retain(|entry| entry["analysis"] != absent.replace('_', "-"));
        for (label, document) in [("current", &report), ("earlier", &earlier)] {
            let file = dir.path().join("saved.json");
            std::fs::write(&file, document.to_string()).unwrap();
            for format in [
                "sarif",
                "codeclimate",
                "markdown",
                "github-annotations",
                "github-summary",
                "pr-comment-github",
                "review-github",
            ] {
                let output = run_fallow_raw(&[
                    "report",
                    "--from",
                    file.to_str().unwrap(),
                    "--root",
                    dir.path().to_str().unwrap(),
                    "--format",
                    format,
                ]);
                assert_ne!(output.code, 2, "{label} {format}: {}", output.stderr);
                if matches!(format, "sarif" | "codeclimate" | "review-github") {
                    assert!(
                        output.stdout.contains(rule),
                        "{label} {format}: {}",
                        output.stdout
                    );
                }
            }
        }
    }
}

/// A mixed baseline has the counts of both commands. Each command compares only
/// its own part, so the other part does not hide a new finding.
#[test]
fn mixed_regression_counts_do_not_hide_new_findings() {
    const UTILS: &str = "export const helper = () => 'help';\nexport const neverUsed = 1;\n";
    let cases = [
        (
            "dead-code",
            "architecture",
            format!("{UTILS}export const another = 2;\n"),
        ),
        (
            "architecture",
            "dead-code",
            format!("import '../db/query';\n{UTILS}"),
        ),
    ];
    for (command, other, source) in cases {
        let dir = architecture_project(r#""unused-export": "warn""#);
        let baseline = dir.path().join("counts.json");
        let path = baseline.to_str().unwrap();
        let machine = ["--format", "json", "--quiet"];
        let save = run_bare(
            dir.path(),
            &[&["--save-regression-baseline", path][..], &machine].concat(),
        );
        assert!(baseline.exists(), "{}", save.stderr);
        write(dir.path(), "src/shared/utils.ts", &source);
        let args = [
            &[
                "--no-findings-gate",
                "--fail-on-regression",
                "--regression-baseline",
                path,
            ][..],
            &machine,
        ]
        .concat();
        for (name, code) in [(command, 1), (other, 0)] {
            let output = run(name, dir.path(), &args);
            assert_eq!(output.code, code, "{command}: {name}: {}", output.stdout);
        }
        let bare = run_bare(
            dir.path(),
            &[&["--only-analyses", "dead-code"][..], &args].concat(),
        );
        let code = i32::from(command == "dead-code");
        assert_eq!(bare.code, code, "{command}: {}", bare.stdout);
    }
}

#[test]
fn bare_only_architecture_reports_the_architecture_findings() {
    let dir = architecture_project("");
    let bare = run_bare(
        dir.path(),
        &[
            "--only-analyses",
            "architecture",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let architecture = run("architecture", dir.path(), &["--format", "json", "--quiet"]);
    let bare_json = crate::common::parse_analysis(&bare);
    let architecture_json = crate::common::parse_analysis(&architecture);
    for key in ARCHITECTURE_ARRAYS {
        assert_eq!(
            bare_json["check"][key], architecture_json[key],
            "{key} must match `fallow architecture`"
        );
    }
    assert_eq!(array_len(&bare_json["check"], "circular_dependencies"), 1);
    assert_eq!(array_len(&bare_json["check"], "unused_exports"), 0);
    assert!(
        bare_json.get("duplication").is_none(),
        "no duplication section"
    );
    assert!(bare_json.get("health").is_none(), "no health section");
}

#[test]
fn bare_skip_architecture_drops_only_the_architecture_findings() {
    let dir = architecture_project("");
    let full = run_bare(dir.path(), &["--format", "json", "--quiet"]);
    let skipped = run_bare(
        dir.path(),
        &[
            "--skip-analyses",
            "architecture",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let full_json = crate::common::parse_analysis(&full);
    let skipped_json = crate::common::parse_analysis(&skipped);
    assert!(array_len(&full_json["check"], "circular_dependencies") > 0);
    for key in ARCHITECTURE_ARRAYS {
        assert_eq!(
            array_len(&skipped_json["check"], key),
            0,
            "{key} is dropped"
        );
    }
    assert_eq!(
        skipped_json["check"]["unused_exports"], full_json["check"]["unused_exports"],
        "the other dead-code findings stay"
    );
    assert!(
        skipped_json.get("duplication").is_some(),
        "duplication still runs"
    );
    assert_eq!(
        skipped_json["health"]["health_score"], full_json["health"]["health_score"],
        "dropping report lines does not change the health score"
    );
}

#[test]
fn shared_state_regression_recovery_keeps_the_requested_architecture_checks() {
    let project = crate::common::copy_fixture("circular-re-export");
    for (path, cycles) in [("inventory.json", false), ("cycles.json", true)] {
        let mut args = vec![
            "architecture",
            "--shared-state",
            "--fail-on-regression",
            "--regression-baseline",
            path,
            "--format",
            "json",
            "--quiet",
        ];
        if cycles {
            args.push("--only-rules=cycles");
        }
        let output = crate::common::run_fallow_raw_in_dir(project.path(), &args);
        assert_eq!(output.code, 2, "{}", output.stderr);
        let json = crate::common::parse_analysis(&output);
        let (_, hint) = json["message"]
            .as_str()
            .expect("error message")
            .rsplit_once(": fallow ")
            .expect("baseline recovery command");
        let recovery: Vec<_> = hint.split_whitespace().collect();
        let saved = crate::common::run_fallow_raw_in_dir(project.path(), &recovery);
        assert!(matches!(saved.code, 0 | 1), "{}", saved.stderr);
        let baseline: serde_json::Value =
            serde_json::from_slice(&std::fs::read(project.path().join(path)).unwrap()).unwrap();
        assert_eq!(
            baseline["dead_code"]["circular_dependencies"],
            usize::from(cycles)
        );
    }
}

#[test]
fn shared_state_inventory_selection_and_format_refusal() {
    let dir = architecture_project("");
    write(
        dir.path(),
        "src/shared/state.ts",
        "export const state = {};\n",
    );
    write(
        dir.path(),
        "src/writer.ts",
        "import {state} from './shared/state'; state.value = 1; window.custom = 2;\n",
    );
    write(
        dir.path(),
        "src/reader.ts",
        "export const read = () => window.custom;\n",
    );
    let output = run(
        "architecture",
        dir.path(),
        &[
            "--shared-state",
            "--format",
            "json",
            "--quiet",
            "--fail-on-findings",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    assert_eq!(json["shared_state"]["version"], 1);
    assert!(
        !json["shared_state"]["imported_writes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(json["circular_dependencies"].as_array().unwrap().is_empty());
    let cycles = run(
        "architecture",
        dir.path(),
        &[
            "--shared-state",
            "--only-rules=cycles",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(
        !crate::common::parse_analysis(&cycles)["circular_dependencies"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for format in ["sarif", "compact", "codeclimate"] {
        let unsupported = run(
            "architecture",
            dir.path(),
            &["--shared-state", "--format", format, "--quiet"],
        );
        assert_eq!(unsupported.code, 2, "{format}: {}", unsupported.stderr);
    }
}

#[test]
fn shared_state_saved_output_and_scope_preserve_supported_evidence() {
    let dir = architecture_project("");
    write(
        dir.path(),
        "src/shared/state.ts",
        "export const state = {};\n",
    );
    write(
        dir.path(),
        "src/writer.ts",
        "import {state} from './shared/state'; state['a.b'] = 1; window.custom = 2;\n",
    );
    write(
        dir.path(),
        "src/reader.ts",
        "export const read = () => window.custom;\n",
    );
    let output = run(
        "architecture",
        dir.path(),
        &["--shared-state", "--format", "json", "--quiet"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(
        json["shared_state"]["imported_writes"][0]["property"],
        serde_json::json!(["a.b"])
    );
    assert_eq!(
        json["shared_state"]["imported_writes"][0]["writer"]["path"],
        "src/writer.ts"
    );
    let scoped = run(
        "architecture",
        dir.path(),
        &[
            "--shared-state",
            "--file",
            "src/reader.ts",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let scoped_json = parse_json(&scoped);
    assert!(
        scoped_json["shared_state"]["imported_writes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        scoped_json["shared_state"]["globals"],
        json["shared_state"]["globals"]
    );
    write(dir.path(), "saved.json", &output.stdout);
    let markdown = run(
        "report",
        dir.path(),
        &[
            "--from",
            dir.path().join("saved.json").to_str().unwrap(),
            "--format",
            "markdown",
        ],
    );
    assert_eq!(markdown.code, 0, "{}", markdown.stderr);
    assert!(markdown.stdout.contains("Shared-state inventory"));
    assert!(markdown.stdout.contains("src/writer.ts"));
    let unsupported = run(
        "report",
        dir.path(),
        &[
            "--from",
            dir.path().join("saved.json").to_str().unwrap(),
            "--format",
            "sarif",
        ],
    );
    assert_eq!(unsupported.code, 2);
    let mut invalid = json;
    invalid["shared_state"]["version"] = serde_json::json!(2);
    write(
        dir.path(),
        "saved.json",
        &serde_json::to_string(&invalid).unwrap(),
    );
    let refused = run(
        "report",
        dir.path(),
        &[
            "--from",
            dir.path().join("saved.json").to_str().unwrap(),
            "--format",
            "markdown",
        ],
    );
    assert_eq!(refused.code, 2);
}

#[test]
fn shared_state_keeps_parse_gates_and_rejects_observation_filters() {
    let dir = architecture_project("");
    write(dir.path(), "src/broken.ts", "export const broken = ;\n");
    let ungated = run(
        "architecture",
        dir.path(),
        &["--shared-state", "--format", "json", "--quiet"],
    );
    assert_eq!(ungated.code, 0, "{}", ungated.stderr);
    assert_eq!(parse_json(&ungated)["shared_state"]["complete"], false);
    let gated = run(
        "architecture",
        dir.path(),
        &[
            "--shared-state",
            "--fail-on-parse-error",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(gated.code, 1, "{}", gated.stderr);
    for selector in [
        ["--group-by", "directory"],
        ["--finding-id", "dc1:unused-file:0000000000000000"],
    ] {
        let refused = run(
            "architecture",
            dir.path(),
            &[
                "--shared-state",
                selector[0],
                selector[1],
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(refused.code, 2);
    }
}

#[test]
fn shared_state_saved_grouped_inventory_is_rejected_even_when_empty() {
    let dir = architecture_project("");
    let grouped = parse_json(&run(
        "architecture",
        dir.path(),
        &["--group-by", "directory", "--format", "json", "--quiet"],
    ));
    let saved = dir.path().join("grouped.json");
    let render = |value: &serde_json::Value| {
        std::fs::write(&saved, serde_json::to_vec(value).unwrap()).unwrap();
        run(
            "report",
            dir.path(),
            &["--from", saved.to_str().unwrap(), "--format", "markdown"],
        )
    };
    let ordinary = render(&grouped);
    assert_eq!(ordinary.code, 0, "{}", ordinary.stderr);
    assert!(ordinary.stdout.contains("Circular"), "{}", ordinary.stdout);
    let empty = serde_json::json!({"version":1,"complete":true,"truncated":false,"imported_writes":[],"globals":[]});
    let mut root = grouped.clone();
    root["shared_state"] = empty.clone();
    let rejected = render(&root);
    assert_eq!(
        rejected.code, 2,
        "present empty inventory must not be dropped: {}",
        rejected.stdout
    );
    let mut nested = grouped;
    nested["groups"][0]["shared_state"] = empty;
    assert_eq!(render(&nested).code, 2);
}

#[test]
fn shared_state_rejects_sarif_sidecar_without_overwriting_artifact() {
    for populated in [false, true] {
        let dir = architecture_project("");
        if populated {
            write(dir.path(), "src/writer.ts", "window.custom = 1;");
            write(
                dir.path(),
                "src/reader.ts",
                "export const read = () => window.custom;",
            );
        }
        let supported = run(
            "architecture",
            dir.path(),
            &["--shared-state", "--format", "json", "--quiet"],
        );
        assert_eq!(supported.code, 0, "{}", supported.stderr);
        assert_eq!(
            parse_json(&supported)["shared_state"]["globals"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(populated)
        );
        let artifact = dir.path().join("inventory.sarif");
        std::fs::write(&artifact, "existing sentinel").unwrap();
        let rejected = run(
            "architecture",
            dir.path(),
            &[
                "--shared-state",
                "--format",
                "json",
                "--sarif-file",
                artifact.to_str().unwrap(),
                "--quiet",
            ],
        );
        assert_eq!(rejected.code, 2, "{}", rejected.stdout);
        assert_eq!(
            std::fs::read_to_string(&artifact).unwrap(),
            "existing sentinel"
        );
    }
}

#[test]
fn prior_schema_saved_reports_preserve_strict_validation() {
    let dir = architecture_project("");
    for (command, version) in [("dead-code", 10), ("architecture", 1)] {
        for grouped in [false, true] {
            let mut args = vec!["--format", "json", "--quiet"];
            let mut rendered_args = vec!["--format", "codeclimate", "--quiet"];
            if grouped {
                args.extend(["--group-by", "directory"]);
                rendered_args.extend(["--group-by", "directory"]);
            }
            let expected = parse_json(&run(command, dir.path(), &rendered_args));
            assert_eq!(
                expected
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["check_name"] == "fallow/circular-dependency"),
                command == "architecture"
            );
            let mut archive = crate::common::parse_analysis(&run(command, dir.path(), &args));
            archive["schema_version"] = version.into();
            let saved = dir.path().join("prior-schema.json");
            let render = |value: &serde_json::Value| {
                std::fs::write(&saved, value.to_string()).unwrap();
                run_fallow_raw(&[
                    "report",
                    "--from",
                    saved.to_str().unwrap(),
                    "--root",
                    dir.path().to_str().unwrap(),
                    "--format",
                    "codeclimate",
                    "--quiet",
                ])
            };
            let valid = render(&archive);
            assert_eq!(
                valid.code, 0,
                "{command}, grouped={grouped}: {}",
                valid.stderr
            );
            assert_eq!(parse_json(&valid), expected);
            archive["total_findings"] = 999.into();
            assert_eq!(
                render(&archive).code,
                2,
                "{command}, grouped={grouped}: corrupt total"
            );
            if grouped {
                archive["total_findings"] = archive["groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|group| group["total_findings"].as_u64().unwrap())
                    .sum::<u64>()
                    .into();
                archive["groups"][0].as_object_mut().unwrap().remove("key");
                assert_eq!(render(&archive).code, 2, "{command}: missing grouped key");
            }
        }
    }
}

#[test]
fn architecture_rule_lists_keep_commands_separate() {
    let project = architecture_project("");
    let report = |command, args: &[&str]| {
        let mut flags = vec!["--format", "json", "--quiet", "--report-only"];
        flags.extend_from_slice(args);
        let output = run(command, project.path(), &flags);
        assert_eq!(output.code, 0, "{args:?} {}", output.stdout);
        parse_json(&output)
    };
    let empty = report(
        "architecture",
        &[
            "--skip-rules",
            "cycles,boundaries",
            "--skip-rules",
            "policy-violation",
        ],
    );
    assert_eq!(empty["findings"], serde_json::json!([]));
    let cycles = report("architecture", &["--only-rules", "circular-dependency"]);
    assert_eq!(array_len(&cycles, "circular_dependencies"), 1);
    let no_cycles = report("architecture", &["--skip-rules", "circular-dependency"]);
    assert_eq!(array_len(&no_cycles, "circular_dependencies"), 0);
    assert_eq!(array_len(&no_cycles, "boundary_violations"), 1);
    assert_eq!(array_len(&no_cycles, "unused_exports"), 0);
}

#[test]
fn rule_lists_accept_report_codes_and_explicit_empty_lists() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "package.json",
        r#"{"name":"fixture","main":"index.js","dependencies":{"unused-a":"1"},"devDependencies":{"unused-b":"1"},"optionalDependencies":{"unused-c":"1"}}"#,
    );
    write(dir.path(), "index.js", "export const entry = 1;");
    let rules = |args: &[&str]| {
        let mut flags = vec!["--format", "json", "--quiet", "--report-only"];
        flags.extend_from_slice(args);
        let result = run("dead-code", dir.path(), &flags);
        assert_eq!(result.code, 0, "{}", result.stdout);
        let mut names = parse_json(&result)["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| finding["rule"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    assert_eq!(
        rules(&["--only-rules", "unused-deps"]),
        [
            "unused-dependency",
            "unused-dev-dependency",
            "unused-optional-dependency"
        ]
    );
    assert_eq!(
        rules(&["--only-rules", "unused-dev-dependency"]),
        ["unused-dev-dependency"]
    );
    assert_eq!(
        rules(&["--skip-rules", "unused-dev-dependency"]),
        ["unused-dependency", "unused-optional-dependency"]
    );
    assert!(rules(&["--only-rules="]).is_empty());
    assert_eq!(rules(&["--skip-rules="]), rules(&[]));
}

#[test]
fn rule_list_errors_suggest_the_correct_name_and_option() {
    for (args, hint) in [
        (
            vec!["dead-code", "--only-rules", "unused-expor"],
            "unused-export",
        ),
        (
            vec!["dead-code", "--only-rules", "unused-file,"],
            "Empty rule name",
        ),
        (
            vec![
                "dead-code",
                "--skip-rules",
                "",
                "--skip-rules",
                "unused-file",
            ],
            "Empty rule name",
        ),
        (
            vec!["dead-code", "--only-rules", "unused-exports"],
            "unused-export",
        ),
        (
            vec!["architecture", "--skip-rules", "dead-code"],
            "--skip-analyses dead-code",
        ),
        (
            vec!["--only-analyses", "unused-export"],
            "--only-rules unused-export",
        ),
        (
            vec!["audit", "--skip-analyses", "cycles"],
            "--skip-rules cycles",
        ),
        (
            vec!["config", "baselines", "prune", "--only-analyses", "healthx"],
            "health",
        ),
        (
            vec![
                "config",
                "show",
                "--resolved",
                "--only-analyses",
                "unused-deps",
            ],
            "--only-rules unused-deps",
        ),
        (
            vec![
                "architecture",
                "--only-rules",
                "cycles",
                "--skip-rules",
                "boundaries",
            ],
            "--skip-rules",
        ),
    ] {
        let mut argv = vec!["--format", "json", "--quiet"];
        argv.extend(&args);
        let output = run_fallow_raw(&argv);
        assert_eq!(output.code, 2, "{args:?}");
        let json = parse_json(&output);
        assert_eq!(json["code"], "FALLOW_INVALID_CLI_ARGUMENTS");
        assert!(
            json["message"].as_str().unwrap().contains(hint),
            "{args:?} {json}"
        );
    }
}

#[test]
fn architecture_and_combined_human_summary_list_boundary_coverage_and_calls() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "boundary-summary-fixture", "main": "src/domain/clock.ts" }"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{
  "entry": ["src/domain/clock.ts"],
  "rules": {
    "boundary-coverage": "warn",
    "boundary-call-violation": "error"
  },
  "boundaries": {
    "zones": [
      { "name": "domain", "patterns": ["src/domain/**"] }
    ],
    "rules": [
      { "from": "domain", "allow": [] }
    ],
    "coverage": { "requireAllFiles": true },
    "calls": {
      "forbidden": [
        { "from": "domain", "callee": "Date.now" }
      ]
    }
  }
}"#,
    );
    write(
        root,
        "src/domain/clock.ts",
        "export const now = () => Date.now();\n",
    );
    write(root, "src/unzoned.ts", "export const orphan = 1;\n");

    let parse_summary_rows = |stdout: &str| -> (Vec<(usize, String)>, usize) {
        let mut rows = Vec::new();
        let mut total = None;
        for line in stdout.lines() {
            let trimmed = line.trim();
            if let Some((count_str, label)) = trimmed.split_once("  ")
                && let Ok(count) = count_str.trim().parse::<usize>()
            {
                let label = label.trim().to_string();
                if label == "Total" {
                    total = Some(count);
                } else {
                    rows.push((count, label));
                }
            }
        }
        (rows, total.expect("Total row in human summary"))
    };

    // Standalone `fallow architecture --summary` matches JSON totals.
    let arch_json = parse_json(&run("architecture", root, &["--format", "json", "--quiet"]));
    let expected_arch_total = arch_json["total_findings"].as_u64().unwrap() as usize;
    assert_eq!(expected_arch_total, 2, "{arch_json}");

    let arch_summary = run("architecture", root, &["--summary", "--quiet"]);
    let (arch_rows, arch_total) = parse_summary_rows(&arch_summary.stdout);
    assert_eq!(arch_total, expected_arch_total, "{}", arch_summary.stdout);
    assert!(
        arch_rows.contains(&(1, "Boundary coverage".to_string())),
        "expected Boundary coverage row: {}",
        arch_summary.stdout
    );
    assert!(
        arch_rows.contains(&(1, "Boundary calls".to_string())),
        "expected Boundary calls row: {}",
        arch_summary.stdout
    );
    let arch_sum: usize = arch_rows.iter().map(|(count, _)| *count).sum();
    assert_eq!(
        arch_sum, arch_total,
        "displayed rows must sum to Total: {}",
        arch_summary.stdout
    );

    // Combined bare `fallow --format human --summary` renders Architecture group
    // with both boundary rows and sums cleanly to Total.
    let bare_json = parse_json(&run_bare(
        root,
        &[
            "--skip-analyses",
            "duplication,health",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let expected_combined_total = (bare_json["dead_code"]["total_findings"].as_u64().unwrap()
        + bare_json["architecture"]["total_findings"]
            .as_u64()
            .unwrap()) as usize;
    assert_eq!(expected_combined_total, 3, "{bare_json}");

    let bare_summary = run_bare(
        root,
        &[
            "--skip-analyses",
            "duplication,health",
            "--format",
            "human",
            "--summary",
            "--quiet",
        ],
    );
    assert!(
        bare_summary.stdout.contains("Architecture"),
        "expected Architecture group heading: {}",
        bare_summary.stdout
    );
    let (combined_rows, combined_total) = parse_summary_rows(&bare_summary.stdout);
    assert_eq!(
        combined_total, expected_combined_total,
        "{}",
        bare_summary.stdout
    );
    assert!(
        combined_rows.contains(&(1, "Unused files".to_string())),
        "expected Unused files row: {}",
        bare_summary.stdout
    );
    assert!(
        combined_rows.contains(&(1, "Boundary coverage".to_string())),
        "expected Boundary coverage row: {}",
        bare_summary.stdout
    );
    assert!(
        combined_rows.contains(&(1, "Boundary calls".to_string())),
        "expected Boundary calls row: {}",
        bare_summary.stdout
    );
    let combined_sum: usize = combined_rows.iter().map(|(count, _)| *count).sum();
    assert_eq!(
        combined_sum, combined_total,
        "combined rows must sum to Total: {}",
        bare_summary.stdout
    );
}

#[test]
fn dead_code_human_summary_lists_unused_dependency_overrides_and_sums_to_total() {
    let fixture = crate::common::fixture_path("issue-336-unused-overrides");
    let json = parse_json(&run(
        "dead-code",
        &fixture,
        &[
            "--only-rules",
            "unused-dependency-override",
            "--format",
            "json",
            "--quiet",
        ],
    ));
    let expected_total = json["total_findings"].as_u64().unwrap() as usize;
    assert!(expected_total > 0, "expected override findings: {json}");

    let summary = run(
        "dead-code",
        &fixture,
        &[
            "--only-rules",
            "unused-dependency-override",
            "--format",
            "human",
            "--summary",
            "--quiet",
        ],
    );
    let mut rows = Vec::new();
    let mut total = None;
    for line in summary.stdout.lines() {
        let trimmed = line.trim();
        if let Some((count_str, label)) = trimmed.split_once("  ")
            && let Ok(count) = count_str.trim().parse::<usize>()
        {
            let label = label.trim().to_string();
            if label == "Total" {
                total = Some(count);
            } else {
                rows.push((count, label));
            }
        }
    }
    let total = total.expect("Total row in human summary");
    assert_eq!(total, expected_total, "{}", summary.stdout);
    assert!(
        rows.contains(&(expected_total, "Unused dependency overrides".to_string())),
        "expected Unused dependency overrides row: {}",
        summary.stdout
    );
    let sum: usize = rows.iter().map(|(count, _)| *count).sum();
    assert_eq!(
        sum, total,
        "displayed rows must sum to Total: {}",
        summary.stdout
    );
}
