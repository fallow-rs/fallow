use super::common::{create_config, create_production_config, fixture_path};

#[test]
fn workspace_package_dependencies_are_checked_like_external_dependencies() {
    let root = fixture_path("workspace-internal-deps");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();

    assert!(
        unused_dep_names.contains(&"@repo/unused-internal"),
        "unused declared workspace dependency should be reported, found: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@repo/ui"),
        "used declared workspace dependency should not be reported, found: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@repo/plugin-framework"),
        "workspace dependency that activates a custom plugin and is listed as tooling should not be reported, found: {unused_dep_names:?}"
    );
}

#[test]
fn missing_workspace_package_dependency_is_unlisted_for_importing_workspace() {
    let root = fixture_path("workspace-internal-deps");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();

    assert!(
        unlisted_names.contains(&"@repo/tool"),
        "workspace package imported without a dependency declaration should be unlisted, found: {unlisted_names:?}"
    );
    let tool = results
        .unlisted_dependencies
        .iter()
        .find(|dep| dep.dep.package_name == "@repo/tool")
        .expect("@repo/tool should be reported as unlisted");
    assert!(
        tool.dep
            .imported_from
            .iter()
            .any(|site| site.path.ends_with("packages/app/src/index.ts")),
        "@repo/tool should point at the importing app file, found: {:?}",
        tool.dep.imported_from
    );
}

#[test]
fn custom_plugin_enabled_by_workspace_dependency_affects_analysis() {
    let root = fixture_path("workspace-internal-deps");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| file.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    assert!(
        !unused_file_paths
            .iter()
            .any(|path| path.ends_with("packages/app/src/plugin-kept.ts")),
        "custom plugin enabled by workspace dependency should keep plugin-kept.ts alive, found: {unused_file_paths:?}"
    );
}

fn write_file(path: &std::path::Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, content).expect("write test file");
}

fn unused_dep_names_for_manifest(
    results: &fallow_core::results::AnalysisResults,
    manifest_suffix: &str,
) -> Vec<String> {
    results
        .unused_dependencies
        .iter()
        .filter(|dep| {
            dep.dep
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(manifest_suffix)
        })
        .map(|dep| dep.dep.package_name.clone())
        .collect()
}

