//! `ssrf` candidates in code that only the browser runs (issue #5397).
//!
//! Fixture `tests/fixtures/security-ssrf-browser-only/` has requests in
//! browser-only files, in browser-only call sites of a component, and in
//! code that the server also runs.

use fallow_config::Severity;
use fallow_core::results::AnalysisResults;

use super::common::{create_config_with_rules, fixture_path};

fn analyze() -> AnalysisResults {
    let root = fixture_path("security-ssrf-browser-only");
    let config = create_config_with_rules(root, |rules| {
        rules.security_sink = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

/// The lines of the `ssrf` candidates in the file that ends with `suffix`.
fn ssrf_lines(results: &AnalysisResults, suffix: &str) -> Vec<u32> {
    let mut lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|finding| {
            finding
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
                && finding.category.as_deref() == Some("ssrf")
        })
        .map(|finding| finding.line)
        .collect();
    lines.sort_unstable();
    lines
}

#[test]
fn requests_in_browser_only_files_are_not_reported() {
    let results = analyze();
    for file in [
        "src/use-client.tsx",
        "src/client-only-marker.ts",
        "src/browser-helper.ts",
    ] {
        assert_eq!(ssrf_lines(&results, file), Vec::<u32>::new(), "{file}");
    }
}

#[test]
fn requests_that_the_server_runs_stay_reported() {
    let results = analyze();
    assert_eq!(ssrf_lines(&results, "src/server.ts"), [3]);
    assert_eq!(ssrf_lines(&results, "src/shared-helper.ts"), [1]);
}

#[test]
fn only_render_time_and_exported_requests_of_a_component_stay_reported() {
    let results = analyze();
    assert_eq!(ssrf_lines(&results, "src/card.tsx"), [5, 7, 20]);
}

#[test]
fn a_use_client_file_with_a_server_export_stays_reported() {
    let results = analyze();
    assert_eq!(ssrf_lines(&results, "src/use-client-server-props.tsx"), [4]);
}
