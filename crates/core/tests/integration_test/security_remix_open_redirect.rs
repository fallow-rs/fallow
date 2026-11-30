//! Integration tests for the `remix-open-redirect` catalogue row (#5594).
//!
//! Remix 3 exports `createRedirectResponse`, also as `redirect`, from
//! `remix/response/redirect` and `@remix-run/response/redirect`. The helper
//! builds a redirect `Response` from its first argument, so a non-literal
//! target is an open-redirect candidate. The row fires only when the project
//! declares `remix` or `@remix-run/response`, and only when the callee is the
//! binding of an import from one of the two redirect modules.

use fallow_config::Severity;
use fallow_core::results::{AnalysisResults, SecurityFinding};

use super::common::{create_config_with_rules, fixture_path};

const CATEGORY: &str = "remix-open-redirect";

fn analyze_fixture(name: &str) -> AnalysisResults {
    let root = fixture_path(name);
    let config = create_config_with_rules(root, |rules| {
        rules.security_sink = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

fn findings_on<'a>(results: &'a AnalysisResults, suffix: &str) -> Vec<&'a SecurityFinding> {
    results
        .security_findings
        .iter()
        .filter(|finding| {
            finding
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
        })
        .collect()
}

fn assert_one_candidate(results: &AnalysisResults, suffix: &str, callee: &str) {
    let findings = findings_on(results, suffix);
    assert_eq!(findings.len(), 1, "{suffix}: {findings:#?}");
    let finding = findings[0];
    assert_eq!(finding.category.as_deref(), Some(CATEGORY), "{suffix}");
    assert_eq!(finding.cwe, Some(601), "{suffix}");
    assert!(
        finding.evidence.contains(&format!("Remix {callee}()")),
        "{suffix}: {}",
        finding.evidence
    );
}

fn assert_no_candidate(results: &AnalysisResults, suffix: &str) {
    let findings = findings_on(results, suffix);
    assert!(
        findings
            .iter()
            .all(|finding| finding.category.as_deref() != Some(CATEGORY)),
        "{suffix}: {findings:#?}"
    );
}

#[test]
fn remix_redirect_helpers_fire_with_a_non_literal_target() {
    let results = analyze_fixture("security-remix-open-redirect");
    assert_one_candidate(&results, "app/routes/login.ts", "redirect");
    assert_one_candidate(&results, "app/routes/create.ts", "createRedirectResponse");
}

#[test]
fn remix_redirect_with_a_literal_target_does_not_fire() {
    let results = analyze_fixture("security-remix-open-redirect");
    assert_no_candidate(&results, "app/routes/home.ts");
}

#[test]
fn local_redirect_function_does_not_fire() {
    // The module imports `createRedirectResponse`, but `redirect` is a local
    // function. The row traces the import binding to the callee.
    let results = analyze_fixture("security-remix-open-redirect");
    assert_no_candidate(&results, "app/routes/local.ts");
}

#[test]
fn remix_response_dependency_enables_the_row() {
    let results = analyze_fixture("security-remix-response-open-redirect");
    assert_one_candidate(&results, "app/routes/login.ts", "createRedirectResponse");
}

#[test]
fn row_does_not_fire_without_a_remix_dependency() {
    let results = analyze_fixture("security-remix-open-redirect-plain");
    assert_no_candidate(&results, "app/routes/login.ts");
}
