//! `verify_reports.json` holds reports that Fallow 3.59.1 and version 4 wrote
//! for the same project, before and after the migration. Each `parity` field
//! names the parity case that supplies the config of the project.

use std::path::Path;

use serde_json::{Value, json};

use super::support;
use super::verify::{
    CommandComparison, CommandRun, VerifyVerdict, check_v3_version, compare_command,
};
use super::verify_changes;
use super::verify_report::root_relative;

struct Case {
    v3: Value,
    v4: Value,
}

impl Case {
    fn load(name: &str) -> Self {
        let mut cases: Value = serde_json::from_str(include_str!("verify_reports.json")).unwrap();
        let case = cases[name].take();
        assert!(case.is_object(), "{name}");
        Self {
            v3: case["v3"].clone(),
            v4: case["v4"].clone(),
        }
    }

    fn try_compare(&self) -> Result<CommandComparison, String> {
        let args = |run: &Value| -> Vec<String> {
            let args = run["args"].as_array().unwrap().iter();
            args.map(|arg| arg.as_str().unwrap().to_owned()).collect()
        };
        let (v3_args, v4_args) = (args(&self.v3), args(&self.v4));
        let v3_args: Vec<_> = v3_args.iter().map(String::as_str).collect();
        let v4_args: Vec<_> = v4_args.iter().map(String::as_str).collect();
        let exit_code = |run: &Value| i32::try_from(run["exit"].as_i64().unwrap()).unwrap();
        compare_command(
            Path::new("/work/app"),
            &CommandRun {
                report: &self.v3["report"],
                exit_code: exit_code(&self.v3),
                args: &v3_args,
            },
            &CommandRun {
                report: &self.v4["report"],
                exit_code: exit_code(&self.v4),
                args: &v4_args,
            },
        )
    }

    fn compare(&self) -> CommandComparison {
        self.try_compare().unwrap()
    }
}

/// The rule, symbol and explanation of each difference.
fn summary(differences: &[super::verify::FindingDifference]) -> Vec<(&str, &str, Option<&str>)> {
    differences
        .iter()
        .map(|item| {
            (
                item.key.rule.as_str(),
                item.key.symbol.as_str(),
                item.explained_by.as_deref(),
            )
        })
        .collect()
}

fn rows<'a>(report: &'a mut Value, pointer: &str) -> &'a mut Vec<Value> {
    report
        .pointer_mut(pointer)
        .and_then(Value::as_array_mut)
        .unwrap()
}

#[test]
fn renamed_rules_with_the_same_findings_are_equal() {
    let result = Case::load("dead_code_no_cycle").compare();
    assert_eq!(result.verdict, VerifyVerdict::Equal, "{result:?}");
    assert_eq!((result.v3_exit_code, result.v4_exit_code), (1, 1));
    // One finding for each of unused_files, unused_exports, unused_types and
    // stale_suppressions.
    assert_eq!(result.matched, 4);
}

#[test]
fn one_v3_function_row_equals_one_v4_finding_for_each_limit() {
    let mut case = Case::load("health_default");
    case.v4["exit"] = case.v3["exit"].clone();
    let result = case.compare();
    assert_eq!(result.verdict, VerifyVerdict::Equal, "{result:?}");
    assert_eq!(result.matched, 3);
}

#[test]
fn every_v3_default_rule_has_a_v4_rule() {
    let v3: Value = serde_json::from_str(include_str!("v3-defaults.json")).unwrap();
    for name in v3.as_object().unwrap().keys() {
        let code = support::replacement_rule_code(name).unwrap_or(name);
        assert!(
            support::is_v4_rule_name(code) || support::group_member_codes(code).next().is_some(),
            "{name} -> {code}"
        );
    }
}

#[test]
fn a_moved_finding_is_equal() {
    let mut case = Case::load("dead_code_no_cycle");
    let findings = rows(&mut case.v4["report"], "/findings");
    findings.reverse();
    for finding in findings {
        for part in ["location", "details"] {
            finding[part]["line"] = json!(90);
            finding[part]["col"] = json!(7);
            let path = finding[part]["path"].as_str().unwrap().to_owned();
            finding[part]["path"] = json!(format!("/work/app/{path}"));
        }
    }
    assert_eq!(case.compare().verdict, VerifyVerdict::Equal);
}

