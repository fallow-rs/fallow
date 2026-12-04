//! Integration tests for the env reads that a `client-server-leak` finding
//! counts (issue #5396).
//!
//! Fixture `tests/fixtures/security-client-leak-runnable-reads/` has one
//! `"use client"` file per import shape. A transitive secret module counts
//! only the reads that the client can run: top-level code, and the functions
//! that the imported exports reach.

use fallow_config::Severity;
use fallow_core::results::{AnalysisResults, SecurityFinding};

use super::common::{create_config_with_rules, fixture_path};

fn analyze_fixture() -> AnalysisResults {
    let root = fixture_path("security-client-leak-runnable-reads");
    let config = create_config_with_rules(root, |rules| {
        rules.security_client_server_leak = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

fn leak_on<'a>(results: &'a AnalysisResults, file: &str) -> Option<&'a SecurityFinding> {
    let suffix = format!("src/{file}");
    results.security_findings.iter().find(|finding| {
        finding
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with(&suffix)
            && finding.category.as_deref() == Some("client-server-leak")
    })
}

/// The names of the env reads on the secret-source hop of a finding.
fn read_names(finding: &SecurityFinding) -> Vec<String> {
    let hop = finding.trace.last().expect("trace must have hops");
    hop.secret_reads
        .iter()
        .map(|read| read.name.clone())
        .collect()
}

#[test]
fn an_import_of_a_helper_without_reads_is_not_reported() {
    let results = analyze_fixture();
    assert!(
        leak_on(&results, "env-helper-client.tsx").is_none(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn an_import_of_the_function_that_reads_is_reported() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "public-env-client.tsx").expect("createPublicEnv import");
    assert_eq!(read_names(finding), ["process.env.SSO_CLIENT_SECRET"]);
}

#[test]
fn a_local_function_that_an_imported_export_calls_is_reported() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "token-client.tsx").expect("token import");
    assert_eq!(read_names(finding), ["process.env.API_TOKEN"]);
}

#[test]
fn an_export_specifier_alias_is_followed() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "signing-client.tsx").expect("signingKey import");
    assert_eq!(read_names(finding), ["process.env.SIGNING_KEY"]);
}

#[test]
fn a_namespace_import_keeps_every_read() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "namespace-client.tsx").expect("namespace import");
    assert_eq!(
        read_names(finding),
        [
            "process.env.SSO_CLIENT_SECRET",
            "process.env.API_TOKEN",
            "process.env.SIGNING_KEY",
        ]
    );
}

#[test]
fn a_top_level_read_runs_on_every_import() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "module-level-client.tsx").expect("module-level import");
    assert_eq!(read_names(finding), ["process.env.MODULE_LEVEL_SECRET"]);
}

#[test]
fn a_default_import_reaches_the_default_export() {
    let results = analyze_fixture();
    let finding = leak_on(&results, "default-import-client.tsx").expect("default import");
    assert_eq!(read_names(finding), ["process.env.DEFAULT_SECRET"]);
    assert!(
        leak_on(&results, "default-unrelated-client.tsx").is_none(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn vite_built_in_env_vars_are_public() {
    let results = analyze_fixture();
    assert!(
        leak_on(&results, "vite-builtins-client.tsx").is_none(),
        "{:#?}",
        results.security_findings
    );
}

#[test]
fn a_dynamic_import_counts_the_exports_that_its_callback_uses() {
    let results = analyze_fixture();
    for file in ["dynamic-then-client.tsx", "dynamic-await-client.tsx"] {
        let finding = leak_on(&results, file).unwrap_or_else(|| panic!("{file}"));
        assert_eq!(
            read_names(finding),
            ["process.env.DYNAMIC_SECRET"],
            "{file}"
        );
    }
}
