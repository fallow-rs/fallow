//! Tests for the scope of `include` patterns in a referenced tsconfig.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use tempfile::tempdir;

use super::tests::{with_ctx_at_root, with_ctx_at_root_and_files};
use crate::resolve::ResolveResult;

/// Issue #3946: a referenced tsconfig whose `include` starts with `./`
/// applies to its files, so its `paths` alias for an asset outside the
/// analyzed file set keeps the file instead of a bare package name.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn referenced_tsconfig_paths_alias_resolves_existing_asset_file() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("app/javascript")).unwrap();
    fs::create_dir_all(root.join("app/assets/images")).unwrap();
    fs::write(root.join("app/javascript/index.ts"), "").unwrap();
    fs::write(root.join("app/assets/images/logo.png"), "").unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./tsconfig.app.json"}]}"#,
    )
    .unwrap();
    fs::write(
        root.join("tsconfig.app.json"),
        r#"{"compilerOptions":{"paths":{"@circle-assets/*":["./app/assets/*"]}},"include":["./app/javascript/**/*"]}"#,
    )
    .unwrap();
    let from_file = root.join("app/javascript/index.ts");

    with_ctx_at_root(root, |ctx| {
        let result = super::resolve_specifier(
            ctx,
            &from_file,
            "@circle-assets/images/logo.png",
            StyleImport::None,
        );
        let ResolveResult::ExternalFile(path) = result else {
            panic!("aliased asset must resolve to its file, got {result:?}");
        };
        assert_eq!(
            dunce::canonicalize(path).unwrap(),
            dunce::canonicalize(root.join("app/assets/images/logo.png")).unwrap()
        );

        let missing = super::resolve_specifier(
            ctx,
            &from_file,
            "@circle-assets/images/gone.png",
            StyleImport::None,
        );
        assert!(
            !matches!(missing, ResolveResult::ExternalFile(_)),
            "a missing aliased asset must not resolve, got {missing:?}"
        );
    });
}

/// A referenced tsconfig in a directory whose name holds glob syntax, such
/// as a Next.js `[id]` route segment, applies to its files. The directory is
/// literal text, so the config stays in the chain and its `paths` apply.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn referenced_tsconfig_in_glob_syntax_directory_applies_to_its_files() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let app = root.join("app/[id]");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(app.join("src/index.ts"), "").unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./app/[id]/tsconfig.app.json"}]}"#,
    )
    .unwrap();
    fs::write(
        app.join("tsconfig.app.json"),
        r#"{"compilerOptions":{"paths":{"@lib/*":["./src/*"]}},"include":["./src/**/*"]}"#,
    )
    .unwrap();
    let from_file = app.join("src/index.ts");

    with_ctx_at_root(root, |ctx| {
        let chain = super::local_tsconfig_chain(ctx, &from_file);
        assert!(
            chain
                .iter()
                .any(|path| path.ends_with("[id]/tsconfig.app.json")),
            "the referenced config must stay in the chain, got {chain:?}"
        );
        assert!(super::matches_nearest_tsconfig_path_alias(
            ctx,
            &from_file,
            "@lib/util"
        ));
    });
}

/// Glob syntax in the tsconfig directory matches only that literal
/// directory, while a wildcard in the entry keeps its glob meaning.
#[test]
fn glob_values_match_treats_tsconfig_directory_as_literal() {
    let include = [serde_json::json!("src/**/*.ts")];
    for dir in ["[id]", "{a,b}", "*", "?"] {
        let base = Path::new("/repo").join(dir);
        assert!(
            super::super::tsconfig_scope::glob_values_match(
                &base,
                &include,
                &base.join("src/index.ts")
            ),
            "a file under `{dir}` must match"
        );
    }
    let base = Path::new("/repo/[id]");
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/i/src/index.ts")
    ));
    let base = Path::new("/repo/{a,b}");
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/a/src/index.ts")
    ));
    let base = Path::new("/repo/*");
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/other/src/index.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/*/src/index.js")
    ));
}

/// A `..` entry leaves the tsconfig directory before glob syntax starts.
#[test]
fn glob_values_match_resolves_parent_segments_before_the_glob() {
    let include = [serde_json::json!("../shared/**/*.ts")];
    let base = Path::new("/repo/[id]/app");
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/[id]/shared/util.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/[id]/app/shared/util.ts")
    ));
}

