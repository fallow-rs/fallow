//! `fallow audit` compares with the merge base of the base ref and `HEAD`. A
//! commit that the base branch got after the fork is no part of the change.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

#[cfg(unix)]
use crate::common::run_fallow_raw_with_env;
use crate::common::{CommandOutput, commit_all, git, git_capture, parse_json, run_fallow_raw};

const UTIL: &str = "export const used = (n: number): number => n + 1;\n";
const UTIL_WITH_DEAD: &str =
    "export const used = (n: number): number => n + 1;\n\n\n\nexport const dead = 1;\n";

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Commit `fork` on `main`. Then commit `on_feature` on the branch `feature`
/// and `on_main` on `main`. The checkout ends on `feature`.
fn diverged(
    fork: impl FnOnce(&Path),
    on_feature: impl FnOnce(&Path),
    on_main: impl FnOnce(&Path),
) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    write(dir, ".gitignore", ".fallow\n");
    write(
        dir,
        "package.json",
        r#"{"name": "app", "private": true, "main": "src/index.ts"}"#,
    );
    write(
        dir,
        "src/index.ts",
        "import { used } from './util';\nconsole.log(used(1));\n",
    );
    fork(dir);
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "fork point");
    git(dir, &["checkout", "-q", "-b", "feature"]);
    on_feature(dir);
    commit_all(dir, "feature work");
    git(dir, &["checkout", "-q", "main"]);
    on_main(dir);
    commit_all(dir, "main moves");
    git(dir, &["checkout", "-q", "feature"]);
    tmp
}

/// `feature` edits another line of the file in which `main` removes `dead`.
fn main_removed_dead_code() -> TempDir {
    diverged(
        |dir| write(dir, "src/util.ts", UTIL_WITH_DEAD),
        |dir| {
            write(
                dir,
                "src/util.ts",
                &UTIL_WITH_DEAD.replace("n + 1", "n + 2"),
            );
        },
        |dir| write(dir, "src/util.ts", UTIL),
    )
}

fn audit(dir: &Path, base: &str, extra: &[&str]) -> CommandOutput {
    let mut args = vec!["audit", "--root", dir.to_str().unwrap(), "--base", base];
    args.extend(["--format", "json", "--quiet"]);
    args.extend(extra);
    run_fallow_raw(&args)
}

#[test]
fn a_finding_that_the_base_branch_removed_is_inherited() {
    let tmp = main_removed_dead_code();
    // Without a cache, then with a cold cache, then with a warm cache.
    for extra in [&["--no-cache"][..], &[], &[]] {
        let output = audit(tmp.path(), "main", extra);
        let json = parse_json(&output);
        assert_eq!(output.code, 0, "{extra:?}: {}", output.stdout);
        assert_eq!(json["base_ref"], "main", "{}", output.stdout);
        assert_eq!(json["attribution"]["dead_code_introduced"], 0);
        assert_eq!(json["attribution"]["dead_code_inherited"], 1);
    }
}

/// A changed manifest needs a checkout of the base. The other tests of this
/// file change only sources, so their base side can run in memory.
#[test]
fn a_base_checkout_uses_the_merge_base() {
    let tmp = main_removed_dead_code();
    write(
        tmp.path(),
        "package.json",
        r#"{"name": "app", "private": true, "main": "src/index.ts", "description": "app"}"#,
    );
    let output = audit(tmp.path(), "main", &["--no-cache"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    let json = parse_json(&output);
    assert_eq!(json["attribution"]["dead_code_introduced"], 0);
    assert_eq!(json["attribution"]["dead_code_inherited"], 1);
}

/// The commit that concludes the merge has the tip of `main` as merge base. A
/// pre-commit hook runs before that commit exists.
#[test]
fn a_finding_that_a_pending_merge_brings_in_is_inherited() {
    let tmp = diverged(
        |dir| write(dir, "src/util.ts", UTIL),
        |dir| write(dir, "src/other.ts", "console.log(1);\n"),
        |dir| write(dir, "src/util.ts", UTIL_WITH_DEAD),
    );
    git(tmp.path(), &["merge", "--no-ff", "--no-commit", "main"]);
    let output = audit(tmp.path(), "main", &["--no-cache"]);
    let json = parse_json(&output);
    let dead: Vec<_> = json["dead_code"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["rule"] == "unused-export")
        .map(|finding| &finding["details"])
        .collect();
    assert_eq!(dead.len(), 1, "{}", output.stdout);
    assert_eq!(dead[0]["export_name"], "dead");
    assert_eq!(dead[0]["introduced"], false);
}

/// Git before 2.31 prints `--path-format=absolute` back as a line and then the
/// relative path. The audit root is a subdirectory, where that output names
/// neither the Git directory nor the pending merge.
#[cfg(unix)]
#[test]
fn a_git_without_path_format_finds_the_repository_and_the_pending_merge() {
    let tmp = diverged(
        |dir| {
            write(dir, "src/util.ts", UTIL);
            write(
                dir,
                "app/package.json",
                r#"{"name": "app", "main": "src/index.ts"}"#,
            );
            write(
                dir,
                "app/src/index.ts",
                "import { used } from './util';\nconsole.log(used(1));\n",
            );
            write(dir, "app/src/util.ts", UTIL);
        },
        |dir| {
            write(
                dir,
                "app/src/index.ts",
                "import { used } from './util';\nconsole.log(used(2));\n",
            );
        },
        |dir| write(dir, "app/src/util.ts", UTIL_WITH_DEAD),
    );
    git(tmp.path(), &["merge", "--no-ff", "--no-commit", "main"]);
    // A changed manifest needs a checkout of the base.
    write(
        tmp.path(),
        "app/package.json",
        r#"{"name": "app", "main": "src/index.ts", "description": "app"}"#,
    );

    let bin = TempDir::new().unwrap();
    let path = path_with_git_before_2_31(bin.path());
    let root = tmp.path().join("app");
    let output = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            root.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
        ],
        &[("PATH", &path)],
    );
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["attribution"]["dead_code_introduced"], 0);
    assert_eq!(json["attribution"]["dead_code_inherited"], 1);
}

