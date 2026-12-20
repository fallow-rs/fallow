#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! Type-aware stale suppression detection (issue #6158).

use std::path::Path;

use crate::common::{
    parse_analysis, run_fallow_raw_with_env, run_fallow_raw_with_type_aware_sidecar,
};

fn write_repro_project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    let files = [
        (
            "package.json",
            r#"{"name":"repro","private":true,"type":"module"}"#,
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler","strict":true,"allowImportingTsExtensions":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/entry.ts","src/tool.ts"],"typeAware":{"enabled":true},"rules":{"stale-suppression":"error","unused-class-member":"error"}}"#,
        ),
        (
            "src/box.ts",
            "export class Box {\n\
               live(): number { return 1; }\n\
               // fallow-ignore-next-line unused-class-member -- obsolete once type-aware runs\n\
               suppressedDev(): number { return 2; }\n\
               unsuppressedDev(): number { return 3; }\n\
             }\n",
        ),
        (
            "src/registry.ts",
            "import { Box } from './box.ts';\n\
             const map = new Map<string, unknown>();\n\
             export function init(): void {\n\
               const b = new Box();\n\
               b.live();\n\
               map.set('box', b);\n\
             }\n\
             export function get<T>(k: string): T { return map.get(k) as T; }\n",
        ),
        (
            "src/entry.ts",
            "import { init } from './registry.ts';\ninit();\n",
        ),
        (
            "src/tool.ts",
            "import type { Box } from './box.ts';\n\
             import { get } from './registry.ts';\n\
             const b = get<Box>('box');\n\
             console.log(b.suppressedDev(), b.unsuppressedDev());\n",
        ),
    ];
    for (name, content) in files {
        std::fs::write(root.join(name), content).expect("write fixture file");
    }
}

fn run_repro_json(root: &Path, subcommand: &str, extra: &[&str]) -> serde_json::Value {
    let root_arg = root.to_string_lossy();
    let mut args: Vec<_> = subcommand.split_ascii_whitespace().collect();
    args.extend(["--root", &root_arg]);
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--format", "json", "--quiet", "--no-cache"]);
    let out = run_fallow_raw_with_type_aware_sidecar(&args);
    if subcommand == "project suppressions" {
        assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    }
    parse_analysis(&out)
}

#[test]
fn type_aware_dead_code_reports_obsolete_class_member_suppression() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);

    // Control: without --type-aware, unsuppressedDev is flagged syntactically
    // and the suppression on suppressedDev is consumed (not stale).
    let syntactic = run_repro_json(root, "dead-code", &["--no-type-aware"]);
    assert_eq!(
        syntactic["unused_class_members"].as_array().unwrap().len(),
        1,
        "syntactic control must flag unsuppressedDev: {syntactic}"
    );
    assert!(
        syntactic["stale_suppressions"]
            .as_array()
            .unwrap()
            .is_empty(),
        "syntactic control must keep suppressedDev comment active: {syntactic}"
    );

    // With --type-aware: unsuppressedDev is confirmed used (0 unused_class_members),
    // suppressedDev's suppression is reported as a non-auto-fixable type-aware
    // stale suppression, and suppressed candidates stay out of D4 accounting.
    let refined = run_repro_json(root, "dead-code", &["--type-aware"]);
    assert!(
        refined["unused_class_members"]
            .as_array()
            .unwrap()
            .is_empty(),
        "type-aware must prove unsuppressedDev live: {refined}"
    );
    let stale = refined["stale_suppressions"].as_array().unwrap();
    assert_eq!(
        stale.len(),
        1,
        "type-aware dead-code must flag suppressedDev comment as stale: {refined}"
    );
    assert_eq!(stale[0]["path"], "src/box.ts");
    assert_eq!(stale[0]["line"], 3);
    assert_eq!(stale[0]["evidence"], "type-aware");
    assert_eq!(stale[0]["actions"][0]["auto_fixable"], false);
    assert_eq!(refined["_meta"]["type_aware"]["candidate_count"], 1);
    assert_eq!(refined["_meta"]["type_aware"]["confirmed_used_count"], 1);
    assert_eq!(
        refined["_meta"]["type_aware"]["projects"][0]["candidate_count"],
        1
    );
    assert_eq!(
        refined["_meta"]["type_aware"]["projects"][0]["status"],
        "complete"
    );
    assert_eq!(
        refined["_meta"]["type_aware"]["identity"]["completeness"],
        "complete"
    );

    // The stale-suppression check refines suppressed candidates even when
    // it runs alone. A class-member check omits suppression findings.
    let filtered_stale = run_repro_json(
        root,
        "dead-code",
        &["--type-aware", "--only-rules", "stale-suppression"],
    );
    assert_eq!(
        filtered_stale["stale_suppressions"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "{filtered_stale}"
    );
    let filtered_members = run_repro_json(
        root,
        "dead-code",
        &["--type-aware", "--only-rules", "unused-class-member"],
    );
    assert!(
        filtered_members["stale_suppressions"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{filtered_members}"
    );
}

#[test]
fn suppressions_command_honors_type_aware_config_and_flags() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);

    let inv_json = run_repro_json(root, "project suppressions", &[]);
    assert_eq!(
        inv_json["summary"]["stale"], 1,
        "fallow project suppressions must honor typeAware.enabled: {inv_json}"
    );
    assert!(
        inv_json["summary"].get("stale_unchecked_kinds").is_none(),
        "healthy type-aware run must omit empty stale_unchecked_kinds: {inv_json}"
    );

    let inv_no_ta_json = run_repro_json(root, "project suppressions", &["--no-type-aware"]);
    assert_eq!(
        inv_no_ta_json["summary"]["stale"], 0,
        "fallow project suppressions --no-type-aware must keep syntactic result: {inv_no_ta_json}"
    );
}

