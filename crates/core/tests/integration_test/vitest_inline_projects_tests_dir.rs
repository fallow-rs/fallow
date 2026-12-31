//! Regression test for issue #5554. A Vitest config with only inline
//! `test.projects` gives every test file of the run, so a helper module below
//! `__tests__/` that no project include selects is no entry point, and its
//! unused export is reported.

use super::common::{create_config, fixture_path};

#[test]
fn inline_projects_keep_a_tests_dir_helper_out_of_the_entry_points() {
    let root = fixture_path("issue-5554-vitest-inline-projects-tests-dir");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| {
            let path = finding
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&finding.export.path);
            format!(
                "{}:{}",
                path.to_string_lossy().replace('\\', "/"),
                finding.export.export_name
            )
        })
        .collect();
    assert_eq!(
        unused_exports,
        vec!["src/__tests__/helpers.ts:unusedHelper".to_string()]
    );
}

#[test]
fn inline_environment_credits_its_peer_without_node_modules() {
    let root = fixture_path("issue-5554-vitest-inline-projects-tests-dir");
    let results = crate::run(&create_config(root)).expect("analysis should succeed");
    assert!(
        !results
            .unused_dev_dependencies
            .iter()
            .any(|finding| finding.dep.package_name == "@edge-runtime/vm")
    );
}
