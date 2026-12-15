//! `compilerOptions.importHelpers: true` causes TypeScript to emit helper
//! imports from `tslib` without any source import (issue #6630).

use std::path::Path;

use super::common::create_config;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent directory");
    }
    std::fs::write(path, content).expect("write fixture file");
}

fn write_package_stub(root: &Path, name: &str) {
    write_file(
        &root.join("node_modules").join(name).join("package.json"),
        &format!(r#"{{"name":"{name}","version":"1.0.0"}}"#),
    );
}

fn unused_dep_pairs(root: &Path) -> Vec<(String, String)> {
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    results
        .unused_dependencies
        .iter()
        .map(|dep| {
            let manifest = dep
                .dep
                .path
                .strip_prefix(root)
                .unwrap_or(&dep.dep.path)
                .to_string_lossy()
                .replace('\\', "/");
            (dep.dep.package_name.clone(), manifest)
        })
        .collect()
}

fn pair(name: &str, manifest: &str) -> (String, String) {
    (name.to_string(), manifest.to_string())
}

#[test]
fn direct_import_helpers_credits_tslib_and_control_stays_unused() {
    let enabled_dir = tempfile::tempdir().expect("temp dir");
    let enabled = enabled_dir.path();
    write_file(
        &enabled.join("package.json"),
        r#"{"name":"repro","private":true,"dependencies":{"tslib":"2.8.1","unused-pkg":"1.0.0"}}"#,
    );
    write_file(
        &enabled.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2023","module":"ESNext","importHelpers":true}}"#,
    );
    write_file(
        &enabled.join("src/index.ts"),
        "export async function wait(): Promise<number> { return await Promise.resolve(1); }\n",
    );
    write_package_stub(enabled, "tslib");
    write_package_stub(enabled, "unused-pkg");

    let unused_enabled = unused_dep_pairs(enabled);
    assert!(
        !unused_enabled.contains(&pair("tslib", "package.json")),
        "tslib must be credited when tsconfig sets importHelpers: true, got {unused_enabled:?}"
    );
    assert!(
        unused_enabled.contains(&pair("unused-pkg", "package.json")),
        "unrelated unused dependency must still report, got {unused_enabled:?}"
    );

    let control_dir = tempfile::tempdir().expect("temp dir");
    let control = control_dir.path();
    write_file(
        &control.join("package.json"),
        r#"{"name":"repro","private":true,"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &control.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2023","module":"ESNext","importHelpers":false}}"#,
    );
    write_file(&control.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(control, "tslib");

    let unused_control = unused_dep_pairs(control);
    assert!(
        unused_control.contains(&pair("tslib", "package.json")),
        "tslib must stay unused when importHelpers is false, got {unused_control:?}"
    );
}

#[test]
fn extends_tsconfig_base_inherits_import_helpers_and_child_false_override_wins() {
    let inherited_dir = tempfile::tempdir().expect("temp dir");
    let inherited = inherited_dir.path();
    write_file(
        &inherited.join("package.json"),
        r#"{"name":"repro","private":true,"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &inherited.join("tsconfig.base.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(
        &inherited.join("tsconfig.json"),
        r#"{"extends":"./tsconfig.base.json"}"#,
    );
    write_file(&inherited.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(inherited, "tslib");

    let unused_inherited = unused_dep_pairs(inherited);
    assert!(
        !unused_inherited.contains(&pair("tslib", "package.json")),
        "tslib must be credited when inherited via extends, got {unused_inherited:?}"
    );

    let overridden_dir = tempfile::tempdir().expect("temp dir");
    let overridden = overridden_dir.path();
    write_file(
        &overridden.join("package.json"),
        r#"{"name":"repro","private":true,"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &overridden.join("tsconfig.base.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(
        &overridden.join("tsconfig.json"),
        r#"{"extends":"./tsconfig.base.json","compilerOptions":{"importHelpers":false}}"#,
    );
    write_file(&overridden.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(overridden, "tslib");

    let unused_overridden = unused_dep_pairs(overridden);
    assert!(
        unused_overridden.contains(&pair("tslib", "package.json")),
        "tslib must stay unused when tsconfig.json overrides tsconfig.base.json with importHelpers: false, got {unused_overridden:?}"
    );
}

#[test]
fn monorepo_tsconfig_base_credits_only_extending_workspaces_without_false_override() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"mono","private":true,"workspaces":["packages/*"],"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("tsconfig.base.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_package_stub(root, "tslib");

    // packages/a inherits importHelpers: true from tsconfig.base.json
    write_file(
        &root.join("packages/a/package.json"),
        r#"{"name":"@mono/a","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/a/tsconfig.json"),
        r#"{"extends":"../../tsconfig.base.json"}"#,
    );
    write_file(
        &root.join("packages/a/src/index.ts"),
        "export const a = 1;\n",
    );

    // packages/b overrides importHelpers: false
    write_file(
        &root.join("packages/b/package.json"),
        r#"{"name":"@mono/b","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/b/tsconfig.json"),
        r#"{"extends":"../../tsconfig.base.json","compilerOptions":{"importHelpers":false}}"#,
    );
    write_file(
        &root.join("packages/b/src/index.ts"),
        "export const b = 1;\n",
    );

    // packages/c has its own independent tsconfig without importHelpers
    write_file(
        &root.join("packages/c/package.json"),
        r#"{"name":"@mono/c","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/c/tsconfig.json"),
        r#"{"compilerOptions":{"strict":true}}"#,
    );
    write_file(
        &root.join("packages/c/src/index.ts"),
        "export const c = 1;\n",
    );

    let unused = unused_dep_pairs(root);
    assert!(
        !unused.contains(&pair("tslib", "package.json")),
        "root manifest must be credited through packages/a, got {unused:?}"
    );
    assert!(
        !unused.contains(&pair("tslib", "packages/a/package.json")),
        "packages/a inherits importHelpers: true and must credit tslib, got {unused:?}"
    );
    assert!(
        unused.contains(&pair("tslib", "packages/b/package.json")),
        "packages/b overrides importHelpers: false so tslib must stay unused, got {unused:?}"
    );
    assert!(
        unused.contains(&pair("tslib", "packages/c/package.json")),
        "packages/c does not enable importHelpers so tslib must stay unused, got {unused:?}"
    );
}

#[test]
fn solution_tsconfig_credits_custom_referenced_leaf_in_own_scope_with_control() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"sol","private":true,"workspaces":["packages/*"],"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./configs/app.json"}]}"#,
    );
    write_file(
        &root.join("configs/app.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(&root.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(root, "tslib");

    // Unrelated workspace without a tsconfig must not be credited by a root
    // solution tsconfig referencing configs/app.json.
    write_file(
        &root.join("packages/b/package.json"),
        r#"{"name":"@sol/b","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/b/src/index.ts"),
        "export const b = 1;\n",
    );

    let unused = unused_dep_pairs(root);
    assert!(
        !unused.contains(&pair("tslib", "package.json")),
        "root solution referencing configs/app.json must credit root tslib, got {unused:?}"
    );
    assert!(
        unused.contains(&pair("tslib", "packages/b/package.json")),
        "unrelated workspace without tsconfig must not be credited by configs/app.json, got {unused:?}"
    );

    // Positive control: removing only the reference makes root tslib unused
    // because configs/app.json is not auto-discovered by tsconfig.*.json.
    write_file(
        &root.join("tsconfig.json"),
        r#"{"files":[],"references":[]}"#,
    );
    let without_ref = unused_dep_pairs(root);
    assert!(
        without_ref.contains(&pair("tslib", "package.json")),
        "removing the reference to configs/app.json must leave tslib unused, got {without_ref:?}"
    );
}

#[test]
fn solution_tsconfig_credits_cross_package_custom_referenced_leaf_in_target_workspace() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"sol","private":true,"workspaces":["packages/*"],"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./packages/a/configs/build.json"}]}"#,
    );
    write_package_stub(root, "tslib");

    write_file(
        &root.join("packages/a/package.json"),
        r#"{"name":"@sol/a","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/a/configs/build.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(
        &root.join("packages/a/src/index.ts"),
        "export const a = 1;\n",
    );

    write_file(
        &root.join("packages/b/package.json"),
        r#"{"name":"@sol/b","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/b/src/index.ts"),
        "export const b = 1;\n",
    );

    let unused = unused_dep_pairs(root);
    assert!(
        !unused.contains(&pair("tslib", "package.json")),
        "root manifest must be credited through packages/a/configs/build.json, got {unused:?}"
    );
    assert!(
        !unused.contains(&pair("tslib", "packages/a/package.json")),
        "packages/a must be credited by its referenced configs/build.json, got {unused:?}"
    );
    assert!(
        unused.contains(&pair("tslib", "packages/b/package.json")),
        "sibling packages/b must stay unused, got {unused:?}"
    );
}

