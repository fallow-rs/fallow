//! An orphan module declaration file is reported as an unused file.
//!
//! A `.d.ts`, `.d.mts` or `.d.cts` file is a module when it has a top-level
//! import or export and no `declare global` or `declare module` block. Such a
//! file adds nothing to the global scope, so it only matters when something
//! points to it. When no same-stem JS or TS sibling, package.json types field,
//! triple-slash reference, reachable import or covering tsconfig keeps it, the
//! file is no longer seeded as an entry point: it is reported, and its own
//! imports no longer keep other modules reachable. Ambient (script-style)
//! declaration files stay entry points.

use super::common::{create_config, fixture_path};

const FIXTURE: &str = "orphan-module-declaration-files";

fn unused_file_paths(results: &fallow_types::results::AnalysisResults) -> Vec<String> {
    let root = fixture_path(FIXTURE);
    results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn orphan_module_declaration_file_is_reported_and_stops_seeding_its_imports() {
    let config = create_config(fixture_path(FIXTURE));
    let results = crate::run(&config).expect("analysis should succeed");
    let paths = unused_file_paths(&results);

    for reported in [
        "legacy/orphan.d.ts",
        "legacy/orphan-helper.ts",
        "covered/excluded/excluded.d.ts",
    ] {
        assert!(
            paths.iter().any(|p| p == reported),
            "{reported} must be reported as an unused file, got {paths:?}"
        );
    }
}

#[test]
fn declaration_files_with_a_consumer_or_global_effect_stay_entry_points() {
    let config = create_config(fixture_path(FIXTURE));
    let results = crate::run(&config).expect("analysis should succeed");
    let paths = unused_file_paths(&results);

    for kept in [
        // Script-style declaration file and the module its type import names.
        "legacy/ambient.d.ts",
        "legacy/ambient-target.ts",
        // `declare global` and `declare module` blocks keep the file and its imports.
        "legacy/augment.d.ts",
        "legacy/augment-target.ts",
        "legacy/virtual.d.ts",
        "legacy/virtual-target.ts",
        // A same-stem JS sibling.
        "legacy/sibling.d.ts",
        // package.json `types`, `exports` types condition and `typesVersions`.
        "types/public.d.ts",
        "types/exported.d.ts",
        "types/versioned/extra.d.ts",
        // A triple-slash reference.
        "types/referenced.d.ts",
        // A tsconfig `include`, and a tsconfig without `include` or `files`.
        "covered/covered.d.ts",
        "nested/inner.d.ts",
    ] {
        assert!(
            !paths.iter().any(|p| p == kept),
            "{kept} must not be reported as an unused file, got {paths:?}"
        );
    }
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).expect("create dest dir");
    for entry in std::fs::read_dir(src).expect("read fixture dir") {
        let entry = entry.expect("dir entry");
        let to = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).expect("copy file");
        }
    }
}

#[test]
fn a_tsconfig_change_misses_the_graph_cache() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_tree(&fixture_path(FIXTURE), &root);
    let config = super::common::create_config_with_cache(root.clone(), temp.path().join("cache"));

    let cold = crate::run(&config).expect("cold analysis succeeds");
    assert!(
        cold.unused_files
            .iter()
            .any(|f| f.file.path.ends_with("legacy/orphan.d.ts"))
    );

    // Only tsconfig.json changes, which is not a discovered source file. The
    // orphan is now covered, so the warm run must not serve the cached graph.
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"include": ["src", "covered", "legacy"], "exclude": ["covered/excluded"]}"#,
    )
    .expect("rewrite tsconfig");
    let warm = crate::run(&config).expect("warm analysis succeeds");
    let warm_paths: Vec<_> = warm.unused_files.iter().map(|f| &f.file.path).collect();
    assert!(
        !warm_paths
            .iter()
            .any(|p| p.ends_with("legacy/orphan.d.ts") || p.ends_with("legacy/orphan-helper.ts")),
        "a covered declaration file and its import must not be reported, got {warm_paths:?}"
    );
}

fn write_file(root: &std::path::Path, relative: &str, content: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create parent dir");
    std::fs::write(path, content).expect("write file");
}

