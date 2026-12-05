use super::common::{create_config, fixture_path};

#[test]
fn babel_module_prefix_credits_the_exact_package() {
    let root = fixture_path("babel-module-prefix");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dev_dependencies: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();

    assert_eq!(unused_dev_dependencies, vec!["unused-control"]);
}