#[test]
fn file_level_suppression_stays_active_when_one_member_is_still_dead() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);
    std::fs::write(
        root.join("src/box.ts"),
        "// fallow-ignore-file unused-class-member -- keep dev helpers\n\
         export class Box {\n\
           live(): number { return 1; }\n\
           suppressedDev(): number { return 2; }\n\
           unsuppressedDev(): number { return 3; }\n\
           genuinelyDead(): number { return 4; }\n\
         }\n",
    )
    .expect("write box.ts");
    let root_arg = root.to_string_lossy();

    let refined = run_fallow_raw_with_type_aware_sidecar(&[
        "dead-code",
        "--root",
        &root_arg,
        "--type-aware",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    let refined_json = crate::common::parse_analysis(&refined);
    assert!(
        refined_json["stale_suppressions"]
            .as_array()
            .unwrap()
            .is_empty(),
        "file-level suppression covering a still-dead member must not be flagged stale: {refined_json}"
    );
}

#[test]
fn suppressions_reports_stale_unchecked_kinds_when_type_aware_degrades() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);
    let root_arg = root.to_string_lossy();
    let missing_bin = root.join("missing-fallow-type-aware");
    let missing_arg = missing_bin.to_string_lossy();

    let output = run_fallow_raw_with_env(
        &[
            "project",
            "suppressions",
            "--root",
            &root_arg,
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
        &[("FALLOW_TYPE_AWARE_BIN", &missing_arg)],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    assert_eq!(json["summary"]["stale"], 0, "{json}");
    assert_eq!(
        json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["unused-class-member"]),
        "degraded type-aware suppressions must report unchecked kinds: {json}"
    );
}

#[test]
fn file_level_suppression_stays_active_when_sibling_member_is_test_only() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["src/entry.ts","src/tool.ts","src/box.test.ts"],"typeAware":{"enabled":true},"rules":{"stale-suppression":"error","unused-class-member":"error"}}"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("src/box.ts"),
        "// fallow-ignore-file unused-class-member -- testOnlyHelper is needed in production mode\n\
         export class Box {\n\
           live(): number { return 1; }\n\
           suppressedDev(): number { return 2; }\n\
           unsuppressedDev(): number { return 3; }\n\
           testOnlyHelper(): number { return 4; }\n\
         }\n",
    )
    .expect("write box.ts");
    std::fs::write(
        root.join("src/box.test.ts"),
        "import { Box } from './box.ts';\nnew Box().testOnlyHelper();\n",
    )
    .expect("write box.test.ts");

    let refined = run_repro_json(root, "dead-code", &["--type-aware"]);
    assert!(
        refined["stale_suppressions"].as_array().unwrap().is_empty(),
        "file-level suppression protecting a production-only sibling must stay active: {refined}"
    );
}

