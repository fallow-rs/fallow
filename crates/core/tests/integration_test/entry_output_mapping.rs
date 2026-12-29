use std::path::Path;

use super::common::create_config;

fn write_package(root: &Path, with_outputs: bool) {
    std::fs::create_dir_all(root.join("source")).expect("source directory");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "configured-output-package",
            "main": "./distribution/index.js",
            "types": "./distribution/index.d.ts",
            "exports": {
                ".": {
                    "types": "./distribution/index.d.ts",
                    "import": "./distribution/index.js"
                }
            }
        }"#,
    )
    .expect("package manifest");
    std::fs::write(
        root.join("tsconfig.build.json"),
        r#"{
            "compilerOptions": {
                "rootDir": "./source",
                "outDir": "./distribution"
            },
            "include": ["source"]
        }"#,
    )
    .expect("TypeScript config");
    std::fs::write(
        root.join("source/index.ts"),
        "export const publicValue = 1;\n",
    )
    .expect("source entry");
    std::fs::write(
        root.join("source/internal.ts"),
        "export const internalValue = 1;\n",
    )
    .expect("unrelated source file");

    if with_outputs {
        std::fs::create_dir_all(root.join("distribution")).expect("output directory");
        std::fs::write(
            root.join("distribution/index.js"),
            "export const publicValue = 1;\n",
        )
        .expect("generated JavaScript entry");
        std::fs::write(
            root.join("distribution/index.d.ts"),
            "export declare const publicValue: 1;\n",
        )
        .expect("generated declaration entry");
    }
}

fn unused_paths(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    unused_paths_in(root, &results)
}

fn unused_paths_in(root: &Path, results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unused_files
        .iter()
        .filter_map(|unused| {
            unused
                .file
                .path
                .strip_prefix(root)
                .ok()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}

#[test]
fn nested_output_formats_keep_only_the_matching_source_entries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"exports":{
            "./hono":"./dist/esm/hono.js",
            "./foo":"./dist/cjs/foo.cjs",
            "./bar":"./build/esm/bar.mjs",
            "./tools/*":"./build/cjs/tools/*.js",
            "./commands/*":"./lib/esm/commands/*.js",
            "./adapters/*":"./dist/cjs/esm/adapters/*.cjs",
            "./view/*":"./dist/esm/view/*.js"
        }}"#,
    )
    .unwrap();
    for file in [
        "src/hono.ts",
        "src/foo.ts",
        "src/bar/index.ts",
        "src/tools/one.ts",
        "src/commands/run.ts",
        "src/esm/adapters/client.ts",
        "src/esm/view/card.ts",
        "src/view/card.ts",
        "src/internal.ts",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "export const value = 1;").unwrap();
    }

    let mut unused = unused_paths(root);
    unused.sort();
    assert_eq!(unused, ["src/internal.ts", "src/view/card.ts"]);
}