/// A tsconfig in the file system root joins its entries without a second `/`.
#[test]
fn glob_values_match_handles_tsconfig_in_root_directory() {
    let include = [serde_json::json!("**/*")];
    assert!(super::super::tsconfig_scope::glob_values_match(
        Path::new("/"),
        &include,
        Path::new("/a/b.ts")
    ));
}

/// tsc reads only `*` and `?` as wildcards, so brackets and braces in an
/// entry, such as a Next.js `app/[id]` route segment, are literal text.
#[test]
fn glob_values_match_treats_brackets_and_braces_in_entry_as_literal() {
    let include = [
        serde_json::json!("app/[id]/**/*"),
        serde_json::json!("lib/{a,b}/*.ts"),
    ];
    let base = Path::new("/repo");
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/app/[id]/page.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/app/i/page.ts")
    ));
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/lib/{a,b}/x.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &include,
        Path::new("/repo/lib/a/x.ts")
    ));
}

/// tsc keeps `*` and `?` inside one path segment. Only `**/` crosses
/// directories.
#[test]
fn glob_values_match_keeps_single_star_in_one_segment() {
    let base = Path::new("/repo");
    let single = [serde_json::json!("src/*.ts")];
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &single,
        Path::new("/repo/src/a.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &single,
        Path::new("/repo/src/nested/a.ts")
    ));

    let recursive = [serde_json::json!("src/**/*.ts")];
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &recursive,
        Path::new("/repo/src/a.ts")
    ));
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &recursive,
        Path::new("/repo/src/nested/a.ts")
    ));

    let question = [serde_json::json!("src/?.ts")];
    assert!(super::super::tsconfig_scope::glob_values_match(
        base,
        &question,
        Path::new("/repo/src/a.ts")
    ));
    assert!(!super::super::tsconfig_scope::glob_values_match(
        base,
        &question,
        Path::new("/repo/src/a/b.ts")
    ));
}

/// Write an outer project with a `#testing/*` tsconfig alias and an inner
/// analysed root with the same alias in `package.json` `imports`. Both
/// projects hold `testing/commands.ts`. The inner root gets its own
/// tsconfig, which excludes `tool.ts`, only when `inner_tsconfig` is true.
/// The returned folders are canonical, as the CLI passes a canonical root.
fn write_nested_checkout(temp: &Path, inner_tsconfig: bool) -> (PathBuf, PathBuf) {
    let outer = dunce::canonicalize(temp).unwrap();
    let inner = outer.join("inner");
    fs::create_dir_all(outer.join("testing")).unwrap();
    fs::create_dir_all(inner.join("testing")).unwrap();
    let alias = r##"{"compilerOptions":{"paths":{"#testing/*":["./testing/*"]}}}"##;
    fs::write(outer.join("tsconfig.json"), alias).unwrap();
    if inner_tsconfig {
        fs::write(
            inner.join("tsconfig.json"),
            r##"{"compilerOptions":{"paths":{"#testing/*":["./testing/*"]}},"exclude":["tool.ts"]}"##,
        )
        .unwrap();
    }
    fs::write(
        inner.join("package.json"),
        r##"{"name":"inner","type":"module","imports":{"#testing/*":"./testing/*"}}"##,
    )
    .unwrap();
    fs::write(outer.join("testing/commands.ts"), "export const a = 1;\n").unwrap();
    fs::write(inner.join("testing/commands.ts"), "export const a = 1;\n").unwrap();
    fs::write(inner.join("tool.ts"), "").unwrap();
    (outer, inner)
}

