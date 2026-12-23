use super::common::{create_config, fixture_path};

/// A bundler loads `less`, `stylus` and `sugarss` for a stylesheet in that
/// language (issue #7379). The fixture has a Less block, an import of a
/// SugarSS file, and a Stylus block in a component that nothing imports.
#[test]
fn preprocessor_package_needs_a_reachable_stylesheet() {
    let config = create_config(fixture_path("style-preprocessor-packages"));
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert_eq!(unused, ["stylus"]);
    assert!(
        results.dev_dependencies_in_production.is_empty(),
        "a preprocessor runs at build time only"
    );
    assert!(results.unlisted_dependencies.is_empty());
}