#[test]
fn svelte_package_wildcards_use_only_the_library_tree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (file, contents) in [
        ("package.json", r#"{"workspaces":["packages/*"]}"#),
        (
            "packages/ui/package.json",
            r#"{"name":"ui","devDependencies":{"@sveltejs/package":"*"},
            "exports":{"./*":"./dist/*.svelte","./icons/*":"./dist/icons/*"}}"#,
        ),
        (
            "packages/ui/src/lib/Card.svelte",
            r"<script>
                import { label, fallback, count, fallbackCount } from './values';
            </script>
            {#each items as { label = fallback }}{label}{/each}
            {#await p then { count = fallbackCount }}{count}{/await}",
        ),
        (
            "packages/ui/src/lib/values.ts",
            "export const label = '', fallback = 'n/a', count = 0, fallbackCount = 1;",
        ),
        (
            "packages/ui/src/lib/icons/nested/icon.ts",
            "export const icon = 1;",
        ),
        ("packages/ui/src/lib/private.ts", "export const hidden = 1;"),
        ("packages/ui/src/Demo.svelte", "<div/>"),
        ("packages/ui/src/icons/demo.ts", "export const demo = 1;"),
        (
            "packages/chart/package.json",
            r#"{"name":"chart","scripts":{"prepack":"svelte-package --input src"},
                "exports":{"./*":"./dist/*.svelte"}}"#,
        ),
        ("packages/chart/src/Plot.svelte", "<div/>"),
        ("packages/chart/src/lib/Chart.svelte", "<div/>"),
        (
            "packages/dual/package.json",
            r#"{"name":"dual","exports":{".":{"svelte":"./dist/esm/index.js"},
                "./adapters/*":"./dist/esm/adapters/*.js"}}"#,
        ),
        ("packages/dual/src/index.ts", "export const entry = 1;"),
        (
            "packages/dual/src/adapters/client.ts",
            "export const client = 1;",
        ),
        (
            "packages/dual/src/lib/private.ts",
            "export const hidden = 1;",
        ),
        (
            "packages/plain/package.json",
            r#"{"name":"plain","exports":{"./icons/*":"./dist/icons/*"}}"#,
        ),
        (
            "packages/plain/src/icons/public.ts",
            "export const icon = 1;",
        ),
        (
            "packages/plain/src/lib/icons/private.ts",
            "export const hidden = 1;",
        ),
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let results = crate::run(&create_config(root.to_path_buf())).unwrap();
    let mut unused = unused_paths_in(root, &results);
    unused.sort();
    assert_eq!(
        unused,
        [
            "packages/dual/src/lib/private.ts",
            "packages/plain/src/lib/icons/private.ts",
            "packages/ui/src/Demo.svelte",
            "packages/ui/src/icons/demo.ts",
            "packages/ui/src/lib/private.ts",
        ]
    );
    let mut exports: Vec<_> = results
        .unused_exports
        .iter()
        .filter(|finding| finding.export.path.ends_with("values.ts"))
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    exports.sort_unstable();
    assert_eq!(exports, ["count", "label"]);
}

#[test]
fn generated_package_entries_resolve_to_configured_source_and_keep_internal_files_private() {
    for with_outputs in [true, false] {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        write_package(root, with_outputs);

        let unused = unused_paths(root);
        assert!(
            !unused.iter().any(|path| path == "source/index.ts"),
            "package exports should keep the configured source entry reachable with outputs present={with_outputs}, unused files: {unused:?}"
        );
        assert!(
            unused.iter().any(|path| path == "source/internal.ts"),
            "mapping one public output must not expose unrelated source files, unused files: {unused:?}"
        );
    }
}

fn write_declaration_only_package(root: &Path, with_output: bool) {
    std::fs::create_dir_all(root.join("source")).expect("source directory");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "declaration-only-package",
            "types": "./types/index.d.ts",
            "exports": {".": {"types": "./types/index.d.ts"}}
        }"#,
    )
    .expect("package manifest");
    std::fs::write(
        root.join("tsconfig.build.json"),
        r#"{
            "compilerOptions": {
                "rootDir": "./source",
                "declarationDir": "./types"
            }
        }"#,
    )
    .expect("TypeScript config");
    std::fs::write(
        root.join("source/index.ts"),
        "export const publicValue = 1;\n",
    )
    .expect("source entry");
    std::fs::write(
        root.join("source/internal.ts"),
        "export const internalValue = 1;\n",
    )
    .expect("unrelated source file");

    if with_output {
        std::fs::create_dir_all(root.join("types")).expect("types directory");
        std::fs::write(
            root.join("types/index.d.ts"),
            "export declare const publicValue: 1;\n",
        )
        .expect("generated declaration entry");
    }
}

#[test]
fn declaration_dir_without_out_dir_resolves_public_types_and_keeps_other_sources_private() {
    for with_output in [true, false] {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        write_declaration_only_package(root, with_output);

        let unused = unused_paths(root);
        assert!(
            !unused.iter().any(|path| path == "source/index.ts"),
            "declarationDir should reach its source entry with output present={with_output}, unused files: {unused:?}"
        );
        assert!(
            unused.iter().any(|path| path == "source/internal.ts"),
            "mapping declarations must not expose unrelated source files, unused files: {unused:?}"
        );
    }
}