/// A `PATH` whose first folder holds a `git` script that handles
/// `--path-format` as Git 2.30 does and runs the real `git` for the rest.
#[cfg(unix)]
fn path_with_git_before_2_31(bin: &Path) -> String {
    let path = std::env::var("PATH").unwrap();
    let real_git = std::env::split_paths(&path)
        .map(|folder| folder.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH");
    fallow_engine::stub_executable::write_stub_executable(
        &bin.join("git"),
        &format!(
            r#"#!/bin/sh
for arg in "$@"; do
  shift
  case "$arg" in
    --path-format=*) printf '%s\n' "$arg" ;;
    *) set -- "$@" "$arg" ;;
  esac
done
exec '{}' "$@"
"#,
            real_git.display()
        ),
    );
    format!("{}:{path}", bin.display())
}

/// `main` has the same export, but the fork point does not have it.
#[test]
fn a_finding_that_both_branches_add_is_introduced() {
    let both = format!("{UTIL}export const extra = 1;\n");
    let tmp = diverged(
        |dir| write(dir, "src/util.ts", UTIL),
        |dir| write(dir, "src/util.ts", &both),
        |dir| write(dir, "src/util.ts", &both),
    );
    let output = audit(tmp.path(), "main", &["--no-cache"]);
    assert_eq!(output.code, 1, "{}", output.stdout);
    let json = parse_json(&output);
    assert_eq!(json["attribution"]["dead_code_introduced"], 1);
}

fn write_all(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        write(root, path, content);
    }
}

/// `main` broke a cycle, removed a forbidden import and added a public export.
#[test]
fn the_brief_names_no_work_of_the_base_branch() {
    const INDEX: &str = "import { a } from './a';\nimport { view } from './ui/view';\nexport const kept = a() + view();\n";
    const A: &str =
        "import { b } from './b';\nexport const a = (): number => b(0);\nexport const base = 1;\n";
    const VIEW: &str =
        "import { query } from '../db/query';\nexport const view = (): number => query();\n";
    let tmp = diverged(
        |dir| {
            write_all(
                dir,
                &[
                    (
                        "package.json",
                        r#"{"name": "lib", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
                    ),
                    (
                        ".fallowrc.json",
                        r#"{"publicPackages": ["lib"], "boundaries": {"zones": [{"name": "ui", "patterns": ["src/ui/**"]}, {"name": "db", "patterns": ["src/db/**"]}], "rules": [{"from": "ui", "allow": []}]}}"#,
                    ),
                    ("src/index.ts", INDEX),
                    ("src/a.ts", A),
                    (
                        "src/b.ts",
                        "import { base } from './a';\nexport const b = (n: number): number => n + base;\n",
                    ),
                    ("src/ui/view.ts", VIEW),
                    ("src/db/query.ts", "export const query = (): number => 1;\n"),
                ],
            );
        },
        |dir| {
            write(dir, "src/a.ts", &A.replace("b(0)", "b(5)"));
            write(
                dir,
                "src/ui/view.ts",
                &VIEW.replace("query();", "query() + 1;"),
            );
        },
        |dir| {
            fs::remove_file(dir.join("src/db/query.ts")).unwrap();
            write_all(
                dir,
                &[
                    (
                        "src/b.ts",
                        "export const b = (n: number): number => n + 1;\n",
                    ),
                    ("src/ui/view.ts", "export const view = (): number => 1;\n"),
                    ("src/index.ts", &format!("{INDEX}export const fresh = 2;\n")),
                ],
            );
        },
    );
    let output = audit(tmp.path(), "main", &["--brief", "--no-cache"]);
    let json = parse_json(&output);
    assert_eq!(json["changed_files_count"], 2, "{}", output.stdout);
    for key in [
        "boundary_introduced",
        "cycle_introduced",
        "public_api_removed",
    ] {
        let rows = json["deltas"][key].as_array();
        assert!(rows.is_none_or(Vec::is_empty), "{key}: {}", output.stdout);
    }
}

fn base_snapshots(dir: &Path) -> usize {
    fs::read_dir(dir.join(".fallow/cache"))
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("audit-base-v")
        })
        .flat_map(|entry| fs::read_dir(entry.path()).unwrap().flatten())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "bin"))
        .count()
}

/// The cache key holds the commit, so a base branch that moves keeps the entry.
#[test]
fn a_moved_base_branch_reuses_the_cached_base() {
    let tmp = main_removed_dead_code();
    let fork = git_capture(tmp.path(), &["merge-base", "main", "HEAD"]);
    let output = audit(tmp.path(), fork.trim(), &[]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(base_snapshots(tmp.path()), 1);
    let output = audit(tmp.path(), "main", &[]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(base_snapshots(tmp.path()), 1);
}

/// Control: without a common commit the audit stops before the compare.
#[test]
fn a_base_without_a_common_commit_is_an_error_that_names_the_ref() {
    let tmp = main_removed_dead_code();
    git(tmp.path(), &["checkout", "-q", "--orphan", "other"]);
    commit_all(tmp.path(), "no common commit");
    let output = audit(tmp.path(), "main", &["--no-cache"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(
        output.stdout.contains("base ref 'main'") && output.stdout.contains("no merge base"),
        "{}",
        output.stdout
    );
}
