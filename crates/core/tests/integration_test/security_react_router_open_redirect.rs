//! Integration tests for the `react-router-open-redirect` catalogue row (#4951).
//!
//! React Router exports `redirect`, `redirectDocument` and `replace`. Each one
//! builds a redirect `Response` and accepts an absolute URL, so a non-literal
//! target in a `loader` or an `action` is an open-redirect candidate. The row
//! fires only when the project declares `react-router`, `@react-router/dev` or
//! `react-router-dom`, and only when the callee is the binding of an import
//! from `react-router` or `react-router-dom`.

use fallow_config::Severity;
use fallow_core::results::{AnalysisResults, SecurityFinding};

use super::common::{create_config_with_rules, fixture_path};

const CATEGORY: &str = "react-router-open-redirect";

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
        finding
            .evidence
            .contains(&format!("React Router {callee}()")),
        "{suffix}: {}",
        finding.evidence
    );
}

#[test]
fn react_router_redirect_helpers_fire_with_a_non_literal_target() {
    let results = analyze_fixture("security-react-router-open-redirect");
    assert_one_candidate(&results, "app/routes/login.tsx", "redirect");
    assert_one_candidate(&results, "app/routes/logout.tsx", "redirectDocument");
    assert_one_candidate(&results, "app/routes/moved.tsx", "replace");
    let login = findings_on(&results, "app/routes/login.tsx")[0];
    assert_eq!(login.candidate.sink.imported_callee, None);
    assert!(
        !login.evidence.contains("imported as"),
        "{}",
        login.evidence
    );
}

/// A literal same-origin path prefix keeps the redirect on the current origin
/// (issue #5398): `/o/${x}`, `"/t/" + x`, and a `const` bound to
/// `/settings?tab=${x}`.
#[test]
fn react_router_redirect_with_a_literal_same_origin_path_does_not_fire() {
    let results = analyze_fixture("security-react-router-open-redirect");
    let findings = findings_on(&results, "app/routes/org-path.tsx");
    assert!(findings.is_empty(), "{findings:#?}");
}

/// A dynamic first segment (`/${slug}`), a `\` or a tab after the root, and
/// a reassigned `let` binding can each leave the current origin.
#[test]
fn react_router_redirect_with_an_open_first_segment_still_fires() {
    let results = analyze_fixture("security-react-router-open-redirect");
    assert_one_candidate(&results, "app/routes/root-segment.tsx", "redirect");
    assert_one_candidate(&results, "app/routes/protocol-relative.tsx", "redirect");
    assert_one_candidate(&results, "app/routes/reassigned-path.tsx", "redirect");
    assert_one_candidate(&results, "app/routes/tab-root.tsx", "redirect");
}

#[test]
fn react_router_redirect_with_a_literal_target_does_not_fire() {
    let results = analyze_fixture("security-react-router-open-redirect");
    assert!(findings_on(&results, "app/routes/home.tsx").is_empty());
}

#[test]
fn local_redirect_and_replace_functions_do_not_fire() {
    // The module imports `Link` from react-router, but `redirect` and
    // `replace` are local functions. The row traces the import binding to the
    // callee, so a module-level import of the package is not enough.
    let results = analyze_fixture("security-react-router-open-redirect");
    let findings = findings_on(&results, "app/routes/local.tsx");
    assert!(
        findings
            .iter()
            .all(|finding| finding.category.as_deref() != Some(CATEGORY)),
        "{findings:#?}"
    );
}

#[test]
fn a_local_binding_that_hides_the_import_does_not_fire() {
    // A parameter, a local `const`, a hoisted inner function and a catch
    // parameter hide the import of the same name, so their calls do not use
    // React Router (#6102). The `loader` calls the import and still fires.
    let results = analyze_fixture("security-react-router-open-redirect");
    let findings = findings_on(&results, "app/routes/shadowed.tsx");
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].line, 35, "{findings:#?}");
}

#[test]
fn aliased_import_of_a_redirect_helper_fires() {
    // `import { redirect as go }` binds the imported name to a local alias
    // (#5597). The row matches the imported name. The candidate keeps the
    // callee as the code writes it, and the evidence names the React Router
    // helper with the alias (#6097).
    let results = analyze_fixture("security-react-router-open-redirect");
    assert_one_candidate(&results, "app/routes/aliased.tsx", "redirect");
    let finding = findings_on(&results, "app/routes/aliased.tsx")[0];
    assert!(
        finding
            .evidence
            .contains("React Router redirect() (imported as go)."),
        "{}",
        finding.evidence
    );
    assert_eq!(finding.candidate.sink.callee.as_deref(), Some("go"));
    assert_eq!(
        finding.candidate.sink.imported_callee.as_deref(),
        Some("redirect")
    );
}

#[test]
fn aliased_import_does_not_make_a_local_helper_fire() {
    // `redirect` is a local function. The import binds only `go`, so the
    // local call is not a React Router redirect.
    let results = analyze_fixture("security-react-router-open-redirect");
    assert!(findings_on(&results, "app/routes/aliased-local.tsx").is_empty());
}

