//! Integration tests for framework entry-point sources (#879).

use fallow_core::results::{AnalysisResults, SecurityFinding, SecurityFindingKind};

use super::common::{create_config_with_rules, fixture_path};

fn analyze_fixture(name: &str) -> AnalysisResults {
    let root = fixture_path(name);
    let config = create_config_with_rules(root, |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    crate::run(&config).expect("analysis should succeed")
}

fn tainted_sink_at_line(results: &AnalysisResults, line: u32) -> &SecurityFinding {
    results
        .security_findings
        .iter()
        .find(|finding| {
            matches!(finding.kind, SecurityFindingKind::TaintedSink) && finding.line == line
        })
        .unwrap_or_else(|| panic!("tainted sink at line {line}"))
}

#[test]
fn express_route_request_param_is_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-879-express");
    let finding = tainted_sink_at_line(&results, 8);
    assert!(finding.source_backed);
    assert!(
        finding.evidence.contains("framework handler input"),
        "evidence should name the matched framework source: {}",
        finding.evidence
    );

    let accessor_finding = tainted_sink_at_line(&results, 9);
    assert!(accessor_finding.source_backed);
    assert!(
        accessor_finding.evidence.contains("http request input"),
        "evidence should prefer the specific request accessor source: {}",
        accessor_finding.evidence
    );
}

#[test]
fn express_source_backed_finding_carries_candidate_source_kind() {
    // Issue #900: slot 1 (source_kind) is the stable catalogue source id, and
    // the sink slot carries the callee. The framework-handler param at line 8
    // matches the framework source; the specific request accessor at line 9
    // matches the http-request source.
    let results = analyze_fixture("security-framework-entry-sources-879-express");

    let handler = tainted_sink_at_line(&results, 8);
    assert_eq!(
        handler.candidate.source_kind.as_deref(),
        Some("framework-handler-input"),
        "slot 1 should be the stable catalogue source id, not the human title"
    );
    assert!(
        handler.candidate.sink.callee.is_some(),
        "the sink slot should carry the captured callee"
    );
    assert_eq!(handler.candidate.sink.category, handler.category);

    let accessor = tainted_sink_at_line(&results, 9);
    assert_eq!(
        accessor.candidate.source_kind.as_deref(),
        Some("http-request-input")
    );
}

#[test]
fn express_enabled_non_route_get_callback_is_not_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-879-express");
    assert!(
        results
            .security_findings
            .iter()
            .all(|finding| finding.line != 12),
        "ordinary cache.get callbacks must not be treated as framework request sources"
    );
}

#[test]
fn generic_route_callback_param_is_not_source_backed_without_enabler() {
    let results = analyze_fixture("security-framework-entry-sources-879-plain");
    let finding = tainted_sink_at_line(&results, 5);
    assert!(!finding.source_backed);
}

#[test]
fn bullmq_worker_job_param_is_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-879-bullmq");
    let finding = tainted_sink_at_line(&results, 4);
    assert!(finding.source_backed);
    assert!(
        finding.evidence.contains("queue job input"),
        "evidence should name the matched queue source: {}",
        finding.evidence
    );
}

#[test]
fn mcp_tool_input_param_is_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-879-mcp");
    let finding = tainted_sink_at_line(&results, 6);
    assert!(finding.source_backed);
    assert!(
        finding.evidence.contains("mcp tool input"),
        "evidence should name the matched MCP source: {}",
        finding.evidence
    );
}

#[test]
fn graphql_resolver_args_param_is_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-899-graphql");
    let finding = tainted_sink_at_line(&results, 4);
    assert!(finding.source_backed);
    assert!(
        finding.evidence.contains("graphql resolver args"),
        "evidence should name the matched GraphQL source: {}",
        finding.evidence
    );
}

#[test]
fn graphql_resolver_args_requires_enabler() {
    let results = analyze_fixture("security-framework-entry-sources-899-plain-graphql");
    let finding = tainted_sink_at_line(&results, 4);
    assert!(!finding.source_backed);
}

#[test]
fn trpc_procedure_input_is_source_backed() {
    let results = analyze_fixture("security-framework-entry-sources-899-trpc");
    let finding = tainted_sink_at_line(&results, 13);
    assert!(finding.source_backed);
    assert!(
        finding.evidence.contains("trpc procedure input"),
        "evidence should name the matched tRPC source: {}",
        finding.evidence
    );
}

#[test]
fn orpc_procedures_report_their_input_source_and_validation() {
    let results = analyze_fixture("security-orpc-procedures");
    let finding = |file: &str| {
        results
            .security_findings
            .iter()
            .find(|finding| finding.path.ends_with(file))
            .unwrap_or_else(|| panic!("finding in {file}"))
    };
    let controls = |file: &str| {
        finding(file)
            .attack_surface
            .as_ref()
            .expect("attack surface entry")
            .defensive_boundary
            .controls
            .iter()
            .map(|control| (control.callee.clone(), control.line))
            .collect::<Vec<_>>()
    };

    for file in ["src/unvalidated.ts", "src/validated.ts"] {
        assert!(finding(file).source_backed, "{file}");
        assert!(
            finding(file).evidence.contains("orpc procedure input"),
            "{}",
            finding(file).evidence
        );
    }
    assert_eq!(controls("src/unvalidated.ts"), []);
    assert_eq!(
        controls("src/validated.ts"),
        [("orpc.procedure.input".to_string(), 5)]
    );
    assert!(!finding("src/other.ts").source_backed);
}

#[test]
fn a_trpc_builder_needs_a_trpc_module_and_no_procedure_name() {
    let results = analyze_fixture("security-trpc-builders");
    let source_backed: Vec<_> = results
        .security_findings
        .iter()
        .filter(|finding| finding.source_backed)
        .map(|finding| finding.path.file_name().expect("file name"))
        .collect();

    assert_eq!(source_backed, ["from-const.ts", "from-function.ts"]);
    // The same chain of another library keeps its candidate without a source.
    assert_eq!(results.security_findings.len(), 3);
}