#[test]
fn documented_changes_explain_differences() {
    let result = Case::load("dead_code").compare();
    assert_eq!(result.verdict, VerifyVerdict::Explained, "{result:?}");
    assert_eq!(
        summary(&result.only_v3),
        [(
            "circular-dependency",
            "src/a.ts:src/b.ts",
            Some(verify_changes::ARCHITECTURE_REPORTS)
        )]
    );
    assert!(result.only_v4.is_empty());

    // Each `?.` counts in v4, so the function also exceeds the cyclomatic limit.
    let result = Case::load("health").compare();
    assert_eq!(result.verdict, VerifyVerdict::Explained, "{result:?}");
    assert_eq!(
        summary(&result.only_v4),
        [(
            "high-cyclomatic-complexity",
            "pick",
            Some(verify_changes::COMPLEXITY_VALUES)
        )]
    );

    // V4 leaves the copy in `test/` out of the group.
    let result = Case::load("duplication").compare();
    assert_eq!(result.verdict, VerifyVerdict::Explained, "{result:?}");
    for side in [&result.only_v3, &result.only_v4] {
        assert_eq!(side.len(), 1);
        assert_eq!(
            side[0].explained_by.as_deref(),
            Some(verify_changes::DUPLICATION_FILES)
        );
    }

    let result = Case::load("security").compare();
    assert_eq!(result.verdict, VerifyVerdict::Explained, "{result:?}");
    assert_eq!(
        result.only_v3[0].explained_by.as_deref(),
        Some(verify_changes::V3_DEFAULTS)
    );
    assert_eq!(
        Case::load("security_preserve").compare().verdict,
        VerifyVerdict::Equal
    );
}

#[test]
fn an_unexpected_finding_is_different() {
    let mut case = Case::load("dead_code");
    rows(&mut case.v4["report"], "/findings").retain(|row| row["rule"] != "unused-export");
    let result = case.compare();
    assert_eq!(result.verdict, VerifyVerdict::Different);
    // The explained cycle does not hide the lost finding.
    assert_eq!(
        summary(&result.only_v3),
        [
            (
                "circular-dependency",
                "src/a.ts:src/b.ts",
                Some(verify_changes::ARCHITECTURE_REPORTS)
            ),
            ("unused-export", "unusedOne", None),
        ]
    );

    let mut case = Case::load("dead_code_no_cycle");
    rows(&mut case.v3["report"], "/unused_files").clear();
    let result = case.compare();
    assert_eq!(result.verdict, VerifyVerdict::Different);
    assert_eq!(summary(&result.only_v4), [("unused-file", "", None)]);
}

