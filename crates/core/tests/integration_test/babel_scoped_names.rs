use super::common::{create_config, fixture_path};

#[test]
fn babel_scoped_names_follow_babel_name_normalization() {
    let root = fixture_path("babel-scoped-names");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dev_dependencies: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert_eq!(unused_dev_dependencies, vec!["unused-control"]);

    let unlisted: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert!(
        unlisted.is_empty(),
        "unexpected unlisted dependencies: {unlisted:?}"
    );
}
