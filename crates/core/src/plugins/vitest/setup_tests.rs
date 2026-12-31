use std::path::Path;

use super::VitestPlugin;
use crate::plugins::{Plugin, PluginResult};

fn resolve(root: &Path, source: &str) -> PluginResult {
    VitestPlugin.resolve_fixture(&root.join("vitest.config.ts"), source, root)
}

/// The packages come from the reader of the setup files, so each form of the
/// list that names a file also names a package.
#[test]
fn setup_options_credit_the_packages_that_they_name() {
    let root = std::env::temp_dir().join("fallow-vitest-setup-packages");
    for source in [
        r#"export default { test: {
            setupFiles: ["fake-indexeddb/auto", "@testing-library/jest-dom/vitest", "./setup.ts"],
        } };"#,
        r#"const setup = ["fake-indexeddb/auto"];
        setup.push("@testing-library/jest-dom/vitest");
        export default { test: { setupFiles: setup } };"#,
        r#"const setup = ["fake-indexeddb/auto"];
        export default { test: { setupFiles: [...setup, "@testing-library/jest-dom/vitest"] } };"#,
        r#"export default { test: {
            setupFiles: ci ? ["fake-indexeddb/auto"] : ["@testing-library/jest-dom/vitest"],
        } };"#,
        r#"export default { test: {
            setupFiles: "fake-indexeddb/auto",
            globalSetup: "@testing-library/jest-dom/vitest",
        } };"#,
        r#"export default { test: { projects: [{ test: {
            setupFiles: ["fake-indexeddb/auto"],
            globalSetup: ["@testing-library/jest-dom/vitest"],
        } }] } };"#,
    ] {
        assert_eq!(
            resolve(&root, source).referenced_dependencies,
            ["fake-indexeddb", "@testing-library/jest-dom"],
            "{source}"
        );
    }
}

#[test]
fn a_project_file_and_a_replaced_value_credit_no_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join("tests")).expect("create folder");
    std::fs::write(dir.path().join("tests/setup.ts"), "").expect("write file");
    let result = resolve(
        dir.path(),
        r#"import { mergeConfig } from "vitest/config";
        export default { test: { setupFiles: ["tests/setup.ts"], projects: [
            mergeConfig({ test: { setupFiles: "old-setup" } }, { test: { setupFiles: "new-setup" } }),
        ] } };"#,
    );
    let packages = &result.referenced_dependencies;
    assert!(packages.contains(&"new-setup".to_owned()), "{packages:?}");
    for name in ["tests", "old-setup"] {
        assert!(!packages.contains(&name.to_owned()), "{packages:?}");
    }
    assert!(
        result
            .setup_files
            .contains(&dir.path().join("tests/setup.ts"))
    );
}

/// A workspace reads the config of the project root, and a script can run
/// Vitest above the config directory. The file is then not below the
/// directory that the plugin takes as the run directory.
#[test]
fn a_file_below_another_run_directory_credits_no_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir(root.join("tests")).expect("create folder");
    std::fs::write(root.join("tests/setup.ts"), "").expect("write file");
    let source =
        r#"export default { test: { setupFiles: ["tests/setup.ts", "fake-indexeddb/auto"] } };"#;
    for (config, package) in [
        ("vitest.config.ts", root.join("packages/a")),
        ("config/vitest.config.ts", root.to_path_buf()),
    ] {
        let result = crate::discover::project_read::with_project_root(root, || {
            VitestPlugin.resolve_fixture(&root.join(config), source, &package)
        });
        assert_eq!(
            result.referenced_dependencies,
            ["fake-indexeddb"],
            "{config}"
        );
    }
}
