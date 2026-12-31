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
