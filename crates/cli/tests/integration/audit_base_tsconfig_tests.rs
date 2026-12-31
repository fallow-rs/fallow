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

/// A linked preset finds its parents in its own `node_modules` first. The
/// preset here comes through a second linked package. A copy of the parent
/// above both packages has the other answer.
#[cfg(unix)]
#[test]
fn the_base_of_a_member_root_reads_the_dependencies_of_a_linked_preset() {
    const EMIT: &str = r#"{"compilerOptions": {"declaration": true}}"#;
    const NO_EMIT: &str = r#"{"compilerOptions": {"declaration": false}}"#;
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let app = repo.join("packages/app");
    let link = |from: &str, to: &str| {
        let scope = repo.join(from).join("node_modules/@acme");
        fs::create_dir_all(&scope).unwrap();
        std::os::unix::fs::symlink(format!("../../../{to}"), scope.join(to)).unwrap();
    };
    write(
        &repo.join("package.json"),
        r#"{"name": "mono", "private": true, "workspaces": ["packages/*"]}"#,
    );
    write_app(&app, "@acme/tsconfig/tsconfig.json");
    for (name, parent) in [
        ("tsconfig", "@acme/base/tsconfig.json"),
        ("base", "inner/base.json"),
    ] {
        let package = repo.join("packages").join(name);
        write(
            &package.join("package.json"),
            &format!(r#"{{"name": "@acme/{name}"}}"#),
        );
        write(
            &package.join("tsconfig.json"),
            &format!(r#"{{"extends": "{parent}"}}"#),
        );
    }
    link("packages/app", "tsconfig");
    link("packages/tsconfig", "base");
    write(
        &repo.join("packages/base/node_modules/inner/base.json"),
        EMIT,
    );
    write(&repo.join("node_modules/inner/base.json"), NO_EMIT);
    commit_base(repo);
    write(&app.join("tsconfig.json"), NO_EMIT);
    commit_head(repo, &app);

    let result = audit(&app, &["--no-cache"]);

    assert_eq!(result.types, types(&[("Shape", true), ("Fresh", true)]));
    assert_eq!(result.notices, []);
}

/// A lockfile does not show an edit of an installed preset. The cached base
/// names the files that the run read, so the edit makes it stale, for a base
/// in a snapshot and for a base that the head pass computes in memory.
#[test]
fn an_edit_of_an_installed_preset_makes_the_cached_base_stale() {
    for snapshot_base in [true, false] {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        let preset = repo.join("node_modules/@acme/tsconfig/base.json");
        write_app(repo, "@acme/tsconfig/base.json");
        write(&preset, r#"{"compilerOptions": {"declaration": true}}"#);
        commit_base(repo);
        commit_head(repo, repo);
        if !snapshot_base {
            write(&repo.join("package.json"), &manifest("1.0.0"));
            commit_all(repo, "keep the manifest");
        }

        let emitting = audit(repo, &[]);
        assert_eq!(emitting.types, [], "snapshot base: {snapshot_base}");
        write(&preset, STRICT);
        let cached = audit(repo, &[]);

        assert_eq!(
            cached.types,
            types(&[("Shape", false), ("Fresh", true)]),
            "snapshot base: {snapshot_base}"
        );
    }
}

/// The cached base also names each lookup. So it is stale when an installed
/// preset appears, and when a link on the way to the preset gets another
/// target, also when the target has no `node_modules` in its path.
#[cfg(unix)]
#[test]
fn a_cached_base_is_stale_when_a_preset_lookup_gives_another_file() {
    use std::os::unix::fs::symlink;

    const EMIT: &str = r#"{"compilerOptions": {"declaration": true}}"#;
    let kept = types(&[]);
    let reported = types(&[("Shape", false), ("Fresh", true)]);
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    write_app(repo, "preset/base.json");
    commit_base(repo);
    commit_head(repo, repo);
    let modules = repo.join("node_modules");
    let preset = repo.join("vendor/a/preset/base.json");
    write(&repo.join("vendor/a/preset/package.json"), "{}");
    write(&repo.join("vendor/b/preset/base.json"), STRICT);

    symlink("vendor/a", &modules).unwrap();
    assert_eq!(audit(repo, &[]).types, kept, "the preset is missing");

    write(&preset, STRICT);
    let appeared = audit(repo, &[]);
    assert_eq!(appeared.types, reported, "the preset appears");
    assert_eq!(appeared.notices, [], "the base loads the preset");

    write(&preset, EMIT);
    assert_eq!(audit(repo, &[]).types, kept, "the preset changes");

    fs::remove_file(&modules).unwrap();
    symlink("vendor/b", &modules).unwrap();
    assert_eq!(audit(repo, &[]).types, reported, "the link changes");
}

/// A workspace package that only the head has must not hide an installed
/// package of the same name in the base, also when the link to it is outside
/// the analysis root.
#[cfg(unix)]
#[test]
fn the_base_of_a_member_root_does_not_see_a_package_that_only_the_head_has() {
    use std::os::unix::fs::symlink;

    const NO_EMIT: &str = r#"{"compilerOptions": {"declaration": false}}"#;
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    let app = repo.join("packages/app");
    let preset = repo.join("packages/tsconfig");
    write(
        &repo.join("package.json"),
        r#"{"name": "mono", "private": true, "workspaces": ["packages/*"]}"#,
    );
    write(&preset.join("package.json"), r#"{"name": "shared"}"#);
    write(
        &preset.join("tsconfig.json"),
        r#"{"extends": "inner/base.json"}"#,
    );
    write(
        &repo.join("node_modules/inner/base.json"),
        r#"{"compilerOptions": {"declaration": true}}"#,
    );
    write_app(&app, "shared/tsconfig.json");
    fs::create_dir_all(app.join("node_modules")).unwrap();
    symlink("../../tsconfig", app.join("node_modules/shared")).unwrap();
    commit_base(repo);
    write(
        &repo.join("packages/inner/package.json"),
        r#"{"name": "inner"}"#,
    );
    write(&repo.join("packages/inner/base.json"), NO_EMIT);
    fs::create_dir_all(preset.join("node_modules")).unwrap();
    symlink("../../inner", preset.join("node_modules/inner")).unwrap();
    write(&app.join("tsconfig.json"), NO_EMIT);
    commit_head(repo, &app);

    let result = audit(&app, &["--no-cache"]);

    assert_eq!(result.types, types(&[("Shape", true), ("Fresh", true)]));
    assert_eq!(result.notices, []);
}

/// A tsconfig path alias targeting a linked workspace package's ignored build
/// output (such as `../types/dist/src/index.d.ts`) must resolve to the package
/// source file in the base snapshot just as it does in the head checkout.
/// Without snapshot remapping, the base snapshot leaves the source file
/// unreachable and reports an existing unused enum member as newly introduced
/// after an unrelated `package.json` version bump (issue #8127).
#[cfg(unix)]
#[test]
fn audit_base_snapshot_maps_tsconfig_alias_to_linked_workspace_dist_output() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    write(&repo.join(".gitignore"), "node_modules/\ndist/\n.fallow/\n");
    write(
        &repo.join("package.json"),
        r#"{"name":"repro","version":"1.0.0","private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        &repo.join("packages/types/package.json"),
        r#"{"name":"@repro/types","version":"1.0.0","type":"module","exports":{".":{"types":"./dist/src/index.d.ts","default":"./dist/src/index.js"}}}"#,
    );
    write(
        &repo.join("packages/types/tsconfig.json"),
        r#"{"compilerOptions":{"module":"NodeNext","target":"ESNext","strict":true,"declaration":true,"rootDir":".","outDir":"dist"},"include":["src"]}"#,
    );
    write(
        &repo.join("packages/app/package.json"),
        r#"{"name":"@repro/app","version":"1.0.0","type":"module","dependencies":{"@repro/types":"*"}}"#,
    );
    write(
        &repo.join("packages/app/tsconfig.json"),
        r#"{"compilerOptions":{"module":"NodeNext","target":"ESNext","strict":true,"types":[],"paths":{"@shared":["../types/dist/src/index.d.ts"]}},"include":["src"]}"#,
    );
    write(
        &repo.join(".fallowrc.json"),
        r#"{"entry":["packages/app/src/main.ts"],"production":{"deadCode":true},"includeEntryExports":true,"rules":{"unused-enum-member":"error"}}"#,
    );
    write(
        &repo.join("packages/types/src/index.ts"),
        "export const enum Kind { Open = 1, Closed = 2 }\n",
    );
    write(
        &repo.join("packages/types/dist/src/index.d.ts"),
        "export declare const enum Kind { Open = 1, Closed = 2 }\n",
    );
    write(
        &repo.join("packages/types/dist/src/index.js"),
        "export {};\n",
    );
    write(
        &repo.join("packages/app/src/main.ts"),
        "import { Kind } from \"@shared\";\nconsole.log(Kind.Open);\n",
    );
    write(
        &repo.join("packages/app/src/main.spec.ts"),
        "import { Kind } from \"../../types/src/index.js\";\nconsole.log(Kind.Closed);\n",
    );
    fs::create_dir_all(repo.join("node_modules/@repro")).unwrap();
    symlink(
        "../../packages/types",
        repo.join("node_modules/@repro/types"),
    )
    .unwrap();
    symlink("../../packages/app", repo.join("node_modules/@repro/app")).unwrap();

    git(repo, &["init", "-b", "main"]);
    git(repo, &["config", "core.autocrlf", "false"]);
    commit_all(repo, "base");

    // Version-only change triggers base snapshot analysis without changing code.
    write(
        &repo.join("package.json"),
        r#"{"name":"repro","version":"1.0.1","private":true,"workspaces":["packages/*"]}"#,
    );

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        repo.to_str().unwrap(),
        "--base",
        "HEAD",
        "--no-cache",
        "--no-type-aware",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(
        output.code, 0,
        "audit should pass on version-only change, stderr: {}",
        output.stderr
    );
    let json = parse_analysis(&output);
    assert_eq!(json["verdict"], "pass");
    assert_eq!(json["attribution"]["dead_code_introduced"], 0);
}
