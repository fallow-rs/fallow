//! A `jsconfig.json` gives the import aliases of a JavaScript project.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use tempfile::tempdir;

use super::tests::with_ctx_at_root_and_files;
use crate::resolve::ResolveResult;

const JSCONFIG_PATHS: &str = r#"{"compilerOptions":{"paths":{"@/*":["./src/*"]}}}"#;

/// Write a file and the directories above it.
fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Resolve `specifier` from `from` in a project with `configs`. The project
/// has `src/util.js`, `lib/util.js` and `packages/a/src/util.js`. Returns the
/// path of the module that the import reaches.
fn resolve(configs: &[(&str, &str)], from: &str, specifier: &str) -> Option<&'static str> {
    const MODULES: [&str; 3] = ["src/util.js", "lib/util.js", "packages/a/src/util.js"];
    let temp = tempdir().unwrap();
    // The resolver returns real paths, and the temporary directory can be a
    // symlink.
    let root = fs::canonicalize(temp.path()).unwrap();
    for (path, content) in MODULES
        .iter()
        .map(|path| (*path, "export {};"))
        .chain([(from, "")])
        .chain(configs.iter().copied())
    {
        write_file(&root.join(path), content);
    }
    let paths: Vec<PathBuf> = MODULES.iter().map(|path| root.join(path)).collect();
    let files: Vec<_> = paths
        .iter()
        .zip(0..)
        .map(|(path, id)| (path.as_path(), FileId(id)))
        .collect();

    let mut reached = None;
    with_ctx_at_root_and_files(&root, &files, |ctx| {
        let result = super::resolve_specifier(ctx, &root.join(from), specifier, StyleImport::None);
        if let ResolveResult::InternalModule(FileId(id)) = result {
            reached = Some(MODULES[id as usize]);
        }
    });
    reached
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn jsconfig_aliases_resolve_and_a_missing_target_does_not() {
    let configs = [("jsconfig.json", JSCONFIG_PATHS)];
    assert_eq!(
        resolve(&configs, "src/index.js", "@/util"),
        Some("src/util.js")
    );
    assert_eq!(resolve(&configs, "src/index.js", "@/gone"), None);

    let inherited = [
        ("jsconfig.json", r#"{"extends":"./config/base.json"}"#),
        (
            "config/base.json",
            r#"{"compilerOptions":{"paths":{"@/*":["../src/*"]}}}"#,
        ),
    ];
    assert_eq!(
        resolve(&inherited, "src/index.js", "@/util"),
        Some("src/util.js")
    );

    let base_url = [("jsconfig.json", r#"{"compilerOptions":{"baseUrl":"src"}}"#)];
    assert_eq!(
        resolve(&base_url, "src/index.js", "util"),
        Some("src/util.js")
    );

    let package_import = [
        ("package.json", r##"{"imports":{"#config":"./base.json"}}"##),
        ("jsconfig.json", r##"{"extends":"#config"}"##),
        ("base.json", JSCONFIG_PATHS),
    ];
    assert_eq!(
        resolve(&package_import, "src/index.js", "@/util"),
        Some("src/util.js")
    );
}

/// A broken `extends` value must not break the other imports, and the fallback
/// keeps the rule that a relative import uses no alias.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn a_broken_extends_target_keeps_the_other_imports() {
    let config = r#"{"extends":"./base.json","compilerOptions":{"paths":{"*":["./src/*"]}}}"#;
    let malformed = ("base.json", r#"{"compilerOptions": "#);
    for name in ["jsconfig.json", "tsconfig.json"] {
        for configs in [&[(name, config)][..], &[(name, config), malformed]] {
            let resolve = |from, specifier| resolve(configs, from, specifier);
            assert_eq!(resolve("src/index.js", "./util"), Some("src/util.js"));
            assert_eq!(resolve("test/index.js", "util"), Some("src/util.js"));
            assert_eq!(resolve("test/index.js", "./util"), None);
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn tsconfig_wins_over_jsconfig_in_one_directory() {
    let configs = [
        ("jsconfig.json", JSCONFIG_PATHS),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@/*":["./lib/*"]}}}"#,
        ),
    ];
    assert_eq!(
        resolve(&configs, "src/index.js", "@/util"),
        Some("lib/util.js")
    );
}

/// The nested package has its own aliases, so the config of the root does not
/// decide them. A nested `jsconfig.json` without aliases hides nothing.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn nested_jsconfig_decides_only_when_it_has_aliases() {
    let root = ("tsconfig.json", JSCONFIG_PATHS);
    let from = "packages/a/src/index.js";
    assert_eq!(
        resolve(
            &[root, ("packages/a/jsconfig.json", JSCONFIG_PATHS)],
            from,
            "@/util"
        ),
        Some("packages/a/src/util.js")
    );
    assert_eq!(
        resolve(
            &[
                root,
                (
                    "packages/a/jsconfig.json",
                    r#"{"compilerOptions":{"checkJs":true}}"#
                )
            ],
            from,
            "@/util"
        ),
        Some("src/util.js")
    );
}

/// The config that contains the file decides, not the nearest one.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn a_jsconfig_that_excludes_the_file_does_not_decide_its_aliases() {
    let nested = r#"{"include":["src"],"compilerOptions":{"paths":{"@/*":["./src/*"]}}}"#;
    let configs = [
        ("jsconfig.json", JSCONFIG_PATHS),
        ("packages/a/jsconfig.json", nested),
    ];
    assert_eq!(
        resolve(&configs, "packages/a/test/index.js", "@/util"),
        Some("src/util.js")
    );
    assert_eq!(
        resolve(&configs, "packages/a/src/index.js", "@/util"),
        Some("packages/a/src/util.js")
    );

    let other_target = r#"{"compilerOptions":{"paths":{"@/*":["./gone/*"]}}}"#;
    let configs = [
        ("jsconfig.json", other_target),
        ("packages/a/jsconfig.json", nested),
    ];
    assert_eq!(
        resolve(&configs, "packages/a/test/index.js", "@/util"),
        None
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn a_wildcard_alias_does_not_match_a_relative_import() {
    let configs = [(
        "jsconfig.json",
        r#"{"compilerOptions":{"paths":{"*":["./src/*"]}}}"#,
    )];
    assert_eq!(
        resolve(&configs, "test/index.js", "util"),
        Some("src/util.js")
    );
    assert_eq!(resolve(&configs, "test/index.js", "./util"), None);
}

/// An alias can reach a file that is not a module of the project. An alias
/// pattern can also match an installed package. TypeScript looks in
/// `node_modules` when no target of the pattern exists.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn aliases_reach_assets_and_do_not_hide_installed_packages() {
    let temp = tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    for (path, content) in [
        (
            "jsconfig.json",
            r#"{"compilerOptions":{"paths":{"@acme/*":["./src/*"]}}}"#,
        ),
        ("src/index.js", ""),
        ("src/data.json", "{}"),
        (
            "node_modules/@acme/ui/package.json",
            r#"{"name":"@acme/ui","main":"index.js"}"#,
        ),
        ("node_modules/@acme/ui/index.js", ""),
    ] {
        write_file(&root.join(path), content);
    }
    with_ctx_at_root_and_files(&root, &[], |ctx| {
        let from = root.join("src/index.js");
        let resolve =
            |specifier| super::resolve_specifier(ctx, &from, specifier, StyleImport::None);
        assert!(
            matches!(resolve("@acme/ui"), ResolveResult::NpmPackage(name) if name == "@acme/ui")
        );
        assert!(
            matches!(resolve("@acme/data.json"), ResolveResult::ExternalFile(path) if path == root.join("src/data.json"))
        );
        assert!(matches!(
            resolve("@acme/gone"),
            ResolveResult::Unresolvable(_)
        ));
    });
}

/// `assets/data.json` has the shape of a package subpath, but `baseUrl` or a
/// catch-all pattern gives a file of the project.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn a_base_url_asset_is_not_a_package() {
    for options in [r#""baseUrl":"src""#, r#""paths":{"*":["./src/*"]}"#] {
        let temp = tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        fs::create_dir_all(root.join("src/assets")).unwrap();
        fs::write(
            root.join("jsconfig.json"),
            format!(r#"{{"compilerOptions":{{{options}}}}}"#),
        )
        .unwrap();
        fs::write(root.join("src/index.js"), "").unwrap();
        let data = root.join("src/assets/data.json");
        fs::write(&data, "{}").unwrap();
        with_ctx_at_root_and_files(&root, &[], |ctx| {
            let result = super::resolve_specifier(
                ctx,
                &root.join("src/index.js"),
                "assets/data.json",
                StyleImport::None,
            );
            assert!(
                matches!(&result, ResolveResult::ExternalFile(path) if *path == data),
                "{options}: {result:?}"
            );
        });
    }
}
