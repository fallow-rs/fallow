//! A package script such as `tsc -p types/` type-checks the files that the
//! `include` and `files` of `types/tsconfig.json` select. These files have
//! no importer, so they must be entry points (issue #5627). A project that
//! emits into an `outDir` and a project in a directory with a named
//! `package.json` add no entry points. A `package.json` without a `name`
//! only sets the module format. A project with an `include` pattern or a
//! `files` path outside its config directory checks a part of the package
//! source and adds no entry points at all (issue #5672). A pattern that
//! leaves the config directory and comes back into it stays inside.

use std::path::Path;

use super::common::{create_config, create_production_config, fixture_path};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent directory");
        }
        std::fs::write(path, content).expect("write fixture file");
    }
}

fn sorted_unused_files(
    results: &fallow_core::results::AnalysisResults,
    root: &Path,
) -> Vec<String> {
    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort();
    unused_files
}

#[test]
fn tsc_project_files_become_entry_points() {
    let root = fixture_path("tsc-project-directory");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort();
    assert_eq!(
        unused_files,
        vec![
            "checks/other.ts",
            "decl-build/src/declared.ts",
            "files-escape/check.ts",
            "lib-build/src/built.ts",
            "packages/pkg/src/pkg.ts",
            "src/core/stale.ts",
            "src/orphan.ts",
            "types/deep/snapshots/snap.ts",
            "types/fixtures/stale.ts",
            "types/notes.js",
        ],
        "files that a type-check project selects must be entry points; \
         excluded files, files of a build or package project, and files \
         of a project that reaches outside its config directory must stay unused"
    );
}

#[test]
fn tsc_project_of_package_source_adds_no_entry_points() {
    let root = fixture_path("tsc-project-directory");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_members: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|m| (m.member.parent_name.as_str(), m.member.member_name.as_str()))
        .collect();
    assert!(
        unused_members.contains(&("Engine", "start")),
        "a file of a project that also includes ../shared is package source, \
         not an entry point, so its unused class members must report: {unused_members:?}"
    );

    let unused_exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|export| export.export.export_name.as_str())
        .collect();
    assert!(
        unused_exports.contains(&"unusedEngineFlag"),
        "an export of package source that no module imports must report: {unused_exports:?}"
    );
}

/// A file of a `tsc -p` project that a module from outside the project
/// imports by name is a module of the program, so its unused exports and
/// class members report (issue #5673). Unlike a fixture file, its default
/// export also needs an importer. A file that such a checked file imports by
/// name reports too. A file that a fixture pattern also seeds keeps its
/// default export used, as a fixture file does. A project file that no module
/// imports, a file that only another file of the project imports, and a
/// file that only a dynamic import loads keep public exports.
#[test]
fn tsc_project_file_with_a_named_importer_checks_its_exports() {
    let root = fixture_path("tsc-project-imported-files");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| &finding.export)
        .chain(results.unused_types.iter().map(|finding| &finding.export))
        .map(|export| {
            let path = export
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&export.path)
                .to_string_lossy()
                .replace('\\', "/");
            format!("{path}:{}", export.export_name)
        })
        .collect();
    unused_exports.sort();
    assert_eq!(
        unused_exports,
        vec![
            "scripts/format.ts:unusedFormatFlag",
            "scripts/releaseUtils.ts:default",
            "scripts/releaseUtils.ts:unusedReleaseHelper",
            "scripts/types.ts:UnusedReleaseType",
        ],
        "a project file with a named importer outside the project must report \
         its unused exports; a project file with no importer, with only an \
         importer of the project, or with a dynamic importer keeps public exports"
    );

    let unused_members: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|m| (m.member.parent_name.as_str(), m.member.member_name.as_str()))
        .collect();
    assert_eq!(
        unused_members,
        vec![("Releaser", "unusedStep")],
        "a class of an imported project file must report its unused members"
    );
    assert!(
        results.unused_files.is_empty(),
        "every project file stays reachable: {:?}",
        results.unused_files
    );
}

