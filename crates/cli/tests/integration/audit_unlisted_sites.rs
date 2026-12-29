//! Multiple callers share one finding for a package or executable.
#![allow(clippy::unwrap_used, reason = "fixture setup")]

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw_in_dir};
use std::fs;

#[test]
fn editing_an_old_site_does_not_hide_a_new_import_or_binary_use() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::create_dir(dir.join("node_modules")).unwrap();
    fs::write(dir.join("node_modules/.keep"), "").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"sites","main":"src/index.ts","private":true}"#,
    )
    .unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unlisted-binary":"error"}}"#,
    )
    .unwrap();
    fs::write(dir.join("src/index.ts"), "import './a'; import './b';\n").unwrap();
    let site = "import pad from 'left-pad';\nimport {execSync} from 'node:child_process';\nconsole.log(pad('a',2),execSync('ghost-lint --check'));\n";
    fs::write(dir.join("src/a.ts"), site).unwrap();
    fs::write(dir.join("src/b.ts"), "console.log(2);\n").unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "old uses");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("src/a.ts"), format!("console.log(1);\n{site}")).unwrap();
    commit_all(dir, "shift the old sites");
    let run = || {
        run_fallow_raw_in_dir(
            dir,
            &["audit", "--base", "main", "--format", "json", "--quiet"],
        )
    };
    assert_eq!(run().code, 0);
    fs::rename(dir.join("src/a.ts"), dir.join("src/renamed.ts")).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import './renamed'; import './b';\n",
    )
    .unwrap();
    commit_all(dir, "rename the original caller");
    let renamed = run();
    let json = parse_analysis(&renamed);
    assert_eq!(renamed.code, 0, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], false, "{json}");
    }
    fs::write(dir.join("src/b.ts"), site).unwrap();
    commit_all(dir, "new uses");
    for _ in 0..2 {
        let output = run();
        let json = parse_analysis(&output);
        assert_eq!(output.code, 1, "{json}");
        for key in ["unlisted_dependencies", "unlisted_binaries"] {
            assert_eq!(json["dead_code"][key][0]["introduced"], true, "{json}");
        }
    }
}

#[test]
fn a_new_script_in_the_same_manifest_introduces_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("node_modules")).unwrap();
    fs::write(dir.join("node_modules/.keep"), "").unwrap();
    fs::write(dir.join("index.ts"), "console.log(1);\n").unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unlisted-binary":"error"}}"#,
    )
    .unwrap();
    let manifest = dir.join("package.json");
    let mut pkg =
        serde_json::json!({"name":"scripts","main":"index.ts","scripts":{"lint":"ghost-lint"}});
    fs::write(&manifest, pkg.to_string()).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    pkg["scripts"]["check"] = "ghost-lint --check".into();
    fs::write(&manifest, pkg.to_string()).unwrap();
    commit_all(dir, "add another script");
    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    let json = parse_analysis(&output);
    assert_eq!(
        json["dead_code"]["unlisted_binaries"][0]["introduced"], true,
        "{json}"
    );
}
