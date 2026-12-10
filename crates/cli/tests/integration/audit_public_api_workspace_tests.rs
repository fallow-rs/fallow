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

/// The number of base snapshot files in the cache of `root`.
fn snapshot_count(root: &Path) -> usize {
    let cache = root.join(".fallow/cache");
    let snapshots = fs::read_dir(&cache)
        .expect("the cache dir should exist")
        .filter_map(Result::ok)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("audit-base-v")
        })
        .expect("the base snapshot dir should exist")
        .path();
    fs::read_dir(snapshots)
        .expect("the base snapshot dir should be readable")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "bin"))
        .count()
}

/// Run `fallow audit --brief` through a counting wrapper around the type-aware
/// sidecar and return `(json, sidecar_calls)`.
fn counted_audit_brief(
    root: &Path,
    wrapper: &Path,
    log: &Path,
    extra: &[&str],
) -> (serde_json::Value, usize) {
    let _ = fs::remove_file(log);
    let root_arg = root.to_str().expect("root should be utf-8");
    let mut args = vec![
        "audit", "--root", root_arg, "--base", "main", "--brief", "--format", "json", "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = crate::common::type_aware_sidecar_command(&args)
        .env("FALLOW_TYPE_AWARE_BIN", wrapper)
        .output()
        .expect("fallow audit should run");
    let output = crate::common::CommandOutput::from_process(output);
    assert!(
        output.code <= 1,
        "brief audit failed: stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let calls = fs::read_to_string(log).map_or(0, |text| text.lines().count());
    (crate::common::parse_json(&output), calls)
}

fn setup_ignored_workspace_repo(root: &Path, link: SiblingLink) {
    write_files(root, &[(".gitignore", "node_modules\n.fallow\ndist\n")]);
    write_files(
        root,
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
            (
                "packages/sib/package.json",
                r#"{"name": "sib", "version": "1.0.0", "types": "dist/index.d.ts"}"#,
            ),
            (
                "packages/sib/dist/index.d.ts",
                "export declare function make(): number;\n",
            ),
        ],
    );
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
    commit_all(root, "change");
}

/// Changing an ignored build output of a linked workspace package must
/// invalidate the cached base snapshot so `public_api_changed` matches
/// `--no-cache`, while an unchanged run reuses the cached base snapshot
/// (#6122).
#[test]
fn audit_brief_invalidates_base_cache_when_ignored_workspace_output_changes() {
    for link in [SiblingLink::Root, SiblingLink::Package] {
        let tmp = TempDir::new().expect("temp dir should be created");
        let root = tmp.path().join("repo");
        setup_ignored_workspace_repo(&root, link);

        let sidecar = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../tools/type-aware-sidecar/fallow-type-aware.mjs");
        let calls_log = tmp.path().join("sidecar-calls.log");
        let wrapper = tmp.path().join("count-sidecar.sh");
        fallow_engine::stub_executable::write_stub_executable(
            &wrapper,
            &format!(
                "#!/bin/sh\necho call >> '{}'\nexec '{}' \"$@\"\n",
                calls_log.display(),
                sidecar.display()
            ),
        );

        let (cold, cold_calls) = counted_audit_brief(&root, &wrapper, &calls_log, &[]);
        assert_eq!(changed_keys(&cold), keys(&["g"]), "cold run: {cold}");
        assert_eq!(
            snapshot_count(&root),
            1,
            "cold run stores one base snapshot"
        );
        assert!(
            cold_calls >= 2,
            "cold run invokes sidecar for head and base"
        );

        let (warm, warm_calls) = counted_audit_brief(&root, &wrapper, &calls_log, &[]);
        assert_eq!(changed_keys(&warm), keys(&["g"]), "warm run: {warm}");
        assert_eq!(
            snapshot_count(&root),
            1,
            "unchanged ignored output must reuse the base snapshot"
        );
        assert!(
            warm_calls < cold_calls,
            "warm run must skip the base sidecar pass: warm={warm_calls}, cold={cold_calls}"
        );

        // Mutate only the ignored declaration file in the linked package.
        write_files(
            &root,
            &[(
                "packages/sib/dist/index.d.ts",
                "export declare function make(): string;\n",
            )],
        );

        let (invalidated, invalidated_calls) =
            counted_audit_brief(&root, &wrapper, &calls_log, &[]);
        let (uncached, _) = counted_audit_brief(&root, &wrapper, &calls_log, &["--no-cache"]);
        assert_eq!(
            changed_keys(&invalidated),
            changed_keys(&uncached),
            "cached run after ignored output change must match --no-cache: cached={invalidated}\nuncached={uncached}"
        );
        assert_eq!(changed_keys(&invalidated), keys(&["g"]));
        assert_eq!(
            snapshot_count(&root),
            2,
            "changed ignored output must write a new base snapshot"
        );
        assert_eq!(
            invalidated_calls, cold_calls,
            "invalidated run must recompute the base sidecar pass"
        );
    }
}