#[test]
fn alias_with_a_pattern_name_for_another_export_does_not_fire() {
    // `import { href as redirect }` calls `href`, which builds a path and
    // does not redirect. The row matches the imported name, not the alias.
    let results = analyze_fixture("security-react-router-open-redirect");
    assert!(findings_on(&results, "app/routes/aliased-other-export.tsx").is_empty());
}

#[test]
fn react_router_dom_imports_fire_with_a_non_literal_target() {
    // `react-router-dom` 7 re-exports `react-router` (#5594).
    let results = analyze_fixture("security-react-router-dom-open-redirect");
    assert_one_candidate(&results, "app/routes/login.tsx", "redirect");
    assert_one_candidate(&results, "app/routes/logout.tsx", "redirectDocument");
    assert!(findings_on(&results, "app/routes/home.tsx").is_empty());
}

#[test]
fn react_router_dev_dependency_enables_the_row() {
    let results = analyze_fixture("security-react-router-open-redirect-dev");
    assert_one_candidate(&results, "app/routes/login.tsx", "redirect");
}

#[test]
fn row_does_not_fire_without_a_react_router_dependency() {
    let results = analyze_fixture("security-react-router-open-redirect-plain");
    assert!(
        results
            .security_findings
            .iter()
            .all(|finding| finding.category.as_deref() != Some(CATEGORY)),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn same_origin_path_guard_does_not_fire() {
    let results = analyze_fixture("security-react-router-same-origin-guard");
    for suffix in [
        "app/routes/safe-helper.tsx",
        "app/routes/safe-arrow-helper.tsx",
        "app/routes/safe-helper-origin-binding.tsx",
        "app/routes/safe-inline.tsx",
        "app/routes/safe-inline-binding.tsx",
        "app/routes/safe-throw-and-search-params.tsx",
        "app/routes/safe-try-catch.tsx",
        "app/routes/safe-try-catch-throw.tsx",
        "app/routes/safe-href-fallback.tsx",
        "app/routes/safe-href-binding.tsx",
        "app/routes/safe-try-href.tsx",
    ] {
        let findings = findings_on(&results, suffix);
        assert!(
            findings
                .iter()
                .all(|finding| finding.category.as_deref() != Some(CATEGORY)),
            "{suffix}: {findings:#?}"
        );
    }
}

#[test]
fn look_alike_same_origin_guards_still_fire() {
    // Each of these files checks the target in a way that does not prove a
    // same-origin path, so the redirect stays a candidate.
    let results = analyze_fixture("security-react-router-same-origin-guard");
    for suffix in [
        "app/routes/unsafe-origin-only.tsx",
        "app/routes/unsafe-href.tsx",
        "app/routes/unsafe-to-string.tsx",
        "app/routes/unsafe-other-origin.tsx",
        "app/routes/unsafe-and-guard.tsx",
        "app/routes/unsafe-no-exit.tsx",
        "app/routes/unsafe-mutated.tsx",
        "app/routes/unsafe-let-url.tsx",
        "app/routes/unsafe-before-guard.tsx",
        "app/routes/unsafe-protocol-prefix.tsx",
        "app/routes/unsafe-helper-raw-return.tsx",
        "app/routes/unsafe-helper-origin-only.tsx",
        "app/routes/unsafe-helper-mutated.tsx",
        "app/routes/unsafe-helper-untrusted-origin.tsx",
        "app/routes/unsafe-helper-var-origin.tsx",
        "app/routes/unsafe-switch-shadow.tsx",
        "app/routes/unsafe-catch-shadow.tsx",
        "app/routes/unsafe-let-target.tsx",
        "app/routes/unsafe-hoisted-function.tsx",
        "app/routes/unsafe-helper-spread.tsx",
        "app/routes/unsafe-local-url-class.tsx",
        "app/routes/unsafe-catch-returns-value.tsx",
        "app/routes/unsafe-catch-built-value.tsx",
        "app/routes/unsafe-try-finally.tsx",
        "app/routes/unsafe-try-let-url.tsx",
        "app/routes/unsafe-try-const-out-of-scope.tsx",
        "app/routes/unsafe-catch-try-const.tsx",
        "app/routes/unsafe-catch-param-shadow.tsx",
        "app/routes/unsafe-href-type-import.tsx",
        "app/routes/unsafe-href-params.tsx",
        "app/routes/unsafe-href-dynamic.tsx",
        "app/routes/unsafe-href-local.tsx",
        "app/routes/unsafe-href-shadowed-binding.tsx",
        "app/routes/unsafe-href-shadowed-callee.tsx",
    ] {
        assert_one_candidate(&results, suffix, "redirect");
    }
}

#[test]
fn shadowed_url_binding_still_fires() {
    // A second binding of `url` in the body disables the guard for the whole
    // body, so both redirects stay candidates.
    let results = analyze_fixture("security-react-router-same-origin-guard");
    let mut lines: Vec<u32> = findings_on(&results, "app/routes/unsafe-shadowed.tsx")
        .iter()
        .map(|finding| finding.line)
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [10, 12]);
}
