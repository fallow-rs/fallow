//! Issue #7377: Angular schematics, `ng-update` migrations, and builders
//! declared in `package.json` collections stay reachable.

use std::path::Path;

use super::common::create_config;

fn write_tree(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    }
}

fn unused_files(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis succeeds");
    let mut paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|issue| {
            issue
                .file
                .path
                .strip_prefix(root)
                .expect("path inside root")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    paths.sort_unstable();
    paths
}

#[test]
fn angular_package_schematics_migrations_and_builders_are_entry_points() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(temp.path()).expect("canonical root");
    write_tree(
        &root,
        &[
            (
                "package.json",
                r#"{
                    "name": "@x/lib",
                    "main": "index.js",
                    "schematics": "./schematics/collection.json",
                    "ng-update": { "migrations": "./migrations/migration.json" },
                    "builders": "./builders/builders.json",
                    "dependencies": { "@angular-devkit/schematics": "21" }
                }"#,
            ),
            ("index.js", "export const lib = 1;\n"),
            (
                "schematics/collection.json",
                r#"{
                    "schematics": {
                        "ng-add": { "factory": "./ng-add", "schema": "./ng-add/schema.json" },
                        "comp": { "factory": "./comp/index#create" }
                    }
                }"#,
            ),
            (
                "schematics/ng-add/index.ts",
                "import { helper } from './helper';\nexport default () => helper();\n",
            ),
            (
                "schematics/ng-add/helper.ts",
                "export const helper = () => 1;\n",
            ),
            ("schematics/ng-add/schema.json", "{}\n"),
            (
                "schematics/comp/index.ts",
                "export function create() { return 1; }\n",
            ),
            (
                "migrations/migration.json",
                r#"{
                    "schematics": {
                        "v2": { "factory": "./2_0_0/index#migrate" }
                    }
                }"#,
            ),
            (
                "migrations/2_0_0/index.ts",
                "export function migrate() { return 2; }\n",
            ),
            (
                "builders/builders.json",
                r#"{
                    "builders": {
                        "b": { "implementation": "./b", "schema": "./b-schema.json" }
                    }
                }"#,
            ),
            (
                "builders/b.ts",
                "export default function build() { return 3; }\n",
            ),
            ("builders/b-schema.json", "{}\n"),
            ("schematics/orphan.ts", "export const dead = 4;\n"),
            ("builders/unused.ts", "export const dead = 5;\n"),
        ],
    );

    assert_eq!(
        unused_files(&root),
        vec!["builders/unused.ts", "schematics/orphan.ts"]
    );
}

#[test]
fn angular_workspace_package_schematics_are_entry_points() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(temp.path()).expect("canonical root");
    write_tree(
        &root,
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "workspaces": ["modules/*"],
                    "devDependencies": { "@angular-devkit/schematics": "21" }
                }"#,
            ),
            (
                "modules/store/package.json",
                r#"{
                    "name": "@x/store",
                    "main": "src/index.ts",
                    "schematics": "./schematics/collection.json"
                }"#,
            ),
            ("modules/store/src/index.ts", "export const store = 1;\n"),
            (
                "modules/store/schematics/collection.json",
                r#"{ "schematics": { "ng-add": { "factory": "./ng-add" } } }"#,
            ),
            (
                "modules/store/schematics/ng-add/index.ts",
                "export default () => 1;\n",
            ),
            (
                "modules/store/schematics/dead.ts",
                "export const dead = 0;\n",
            ),
        ],
    );

    assert_eq!(
        unused_files(&root),
        vec!["modules/store/schematics/dead.ts"]
    );
}

fn unused_dependencies(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis succeeds");
    let mut names: Vec<String> = results
        .unused_dependencies
        .iter()
        .map(|issue| issue.dep.package_name.clone())
        .collect();
    names.sort_unstable();
    names
}

/// The collection fields and the devkit packages do not make a package an
/// Angular application. Its `src/app/` files and its `rxjs`, `tslib` and
/// `zone.js` dependencies stay reported.
#[test]
fn collection_signals_do_not_apply_the_angular_application_rules() {
    let signals = [
        r#""builders": "some words""#,
        r#""schematics": "./collection.json""#,
        r#""devDependencies": { "@angular-devkit/schematics": "21" }"#,
        r#""devDependencies": { "@angular-devkit/architect": "21" }"#,
    ];
    for signal in signals {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(temp.path()).expect("canonical root");
        let manifest = format!(
            r#"{{ "name": "tool", "main": "index.js", {signal},
                "dependencies": {{ "rxjs": "7", "tslib": "2", "zone.js": "0.15" }} }}"#
        );
        write_tree(
            &root,
            &[
                ("package.json", &manifest),
                ("collection.json", r#"{ "schematics": {} }"#),
                ("index.js", "export const tool = 1;\n"),
                ("src/app/foo.service.ts", "export const foo = 1;\n"),
            ],
        );
        assert_eq!(unused_files(&root), ["src/app/foo.service.ts"], "{signal}");
        assert_eq!(
            unused_dependencies(&root),
            ["rxjs", "tslib", "zone.js"],
            "{signal}"
        );
    }
}

#[test]
fn a_sibling_workspace_without_angular_keeps_its_findings() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(temp.path()).expect("canonical root");
    write_tree(
        &root,
        &[
            (
                "package.json",
                r#"{ "name": "repo", "private": true, "workspaces": ["packages/*"] }"#,
            ),
            (
                "packages/schematics/package.json",
                r#"{
                    "name": "@x/schematics",
                    "schematics": "./collection.json",
                    "devDependencies": { "@angular-devkit/schematics": "21" }
                }"#,
            ),
            (
                "packages/schematics/collection.json",
                r#"{ "schematics": { "ng-add": { "factory": "./ng-add" } } }"#,
            ),
            ("packages/schematics/ng-add.ts", "export default () => 1;\n"),
            (
                "packages/api/package.json",
                r#"{ "name": "@x/api", "main": "index.js", "dependencies": { "rxjs": "7" } }"#,
            ),
            ("packages/api/index.js", "export const api = 1;\n"),
            (
                "packages/api/src/app/foo.service.ts",
                "export const foo = 1;\n",
            ),
        ],
    );
    assert_eq!(unused_files(&root), ["packages/api/src/app/foo.service.ts"]);
    assert_eq!(unused_dependencies(&root), ["rxjs"]);
}
