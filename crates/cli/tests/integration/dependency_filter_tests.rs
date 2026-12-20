//! Dependency selectors affect the gate and the public JSON report.

use crate::common::{parse_json, run_fallow_in_root};
use serde_json::json;

#[test]
fn dependency_selectors_split_the_v3_selection() {
    let project = crate::common::copy_fixture("test-only-prod-dep");
    let root = project.path();
    let manifest = root.join("package.json");
    let mut pkg: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    pkg["dependencies"]["unused-prod"] = json!("1");
    pkg["devDependencies"] = json!({"unused-dev":"1", "left-pad":"1"});
    pkg["optionalDependencies"] = json!({"unused-optional":"1"});
    std::fs::write(manifest, pkg.to_string()).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import 'left-pad';\nimport 'lodash';\n",
    )
    .unwrap();
    let run = |flags: &[&str]| {
        let args = [flags, &["--format", "json", "--quiet"]].concat();
        parse_json(&run_fallow_in_root("dead-code", root, &args))
    };
    let unused = run(&["--only-rules=unused-deps"]);
    assert_eq!(
        unused["summary"]["by_rule"],
        json!({
            "unused-dependency": 1, "unused-dev-dependency": 1, "unused-optional-dependency": 1
        })
    );
    assert_eq!(unused["misplaced_dependencies_hidden"], 2);
    assert_eq!(unused["total_findings"], 3);
    let misplaced = run(&["--only-rules=misplaced-deps"]);
    assert_eq!(
        misplaced["summary"]["by_rule"],
        json!({
            "test-only-dependency": 1, "dev-dependency-in-production": 1
        })
    );
    let both = run(&["--only-rules=unused-deps", "--only-rules=misplaced-deps"]);
    assert_eq!(both["total_findings"], 5);
    for report in [&unused, &misplaced] {
        for row in report["findings"].as_array().unwrap() {
            assert!(both["findings"].as_array().unwrap().contains(row));
        }
    }
    assert!(both.get("misplaced_dependencies_hidden").is_none());
    assert!(misplaced.get("misplaced_dependencies_hidden").is_none());
}

#[test]
fn unused_deps_counts_only_enabled_placement_findings_before_baselines() {
    let project = crate::common::copy_fixture("type-only-deps");
    let root = project.path();
    let run = |flags: &[&str]| {
        let args = [
            flags,
            &[
                "--production",
                "--only-rules=unused-deps",
                "--format",
                "json",
                "--quiet",
                "--fail-on-findings",
            ],
        ]
        .concat();
        run_fallow_in_root("dead-code", root, &args)
    };
    let hidden = run(&["--lean"]);
    assert_eq!(hidden.code, 0, "{}", hidden.stdout);
    assert_eq!(parse_json(&hidden)["misplaced_dependencies_hidden"], 1);
    assert!(
        hidden
            .stderr
            .contains("--only-rules unused-deps,misplaced-deps")
    );
    assert_eq!(run(&["--only-rules=misplaced-deps"]).code, 1);
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"type-only-dependency":"off"}}"#,
    )
    .unwrap();
    let disabled = run(&["--group-by", "directory"]);
    assert_eq!(parse_json(&disabled)["misplaced_dependencies_hidden"], 0);
}
