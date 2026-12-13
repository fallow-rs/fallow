//! Integration tests for the Lingui plugin.

use super::common::{create_config, fixture_path};

#[test]
fn lingui_keeps_config_files_and_credits_their_packages() {
    let root = fixture_path("lingui-plugin");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(&root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    for path in [
        "lingui.config.ts",
        "lib/locales.ts",
        "config/lingui.admin.ts",
    ] {
        assert!(
            !unused_paths.contains(&path.to_string()),
            "{path} is loaded by the Lingui CLI, unused files: {unused_paths:?}"
        );
    }
    assert!(
        unused_paths.contains(&"src/orphan.ts".to_string()),
        "ordinary unused files should still report, unused files: {unused_paths:?}"
    );

    let unused_dev_dependencies: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    for dep in ["@lingui/cli", "@lingui/format-po", "@lingui/format-json"] {
        assert!(
            !unused_dev_dependencies.contains(&dep),
            "{dep} should be credited through the Lingui config, unused dev deps: {unused_dev_dependencies:?}"
        );
    }
    assert!(
        unused_dev_dependencies.contains(&"unused-control"),
        "an unreferenced dependency should still report, unused dev deps: {unused_dev_dependencies:?}"
    );
}