fn collect_unused_files(root: &std::path::Path) -> Vec<String> {
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

fn populate_ambient_ts_fixture(root: &std::path::Path) {
    write_file(
        root,
        "package.json",
        r#"{ "name": "repro", "private": true, "dependencies": { "@rails/actioncable": "8.1.0" } }"#,
    );
    write_file(
        root,
        "node_modules/@rails/actioncable/package.json",
        r#"{ "name": "@rails/actioncable", "version": "8.1.0" }"#,
    );
    write_file(
        root,
        "tsconfig.json",
        r#"{
  "compilerOptions": { "target": "ES2023", "module": "ESNext", "moduleResolution": "bundler", "noEmit": true },
  "include": ["src"]
}"#,
    );
    write_file(
        root,
        "src/index.ts",
        "import * as ActionCable from \"@rails/actioncable\";\n\
         export const consumer = ActionCable.createConsumer();\n",
    );
    write_file(
        root,
        "src/types.ts",
        "declare module \"@rails/actioncable\" {\n\
           export interface Consumer { disconnect: () => void; }\n\
           export const createConsumer: () => Consumer;\n\
         }\n",
    );
    write_file(
        root,
        "src/globals.tsx",
        "declare const BUILD_ID: string;\ninterface Window { __APP__: boolean }\n",
    );
    write_file(
        root,
        "src/ambient-target.ts",
        "export interface TargetShape { id: string }\n",
    );
    write_file(
        root,
        "src/virtual.ts",
        "declare module \"virtual:target\" {\n\
           export type TargetShape = import(\"./ambient-target\").TargetShape;\n\
         }\n",
    );
    write_file(
        root,
        "src/module-aug.ts",
        "declare module \"@rails/actioncable\" {\n  export interface Extra { x: number }\n}\nexport {};\n",
    );
    write_file(
        root,
        "src/mixed-runtime.ts",
        "declare module \"mixed-pkg\" {\n  export const value: number;\n}\nconsole.log(\"side effect\");\n",
    );
    write_file(root, "src/normal-unused.ts", "export const unused = 1;\n");
    write_file(
        root,
        "src/runtime-script.ts",
        "const value = 1;\nconsole.log(value);\n",
    );
    write_file(root, "src/empty.ts", "// empty file\n");
    write_file(
        root,
        "src/always-module.mts",
        "declare module \"mts-pkg\" {\n  export const x: number;\n}\n",
    );
    write_file(
        root,
        "excluded/ambient-outside.ts",
        "declare module \"outside-pkg\" {\n  export const x: number;\n}\n",
    );
}

#[test]
fn ambient_typescript_script_covered_by_tsconfig_is_not_unused() {
    let temp = tempfile::tempdir().expect("create temp dir");
    populate_ambient_ts_fixture(temp.path());
    let unused = collect_unused_files(temp.path());

    for kept in [
        "src/types.ts",
        "src/globals.tsx",
        "src/virtual.ts",
        "src/ambient-target.ts",
    ] {
        assert!(
            !unused.iter().any(|p| p == kept),
            "{kept} must not be reported as an unused file, got {unused:?}"
        );
    }
    for reported in [
        "src/module-aug.ts",
        "src/mixed-runtime.ts",
        "src/normal-unused.ts",
        "src/runtime-script.ts",
        "src/empty.ts",
        "src/always-module.mts",
        "excluded/ambient-outside.ts",
    ] {
        assert!(
            unused.iter().any(|p| p == reported),
            "{reported} must stay reported as an unused file, got {unused:?}"
        );
    }
}

#[test]
fn seeded_ambient_script_does_not_classify_referenced_types_as_test_only() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path();

    write_file(
        root,
        "package.json",
        r#"{ "name": "repro", "private": true }"#,
    );
    write_file(root, "tsconfig.json", r#"{ "include": ["src"] }"#);
    write_file(
        root,
        "src/lib.ts",
        "export const runtimeVal = 1;\nexport interface GlobalShape { id: string }\n",
    );
    write_file(
        root,
        "src/index.ts",
        "import { runtimeVal } from \"./lib\";\nexport const out = runtimeVal;\n",
    );
    write_file(
        root,
        "src/globals.ts",
        "interface Window { data: import(\"./lib\").GlobalShape }\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.rules.test_only_exports = fallow_config::Severity::Error;
    config.test_only_exports.include_types = true;
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.test_only_exports.is_empty(),
        "ambient script type import must not mark GlobalShape as test-only: {:?}",
        results.test_only_exports
    );
}

#[test]
fn a_tsconfig_change_for_an_ambient_ts_script_misses_the_graph_cache() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");

    write_file(
        &root,
        "package.json",
        r#"{ "name": "repro", "private": true }"#,
    );
    write_file(&root, "tsconfig.json", r#"{ "include": ["src"] }"#);
    write_file(&root, "src/index.ts", "export const app = 1;\n");
    write_file(
        &root,
        "ambient/types.ts",
        "declare module \"untyped-pkg\" {\n  export const value: number;\n}\n",
    );

    let config = super::common::create_config_with_cache(root.clone(), temp.path().join("cache"));

    let cold = crate::run(&config).expect("cold analysis succeeds");
    assert!(
        cold.unused_files
            .iter()
            .any(|f| f.file.path.ends_with("ambient/types.ts")),
        "ambient/types.ts outside tsconfig include must be reported as unused"
    );

    // Add a variant tsconfig that resolution_inputs does not hash directly.
    write_file(
        &root,
        "tsconfig.types.json",
        r#"{ "include": ["ambient"] }"#,
    );
    let warm = crate::run(&config).expect("warm analysis succeeds");
    assert!(
        !warm
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("ambient/types.ts")),
        "covered ambient/types.ts must not be reported after tsconfig.types.json is added"
    );
}
