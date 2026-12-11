//! Regression tests for issues #6216 and #6222. A Playwright config with
//! computed projects or with a regular-expression `testMatch` keeps the test
//! files as entry points, and no other file. A source file that nothing
//! imports stays an unused file, and a helper keeps its unused exports.

use super::common::{create_config, fixture_path};

fn analyze(fixture: &str) -> (std::path::PathBuf, fallow_core::results::AnalysisResults) {
    let root = fixture_path(fixture);
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    (root, results)
}

fn unused_files(fixture: &str) -> Vec<String> {
    let (root, results) = analyze(fixture);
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

#[test]
fn regex_test_match_keeps_only_the_matched_files() {
    assert_eq!(
        unused_files("issue-6222-playwright-regex-test-match"),
        vec!["e2e/orphan.ts".to_string()]
    );
    let (_, results) = analyze("issue-6222-playwright-regex-test-match");
    let exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    assert_eq!(exports, vec!["unusedHelper"]);
}
