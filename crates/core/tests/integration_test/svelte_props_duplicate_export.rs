//! An `export` in the instance script of a Svelte component declares a prop
//! or a member of the component instance, not a module export (issue #7375).

use super::common::{create_config, fixture_path};

#[test]
fn duplicate_export_reads_only_the_module_script_of_a_svelte_component() {
    let config = create_config(fixture_path("svelte-props-duplicate-export"));
    let results = crate::run(&config).expect("analysis should succeed");

    let names: Vec<&str> = results
        .duplicate_exports
        .iter()
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    assert_eq!(
        names,
        ["load"],
        "only the export of the two module scripts is a duplicate module export"
    );
}
