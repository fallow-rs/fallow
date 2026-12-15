//! The syntactic pass names a member of a default-exported class after the
//! export (`default.update`). The type-aware pass must still resolve that
//! member to its exact class declaration (issue #4792).

#![expect(clippy::expect_used, reason = "tests use expect for fixture setup")]

use crate::common::{copy_fixture, run_fallow_raw_with_type_aware_sidecar};

const RENDERER_FILES: [&str; 3] = [
    "src/anonymous-renderer.ts",
    "src/assigned-renderer.ts",
    "src/declared-renderer.ts",
];

#[test]
fn type_aware_resolves_members_of_default_exported_classes() {
    let root = copy_fixture("type-aware-default-export-class-members");
    let root_arg = root.path().to_string_lossy();
    let run = || {
        run_fallow_raw_with_type_aware_sidecar(&[
            "dead-code",
            "--root",
            &root_arg,
            "--type-aware",
            "--only-rules=unused-class-member",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ])
    };
    let output = run();
    assert_eq!(
        output.code, 1,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let json = crate::common::parse_analysis(&output);
    let type_aware = &json["_meta"]["type_aware"];
    assert_eq!(type_aware["executed"], true, "{type_aware}");
    assert_eq!(
        type_aware["abstention_reasons"]["unknown_symbol"], 0,
        "{type_aware}"
    );

    let members: Vec<(String, String, String)> = json["unused_class_members"]
        .as_array()
        .expect("unused class members")
        .iter()
        .map(|member| {
            assert_eq!(member["effective_severity"], "error", "{member}");
            (
                member["path"]
                    .as_str()
                    .expect("member path")
                    .replace('\\', "/"),
                member["parent_name"].as_str().expect("parent").to_owned(),
                member["member_name"].as_str().expect("member").to_owned(),
            )
        })
        .collect();
    let mut expected: Vec<(String, String, String)> = RENDERER_FILES
        .iter()
        .map(|path| {
            (
                (*path).to_owned(),
                "default".to_owned(),
                "neverCalled".to_owned(),
            )
        })
        .collect();
    let mut actual = members;
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected, "{type_aware}");

    let decisions = type_aware["candidate_decisions"]
        .as_array()
        .expect("candidate decisions");
    for decision in decisions {
        let expected_decision = if decision["subject"]["exported_name"] == "update" {
            "confirmed-used"
        } else {
            "confirmed-no-static-references"
        };
        assert_eq!(decision["decision"], expected_decision, "{decision}");
        assert_eq!(decision["subject"]["owner"], "default", "{decision}");
    }

    for rules in [
        r#"{"rules":{"unused-class-member":"warn"}}"#,
        r#"{"overrides":[{"files":["src/**"],"rules":{"unused-class-member":"warn"}}]}"#,
    ] {
        std::fs::write(root.path().join(".fallowrc.json"), rules).expect("write class member rule");
        let output = run();
        assert_eq!(output.code, 0, "{}", output.stdout);
        let report = crate::common::parse_analysis(&output);
        let findings = report["unused_class_members"].as_array().expect("members");
        assert_eq!(findings.len(), RENDERER_FILES.len());
        for finding in findings {
            assert_eq!(finding["effective_severity"], "warn", "{finding}");
        }
    }
}
