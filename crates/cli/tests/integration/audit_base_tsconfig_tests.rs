//! `audit --gate new-only` attribution of `unused-type` findings when the
//! tsconfig extends a config of an installed package.
//!
//! A type that only a signature uses is kept when the project emits
//! declarations, and when a tsconfig does not load. The base snapshot must
//! load the same installed configs as the head. Else the base keeps the type,
//! and the old finding of the head looks new (issue #6984).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw};

const STRICT: &str = r#"{"compilerOptions": {"strict": true}}"#;
const LIB: &str =
    "export interface Shape {\n  a: number;\n}\nexport const make = (): Shape => ({ a: 1 });\n";
const FRESH: &str =
    "export interface Fresh {\n  b: number;\n}\nexport const fresh = (): Fresh => ({ b: 1 });\n";

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn manifest(version: &str) -> String {
    format!(r#"{{"name": "app", "version": "{version}", "private": true, "main": "src/index.ts"}}"#)
}

/// Write an application below `app` whose tsconfig extends `preset`.
fn write_app(app: &Path, preset: &str) {
    write(&app.join("package.json"), &manifest("1.0.0"));
    write(
        &app.join("tsconfig.json"),
        &format!(r#"{{"extends": "{preset}"}}"#),
    );
    write(&app.join("src/lib.ts"), LIB);
    write(
        &app.join("src/index.ts"),
        "import { make } from './lib';\nconsole.log(make());\n",
    );
}

fn commit_base(repo: &Path) {
    write(&repo.join(".gitignore"), "node_modules\n.fallow\n");
    git(repo, &["init", "-b", "main"]);
    git(repo, &["config", "core.autocrlf", "false"]);
    commit_all(repo, "baseline");
    git(repo, &["checkout", "-b", "head"]);
}

/// Add an unused type next to the old one, and touch `package.json`, so the
/// audit analyzes the base in a snapshot.
fn commit_head(repo: &Path, app: &Path) {
    write(&app.join("package.json"), &manifest("1.0.1"));
    write(&app.join("src/lib.ts"), &format!("{LIB}{FRESH}"));
    write(
        &app.join("src/index.ts"),
        "import { fresh, make } from './lib';\nconsole.log(make(), fresh());\n",
    );
    commit_all(repo, "head");
}

struct Audit {
    /// `(export_name, introduced)` of each unused type.
    types: Vec<(String, bool)>,
    /// `(path, finding_count)` of each notice about a base tsconfig.
    notices: Vec<(String, u64)>,
}

fn audit(root: &Path, extra: &[&str]) -> Audit {
    let mut args = vec![
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_analysis(&output);
    let types = json["dead_code"]["unused_types"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            (
                item["export_name"].as_str().unwrap().to_owned(),
                item["introduced"].as_bool().expect("introduced flag"),
            )
        })
        .collect();
    let notices = json["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["kind"] == "audit-base-tsconfig-unresolved")
        .map(|item| {
            (
                item["path"].as_str().unwrap().to_owned(),
                item["finding_count"].as_u64().unwrap(),
            )
        })
        .collect();
    Audit { types, notices }
}

fn types(items: &[(&str, bool)]) -> Vec<(String, bool)> {
    items
        .iter()
        .map(|(name, introduced)| ((*name).to_owned(), *introduced))
        .collect()
}

#[test]
fn the_base_loads_an_installed_tsconfig_preset() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    write_app(repo, "@acme/tsconfig/base.json");
    write(&repo.join("node_modules/@acme/tsconfig/base.json"), STRICT);
    commit_base(repo);
    commit_head(repo, repo);

    let result = audit(repo, &["--no-cache"]);

    assert_eq!(result.types, types(&[("Shape", false), ("Fresh", true)]));
    assert_eq!(result.notices, []);
}

/// npm and Yarn install the packages of a member in the workspace root, which
/// is above the analysis root here.
#[test]
fn the_base_of_a_member_root_loads_a_hoisted_preset() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let app = repo.join("packages/app");
    write(
        &repo.join("package.json"),
        r#"{"name": "mono", "private": true, "workspaces": ["packages/*"]}"#,
    );
    write_app(&app, "@acme/tsconfig/base.json");
    write(&repo.join("node_modules/@acme/tsconfig/base.json"), STRICT);
    commit_base(repo);
    commit_head(repo, &app);

    let result = audit(&app, &["--no-cache"]);

    assert_eq!(result.types, types(&[("Shape", false), ("Fresh", true)]));
    assert_eq!(result.notices, []);
}

/// A preset in a workspace package has a base version in Git. The base reads
/// that version, so a change of the preset decides what is new, also when the
/// head moves the preset to another file.
#[cfg(unix)]
#[test]
fn the_base_of_a_member_root_reads_the_base_version_of_a_workspace_preset() {
    for (base_declaration, shape_is_new) in [("false", false), ("true", true)] {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let app = repo.join("packages/app");
        let preset = |declaration: &str| {
            let content = format!(r#"{{"compilerOptions": {{"declaration": {declaration}}}}}"#);
            write(&repo.join("packages/tsconfig/configs/base.json"), &content);
        };
        write(
            &repo.join("package.json"),
            r#"{"name": "mono", "private": true, "workspaces": ["packages/*"]}"#,
        );
        write(
            &repo.join("packages/tsconfig/package.json"),
            r#"{"name": "@acme/tsconfig"}"#,
        );
        preset(base_declaration);
        write_app(&app, "@acme/tsconfig/configs/base.json");
        fs::create_dir_all(app.join("node_modules/@acme")).unwrap();
        std::os::unix::fs::symlink("../../../tsconfig", app.join("node_modules/@acme/tsconfig"))
            .unwrap();
        commit_base(repo);
        preset("false");
        git(
            repo,
            &[
                "mv",
                "-f",
                "packages/tsconfig/configs/base.json",
                "packages/tsconfig/moved.json",
            ],
        );
        write(
            &app.join("tsconfig.json"),
            r#"{"extends": "@acme/tsconfig/moved.json"}"#,
        );
        commit_head(repo, &app);

        let result = audit(&app, &["--no-cache"]);

        assert_eq!(
            result.types,
            types(&[("Shape", shape_is_new), ("Fresh", true)]),
            "base declaration: {base_declaration}"
        );
        assert_eq!(result.notices, []);
    }
}

#[test]
fn a_base_preset_that_is_not_installed_gives_a_notice_and_no_new_finding() {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    write_app(repo, "@acme/old/base.json");
    write(&repo.join("node_modules/@acme/new/base.json"), STRICT);
    commit_base(repo);
    write(
        &repo.join("tsconfig.json"),
        r#"{"extends": "@acme/new/base.json"}"#,
    );
    commit_head(repo, repo);

    let cold = audit(repo, &[]);
    let warm = audit(repo, &[]);

    for result in [cold, warm] {
        assert_eq!(result.types, types(&[("Shape", false), ("Fresh", true)]));
        assert_eq!(result.notices, [("tsconfig.json".to_owned(), 1)]);
    }
}