#[test]
fn client_leak_defaults_explain_only_omissions_with_ordinary_names() {
    let mut case = Case::load("security");
    let rule = "client-server-leak";
    case.v4["report"]["config"]["rules"][rule] = json!({"effective":"warn"});
    let row = &mut case.v3["report"]["security_findings"][0];
    row["kind"] = json!(rule);
    row["category"] = json!(rule);
    row["trace"] = json!([{"role":"secret-source", "secret_reads":[{"name":"process.env.PORT"}]}]);
    assert_eq!(case.compare().verdict, VerifyVerdict::Explained);

    case.v4["args"] = json!(["security", "--only-rules", rule]);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
    case.v4["args"] = json!(["security"]);
    case.v3["report"]["security_findings"][0]["trace"][0]["secret_reads"] =
        json!([{"name":"process.env.PORT"}, {"name":"process.env.API_TOKEN"}]);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn a_change_without_its_evidence_explains_nothing() {
    // The migration lost a complexity limit.
    let mut case = Case::load("health");
    case.v3["report"]["summary"]["max_cyclomatic_threshold"] = json!(40);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);

    // The v4 run used the v3 security scope, or its config disables the rule.
    let mut case = Case::load("security");
    case.v4["args"] = json!(["security", "--candidates"]);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
    let mut case = Case::load("security");
    case.v4["report"]["config"]["rules"]["command-injection"]["effective"] = json!("off");
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);

    // The v4 run read the test files and still lost a group.
    let mut case = Case::load("duplication");
    case.v4["report"]["findings"][0]["details"]["location"] = json!("mixed");
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn a_lost_function_limit_is_different() {
    // Both versions compute the same value, so only the limit can differ.
    let mut case = Case::load("health");
    case.v3["report"]["file_scores"] = case.v4["report"]["file_scores"].clone();
    rows(&mut case.v3["report"], "/findings").clear();
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);

    // The value changed too, but v3 had a limit for this function.
    let mut case = Case::load("health");
    case.v3["report"]["threshold_overrides"] =
        json!([{"path": "src/math.ts", "function": "pick", "dimension": "cyclomatic"}]);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn a_changed_value_without_a_v3_row_is_explained() {
    // The file totals give a v3 value of 12, below the limit of 20.
    let mut case = Case::load("health");
    rows(&mut case.v3["report"], "/findings").clear();
    rows(&mut case.v4["report"], "/findings").retain(|row| row["rule"] != "high-crap-score");
    let result = case.compare();
    assert_eq!(result.verdict, VerifyVerdict::Explained, "{result:?}");
}

#[test]
fn a_lost_clone_group_with_two_source_copies_is_different() {
    let mut case = Case::load("duplication");
    rows(&mut case.v4["report"], "/findings").clear();
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);

    // One source copy and one test copy leave no duplicate.
    rows(&mut case.v3["report"], "/clone_groups/0/instances").remove(0);
    assert_eq!(case.compare().verdict, VerifyVerdict::Explained);
}

#[test]
fn a_v3_selection_that_v4_lost_is_different() {
    for args in [
        json!(["dead-code", "--only-rules", "circular-dependencies"]),
        json!(["dead-code", "--skip-rules=unused-files"]),
        json!(["dead-code", "--circular-deps"]),
    ] {
        let mut case = Case::load("dead_code");
        case.v3["args"] = args.clone();
        assert_eq!(case.compare().verdict, VerifyVerdict::Different, "{args}");
    }

    let deprecated = json!({"rule": "deprecated-export-in-use", "details": {
        "path": "src/a.ts", "export_name": "a",
    }});
    let mut case = Case::load("dead_code");
    rows(&mut case.v4["report"], "/findings").push(deprecated);
    assert_eq!(case.compare().verdict, VerifyVerdict::Explained);
    case.v3["args"] = json!(["dead-code", "--skip-rules", "deprecated-export-in-use"]);
    let result = case.compare();
    assert_eq!(
        summary(&result.only_v4),
        [("deprecated-export-in-use", "a", None)]
    );
}

#[test]
fn only_the_default_low_signal_categories_explain_a_new_finding() {
    for (category, verdict) in [
        ("empty-test-body", VerifyVerdict::Explained),
        ("smoke", VerifyVerdict::Different),
    ] {
        let mut case = Case::load("dead_code");
        rows(&mut case.v4["report"], "/findings").push(json!({
            "rule": "low-signal-test",
            "details": {"path": "src/a.test.ts", "line": 1, "category": category},
        }));
        assert_eq!(case.compare().verdict, verdict, "{category}");
    }
}

#[test]
fn a_combined_selection_explains_only_the_analysis_it_omits() {
    for (selection, change) in [
        ("dead-code,health", Some(verify_changes::ANALYSIS_SELECTION)),
        ("dead-code,architecture", None),
        ("architecture", None),
    ] {
        let mut case = Case::load("combined");
        case.v3["args"] = json!(["--only", selection]);
        let report = case.v4["report"].as_object_mut().unwrap();
        report.remove("architecture").unwrap();
        let result = case.compare();
        let cycle = result
            .only_v3
            .iter()
            .find(|item| item.key.rule == "circular-dependency")
            .unwrap();
        assert_eq!(cycle.explained_by.as_deref(), change, "{selection}");
    }
}

