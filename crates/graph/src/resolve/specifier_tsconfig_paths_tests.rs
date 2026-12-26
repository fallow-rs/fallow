//! The tsconfig `paths` fallback picks one pattern and falls back to
//! `baseUrl`, as TypeScript does.

use std::fs;

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use tempfile::tempdir;

use super::tests::with_ctx_at_root_and_files;
use crate::resolve::ResolveResult;
use crate::resolve::package_credit::nearest_tsconfig_alias_targets;

use super::{path_alias_capture, path_alias_specificity, select_path_alias};

/// A `paths` map that has no pattern for the specifier does not stop the
/// `baseUrl` lookup.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn base_url_resolves_after_paths_has_no_matching_pattern() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/lib")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"baseUrl":"src","paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(root.join("src/lib/util.ts"), "export {};").unwrap();
    let from_file = root.join("src/index.ts");
    let util = root.join("src/lib/util.ts");
    let files = [(util.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "lib/util", StyleImport::None);
        assert!(
            matches!(result, Some(ResolveResult::InternalModule(FileId(1)))),
            "got {result:?}"
        );
    });
}

/// TypeScript uses only the matching pattern with the longest prefix. A
/// pattern with a shorter prefix and a longer suffix does not win, and its
/// targets are not tried.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn paths_use_only_the_pattern_with_the_longest_prefix() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(root.join("b/pp")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@a*.styles":["b/*.styles"],"@app/*":["a/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("index.ts"), "").unwrap();
    fs::write(root.join("a/x.styles.ts"), "export {};").unwrap();
    fs::write(root.join("b/pp/x.styles.ts"), "export {};").unwrap();
    fs::create_dir_all(root.join("b/pp/pp")).unwrap();
    fs::write(root.join("b/pp/pp/x.styles.ts"), "export {};").unwrap();
    let from_file = root.join("index.ts");
    let a = root.join("a/x.styles.ts");
    let b = root.join("b/pp/x.styles.ts");
    let files = [(a.as_path(), FileId(1)), (b.as_path(), FileId(2))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let result = super::try_nearest_tsconfig_path_alias(
            ctx,
            &from_file,
            "@app/x.styles",
            StyleImport::None,
        );
        assert!(
            matches!(result, Some(ResolveResult::InternalModule(FileId(1)))),
            "got {result:?}"
        );
        let missing = super::try_nearest_tsconfig_path_alias(
            ctx,
            &from_file,
            "@app/pp/x.styles",
            StyleImport::None,
        );
        assert!(
            missing.is_none(),
            "a miss of the selected pattern must not try another pattern, got {missing:?}"
        );
        let targets = nearest_tsconfig_alias_targets(ctx, &from_file, "@app/x.styles");
        assert!(!targets.is_empty());
        assert!(
            targets
                .iter()
                .all(|target| target.starts_with(root.join("a"))),
            "only the targets of the selected pattern get credit, got {targets:?}"
        );
    });
}

#[test]
fn path_alias_capture_takes_the_text_at_the_wildcard() {
    assert_eq!(
        path_alias_capture("@/*", "@/components/Button"),
        Some("components/Button")
    );
    assert_eq!(
        path_alias_capture("@app/*/test", "@app/foo/bar/test"),
        Some("foo/bar")
    );
    assert_eq!(path_alias_capture("@/*", "@"), None);
    assert_eq!(path_alias_capture("*", "shared"), Some("shared"));
    assert_eq!(path_alias_capture("$lib", "$lib"), Some(""));
    assert_eq!(path_alias_capture("$lib", "$lib/utils"), None);
}

#[test]
fn path_alias_specificity_ranks_exact_then_prefix_length() {
    assert_eq!(path_alias_specificity("$lib"), usize::MAX);
    assert_eq!(path_alias_specificity("@app/*"), "@app/".len());
    assert_eq!(path_alias_specificity("@a*.styles"), "@a".len());
    assert_eq!(path_alias_specificity("*"), 0);
}

#[test]
fn select_path_alias_prefers_exact_then_longest_prefix_then_first() {
    let patterns: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
        r#"{"*":["any/*"],"@app/*":["first/*"],"@app/*.ts":["second/*"],"@app/x":["exact"]}"#,
    )
    .unwrap();
    let pick =
        |specifier: &'static str| select_path_alias(&patterns, specifier).map(|(p, c, _)| (p, c));
    assert_eq!(pick("@app/x"), Some(("@app/x", "")));
    assert_eq!(pick("@app/y.ts"), Some(("@app/*", "y.ts")));
    assert_eq!(pick("lodash"), Some(("*", "lodash")));
}

