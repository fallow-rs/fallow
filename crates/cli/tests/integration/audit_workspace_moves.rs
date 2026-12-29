//! Workspace filters must preserve the evidence that distinguishes a copy from a move.
#![allow(clippy::unwrap_used, reason = "fixture setup")]

use crate::common::{
    commit_all, git, parse_analysis, run_fallow_raw_in_dir, run_fallow_raw_with_type_aware_sidecar,
};
use std::fs;

const USED_LIB: &str = "export const used = 2;\n";
const SHARED_LIB: &str =
    "export const used = 2;\nexport const shared = 1;\nexport type SharedType = string;\n";

fn setup_workspace_fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unused-export":"error","unused-type":"error"}}"#,
    )
    .unwrap();
    for name in ["a", "b"] {
        let pkg = dir.join("packages").join(name);
        fs::create_dir_all(pkg.join("src")).unwrap();
        fs::write(
            pkg.join("package.json"),
            format!(r#"{{"name":"@org/{name}","main":"src/index.ts","private":true}}"#),
        )
        .unwrap();
        fs::write(
            pkg.join("src/index.ts"),
            "import { used } from './lib'; console.log(used);\n",
        )
        .unwrap();
    }
    fs::write(dir.join("packages/a/src/lib.ts"), USED_LIB).unwrap();
    fs::write(dir.join("packages/b/src/lib.ts"), SHARED_LIB).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

#[test]
fn workspace_audit_inherits_a_move_but_gates_a_copy() {
    let tmp = setup_workspace_fixture();
    let dir = tmp.path();
    let a = dir.join("packages/a/src/lib.ts");
    let b = dir.join("packages/b/src/lib.ts");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(&a, SHARED_LIB).unwrap();
    fs::write(&b, USED_LIB).unwrap();
    commit_all(dir, "move shared");
    let run = || {
        run_fallow_raw_in_dir(
            dir,
            &[
                "audit",
                "--workspace",
                "@org/a",
                "--base",
                "main",
                "--format",
                "json",
                "--quiet",
            ],
        )
    };
    for _ in 0..2 {
        let output = run();
        let json = parse_analysis(&output);
        assert_eq!(output.code, 0, "{json}");
        for kind in ["unused_exports", "unused_types"] {
            let findings = json["dead_code"][kind].as_array().unwrap();
            assert_eq!(findings.len(), 1, "{json}");
            assert_eq!(findings[0]["introduced"], false, "{json}");
        }
    }
    fs::write(&b, format!("{SHARED_LIB}console.log(used);\n")).unwrap();
    commit_all(dir, "keep shared in the changed source file");
    let output = run();
    let json = parse_analysis(&output);
    assert_eq!(output.code, 1, "{json}");
    for kind in ["unused_exports", "unused_types"] {
        let findings = json["dead_code"][kind].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{json}");
        assert_eq!(findings[0]["introduced"], true, "{json}");
    }
}

#[test]
fn workspace_audit_gates_copy_of_baselined_export_and_keeps_baseline_scoped() {
    let tmp = setup_workspace_fixture();
    let dir = tmp.path();
    let baseline = dir.join("baseline.json");
    let saved = run_fallow_raw_in_dir(
        dir,
        &[
            "dead-code",
            "--save-baseline",
            baseline.to_str().unwrap(),
            "--quiet",
        ],
    );
    assert!(
        baseline.is_file(),
        "baseline file must be saved (exit {}): {}",
        saved.code,
        saved.stderr
    );

    let a = dir.join("packages/a/src/lib.ts");
    let b = dir.join("packages/b/src/lib.ts");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(&a, SHARED_LIB).unwrap();
    fs::write(&b, format!("{SHARED_LIB}console.log(used);\n")).unwrap();
    commit_all(dir, "copy baselined declarations into package a");

    let run = || {
        run_fallow_raw_in_dir(
            dir,
            &[
                "audit",
                "--workspace",
                "@org/a",
                "--base",
                "main",
                "--dead-code-baseline",
                baseline.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
        )
    };

    let copy = run();
    let copy_json = parse_analysis(&copy);
    assert_eq!(copy.code, 1, "{copy_json}");
    assert_eq!(
        copy_json["dead_code"]["baseline_staleness"]["matched_entries"], 0,
        "{copy_json}"
    );
    for kind in ["unused_exports", "unused_types"] {
        let findings = copy_json["dead_code"][kind].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{copy_json}");
        assert_eq!(findings[0]["introduced"], true, "{copy_json}");
    }

    fs::write(&b, USED_LIB).unwrap();
    commit_all(dir, "remove originals from package b to complete the move");
    let moved = run();
    let moved_json = parse_analysis(&moved);
    assert_eq!(moved.code, 0, "{moved_json}");
    assert_eq!(
        moved_json["dead_code"]["baseline_staleness"]["matched_entries"], 0,
        "{moved_json}"
    );
    for kind in ["unused_exports", "unused_types"] {
        let findings = moved_json["dead_code"][kind].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{moved_json}");
        assert_eq!(findings[0]["introduced"], false, "{moved_json}");
    }
}

#[test]
fn workspace_audit_type_aware_complete_ignores_outside_workspace_without_tsconfig() {
    let tmp = setup_workspace_fixture();
    let dir = tmp.path();
    fs::write(
        dir.join("packages/a/tsconfig.json"),
        r#"{"compilerOptions":{"strict":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/a/src/lib.ts"),
        format!("{USED_LIB}export const existingInA = 1;\n"),
    )
    .unwrap();
    commit_all(dir, "add tsconfig and candidate export to workspace a only");

    git(dir, &["checkout", "-b", "feature"]);
    fs::write(
        dir.join("packages/a/src/lib.ts"),
        format!("{USED_LIB}export const existingInA = 1;\n// touch\n"),
    )
    .unwrap();
    commit_all(dir, "touch workspace a");

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--workspace",
        "@org/a",
        "--base",
        "main",
        "--type-aware",
        "--type-aware-require",
        "complete",
        "--format",
        "json",
        "--quiet",
    ]);
    let json = parse_analysis(&output);
    assert_eq!(
        output.code, 0,
        "outside workspace without tsconfig must not break completeness: {json}\nstderr: {}",
        output.stderr
    );
    assert_eq!(json["_meta"]["type_aware"]["executed"], true, "{json}");
    assert_eq!(
        json["_meta"]["type_aware"]["identity"]["completeness"], "complete",
        "{json}"
    );
}