#[test]
fn a_v3_note_explains_one_finding() {
    let mut case = Case::load("duplication");
    let problem = json!({"path": "src/one.ts", "line": 3, "problem": "unclosed"});
    let finding = json!({"rule": "invalid-suppression-marker", "details": problem});
    case.v3["report"]["range_marker_problems"] = json!([problem]);
    rows(&mut case.v4["report"], "/findings").push(finding.clone());
    assert_eq!(case.compare().verdict, VerifyVerdict::Explained);
    rows(&mut case.v4["report"], "/findings").push(finding);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn findings_that_differ_in_one_identity_field_are_different() {
    let test_finding = |category: &str, title: Value| {
        json!({
            "path": "test/a.test.ts", "line": 1,
            "category": category, "title_path": ["suite", title],
        })
    };
    let compare = |before: Value, after: Value| {
        let mut case = Case::load("dead_code_no_cycle");
        case.v3["report"]["low_signal_tests"] = json!([before]);
        rows(&mut case.v4["report"], "/findings")
            .push(json!({"rule": "low-signal-test", "details": after}));
        case.compare().verdict
    };
    let row = test_finding("no-assertion", json!(null));
    assert_eq!(compare(row.clone(), row.clone()), VerifyVerdict::Equal);
    for other in [
        test_finding("tautology", json!(null)),
        test_finding("no-assertion", json!("works")),
    ] {
        assert_eq!(compare(row.clone(), other), VerifyVerdict::Different);
    }

    let diff_risk = |evidence: &str| {
        json!({"findings": [{
            "rule": "dependency-change", "kind": "added",
            "path": "package.json", "line": 4, "evidence": evidence,
        }]})
    };
    let mut case = Case::load("dead_code_no_cycle");
    case.v3["report"]["diff_risk"] = diff_risk("lodash");
    case.v4["report"]["diff_risk"] = diff_risk("lodash");
    assert_eq!(case.compare().verdict, VerifyVerdict::Equal);
    case.v4["report"]["diff_risk"] = diff_risk("zod");
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn a_report_that_omits_findings_is_an_error() {
    let mut case = Case::load("dead_code");
    case.v3["report"]["grouped_by"] = json!("directory");
    assert!(case.try_compare().unwrap_err().contains("--group-by"));

    let mut case = Case::load("health");
    case.v4["report"]["sections"] = json!(["score"]);
    assert_eq!(
        case.try_compare().unwrap_err(),
        "v4 report: the report does not list the complexity findings"
    );

    let mut case = Case::load("duplication");
    case.v3["report"]["clone_groups_omitted"] = json!(2);
    assert!(case.try_compare().unwrap_err().contains("clone group"));

    for option in ["--top", "--top=5"] {
        let mut case = Case::load("health");
        case.v4["args"] = json!(["health", option]);
        assert!(case.try_compare().unwrap_err().contains("--top"));
    }
}

#[test]
fn a_different_exit_code_is_different() {
    // V4 lowers the complexity rules to `warn`, so the gate passes.
    let result = Case::load("health_default").compare();
    assert_eq!(result.verdict, VerifyVerdict::Different);
    assert_eq!((result.v3_exit_code, result.v4_exit_code), (1, 0));
    assert!(result.only_v3.is_empty() && result.only_v4.is_empty());

    let mut case = Case::load("dead_code");
    case.v4["exit"] = json!(0);
    assert_eq!(case.compare().verdict, VerifyVerdict::Different);
}

#[test]
fn repeated_findings_count_each_time() {
    let mut case = Case::load("dead_code_no_cycle");
    let v3 = rows(&mut case.v3["report"], "/unused_exports");
    let row = v3[0].clone();
    v3.extend([row.clone(), row]);
    let result = case.compare();
    assert_eq!(result.verdict, VerifyVerdict::Different);
    assert_eq!(result.matched, 4);
    assert_eq!(result.only_v3.len(), 1);
    assert_eq!(result.only_v3[0].count, 2);
}

#[test]
fn a_combined_report_counts_a_shared_chain_one_time() {
    let mut case = Case::load("combined");
    let chain = json!({
        "finding_id": "dc1:prop-drilling:1",
        "prop": "user",
        "hops": [{"file": "src/a.ts", "component": "A", "line": 1}],
    });
    case.v3["report"]["check"]["prop_drilling_chains"] = json!([chain]);
    case.v3["report"]["health"]["prop_drilling_chains"] = json!([chain]);
    rows(&mut case.v4["report"], "/dead_code/findings")
        .push(json!({"rule": "prop-drilling", "details": chain}));
    let result = case.compare();
    assert!(result.only_v3.is_empty(), "{result:?}");
    // The run without a command exits 0 in v3 and 1 in v4.
    assert_eq!(result.verdict, VerifyVerdict::Different);
}

#[test]
fn a_report_without_a_finding_list_is_an_error() {
    let with_v4 = |report: Value| {
        let mut case = Case::load("dead_code");
        case.v4["report"] = report;
        case.try_compare().unwrap_err()
    };
    let error = with_v4(json!({"error": true, "message": "Unknown rule x", "exit_code": 2}));
    assert_eq!(error, "v4 report: the run failed: Unknown rule x");
    let error = with_v4(json!({"kind": "dead-code", "protocol_version": 1, "summary": {}}));
    assert_eq!(error, "v4 report: the report has no `findings` list");
    let error = with_v4(Case::load("dead_code").v3["report"].clone());
    assert_eq!(error, "v4 report: this is not a v4 report");
    let error = with_v4(Case::load("health").v4["report"].clone());
    assert_eq!(
        error,
        "The reports cover different analyses (v3: dead-code, v4: health)."
    );
}

#[test]
fn paths_are_relative_to_the_root() {
    for (root, path, expected) in [
        ("/work/app", "/work/app/src/a.ts", "src/a.ts"),
        ("/work/app/", "/work/app/src/a.ts", "src/a.ts"),
        ("/work/app", "./src/a.ts", "src/a.ts"),
        ("/work/app", r"src\a.ts", "src/a.ts"),
        (r"C:\work\app", r"C:\work\app\src\a.ts", "src/a.ts"),
        (r"\\?\C:\work\app", r"c:\work\app\src\a.ts", "src/a.ts"),
        (r"\\?\UNC\host\app", r"\\host\app\src\a.ts", "src/a.ts"),
        ("/work/app", "/work/app2/src/a.ts", "/work/app2/src/a.ts"),
        ("", "src/a.ts", "src/a.ts"),
    ] {
        assert_eq!(root_relative(Path::new(root), path), expected, "{path}");
    }
}

#[test]
fn only_a_3_59_release_is_a_v3_version() {
    for (output, version) in [
        ("3.59.0", "3.59.0"),
        ("3.59.1", "3.59.1"),
        ("fallow 3.59.1\n", "3.59.1"),
        ("fallow 3.59.1\nverified: ed25519 signature\n", "3.59.1"),
    ] {
        assert_eq!(check_v3_version(output), Ok(version));
    }
    for output in [
        "3.40.0",
        "3.58.9",
        "4.0.0",
        "3.59",
        "3.59.",
        "3.59.x",
        "3.59.01",
        "3.59.0-rc.1",
        "3.590.0",
        "13.59.0",
        "",
        "garbage",
    ] {
        assert!(check_v3_version(output).is_err(), "{output}");
    }
}

#[test]
fn explanations_name_headings_of_the_compatibility_document() {
    let path =
        super::parity_cases::migration_dir().join("../../../../../docs/backwards-compatibility.md");
    let document = std::fs::read_to_string(path).unwrap();
    let anchors: Vec<String> = document
        .lines()
        .filter(|line| line.starts_with('#'))
        .map(|line| {
            line.trim_start_matches('#')
                .trim()
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                .map(|c| if c == ' ' { '-' } else { c })
                .collect()
        })
        .collect();
    for change in verify_changes::ALL {
        assert!(anchors.iter().any(|anchor| anchor == change), "{change}");
    }
}