#[test]
fn script_tsc_project_target_is_preserved_and_custom_script_override_prunes_base() {
    // 1. Explicit `tsc -p tsconfig.build.json` (importHelpers: true) stays
    //    credited even when tsconfig.test.json extends it with false.
    let build_dir = tempfile::tempdir().expect("temp dir");
    let build = build_dir.path();
    write_file(
        &build.join("package.json"),
        r#"{"name":"app","private":true,"scripts":{"build":"tsc -p tsconfig.build.json"},"dependencies":{"tslib":"2.8.1"},"devDependencies":{"typescript":"5.8.0"}}"#,
    );
    write_file(
        &build.join("tsconfig.build.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(
        &build.join("tsconfig.test.json"),
        r#"{"extends":"./tsconfig.build.json","compilerOptions":{"importHelpers":false}}"#,
    );
    write_file(&build.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(build, "tslib");
    write_package_stub(build, "typescript");

    let unused_build = unused_dep_pairs(build);
    assert!(
        !unused_build.contains(&pair("tslib", "package.json")),
        "explicit tsc -p tsconfig.build.json target must not be pruned as a base config, got {unused_build:?}"
    );

    // 2. Explicit `tsc -p configs/build.json` extending tsconfig.base.json with
    //    importHelpers: false prunes tsconfig.base.json's standalone credit.
    let override_dir = tempfile::tempdir().expect("temp dir");
    let overridden = override_dir.path();
    write_file(
        &overridden.join("package.json"),
        r#"{"name":"app","private":true,"scripts":{"build":"tsc -p configs/build.json"},"dependencies":{"tslib":"2.8.1"},"devDependencies":{"typescript":"5.8.0"}}"#,
    );
    write_file(
        &overridden.join("tsconfig.base.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(
        &overridden.join("configs/build.json"),
        r#"{"extends":"../tsconfig.base.json","compilerOptions":{"importHelpers":false}}"#,
    );
    write_file(&overridden.join("src/index.ts"), "export const x = 1;\n");
    write_package_stub(overridden, "tslib");
    write_package_stub(overridden, "typescript");

    let unused_override = unused_dep_pairs(overridden);
    assert!(
        unused_override.contains(&pair("tslib", "package.json")),
        "tsc -p configs/build.json overriding tsconfig.base.json with importHelpers: false must leave tslib unused, got {unused_override:?}"
    );
}

#[test]
fn root_tsconfig_import_helpers_skips_workspace_with_own_tsconfig() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_file(
        &root.join("package.json"),
        r#"{"name":"mono","private":true,"workspaces":["packages/*"],"dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("tsconfig.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    );
    write_file(&root.join("src/index.ts"), "export const r = 1;\n");
    write_package_stub(root, "tslib");

    // packages/a has no tsconfig.json so root tsconfig.json applies
    write_file(
        &root.join("packages/a/package.json"),
        r#"{"name":"@mono/a","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/a/src/index.ts"),
        "export const a = 1;\n",
    );

    // packages/b has its own tsconfig.json overriding importHelpers to false
    write_file(
        &root.join("packages/b/package.json"),
        r#"{"name":"@mono/b","dependencies":{"tslib":"2.8.1"}}"#,
    );
    write_file(
        &root.join("packages/b/tsconfig.json"),
        r#"{"extends":"../../tsconfig.json","compilerOptions":{"importHelpers":false}}"#,
    );
    write_file(
        &root.join("packages/b/src/index.ts"),
        "export const b = 1;\n",
    );

    let unused = unused_dep_pairs(root);
    assert!(
        !unused.contains(&pair("tslib", "package.json")),
        "root tsconfig.json sets importHelpers: true, got {unused:?}"
    );
    assert!(
        !unused.contains(&pair("tslib", "packages/a/package.json")),
        "packages/a has no tsconfig.json so root tsconfig.json applies, got {unused:?}"
    );
    assert!(
        unused.contains(&pair("tslib", "packages/b/package.json")),
        "packages/b overrides importHelpers: false so tslib must stay unused, got {unused:?}"
    );
}
