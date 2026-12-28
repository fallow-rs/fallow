//! Astro config with the Starlight integration: files named in the
//! `components` overrides, the local `customCss` entries and `routeMiddleware`
//! are used, and a package named in `customCss` is a used dependency. So is
//! `ec.config.mjs`. A component that the config does not name stays an unused
//! file, and an export that Starlight does not import stays an unused export.

use super::common::{create_config, fixture_path};

#[test]
fn credits_the_files_that_starlight_loads() {
    let root = fixture_path("astro-starlight-config");
    let mut config = create_config(root);
    config.force_include_entry_exports();
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        !unused_files
            .iter()
            .any(|p| p.ends_with("src/components/Header.astro")),
        "a component override named in the config is used: {unused_files:?}"
    );
    assert!(
        !unused_files
            .iter()
            .any(|p| p.ends_with("src/styles/custom.css")),
        "a local customCss file is used: {unused_files:?}"
    );
    assert!(
        unused_files
            .iter()
            .any(|p| p.ends_with("src/components/Orphan.astro")),
        "a component that the config does not name stays unused: {unused_files:?}"
    );

    for loaded in ["ec.config.mjs", "src/routeData.ts"] {
        assert!(
            !unused_files.iter().any(|p| p.ends_with(loaded)),
            "Starlight loads {loaded}: {unused_files:?}"
        );
    }

    let unused_exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert_eq!(unused_exports, ["unusedHelper"]);

    let unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_deps.contains(&"@fontsource/inter"),
        "a package named in customCss is used: {unused_deps:?}"
    );
}