fn write_ambiguous_output_package(root: &Path, with_output: bool) {
    std::fs::create_dir_all(root.join("src")).expect("legacy source directory");
    std::fs::create_dir_all(root.join("source")).expect("configured source directory");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"ambiguous-output-package","main":"./dist/index.js","module":"./runtime.ts"}"#,
    )
    .expect("package manifest");
    for (name, root_dir) in [
        ("tsconfig.source.json", "source"),
        ("tsconfig.src.json", "src"),
    ] {
        std::fs::write(
            root.join(name),
            format!(r#"{{"compilerOptions":{{"rootDir":"./{root_dir}","outDir":"./dist"}}}}"#),
        )
        .expect("TypeScript config");
    }
    std::fs::write(root.join("source/index.ts"), "export const value = 1;\n")
        .expect("configured source entry");
    std::fs::write(root.join("src/index.ts"), "export const value = 1;\n")
        .expect("legacy source entry");
    std::fs::write(root.join("runtime.ts"), "export const runtime = 1;\n")
        .expect("independent runtime entry");
    if with_output {
        std::fs::create_dir_all(root.join("dist")).expect("output directory");
        std::fs::write(root.join("dist/index.js"), "export const value = 1;\n")
            .expect("generated output entry");
    }
}

#[test]
fn ambiguous_configured_output_does_not_fall_back_to_a_guessed_source_index() {
    for with_output in [true, false] {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        write_ambiguous_output_package(root, with_output);

        let unused = unused_paths(root);
        assert!(
            unused.iter().any(|path| path == "src/index.ts"),
            "the ambiguous mapping must not select the legacy src candidate with output present={with_output}, unused files: {unused:?}"
        );
        assert!(
            unused.iter().any(|path| path == "source/index.ts"),
            "the ambiguous mapping must not expose either configured source, unused files: {unused:?}"
        );
    }

    let legacy = tempfile::tempdir().expect("legacy project directory");
    std::fs::create_dir_all(legacy.path().join("src")).expect("legacy source directory");
    std::fs::write(
        legacy.path().join("package.json"),
        r#"{"name":"legacy-output-package","main":"./dist/index.js"}"#,
    )
    .expect("legacy package manifest");
    std::fs::write(
        legacy.path().join("src/index.ts"),
        "export const value = 1;\n",
    )
    .expect("legacy source entry");
    let legacy_unused = unused_paths(legacy.path());
    assert!(
        !legacy_unused.iter().any(|path| path == "src/index.ts"),
        "the legacy dist/src fallback should remain for packages without a matching config"
    );
}

#[test]
fn out_dir_without_root_dir_keeps_subpath_and_bin_sources_reachable() {
    let directory = tempfile::tempdir().expect("temporary project directory");
    let root = directory.path();
    std::fs::create_dir_all(root.join("src")).expect("source directory");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "out-dir-only-package",
            "main": "./dist/index.js",
            "bin": "./dist/cli.js",
            "exports": {
                ".": "./dist/index.js",
                "./browser": "./dist/browser.js"
            }
        }"#,
    )
    .expect("package manifest");
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"outDir":"./dist"},"include":["src"]}"#,
    )
    .expect("TypeScript config");
    for (name, source) in [
        ("index.ts", "export const main = 1;\n"),
        ("browser.ts", "export const browser = 1;\n"),
        ("cli.ts", "export const cli = 1;\n"),
        ("internal.ts", "export const internal = 1;\n"),
    ] {
        std::fs::write(root.join("src").join(name), source).expect("source module");
    }

    let unused = unused_paths(root);
    for entry in ["src/index.ts", "src/browser.ts", "src/cli.ts"] {
        assert!(
            !unused.iter().any(|path| path == entry),
            "public output entry {entry} should map to its source, unused files: {unused:?}"
        );
    }
    assert!(
        unused.iter().any(|path| path == "src/internal.ts"),
        "mapping package entries must not expose unrelated source files, unused files: {unused:?}"
    );
}
