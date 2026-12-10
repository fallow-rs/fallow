//! Integration tests for the scope check of import provenance (#6102).
//!
//! A catalogue row with an import provenance fires only when the callee root
//! is the import binding. A local binding with the name of the import hides
//! it. A local binding that the extractor traced to a module, such as a
//! function-local `require("node:fs")`, still fires.

use fallow_config::Severity;
use fallow_core::results::AnalysisResults;

use super::common::{create_config_with_rules, fixture_path};

fn analyze_fixture() -> AnalysisResults {
    let root = fixture_path("security-scope-local-bindings");
    let config = create_config_with_rules(root, |rules| {
        rules.security_sink = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

fn findings(results: &AnalysisResults) -> Vec<(String, u32, String)> {
    let mut findings: Vec<(String, u32, String)> = results
        .security_findings
        .iter()
        .map(|finding| {
            let path = finding.path.to_string_lossy().replace('\\', "/");
            let file = path
                .rsplit_once("/src/")
                .map_or(path.as_str(), |(_, file)| file);
            (
                file.to_owned(),
                finding.line,
                finding.category.clone().unwrap_or_default(),
            )
        })
        .collect();
    findings.sort();
    findings
}

#[test]
fn a_local_binding_hides_the_import_of_the_same_name() {
    let results = analyze_fixture();
    let expected = [
        ("local-alias.mjs", 7, "insecure-temp-file"),
        ("local-require.cjs", 5, "insecure-temp-file"),
        ("sequence.ts", 10, "react-router-open-redirect"),
        ("split.svelte", 6, "react-router-open-redirect"),
        ("split.vue", 6, "react-router-open-redirect"),
        ("two-imports.ts", 11, "ssrf"),
    ]
    .map(|(file, line, category)| (file.to_owned(), line, category.to_owned()));
    assert_eq!(findings(&results), expected);
}