/// `tsrs` is a native port of the TypeScript compiler with the same `-p`
/// and `-b` flags. A `tsrs -p types` script type-checks the files of
/// `types/tsconfig.json`, so these files are entry points (issue #5898).
#[test]
fn tsrs_project_files_become_entry_points() {
    let root = fixture_path("tsrs-project-directory");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(
        unused_files,
        vec!["src/orphan.ts"],
        "the files that a `tsrs -p` project selects must be entry points"
    );
}

#[test]
fn named_private_dts_test_package_becomes_entry_points() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "test-dts-only": "tsc -p packages-private/dts-test/tsconfig.json --noEmit"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "packages-private/dts-test/package.json",
                r#"{ "name": "@acme/dts-test", "private": true }"#,
            ),
            (
                "packages-private/dts-test/tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["./*"] }"#,
            ),
            (
                "packages-private/dts-test/ref.test-d.ts",
                "export type RefCheck = string;\n",
            ),
            (
                "packages-private/dts-test/component.ts",
                "export type ComponentCheck = { id: number };\n",
            ),
            ("src/index.ts", "export const version = '1.0.0';\n"),
            ("src/orphan.ts", "export const dead = 1;\n"),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec!["src/orphan.ts"],
        "a named private dts-test package targeted by `tsc -p` must seed its included type tests"
    );
}

#[test]
fn root_no_emit_tsconfig_test_covers_test_types_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "test:types": "tsc -p tsconfig.test.json --noEmit"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "strict": true }, "include": ["src"] }"#,
            ),
            (
                "tsconfig.test.json",
                r#"{
                    "extends": "./tsconfig.json",
                    "compilerOptions": { "noEmit": true },
                    "include": ["test/types/**/*"]
                }"#,
            ),
            ("src/index.ts", "export const app = 1;\n"),
            ("src/dead.ts", "export const dead = 2;\n"),
            (
                "test/types/response.ts",
                "export type ResponseCheck = { ok: boolean };\n",
            ),
            (
                "test/types/nested/route.ts",
                "export type RouteCheck = string;\n",
            ),
            ("test/dead-helper.ts", "export const deadHelper = 3;\n"),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec!["src/dead.ts", "test/dead-helper.ts"],
        "a root no-emit tsconfig targeting test/types/**/* must seed those type tests without exempting dead source or helpers"
    );
}

#[test]
fn root_tsc_no_emit_covers_test_d_files_without_exempting_src() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "typecheck": "tsc --noEmit"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{
                    "compilerOptions": { "declaration": true, "outDir": "dist" },
                    "include": ["src", "test"],
                    "exclude": ["test/ignored"]
                }"#,
            ),
            ("src/index.ts", "export const main = 1;\n"),
            ("src/dead.ts", "export const dead = 2;\n"),
            ("test/h3.test-d.ts", "export type H3Check = number;\n"),
            ("test/jsx.test-d.tsx", "export type JsxCheck = string;\n"),
            ("test/dead-helper.ts", "export const deadHelper = 3;\n"),
            (
                "test/ignored/skipped.test-d.ts",
                "export type Skipped = boolean;\n",
            ),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec![
            "src/dead.ts",
            "test/dead-helper.ts",
            "test/ignored/skipped.test-d.ts",
        ],
        "root `tsc --noEmit` must seed included .test-d.ts and .test-d.tsx files while keeping ordinary dead src/test files and excluded files unused"
    );
}

#[test]
fn unreferenced_tsconfig_does_not_seed_type_test_entries() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "build": "echo ok"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.unused.json",
                r#"{
                    "compilerOptions": { "noEmit": true },
                    "include": ["test/types/**/*"]
                }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            (
                "test/types/unreferenced.ts",
                "export type Unreferenced = string;\n",
            ),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec!["test/types/unreferenced.ts"],
        "a tsconfig that no script invokes must not seed type-test entry points"
    );
}

