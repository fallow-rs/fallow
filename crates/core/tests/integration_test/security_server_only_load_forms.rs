//! Integration tests for the forms that load a server-only module in the
//! `server-only-import` rule: a static import, a re-export and an `import()`.
//!
//! Fixture `tests/fixtures/security-react-router-server-only-forms/` has one
//! React Router route per form. Each route reaches `node:fs` or
//! `next/headers` through one module of `app/utils/`, or loads it itself.

use fallow_config::Severity;
use fallow_core::results::{AnalysisResults, SecurityFinding};

use super::common::{create_config_with_rules, fixture_path};

const SERVER_ONLY: &str = "server-only-import";

fn analyze_fixture() -> AnalysisResults {
    let root = fixture_path("security-react-router-server-only-forms");
    let config = create_config_with_rules(root, |rules| {
        rules.security_client_server_leak = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

fn normalized(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn server_only_on<'a>(results: &'a AnalysisResults, route: &str) -> Vec<&'a SecurityFinding> {
    let suffix = format!("app/routes/{route}.tsx");
    results
        .security_findings
        .iter()
        .filter(|f| {
            normalized(&f.path).ends_with(&suffix) && f.category.as_deref() == Some(SERVER_ONLY)
        })
        .collect()
}

/// The callee, the sink path and the sink position of the one candidate of a
/// route.
fn single_sink(results: &AnalysisResults, route: &str) -> (Option<String>, String, (u32, u32)) {
    let findings = server_only_on(results, route);
    assert_eq!(
        findings.len(),
        1,
        "{route}: {:#?}",
        results.security_findings
    );
    let hop = findings[0].trace.last().expect("trace must have hops");
    (
        findings[0].candidate.sink.callee.clone(),
        normalized(&hop.path),
        (hop.line, hop.col),
    )
}

#[test]
fn a_static_import_names_the_module() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "static-control");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(sink.ends_with("app/utils/static-control.ts"), "{sink}");
}

#[test]
fn a_named_re_export_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, position) = single_sink(&results, "reexport-named");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(sink.ends_with("app/utils/reexport-named.ts"), "{sink}");
    assert_eq!(position, (1, 9));
}

#[test]
fn a_star_re_export_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "reexport-star");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(sink.ends_with("app/utils/reexport-star.ts"), "{sink}");
}

#[test]
fn a_namespace_re_export_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "reexport-star-as");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(sink.ends_with("app/utils/reexport-star-as.ts"), "{sink}");
}

#[test]
fn a_type_only_re_export_is_not_a_server_only_load() {
    let results = analyze_fixture();
    assert!(
        server_only_on(&results, "reexport-type").is_empty(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn a_re_export_of_a_server_only_next_headers_api_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "reexport-next-headers");
    assert_eq!(callee.as_deref(), Some("next/headers"));
    assert!(
        sink.ends_with("app/utils/reexport-next-headers.ts"),
        "{sink}"
    );
}

#[test]
fn a_re_export_of_another_next_headers_name_is_not_a_server_only_load() {
    let results = analyze_fixture();
    assert!(
        server_only_on(&results, "reexport-next-headers-other").is_empty(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn an_import_call_in_a_route_component_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, position) = single_sink(&results, "dynamic-in-component");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(
        sink.ends_with("app/routes/dynamic-in-component.tsx"),
        "{sink}"
    );
    assert_eq!(position, (5, 7));
}

#[test]
fn an_import_call_in_a_helper_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "dynamic-in-helper");
    assert_eq!(callee.as_deref(), Some("node:fs"));
    assert!(sink.ends_with("app/utils/dynamic-helper.ts"), "{sink}");
}

#[test]
fn an_import_call_that_destructures_a_server_only_next_headers_api_is_a_server_only_load() {
    let results = analyze_fixture();
    let (callee, sink, _) = single_sink(&results, "dynamic-next-headers");
    assert_eq!(callee.as_deref(), Some("next/headers"));
    assert!(
        sink.ends_with("app/routes/dynamic-next-headers.tsx"),
        "{sink}"
    );
}

#[test]
fn an_import_call_that_destructures_another_next_headers_name_is_not_a_server_only_load() {
    let results = analyze_fixture();
    assert!(
        server_only_on(&results, "dynamic-next-headers-other").is_empty(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn an_import_call_in_the_loader_is_not_a_server_only_load() {
    let results = analyze_fixture();
    assert!(
        server_only_on(&results, "dynamic-in-loader").is_empty(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn an_ssr_false_import_call_is_not_a_server_only_load() {
    let results = analyze_fixture();
    assert!(
        server_only_on(&results, "dynamic-ssr-false").is_empty(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn a_dot_server_module_stays_a_sink_through_a_re_export_and_an_import_call() {
    let results = analyze_fixture();
    for route in ["reexport-server-module", "dynamic-server-module"] {
        let (callee, sink, _) = single_sink(&results, route);
        assert_eq!(callee, None, "{route}");
        assert!(
            sink.ends_with("app/utils/config.server.ts"),
            "{route}: {sink}"
        );
    }
}

/// The intermediate hop of a re-export from a `.server` module names the
/// `export ... from` line. A `--gate new` run matches a candidate to the
/// changed lines by this hop, so line 1 hides a re-export that a change
/// appends to an existing module.
#[test]
fn the_intermediate_hop_of_a_dot_server_re_export_names_the_re_export_line() {
    let results = analyze_fixture();
    for route in ["reexport-server-module-late", "reexport-star-server-module"] {
        let findings = server_only_on(&results, route);
        assert_eq!(
            findings.len(),
            1,
            "{route}: {:#?}",
            results.security_findings
        );
        let trace = &findings[0].trace;
        assert_eq!(trace.len(), 3, "{route}: {trace:#?}");
        let hop = &trace[1];
        assert!(
            normalized(&hop.path).ends_with(&format!("app/utils/{route}.ts")),
            "{route}: {hop:#?}"
        );
        assert_eq!(hop.line, 5, "{route}: {hop:#?}");
    }
}
