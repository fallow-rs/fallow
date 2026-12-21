use super::common::{create_config, fixture_path};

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