fn run_suppressions_require(
    root: &Path,
    require: &str,
    format: &str,
) -> crate::common::CommandOutput {
    let root_arg = root.to_string_lossy();
    run_fallow_raw_with_type_aware_sidecar(&[
        "project",
        "suppressions",
        "--root",
        &root_arg,
        "--type-aware",
        "--type-aware-require",
        require,
        "--format",
        format,
        "--quiet",
        "--no-cache",
    ])
}

#[test]
fn suppressions_require_complete_exits_two_when_suppressed_query_is_unresolved() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_repro_project(root);
    // Exclude src/box.ts from tsconfig so the sidecar returns a valid response
    // whose suppressed-candidate query is unresolved (`no-project`).
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler","strict":true,"allowImportingTsExtensions":true,"noEmit":true},"include":["src/entry.ts"]}"#,
    )
    .expect("write tsconfig");
    std::fs::write(root.join("src/entry.ts"), "export const entryOk = 1;\n")
        .expect("write entry.ts");
    std::fs::write(
        root.join("src/tool.ts"),
        "import { Box } from './box.ts';\nnew Box().live();\n",
    )
    .expect("write tool.ts");

    // Positive control: best-effort exits 0 and reports the unchecked kind.
    let best_effort = run_suppressions_require(root, "best-effort", "json");
    assert_eq!(best_effort.code, 0, "stderr: {}", best_effort.stderr);
    let best_effort_json = parse_analysis(&best_effort);
    assert_eq!(
        best_effort_json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["unused-class-member"]),
        "best-effort must report unresolved suppressed kind: {best_effort_json}"
    );

    // Under --type-aware-require complete, JSON format emits a structured error and exits 2.
    let complete_json_out = run_suppressions_require(root, "complete", "json");
    assert_eq!(
        complete_json_out.code, 2,
        "complete mode must exit 2 when suppressed queries stay unchecked; stdout: {}, stderr: {}",
        complete_json_out.stdout, complete_json_out.stderr
    );
    let complete_json = parse_analysis(&complete_json_out);
    assert_eq!(complete_json["error"], true, "{complete_json}");
    assert_eq!(complete_json["exit_code"], 2, "{complete_json}");
    assert!(
        complete_json["message"]
            .as_str()
            .is_some_and(|m| m.contains("unused-class-member")),
        "JSON error message must name unchecked kind: {complete_json}"
    );

    // Under --type-aware-require complete, human format writes the error to stderr and exits 2.
    let complete_human_out = run_suppressions_require(root, "complete", "human");
    assert_eq!(
        complete_human_out.code, 2,
        "human complete mode must exit 2; stdout: {}, stderr: {}",
        complete_human_out.stdout, complete_human_out.stderr
    );
    assert!(
        complete_human_out.stderr.contains("unused-class-member"),
        "human stderr must name unchecked kind: {}",
        complete_human_out.stderr
    );
    assert!(
        complete_human_out.stdout.is_empty(),
        "human completeness failure must not emit inventory on stdout: {}",
        complete_human_out.stdout
    );

    // Non-core unchecked kinds (like code-duplication) must not trip
    // --type-aware-require complete once all type-aware groups verify cleanly.
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"bundler","strict":true,"allowImportingTsExtensions":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
    )
    .expect("restore tsconfig");
    std::fs::write(
        root.join("src/entry.ts"),
        "// fallow-ignore-next-line code-duplication -- intentional template\nexport const entryOk = 1;\n",
    )
    .expect("add non-core marker");
    let non_core_complete = run_suppressions_require(root, "complete", "json");
    assert_eq!(
        non_core_complete.code, 0,
        "non-core unchecked markers must not fail --type-aware-require complete; stdout: {}, stderr: {}",
        non_core_complete.stdout, non_core_complete.stderr
    );
    let non_core_json = parse_analysis(&non_core_complete);
    assert_eq!(
        non_core_json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["code-duplication"]),
        "non-core kind must still appear in stale_unchecked_kinds: {non_core_json}"
    );
}