#[test]
fn production_mode_does_not_seed_compiler_selected_type_tests() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "build": "tsc --noEmit && tsc -p packages-private/dts-test",
                        "test:types": "tsc -p tsconfig.test.json --noEmit"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["src", "test"] }"#,
            ),
            (
                "tsconfig.test.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["test/types/**/*"] }"#,
            ),
            (
                "packages-private/dts-test/package.json",
                r#"{ "name": "@acme/dts-test", "private": true }"#,
            ),
            (
                "packages-private/dts-test/tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["./*"] }"#,
            ),
            (
                "packages-private/dts-test/ref.test-d.ts",
                "export type RefCheck = string;\n",
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("src/extra.test-d.ts", "export type ExtraCheck = number;\n"),
            ("test/types/response.ts", "export type Res = string;\n"),
        ],
    );

    let dev_config = create_config(tmp.path().to_path_buf());
    let dev_results = crate::run(&dev_config).expect("dev analysis should succeed");
    assert!(
        dev_results.unused_files.is_empty(),
        "non-production analysis must recognize all compiler-selected type tests: {:?}",
        sorted_unused_files(&dev_results, &dev_config.root)
    );

    let prod_config = create_production_config(tmp.path().to_path_buf());
    let prod_results = crate::run(&prod_config).expect("production analysis should succeed");
    assert_eq!(
        sorted_unused_files(&prod_results, &prod_config.root),
        vec![
            "packages-private/dts-test/ref.test-d.ts",
            "src/extra.test-d.ts",
        ],
        "production mode must not treat compiler-selected type tests as production entry points"
    );

    let mut cached_config = create_config(tmp.path().to_path_buf());
    cached_config.runtime = cached_config
        .runtime
        .with_value(fallow_config::ResolvedConfigFlags::NO_CACHE, false);
    let cold = crate::run(&cached_config).expect("cold cached analysis should succeed");
    let warm = crate::run(&cached_config).expect("warm cached analysis should succeed");
    assert_eq!(
        sorted_unused_files(&cold, &cached_config.root),
        sorted_unused_files(&warm, &cached_config.root),
        "cold and warm cache runs must produce identical unused-file results"
    );
}

#[test]
fn root_no_emit_config_does_not_exempt_runtime_package_named_dts_test() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "test:types": "tsc -p tsconfig.test.json --noEmit"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.test.json",
                r#"{
                    "compilerOptions": { "noEmit": true },
                    "include": [
                        "packages/dts-test/src/**/*",
                        "packages/public-pkg/dts-test/src/**/*"
                    ]
                }"#,
            ),
            (
                "packages/dts-test/package.json",
                r#"{ "name": "@acme/dts-test", "private": true, "main": "src/index.ts" }"#,
            ),
            ("packages/dts-test/src/index.ts", "export const ok = 1;\n"),
            ("packages/dts-test/src/dead.ts", "export const dead = 2;\n"),
            (
                "packages/public-pkg/dts-test/package.json",
                r#"{ "name": "public-dts-test", "private": false }"#,
            ),
            (
                "packages/public-pkg/dts-test/src/dead.ts",
                "export const deadPublic = 3;\n",
            ),
            ("src/index.ts", "export const root = 1;\n"),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused = sorted_unused_files(&results, &config.root);
    assert!(
        unused.contains(&"packages/dts-test/src/dead.ts".to_string()),
        "a runtime package named dts-test must not have its dead source exempted by a root tsconfig: {unused:?}"
    );
    assert!(
        unused.contains(&"packages/public-pkg/dts-test/src/dead.ts".to_string()),
        "a non-private package named dts-test must not have its dead source exempted by a root tsconfig: {unused:?}"
    );
}

