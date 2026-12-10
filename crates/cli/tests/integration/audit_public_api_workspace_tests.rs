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
    let json = sibling_audit(
        Workspace {
            top: tmp.path(),
            prefix: "",
            link,
            sib,
        },
        |_| {},
        head,
        &[],
    );
    changed_keys(&json)
}

/// A workspace of [`sibling_audit`]: the Git root `top`, the analysis root
/// `prefix` below it, the link of `sib`, and the files of `sib`.
struct Workspace<'a> {
    top: &'a Path,
    prefix: &'a str,
    link: SiblingLink,
    sib: &'a [(&'a str, &'a str)],
}

/// The brief of the workspace of [`sibling_keys`], with the analysis root
/// at `prefix` below the Git root `top`. `base` runs before the base commit
/// and `head` before the head commit. Both get the analysis root.
fn sibling_audit(
    Workspace {
        top,
        prefix,
        link,
        sib,
    }: Workspace<'_>,
    base: impl FnOnce(&Path),
    head: impl FnOnce(&Path),
    extra: &[&str],
) -> serde_json::Value {
    let root = top.join(prefix);
    write_files(top, &[(".gitignore", "node_modules\n.fallow\ndist\n")]);
    write_files(
        &root,
        &[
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
    write_files(&root, &files);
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
    git(top, &["init", "-b", "main"]);
    base(&root);
    commit_all(top, "base");
    git(top, &["checkout", "-b", "feature"]);
    write_files(&root, &[("packages/app/src/index.ts", APP_HEAD)]);
    head(&root);
    commit_all(top, "change");

    let mut args = vec!["--no-cache"];
    args.extend_from_slice(extra);
    audit_brief(&root, &args)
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

const IGNORED_DIST_TYPES: [(&str, &str); 1] = [(
    "package.json",
    r#"{"name": "sib", "version": "1.0.0", "types": "dist/index.d.ts"}"#,
)];

fn write_ignored_dist_types(root: &Path) {
    write_files(
        root,
        &[(
            "packages/sib/dist/index.d.ts",
            "export declare function make(): { n: number };\n",
        )],
    );
}

/// The analysis root is the workspace `web` below the Git root. The base
/// view must map the workspace packages below `web` of the snapshot.
#[test]
fn audit_brief_maps_workspace_packages_below_the_git_root() {
    let tmp = TempDir::new().expect("temp dir should be created");

    let json = sibling_audit(
        Workspace {
            top: tmp.path(),
            prefix: "web",
            link: SiblingLink::Root,
            sib: &IGNORED_DIST_TYPES,
        },
        |_| {},
        write_ignored_dist_types,
        &[],
    );

    assert_eq!(changed_keys(&json), keys(&["g"]), "{json}");
}

/// The base tracks `dist/tracked.js`, and the head removes it. Git then
/// lists the whole ignored `dist` directory, which the snapshot already has
/// from the base. The ignored `dist/index.d.ts` must still reach the base.
#[test]
fn audit_brief_links_ignored_files_into_a_directory_that_the_base_tracks() {
    let tmp = TempDir::new().expect("temp dir should be created");

    let json = sibling_audit(
        Workspace {
            top: tmp.path(),
            prefix: "",
            link: SiblingLink::Root,
            sib: &IGNORED_DIST_TYPES,
        },
        |root| {
            write_files(root, &[("packages/sib/dist/tracked.js", "export {};\n")]);
            git(root, &["add", "-f", "packages/sib/dist/tracked.js"]);
        },
        |root| {
            git(root, &["rm", "-q", "packages/sib/dist/tracked.js"]);
            write_ignored_dist_types(root);
        },
        &[],
    );

    assert_eq!(changed_keys(&json), keys(&["g"]), "{json}");
}

/// Many ignored declaration files beside the tracked sources of `sib`. The
/// relation that the companion gets must stay small enough to start it.
#[test]
fn audit_brief_starts_the_companion_with_many_ignored_files() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let sib = [
        (
            "package.json",
            r#"{"name": "sib", "version": "1.0.0", "types": "src/index.ts"}"#,
        ),
        (
            "src/index.ts",
            "export function make(): { n: number } { return { n: 1 }; }\n",
        ),
        ("src/.gitignore", "*.d.ts\n"),
    ];

    let json = sibling_audit(
        Workspace {
            top: tmp.path(),
            prefix: "",
            link: SiblingLink::Root,
            sib: &sib,
        },
        |_| {},
        |root| {
            let src = root.join("packages/sib/src");
            for index in 0..7_500 {
                fs::write(
                    src.join(format!(
                        "generated-declaration-of-module-number-{index:05}.d.ts"
                    )),
                    "export {};\n",
                )
                .unwrap();
            }
        },
        &["--type-aware-require", "complete"],
    );

    assert_eq!(changed_keys(&json), keys(&["g"]), "{json}");
}
