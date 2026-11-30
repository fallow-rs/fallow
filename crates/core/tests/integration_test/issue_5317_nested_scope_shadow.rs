use crate::common::{create_config, fixture_path};

/// Issue #5317: a `const` in a class static block or in a switch case is
/// local to that scope. A later read on the namespace import of the same name
/// in the enclosing function uses the export, so only `unusedError` stays
/// unused.
#[test]
fn nested_scope_local_does_not_hide_a_later_namespace_read() {
    let root = fixture_path("issue-5317-nested-scope-shadow");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    assert_eq!(
        unused,
        ["unusedError"],
        "a local in a static block or a switch case must not hide the namespace import"
    );
}
