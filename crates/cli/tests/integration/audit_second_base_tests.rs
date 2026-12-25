//! `fallow audit` without `--base` on a branch that merged the default branch.
//!
//! Such an audit analyzes two base commits in one process: the merge-base with
//! the upstream, and the merged commit of the default branch. Each test uses a
//! project file that differs between the two commits, so a result of the first
//! base that answers for the second base changes the verdict (issue #7015).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw_with_env};

const INDEX: &str = "import { make } from './lib';\nconsole.log(make());\n";
const LIB: &str =
    "export interface Shape {\n  a: number;\n}\nexport const make = (): Shape => ({ a: 1 });\n";

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn manifest(main: &str) -> String {
    format!(r#"{{"name": "app", "private": true, "main": "{main}"}}"#)
}

/// Commit the project of `fork` on `main`, and an upstream commit on `feature`.
/// Then apply `on_main` to `main`, merge `main` into `feature`, and apply
/// `on_feature` in a last commit of `feature`.
fn branch_that_merged_main(
    fork: impl FnOnce(&Path),
    on_main: impl FnOnce(&Path),
    on_feature: impl FnOnce(&Path),
) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    write(dir, ".gitignore", "node_modules\n.fallow\n");
    write(dir, "package.json", &manifest("src/index.ts"));
    write(dir, "src/index.ts", INDEX);
    write(dir, "src/lib.ts", LIB);
    fork(dir);
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "fork point");

    git(dir, &["checkout", "-q", "-b", "feature"]);
    write(dir, "note.md", "pushed\n");
    commit_all(dir, "feature: pushed work");
    git(dir, &["remote", "add", "origin", "."]);
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["config", "branch.feature.remote", "origin"]);
    git(
        dir,
        &["config", "branch.feature.merge", "refs/heads/feature"],
    );

    git(dir, &["checkout", "-q", "main"]);
    on_main(dir);
    commit_all(dir, "main: later work");
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );

    git(dir, &["checkout", "-q", "feature"]);
    git(dir, &["merge", "-q", "--no-edit", "origin/main"]);
    on_feature(dir);
    commit_all(dir, "feature: unpushed work");
    tmp
}

/// Assert that the audit reports one finding of `rule` as introduced with the
/// expected default exit code: on a first run, on a second run that reads the
/// caches of the first, and without a cache.
fn assert_introduced(dir: &Path, rule: &str) {
    for extra in [&[][..], &[], &["--no-cache"]] {
        let mut args = vec!["audit", "--root", dir.to_str().unwrap()];
        args.extend(["--format", "json", "--quiet"]);
        args.extend(extra);
        let output = run_fallow_raw_with_env(&args, &[("FALLOW_AUDIT_BASE", "")]);
        let json = parse_json(&output);
        let introduced: Vec<_> = json["dead_code"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["rule"] == rule)
            .map(|finding| finding["details"]["introduced"].as_bool())
            .collect();
        assert_eq!(
            json["base_description"], "merge-base with origin/feature",
            "{}",
            output.stdout
        );
        assert_eq!(introduced, [Some(true)], "{extra:?}: {}", output.stdout);
        let expected_code = i32::from(rule != "unused-file");
        assert_eq!(output.code, expected_code, "{extra:?}: {}", output.stdout);
    }
}

#[test]
fn a_config_that_the_default_branch_renamed_does_not_stay_in_the_second_base() {
    let emit = r#"{"compilerOptions": {"declaration": true}}"#;
    let dir = branch_that_merged_main(
        |dir| write(dir, "tsconfig.json", emit),
        |dir| {
            fs::rename(dir.join("tsconfig.json"), dir.join("tsconfig.build.json")).unwrap();
        },
        |dir| {
            let no_emit = r#"{"compilerOptions": {"declaration": false}}"#;
            write(dir, "tsconfig.build.json", no_emit);
            write(dir, "src/lib.ts", &format!("{LIB}// changed\n"));
        },
    );
    assert_introduced(dir.path(), "unused-type");
}

#[test]
fn a_manifest_that_the_default_branch_changed_does_not_stay_in_the_second_base() {
    let legacy = "import './index';\n";
    let dir = branch_that_merged_main(
        |_| {},
        |dir| {
            write(dir, "src/legacy.ts", legacy);
            write(dir, "package.json", &manifest("src/legacy.ts"));
        },
        |dir| {
            write(dir, "src/legacy.ts", &format!("{legacy}// changed\n"));
            write(dir, "package.json", &manifest("src/index.ts"));
        },
    );
    assert_introduced(dir.path(), "unused-file");
}
