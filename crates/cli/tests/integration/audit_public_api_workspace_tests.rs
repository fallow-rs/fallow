#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! `fallow audit --brief` with type-aware analysis, for an export whose type
//! comes from a workspace package that a `node_modules` link holds. The base
//! pass must see the base version of that package.

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::audit_public_api_changed_tests::{audit_brief, changed_keys, write_files};
use crate::common::{commit_all, git};

const APP_BASE: &str = "import { make } from \"sib\";\nexport const h = make();\nexport function g(): number { return 1; }\n";
const APP_HEAD: &str = "import { make } from \"sib\";\nexport const h = make();\nexport function g(): string { return \"1\"; }\n";

/// Where the checkout links the package `sib`.
#[derive(Clone, Copy)]
enum SiblingLink {
    /// `node_modules/sib` of the root, as npm and Yarn link it.
    Root,
    /// `packages/app/node_modules/sib`, as pnpm links it.
    Package,
}

/// The keys of `public_api_changed` for a workspace whose package `app`
/// exports `h`, typed by `make` of the package `sib`. The base commit holds
/// the files `sib` of the package `sib`. The head changes `g` of `app`, then
/// `head` changes the checkout.
fn sibling_keys(link: SiblingLink, sib: &[(&str, &str)], head: impl FnOnce(&Path)) -> Vec<String> {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_files(
        root,
        &[
            (".gitignore", "node_modules\n.fallow\ndist\n"),
            (
                "package.json",
                r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true, "module": "esnext", "moduleResolution": "bundler"}, "include": ["packages/app/src/**/*.ts"]}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"typeAware": {"enabled": true}, "publicPackages": ["app"]}"#,
            ),
            (
                "packages/app/package.json",
                r#"{"name": "app", "version": "1.0.0", "exports": {".": "./src/index.ts"}, "dependencies": {"sib": "1.0.0"}}"#,
            ),
            ("packages/app/src/index.ts", APP_BASE),
        ],
    );
    let files: Vec<(String, &str)> = sib
        .iter()
        .map(|(name, text)| (format!("packages/sib/{name}"), *text))
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, text)| (name.as_str(), *text))
        .collect();
    write_files(root, &files);
    match link {
        SiblingLink::Root => {
            fs::create_dir_all(root.join("node_modules")).unwrap();
            std::os::unix::fs::symlink("../packages/sib", root.join("node_modules/sib")).unwrap();
        }
        SiblingLink::Package => {
            fs::create_dir_all(root.join("packages/app/node_modules")).unwrap();
            std::os::unix::fs::symlink("../../sib", root.join("packages/app/node_modules/sib"))
                .unwrap();
        }
    }
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(root, &[("packages/app/src/index.ts", APP_HEAD)]);
    head(root);
    commit_all(root, "change");

    changed_keys(&audit_brief(root, &["--no-cache"]))
}

fn keys(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("packages/app/src/index.ts::{name}"))
        .collect()
}

/// The package `sib` gives its types from a tracked source file, and pnpm
/// links it into the `node_modules` directory of `app`.
#[test]
fn audit_brief_reads_the_tracked_source_types_of_a_workspace_package() {
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "src/index.ts"}"#,
        ),
        (
            "src/index.ts",
            "export function make(): { n: number } { return { n: 1 }; }\n",
        ),
    ];

    assert_eq!(
        sibling_keys(SiblingLink::Package, &sib, |_| {}),
        keys(&["g"])
    );
}

/// The head changes the return type of `make`, so `h` changed.
#[test]
fn audit_brief_reports_a_changed_workspace_package_type() {
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "src/index.ts"}"#,
        ),
        (
            "src/index.ts",
            "export function make(): number { return 1; }\n",
        ),
    ];

    let changed = sibling_keys(SiblingLink::Package, &sib, |root| {
        write_files(
            root,
            &[(
                "packages/sib/src/index.ts",
                "export function make(): string { return \"1\"; }\n",
            )],
        );
    });

    assert_eq!(changed, keys(&["g", "h"]));
}

/// The head renames a module of `sib` that the entry of the package uses.
/// The base still resolves the old module of the base commit.
#[test]
fn audit_brief_reads_a_base_module_that_the_head_renamed() {
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "src/index.ts"}"#,
        ),
        ("src/index.ts", "export { make } from \"./make\";\n"),
        (
            "src/make.ts",
            "export function make(): number { return 1; }\n",
        ),
    ];

    let changed = sibling_keys(SiblingLink::Root, &sib, |root| {
        fs::remove_file(root.join("packages/sib/src/make.ts")).unwrap();
        write_files(
            root,
            &[
                (
                    "packages/sib/src/index.ts",
                    "export { make } from \"./build\";\n",
                ),
                (
                    "packages/sib/src/build.ts",
                    "export function make(): number { return 1; }\n",
                ),
            ],
        );
    });

    assert_eq!(changed, keys(&["g"]));
}

/// The head turns the tracked `index.d.ts` of `sib` into a link to a new
/// file with another type. The base still reads its own `index.d.ts`.
#[test]
fn audit_brief_reads_a_base_declaration_that_the_head_turned_into_a_link() {
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "index.d.ts"}"#,
        ),
        ("index.d.ts", "export declare function make(): number;\n"),
    ];

    let changed = sibling_keys(SiblingLink::Root, &sib, |root| {
        let package = root.join("packages/sib");
        fs::write(
            package.join("new.d.ts"),
            "export declare function make(): string;\n",
        )
        .unwrap();
        fs::remove_file(package.join("index.d.ts")).unwrap();
        std::os::unix::fs::symlink("new.d.ts", package.join("index.d.ts")).unwrap();
    });

    assert_eq!(changed, keys(&["g", "h"]));
}

/// The head adds a tracked `index.ts` to `sib`, which the compiler prefers
/// over the `index.d.ts` of the base for `types: index.js`. The base keeps
/// the type of its `index.d.ts`.
#[test]
fn audit_brief_ignores_a_head_only_module_of_a_workspace_package_in_the_base() {
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "index.js"}"#,
        ),
        ("index.d.ts", "export declare function make(): number;\n"),
    ];

    let changed = sibling_keys(SiblingLink::Root, &sib, |root| {
        write_files(
            root,
            &[(
                "packages/sib/index.ts",
                "export function make(): string { return \"1\"; }\n",
            )],
        );
    });

    assert_eq!(changed, keys(&["g", "h"]));
}

/// pnpm links `sib` into the `node_modules` directory of `app`, and the
/// types of `sib` are a build output that Git ignores.
#[test]
fn audit_brief_reads_ignored_build_types_through_a_package_link() {
    let sib = [(
        "package.json",
        r#"{"name": "sib", "version": "1.0.0", "types": "dist/index.d.ts"}"#,
    )];

    let changed = sibling_keys(SiblingLink::Package, &sib, |root| {
        write_files(
            root,
            &[(
                "packages/sib/dist/index.d.ts",
                "export declare function make(): { n: number };\n",
            )],
        );
    });

    assert_eq!(changed, keys(&["g"]));
}
