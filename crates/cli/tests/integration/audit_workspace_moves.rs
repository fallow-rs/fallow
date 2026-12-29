//! Workspace filters must preserve the evidence that distinguishes a copy from a move.
#![allow(clippy::unwrap_used, reason = "fixture setup")]

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw_in_dir};
use std::fs;

#[test]
fn workspace_audit_inherits_a_move_but_gates_a_copy() {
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
    let a = dir.join("packages/a/src/lib.ts");
    let b = dir.join("packages/b/src/lib.ts");
    let used = "export const used = 2;\n";
    let both = format!("{used}export const shared = 1;\nexport type SharedType = string;\n");
    fs::write(&a, used).unwrap();
    fs::write(&b, &both).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(&a, &both).unwrap();
    fs::write(&b, used).unwrap();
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
    fs::write(&b, format!("{both}console.log(used);\n")).unwrap();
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