#[test]
fn cli_no_emit_override_seeds_root_test_types_despite_inherited_emit_options() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "test:types": "tsc -p tsconfig.test.json --noEmit",
                        "build:types": "tsc -p types --noEmit false"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{
                    "compilerOptions": { "outDir": "dist", "declaration": true },
                    "include": ["src"]
                }"#,
            ),
            (
                "tsconfig.test.json",
                r#"{
                    "extends": "./tsconfig.json",
                    "include": ["test/types/**/*"]
                }"#,
            ),
            (
                "types/tsconfig.json",
                r#"{
                    "compilerOptions": { "noEmit": true, "outDir": "dist" },
                    "include": ["./*"]
                }"#,
            ),
            ("types/built.ts", "export type Built = string;\n"),
            ("src/index.ts", "export const app = 1;\n"),
            ("src/dead.ts", "export const dead = 2;\n"),
            ("test/types/check.ts", "export type Check = number;\n"),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec!["src/dead.ts", "types/built.ts"],
        "CLI `--noEmit` must override inherited emit options, and `--noEmit false` must disable noEmit"
    );
}

#[test]
fn root_include_and_exclude_globs_preserve_compiler_selection() {
    // 1. `test/*l.ts` does not match `test/val.test-d.ts` in tsc.
    let tmp_mismatch = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp_mismatch.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": { "typecheck": "tsc --noEmit" },
                    "devDependencies": { "typescript": "^5.0.0" }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["test/*l.ts"] }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("test/val.test-d.ts", "export type Val = string;\n"),
        ],
    );
    let cfg = create_config(tmp_mismatch.path().to_path_buf());
    let res = crate::run(&cfg).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&res, &cfg.root),
        vec!["test/val.test-d.ts"],
        "`test/*l.ts` must not seed `test/val.test-d.ts`"
    );

    // 2. `test/*.ts*` matches `test/val.test-d.ts` and `test/val.test-d.tsx` in tsc.
    let tmp_match = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp_match.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": { "typecheck": "tsc --noEmit" },
                    "devDependencies": { "typescript": "^5.0.0" }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["test/*.ts*"] }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("test/val.test-d.ts", "export type Val = string;\n"),
            ("test/dead.ts", "export const dead = 1;\n"),
        ],
    );
    let cfg = create_config(tmp_match.path().to_path_buf());
    let res = crate::run(&cfg).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&res, &cfg.root),
        vec!["test/dead.ts"],
        "`test/*.ts*` must seed `test/val.test-d.ts` without exempting `test/dead.ts`"
    );

    // 3. `exclude: ["."]` excludes all files under root.
    let tmp_exclude = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp_exclude.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": { "typecheck": "tsc --noEmit" },
                    "devDependencies": { "typescript": "^5.0.0" }
                }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "noEmit": true }, "include": ["test/**/*"], "exclude": ["."] }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("test/val.test-d.ts", "export type Val = string;\n"),
        ],
    );
    let cfg = create_config(tmp_exclude.path().to_path_buf());
    let res = crate::run(&cfg).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&res, &cfg.root),
        vec!["test/val.test-d.ts"],
        "`exclude: [\".\"]` must exclude root files"
    );
}

#[test]
fn informational_and_clean_tsc_commands_do_not_seed_entries() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_files(
        tmp.path(),
        &[
            (
                "package.json",
                r#"{
                    "name": "repo",
                    "private": true,
                    "main": "src/index.ts",
                    "scripts": {
                        "debug:config": "tsc -p tsconfig.test.json --showConfig",
                        "debug:files": "tsc -p tsconfig.test.json --listFilesOnly",
                        "clean:types": "tsc -b tsconfig.test.json --clean"
                    },
                    "devDependencies": {
                        "typescript": "^5.0.0"
                    }
                }"#,
            ),
            (
                "tsconfig.test.json",
                r#"{
                    "compilerOptions": { "noEmit": true },
                    "include": ["test/types/**/*"]
                }"#,
            ),
            ("src/index.ts", "export const ok = 1;\n"),
            ("test/types/check.ts", "export type Check = string;\n"),
        ],
    );

    let config = create_config(tmp.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        sorted_unused_files(&results, &config.root),
        vec!["test/types/check.ts"],
        "informational (`--showConfig`, `--listFilesOnly`) and `--clean` tsc commands must not seed entry points"
    );
}