/// The `baseUrl` fallback after a `paths` miss reads only the config that
/// sets `paths`, as TypeScript reads one config for a file.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn paths_miss_without_base_url_does_not_use_another_config() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/lib")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}},"references":[{"path":"./tsconfig.lib.json"}]}"#,
    )
    .unwrap();
    fs::write(
        root.join("tsconfig.lib.json"),
        r#"{"compilerOptions":{"baseUrl":"src"},"include":["*.ts"]}"#,
    )
    .unwrap();
    fs::write(root.join("index.ts"), "").unwrap();
    fs::write(root.join("src/lib/util.ts"), "export {};").unwrap();
    let from_file = root.join("index.ts");
    let util = root.join("src/lib/util.ts");
    let files = [(util.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "lib/util", StyleImport::None);
        assert!(result.is_none(), "got {result:?}");
    });
}

/// Self-referential `package.json` `module` and `main` fields pointing to `.`
/// must terminate instead of hanging in exponential recursion, while still
/// allowing fallback to `index.ts` when present.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_self_dot_package_json_terminates() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/loop")).unwrap();
    fs::create_dir_all(root.join("src/with-index")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(
        root.join("src/loop/package.json"),
        r#"{"module":".","main":"."}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/with-index/package.json"),
        r#"{"module":".","main":"."}"#,
    )
    .unwrap();
    fs::write(root.join("src/with-index/index.ts"), "export {};").unwrap();
    let from_file = root.join("src/index.ts");
    let index_file = root.join("src/with-index/index.ts");
    let files = [(index_file.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let missing =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/loop", StyleImport::None);
        assert!(missing.is_none(), "got {missing:?}");

        let resolved = super::try_nearest_tsconfig_path_alias(
            ctx,
            &from_file,
            "@/with-index",
            StyleImport::None,
        );
        assert!(
            matches!(resolved, Some(ResolveResult::InternalModule(FileId(1)))),
            "got {resolved:?}"
        );
    });
}

/// An empty `main` field in a directory `package.json` resolves to the same
/// path and must not overflow the stack.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_empty_main_package_json_terminates() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/empty")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(root.join("src/empty/package.json"), r#"{"main":""}"#).unwrap();
    let from_file = root.join("src/index.ts");

    with_ctx_at_root_and_files(root, &[], |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/empty", StyleImport::None);
        assert!(result.is_none(), "got {result:?}");
    });
}

/// Mutually recursive `package.json` entries across directories must terminate,
/// while valid multi-hop `package.json` directory chains still resolve.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_mutual_cycle_terminates_and_valid_chain_resolves() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/a")).unwrap();
    fs::create_dir_all(root.join("src/b")).unwrap();
    fs::create_dir_all(root.join("src/pkg/dist")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(
        root.join("src/a/package.json"),
        r#"{"module":"../b","main":"../b"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/b/package.json"),
        r#"{"module":"../a","main":"../a"}"#,
    )
    .unwrap();
    fs::write(root.join("src/pkg/package.json"), r#"{"main":"./dist"}"#).unwrap();
    fs::write(
        root.join("src/pkg/dist/package.json"),
        r#"{"module":"./entry.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/pkg/dist/entry.ts"), "export {};").unwrap();
    let from_file = root.join("src/index.ts");
    let entry_file = root.join("src/pkg/dist/entry.ts");
    let files = [(entry_file.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let cycle =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/a", StyleImport::None);
        assert!(cycle.is_none(), "got {cycle:?}");

        let valid =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/pkg", StyleImport::None);
        assert!(
            matches!(valid, Some(ResolveResult::InternalModule(FileId(1)))),
            "got {valid:?}"
        );
    });
}

/// A directory symlink pointing back to `.` referenced by `package.json`
/// `main` must not loop.
#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_symlink_self_loop_terminates() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let dir = root.join("src/sym");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(dir.join("package.json"), r#"{"main":"./self"}"#).unwrap();
    std::os::unix::fs::symlink(".", dir.join("self")).unwrap();
    let from_file = root.join("src/index.ts");

    with_ctx_at_root_and_files(root, &[], |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/sym", StyleImport::None);
        assert!(result.is_none(), "got {result:?}");
    });
}

