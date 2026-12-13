//! Integration tests for the Lingui plugin.

use super::common::{create_config, fixture_path};

#[test]
fn lingui_keeps_config_files_and_credits_their_packages() {
    // The root declares `@lingui/cli`. The `web` workspace runs `lingui extract`
    // with its own `lingui.config.ts`, and the `admin` workspace names its
    // config with `--config`.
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
        "packages/web/lingui.config.ts",
        "packages/web/lib/locales.ts",
        "packages/admin/config/lingui.admin.ts",
    ] {
        assert!(
            !unused_paths.contains(&path.to_string()),
            "{path} is loaded by the Lingui CLI, unused files: {unused_paths:?}"
        );
    }
    assert!(
        unused_paths.contains(&"packages/web/src/orphan.ts".to_string()),
        "ordinary unused files should still report, unused files: {unused_paths:?}"
    );

    let unused_dependencies: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|dep| dep.dep.package_name.as_str()),
        )
        .collect();
    for dep in ["@lingui/cli", "@lingui/format-po", "@app/i18n-runtime"] {
        assert!(
            !unused_dependencies.contains(&dep),
            "{dep} should be credited through the Lingui config, unused deps: {unused_dependencies:?}"
        );
    }
    assert!(
        unused_dependencies.contains(&"unused-control"),
        "an unreferenced dependency should still report, unused deps: {unused_dependencies:?}"
    );
}
