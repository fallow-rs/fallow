//! Issue #5565: Vite+ reads only the default export of `vite.config.*`, as
//! Vite does. A named export of the config needs an importer, also when the
//! manifest lists only `vite-plus`. Without this rule a Vite+ project and a
//! Vite project get different results for the same config file.

use super::common::{create_config, fixture_path};

#[test]
fn vite_plus_config_named_export_needs_an_importer() {
    let root = fixture_path("issue-5565-vite-plus-config-exports");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let mut unused: Vec<(String, &str)> = results
        .unused_exports
        .iter()
        .map(|export| {
            let path = export
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&export.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (path, export.export.export_name.as_str())
        })
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        vec![("vite.config.ts".to_string(), "shouldBundle")],
        "the default export and the imported `sharedAlias` are used; the re-export has no importer"
    );
}
