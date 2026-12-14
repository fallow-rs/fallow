//! CRAP scores of the functions that a coverage map does not match: the
//! `--crap-coverage measured` and `--fail-on-unmatched-coverage` settings
//! (#6346), and the static estimate that such a function keeps.

use std::fmt::Write as _;
use std::path::Path;

use crate::common::{copy_fixture_tree, fixture_path, parse_analysis, run_fallow_in_root};

/// A file with one function that the coverage map matches and one branchy
/// function that the map does not match.
fn project_with_partial_map() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"repro","private":true,"type":"module"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["src/entry.js"],"rules":{"complexity-crap":"error"}}"#,
    )
    .expect("write config");
    std::fs::create_dir(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/entry.js"),
        "import { covered, branchy } from \"./lib.js\";\nconsole.log(covered(1), branchy(1));\n",
    )
    .expect("write entry");
    let mut lib = String::from("export function covered(x) {\n  return x + 1;\n}\n");
    lib.push_str("export function branchy(x) {\n  let s = 0;\n");
    for i in 0..10 {
        writeln!(lib, "  if (x === {i}) s += {i};").expect("write to string");
    }
    lib.push_str("  return s;\n}\n");
    std::fs::write(root.join("src/lib.js"), lib).expect("write lib");

    let lib_path = dunce::canonicalize(root.join("src/lib.js")).expect("canonical lib");
    let key = lib_path.to_string_lossy().into_owned();
    let map = serde_json::json!({
        key.clone(): {
            "path": key,
            "statementMap": {"0": {"start": {"line": 2, "column": 2}, "end": {"line": 2, "column": 15}}},
            "fnMap": {"0": {
                "name": "covered",
                "decl": {"start": {"line": 1, "column": 16}, "end": {"line": 1, "column": 23}},
                "loc": {"start": {"line": 1, "column": 27}, "end": {"line": 3, "column": 1}},
                "line": 1
            }},
            "branchMap": {},
            "s": {"0": 1},
            "f": {"0": 1},
            "b": {}
        }
    });
    std::fs::write(root.join("coverage-final.json"), map.to_string()).expect("write map");
    dir
}

fn health(root: &Path, extra: &[&str]) -> (serde_json::Value, i32) {
    let mut args = vec![
        "--complexity",
        "--max-crap",
        "30",
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root("health", root, &args);
    let code = output.code;
    (parse_analysis(&output), code)
}

fn has_crap_finding(json: &serde_json::Value, name: &str) -> bool {
    json["findings"].as_array().is_some_and(|findings| {
        findings
            .iter()
            .any(|finding| finding["name"] == name && !finding["crap"].is_null())
    })
}

#[test]
fn measured_crap_coverage_skips_and_the_gate_fails_on_unmatched_functions() {
    let dir = project_with_partial_map();
    let root = dir.path();
    let with_map = ["--coverage", "coverage-final.json"];

    // The default keeps the estimated CRAP finding and reports no list.
    let (json, code) = health(root, &with_map);
    assert_eq!(code, 1);
    assert!(has_crap_finding(&json, "branchy"));
    assert!(json.get("crap_unmatched").is_none());

    // `measured` drops the finding and lists the function instead.
    let (json, code) = health(
        root,
        &[&with_map[..], &["--crap-coverage", "measured"]].concat(),
    );
    assert_eq!(code, 0, "{json}");
    assert!(!has_crap_finding(&json, "branchy"));
    assert_eq!(json["summary"]["crap_coverage"], "measured");
    let unmatched = json["crap_unmatched"].as_array().expect("crap_unmatched");
    assert_eq!(unmatched.len(), 1);
    assert_eq!(unmatched[0]["name"], "branchy");
    assert_eq!(unmatched[0]["reason"], "function_not_in_map");
    assert_eq!(unmatched[0]["estimated_crap"], 132.0);

    // The gate counts the unmatched function.
    let (json, code) = health(
        root,
        &[
            &with_map[..],
            &[
                "--crap-coverage",
                "measured",
                "--fail-on-unmatched-coverage",
            ],
        ]
        .concat(),
    );
    assert_eq!(code, 1);
    let gate = &json["gate_outcomes"]["health-unmatched-coverage"];
    assert_eq!(gate["status"], "fail");
    assert_eq!(gate["observed"], 1.0);

    // A diff that touches only another file leaves the function out of the
    // list and the gate, the same as the complexity findings.
    std::fs::write(
        root.join("entry.diff"),
        "diff --git a/src/entry.js b/src/entry.js\n--- a/src/entry.js\n+++ b/src/entry.js\n@@ -2,0 +3,1 @@\n+// note\n",
    )
    .expect("write diff");
    let (json, code) = health(
        root,
        &[
            &with_map[..],
            &["--fail-on-unmatched-coverage", "--diff-file", "entry.diff"],
        ]
        .concat(),
    );
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["crap_unmatched"], serde_json::json!([]));
    assert_eq!(
        json["gate_outcomes"]["health-unmatched-coverage"]["status"],
        "pass"
    );

    // Without a coverage map, the gate fails and compares no number.
    let (json, code) = health(root, &["--fail-on-unmatched-coverage"]);
    assert_eq!(code, 1);
    let gate = &json["gate_outcomes"]["health-unmatched-coverage"];
    assert_eq!(gate["status"], "fail");
    assert!(gate.get("observed").is_none());
}

/// The CRAP score and coverage tier of each finding, keyed by path and name.
fn crap_by_function(json: &serde_json::Value) -> Vec<(String, String, serde_json::Value)> {
    let mut rows: Vec<_> = json["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .map(|finding| {
            (
                finding["path"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\\', "/"),
                finding["name"].as_str().unwrap_or_default().to_owned(),
                serde_json::json!([finding["crap"], finding["coverage_tier"]]),
            )
        })
        .collect();
    rows.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
    rows
}

#[test]
fn a_map_that_matches_no_function_keeps_every_static_estimate() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    copy_fixture_tree(&fixture_path("type-only-test-reach"), root);
    // A map with one record for a file outside the project, the shape of a
    // map from another checkout that the analyzed files do not join.
    std::fs::write(
        root.join("stale-coverage.json"),
        serde_json::json!({
            "/elsewhere/gone.js": {
                "path": "/elsewhere/gone.js",
                "statementMap": {"0": {"start": {"line": 1, "column": 0}, "end": {"line": 1, "column": 5}}},
                "fnMap": {},
                "branchMap": {},
                "s": {"0": 1},
                "f": {},
                "b": {}
            }
        })
        .to_string(),
    )
    .expect("write map");

    let run = |extra: &[&str]| {
        let mut args = vec![
            "--max-crap",
            "1",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ];
        args.extend_from_slice(extra);
        parse_analysis(&run_fallow_in_root("health", root, &args))
    };
    let without_map = run(&[]);
    let with_map = run(&["--coverage", "stale-coverage.json"]);

    // The fixture has a test-imported export (`called`, high tier), code in a
    // tested file and untested code, so each estimate tier is compared.
    let expected = crap_by_function(&without_map);
    assert!(
        expected.iter().any(|(_, _, row)| row[1] == "high"),
        "the fixture must hold a test-imported export: {expected:#?}"
    );
    assert_eq!(crap_by_function(&with_map), expected);
}