/// Issue #6116: the project tsconfig excludes the importing file, so
/// `oxc_resolver` walks up to a tsconfig above the analysed root. That
/// tsconfig must not decide `paths` for a file inside the root. The alias
/// resolves to the file inside the root instead of the outer copy.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn tsconfig_above_root_does_not_decide_paths_for_excluded_file() {
    let temp = tempdir().unwrap();
    let (_, inner) = write_nested_checkout(temp.path(), true);
    let commands = inner.join("testing/commands.ts");
    let files = [(commands.as_path(), FileId(1))];

    with_ctx_at_root_and_files(&inner, &files, |ctx| {
        let result = super::resolve_specifier(
            ctx,
            &inner.join("tool.ts"),
            "#testing/commands.ts",
            StyleImport::None,
        );
        assert!(
            matches!(result, ResolveResult::InternalModule(FileId(1))),
            "alias must resolve inside the root, got {result:?}"
        );
    });
}

/// A root without its own tsconfig, such as a workspace package analysed
/// with `--root`, keeps the `paths` of the tsconfig above it.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn tsconfig_above_root_still_applies_when_root_has_no_tsconfig() {
    let temp = tempdir().unwrap();
    let (outer, inner) = write_nested_checkout(temp.path(), false);
    let commands = inner.join("testing/commands.ts");
    let files = [(commands.as_path(), FileId(1))];

    with_ctx_at_root_and_files(&inner, &files, |ctx| {
        let result = super::resolve_specifier(
            ctx,
            &inner.join("tool.ts"),
            "#testing/commands.ts",
            StyleImport::None,
        );
        let ResolveResult::ExternalFile(path) = result else {
            panic!("the outer tsconfig alias must still apply, got {result:?}");
        };
        assert_eq!(path, outer.join("testing/commands.ts"));
    });
}

/// A tsconfig above the root without `paths` must not change the result.
/// The project tsconfig excludes the importer and maps the alias to a file
/// that does not exist. The `package.json` `imports` entry still resolves it,
/// as it does when no tsconfig exists above the root.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn tsconfig_above_root_without_paths_keeps_package_imports() {
    let temp = tempdir().unwrap();
    let (outer, inner) = write_nested_checkout(temp.path(), true);
    fs::write(outer.join("tsconfig.json"), "{}").unwrap();
    fs::write(
        inner.join("tsconfig.json"),
        r##"{"compilerOptions":{"paths":{"#testing/*":["./missing/*"]}},"exclude":["tool.ts"]}"##,
    )
    .unwrap();
    let commands = inner.join("testing/commands.ts");
    let files = [(commands.as_path(), FileId(1))];

    with_ctx_at_root_and_files(&inner, &files, |ctx| {
        let result = super::resolve_specifier(
            ctx,
            &inner.join("tool.ts"),
            "#testing/commands.ts",
            StyleImport::None,
        );
        assert!(
            matches!(result, ResolveResult::InternalModule(FileId(1))),
            "package imports must resolve the alias, got {result:?}"
        );
    });
}

/// A solution tsconfig above the root that references a tsconfig inside the
/// root must not select that tsconfig. The project tsconfig does not
/// reference it, so its `paths` do not count.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn tsconfig_above_root_does_not_select_unreferenced_inner_config() {
    let temp = tempdir().unwrap();
    let (outer, inner) = write_nested_checkout(temp.path(), true);
    fs::write(
        outer.join("tsconfig.json"),
        r#"{"files":[],"include":[],"references":[{"path":"./inner/tsconfig.tools.json"}]}"#,
    )
    .unwrap();
    fs::write(
        inner.join("tsconfig.tools.json"),
        r##"{"compilerOptions":{"paths":{"#testing/*":["./wrong/*"]}},"files":["tool.ts"]}"##,
    )
    .unwrap();
    fs::create_dir_all(inner.join("wrong")).unwrap();
    fs::write(inner.join("wrong/commands.ts"), "export const a = 1;\n").unwrap();
    let commands = inner.join("testing/commands.ts");
    let wrong = inner.join("wrong/commands.ts");
    let files = [
        (commands.as_path(), FileId(1)),
        (wrong.as_path(), FileId(2)),
    ];

    with_ctx_at_root_and_files(&inner, &files, |ctx| {
        let result = super::resolve_specifier(
            ctx,
            &inner.join("tool.ts"),
            "#testing/commands.ts",
            StyleImport::None,
        );
        assert!(
            matches!(result, ResolveResult::InternalModule(FileId(1))),
            "the unreferenced inner config must not decide paths, got {result:?}"
        );
    });
}