#[test]
fn workspace_audit_with_diff_file_gates_copy_and_inherits_move() {
    let tmp = setup_workspace_fixture();
    let dir = tmp.path();
    let a = dir.join("packages/a/src/lib.ts");
    let b = dir.join("packages/b/src/lib.ts");
    let diff_path = dir.join("pr.diff");

    git(dir, &["checkout", "-b", "feature"]);
    fs::write(&a, SHARED_LIB).unwrap();
    fs::write(&b, format!("{SHARED_LIB}console.log(used);\n")).unwrap();
    commit_all(dir, "copy declarations into package a");

    let diff = std::process::Command::new("git")
        .args(["diff", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(diff.status.success());
    fs::write(&diff_path, &diff.stdout).unwrap();

    let run = || {
        run_fallow_raw_in_dir(
            dir,
            &[
                "audit",
                "--workspace",
                "@org/a",
                "--base",
                "main",
                "--diff-file",
                diff_path.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
        )
    };

    let copy = run();
    let copy_json = parse_analysis(&copy);
    assert_eq!(copy.code, 1, "{copy_json}");
    for kind in ["unused_exports", "unused_types"] {
        let findings = copy_json["dead_code"][kind].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{copy_json}");
        assert_eq!(findings[0]["introduced"], true, "{copy_json}");
    }

    fs::write(&b, USED_LIB).unwrap();
    commit_all(dir, "remove originals from package b");
    let diff = std::process::Command::new("git")
        .args(["diff", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(diff.status.success());
    fs::write(&diff_path, &diff.stdout).unwrap();

    let moved = run();
    let moved_json = parse_analysis(&moved);
    assert_eq!(moved.code, 0, "{moved_json}");
    for kind in ["unused_exports", "unused_types"] {
        let findings = moved_json["dead_code"][kind].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{moved_json}");
        assert_eq!(findings[0]["introduced"], false, "{moved_json}");
    }
}

#[test]
fn workspace_audit_type_aware_gates_newly_dead_class_members_moved_across_workspaces() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unused-class-member":"error"}}"#,
    )
    .unwrap();
    for name in ["a", "b"] {
        let pkg = dir.join("packages").join(name);
        fs::create_dir_all(pkg.join("src")).unwrap();
        fs::write(
            pkg.join("package.json"),
            format!(r#"{{"name":"@org/{name}","main":"src/index.ts","private":true}}"#),
        )
        .unwrap();
        fs::write(
            pkg.join("tsconfig.json"),
            r#"{"compilerOptions":{"strict":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
        )
        .unwrap();
    }
    let box_src = "export class Box {\n  first() {}\n  label() {}\n}\n";
    fs::write(
        dir.join("packages/a/src/index.ts"),
        "export const ok = 1;\n",
    )
    .unwrap();
    fs::write(dir.join("packages/b/src/box.ts"), box_src).unwrap();
    fs::write(
        dir.join("packages/b/src/index.ts"),
        "import { Box } from './box';\n\
         function wrap<T>(v: T) { return { inner: { v } }; }\n\
         [wrap(new Box())].map((x) => x.inner).forEach(({ v }) => { v.label(); v.first(); });\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");

    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("packages/a/src/box.ts"), box_src).unwrap();
    fs::write(
        dir.join("packages/a/src/index.ts"),
        "import { Box } from './box';\nconsole.log(new Box());\n",
    )
    .unwrap();
    fs::remove_file(dir.join("packages/b/src/box.ts")).unwrap();
    fs::write(
        dir.join("packages/b/src/index.ts"),
        "export const ok = 1;\n",
    )
    .unwrap();
    commit_all(dir, "move Box to package a and drop member calls");

    let output = run_fallow_raw_with_type_aware_sidecar(&[
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--workspace",
        "@org/a",
        "--base",
        "main",
        "--type-aware",
        "--format",
        "json",
        "--quiet",
    ]);
    let json = parse_analysis(&output);
    assert_eq!(output.code, 1, "{json}\nstderr: {}", output.stderr);
    let members = json["dead_code"]["unused_class_members"]
        .as_array()
        .unwrap();
    assert_eq!(members.len(), 2, "{json}");
    assert!(
        members.iter().all(|item| item["introduced"] == true),
        "members proved used in base must be introduced when calls are dropped: {json}"
    );
}
