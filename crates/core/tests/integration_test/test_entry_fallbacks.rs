//! Regression test for issue #6216. A Playwright config with `testDir: '.'`
//! and computed projects keeps the test files as entry points, and no other
//! file. A source file that nothing imports stays an unused file.

use super::common::{create_config, fixture_path};

fn unused_files(fixture: &str) -> Vec<String> {
    let root = fixture_path(fixture);
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            let path = finding
                .file
                .path
                .strip_prefix(&root)
                .unwrap_or(&finding.file.path);
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

#[test]
fn computed_playwright_projects_keep_only_test_files() {
    assert_eq!(
        unused_files("issue-6216-playwright-computed-projects"),
        vec!["util/orphan.ts".to_string()]
    );
}
