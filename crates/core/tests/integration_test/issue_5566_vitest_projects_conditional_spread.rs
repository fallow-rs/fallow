//! Issue #5566: `test.projects` can hold a project behind a conditional
//! spread, `...(flag === false ? [] : [defineProject(project)])`. The setup
//! file and the test files of such a project must stay reachable, or each one
//! is a false `unused-file`.

use super::common::{create_config, fixture_path};

#[test]
fn project_behind_a_conditional_spread_keeps_its_setup_and_test_files() {
    let root = fixture_path("issue-5566-vitest-projects-conditional-spread");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let mut unused: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        vec!["test/orphan.ts".to_string()],
        "only the orphan is unused: Vitest loads the setup file and both test files"
    );
}