/// A `package.json` directory chain deeper than the recursion cap terminates
/// cleanly without exhausting the stack.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_deep_chain_terminates_at_depth_limit() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();

    let mut current = root.join("src/deep");
    for hop in 0..12 {
        fs::create_dir_all(&current).unwrap();
        let next_name = format!("d{hop}");
        fs::write(
            current.join("package.json"),
            format!(r#"{{"main":"./{next_name}"}}"#),
        )
        .unwrap();
        current = current.join(next_name);
    }
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join("entry.ts"), "export {};").unwrap();
    fs::write(current.join("package.json"), r#"{"main":"./entry.ts"}"#).unwrap();

    let from_file = root.join("src/index.ts");
    let leaf = current.join("entry.ts");
    let files = [(leaf.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/deep", StyleImport::None);
        assert!(
            result.is_none(),
            "expected depth cap to stop at hop 8, got {result:?}"
        );
    });
}

/// When `package.json` has a dead `module` target and a valid `main` target,
/// resolution falls through to `main`.
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn alias_directory_dead_module_falls_through_to_live_main() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src/pkg/cjs")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@/*":["src/*"]}}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "").unwrap();
    fs::write(
        root.join("src/pkg/package.json"),
        r#"{"module":"./missing.mjs","main":"./cjs/entry.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/pkg/cjs/entry.ts"), "export {};").unwrap();

    let from_file = root.join("src/index.ts");
    let entry = root.join("src/pkg/cjs/entry.ts");
    let files = [(entry.as_path(), FileId(1))];

    with_ctx_at_root_and_files(root, &files, |ctx| {
        let result =
            super::try_nearest_tsconfig_path_alias(ctx, &from_file, "@/pkg", StyleImport::None);
        assert!(
            matches!(result, Some(ResolveResult::InternalModule(FileId(1)))),
            "got {result:?}"
        );
    });
}

/// Directory symlinks `a -> .`, `b -> .`, and `c -> .` in `tsconfig.json`
/// `references` must collapse by canonical parent directory instead of
/// expanding exponentially.
#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn collect_local_tsconfig_chain_terminates_on_symlink_reference_cycle() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/index.ts"), "export {};").unwrap();
    std::os::unix::fs::symlink(".", root.join("a")).unwrap();
    std::os::unix::fs::symlink(".", root.join("b")).unwrap();
    std::os::unix::fs::symlink(".", root.join("c")).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        format!(
            r#"{{"include":["{}/**/*"],"references":[{{"path":"./a"}},{{"path":"./b"}},{{"path":"./c"}}]}}"#,
            root.display()
        ),
    )
    .unwrap();

    let from_file = root.join("src/index.ts");
    with_ctx_at_root_and_files(root, &[], |ctx| {
        let chain = super::local_tsconfig_chain(ctx, &from_file);
        assert_eq!(
            chain.len(),
            1,
            "expected canonical parent dedup, got {chain:?}"
        );
    });
}

/// Two package directories sharing one symlinked `tsconfig.json` file must
/// stay distinct in the local tsconfig chain so each resolves paths relative
/// to its own package directory.
#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn collect_local_tsconfig_chain_keeps_distinct_dirs_sharing_symlinked_tsconfig() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("shared")).unwrap();
    fs::create_dir_all(root.join("pkg-a")).unwrap();
    fs::create_dir_all(root.join("pkg-b")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/index.ts"), "export {};").unwrap();
    fs::write(
        root.join("shared/tsconfig.base.json"),
        r#"{"include":["../src/**/*"]}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(
        "../shared/tsconfig.base.json",
        root.join("pkg-a/tsconfig.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        "../shared/tsconfig.base.json",
        root.join("pkg-b/tsconfig.json"),
    )
    .unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./pkg-a"},{"path":"./pkg-b"}]}"#,
    )
    .unwrap();

    let from_file = root.join("src/index.ts");
    with_ctx_at_root_and_files(root, &[], |ctx| {
        let chain = super::local_tsconfig_chain(ctx, &from_file);
        assert_eq!(
            chain.as_ref(),
            &[
                root.join("pkg-a/tsconfig.json"),
                root.join("pkg-b/tsconfig.json"),
            ],
            "both package directories sharing a symlinked tsconfig must remain in chain"
        );
    });
}