/// Shared source in an unnamed or private workspace is bundled into the
/// consumer when imported through a TypeScript path alias or relative path.
/// Dependencies imported by the reached shared files must be credited to the
/// consumer, while unreached files and unused control dependencies stay flagged.
#[test]
fn private_or_unnamed_workspace_source_imported_via_alias_and_relative_credits_consumer_dep() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*", "virtual-shared/*"]
}"#,
    );
    write_file(
        &root.join("tsconfig.json"),
        r##"{
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "#integration/*": ["./virtual-shared/integration/src/*"]
    }
  }
}"##,
    );

    // Unnamed private workspace imported through a path alias.
    write_file(
        &root.join("virtual-shared/integration/package.json"),
        r#"{
  "private": true,
  "dependencies": {
    "dep-a": "1.0.0",
    "dep-unimported": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/integration/src/foo.ts"),
        "import x from \"dep-a\";\nexport const runFoo = () => x;\n",
    );
    write_file(
        &root.join("virtual-shared/integration/src/unimported.ts"),
        "import y from \"dep-unimported\";\nexport const runOther = () => y;\n",
    );

    // Unnamed workspace (no name, no private flag) imported through a relative path.
    write_file(
        &root.join("virtual-shared/helpers/package.json"),
        r#"{
  "dependencies": {
    "dep-rel": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/helpers/src/bar.ts"),
        "import z from \"dep-rel\";\nexport const runBar = () => z;\n",
    );

    // Consumer app workspace declaring the bundled dependencies and two unused controls.
    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "src/index.ts",
  "scripts": {
    "build": "tsdown"
  },
  "dependencies": {
    "dep-a": "1.0.0",
    "dep-rel": "1.0.0",
    "dep-unimported": "1.0.0",
    "unused-control": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        "import { runFoo } from \"#integration/foo\";\nimport { runBar } from \"../../../virtual-shared/helpers/src/bar\";\nexport const main = () => [runFoo(), runBar()];\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        !app_unused.iter().any(|name| name == "dep-a"),
        "dep-a imported by reached private workspace file via alias must be credited, got: {app_unused:?}"
    );
    assert!(
        !app_unused.iter().any(|name| name == "dep-rel"),
        "dep-rel imported by reached unnamed workspace file via relative path must be credited, got: {app_unused:?}"
    );
    assert!(
        app_unused.iter().any(|name| name == "dep-unimported"),
        "dependency only used by an unreached file in the private workspace must stay flagged, got: {app_unused:?}"
    );
    assert!(
        app_unused.iter().any(|name| name == "unused-control"),
        "genuinely unused control dependency must stay flagged, got: {app_unused:?}"
    );
}

/// A published (named, non-private) sibling workspace owns its own dependency
/// tree. Direct source imports across a published workspace boundary must not
/// credit that sibling's dependencies to the consumer.
#[test]
fn published_sibling_source_import_does_not_credit_consumer_dep() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*"]
}"#,
    );
    write_file(
        &root.join("tsconfig.json"),
        r##"{
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "#published/*": ["./packages/published-lib/src/*"]
    }
  }
}"##,
    );

    write_file(
        &root.join("packages/published-lib/package.json"),
        r#"{
  "name": "@repo/published-lib",
  "version": "1.0.0",
  "main": "src/foo.ts",
  "dependencies": {
    "dep-a": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/published-lib/src/foo.ts"),
        "import x from \"dep-a\";\nexport const runFoo = () => x;\n",
    );

    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "src/index.ts",
  "dependencies": {
    "dep-a": "1.0.0",
    "unused-control": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        "import { runFoo } from \"#published/foo\";\nexport const main = () => runFoo();\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        app_unused.iter().any(|name| name == "dep-a"),
        "published sibling dependency must remain flagged as unused in the consumer, got: {app_unused:?}"
    );
    assert!(
        app_unused.iter().any(|name| name == "unused-control"),
        "unused control dependency must remain flagged, got: {app_unused:?}"
    );
}

fn unused_dev_dep_names_for_manifest(
    results: &fallow_core::results::AnalysisResults,
    manifest_suffix: &str,
) -> Vec<String> {
    results
        .unused_dev_dependencies
        .iter()
        .filter(|dep| {
            dep.dep
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(manifest_suffix)
        })
        .map(|dep| dep.dep.package_name.clone())
        .collect()
}

/// An unbundled plain Node consumer loads the private workspace file directly
/// from disk, where Node resolves dependencies from the target workspace's own
/// manifest. Without positive bundle evidence, the consumer's duplicate
/// declaration must stay flagged as unused.
#[test]
fn unbundled_node_consumer_does_not_get_source_edge_credit() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*", "virtual-shared/*"]
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/package.json"),
        r#"{
  "private": true,
  "dependencies": {
    "dep-a": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/index.cjs"),
        "const x = require(\"dep-a\");\nmodule.exports = { x };\n",
    );
    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "index.cjs",
  "scripts": {
    "start": "node index.cjs"
  },
  "dependencies": {
    "dep-a": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/index.cjs"),
        "const a = require(\"../../virtual-shared/a/index.cjs\");\nmodule.exports = a;\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        app_unused.iter().any(|name| name == "dep-a"),
        "unbundled plain Node consumer must still flag dep-a as unused, got: {app_unused:?}"
    );
}

/// When only a test file in a bundled consumer imports a private workspace
/// file, the reached package credits `devDependencies` but must not credit
/// runtime `dependencies`.
#[test]
fn test_only_bundled_private_source_credits_dev_dep_only() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*", "virtual-shared/*"],
  "devDependencies": {
    "vitest": "3.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/package.json"),
        r#"{
  "private": true,
  "dependencies": {
    "dep-prod": "1.0.0",
    "dep-dev": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/index.ts"),
        "import a from \"dep-prod\";\nimport b from \"dep-dev\";\nexport const helper = () => [a, b];\n",
    );
    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "src/index.ts",
  "scripts": {
    "build": "tsdown"
  },
  "dependencies": {
    "dep-prod": "1.0.0"
  },
  "devDependencies": {
    "dep-dev": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        "export const app = 1;\n",
    );
    write_file(
        &root.join("packages/app/src/index.test.ts"),
        "import { helper } from \"../../../virtual-shared/a/index\";\nexport const run = () => helper();\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused_prod = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        app_unused_prod.iter().any(|name| name == "dep-prod"),
        "test-only import of private source must not credit runtime dependencies, got: {app_unused_prod:?}"
    );
    let app_unused_dev = unused_dev_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        !app_unused_dev.iter().any(|name| name == "dep-dev"),
        "test-only import of private source must still credit devDependencies, got: {app_unused_dev:?}"
    );
}

/// An unreachable orphan file in a bundled consumer is not part of the
/// production bundle and must not credit dependencies in `--production` mode.
#[test]
fn unreachable_orphan_does_not_credit_bundled_dep_in_production() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*", "virtual-shared/*"]
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/package.json"),
        r#"{
  "private": true,
  "dependencies": {
    "dep-a": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/index.ts"),
        "import x from \"dep-a\";\nexport const shared = () => x;\n",
    );
    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "src/index.ts",
  "scripts": {
    "build": "tsdown"
  },
  "dependencies": {
    "dep-a": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        "export const app = 1;\n",
    );
    write_file(
        &root.join("packages/app/src/orphan.ts"),
        "import { shared } from \"../../../virtual-shared/a/index\";\nexport const dead = () => shared();\n",
    );

    let config = create_production_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        app_unused.iter().any(|name| name == "dep-a"),
        "unreachable orphan file must not credit dep-a in production mode, got: {app_unused:?}"
    );
}

/// Type-only package imports in a reached private workspace file are erased
/// at build time and must not credit the consumer's dependency, while a mixed
/// runtime value and type import must still credit it.
#[test]
fn type_only_import_in_private_workspace_does_not_credit_consumer_dep() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();

    write_file(
        &root.join("package.json"),
        r#"{
  "name": "root",
  "private": true,
  "workspaces": ["packages/*", "virtual-shared/*"]
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/package.json"),
        r#"{
  "private": true,
  "dependencies": {
    "dep-type-only": "1.0.0",
    "dep-mixed": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("virtual-shared/a/index.ts"),
        "import type { T } from \"dep-type-only\";\nimport type { M } from \"dep-mixed\";\nimport { val } from \"dep-mixed\";\nexport type Used = T | M;\nexport const x = val;\n",
    );
    write_file(
        &root.join("packages/app/package.json"),
        r#"{
  "name": "@repo/app",
  "version": "1.0.0",
  "main": "src/index.ts",
  "scripts": {
    "build": "tsdown"
  },
  "dependencies": {
    "dep-type-only": "1.0.0",
    "dep-mixed": "1.0.0"
  }
}"#,
    );
    write_file(
        &root.join("packages/app/src/index.ts"),
        "export { x } from \"../../../virtual-shared/a/index\";\n",
    );

    let config = create_production_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unresolved_imports.is_empty(),
        "test fixture imports must resolve, got: {:?}",
        results.unresolved_imports
    );

    let app_unused = unused_dep_names_for_manifest(&results, "packages/app/package.json");
    assert!(
        app_unused.iter().any(|name| name == "dep-type-only"),
        "type-only package import in private workspace must not credit consumer dep, got: {app_unused:?}"
    );
    assert!(
        !app_unused.iter().any(|name| name == "dep-mixed"),
        "mixed runtime value and type import in private workspace must credit consumer dep, got: {app_unused:?}"
    );
}
