use super::*;

#[test]
fn companions_do_not_own_sarif_family_assembly() {
    let clients = ["crates/similar/src", "crates/type-aware/src"];
    for client in clients {
        for file in ["dead_code_sarif.rs", "sarif_output.rs"] {
            assert!(
                !workspace_root().join(client).join(file).exists(),
                "{file} must stay in fallow-output"
            );
        }
    }
    for source_path in rust_sources_under(clients) {
        let source = read_source_without_line_comments(&source_path)
            .unwrap_or_else(|error| panic!("read {source_path}: {error}"));
        if source_path.contains("sarif") || source.contains("Sarif") {
            assert!(
                !source.contains("fn push_"),
                "{source_path} must delegate SARIF builders to fallow-output"
            );
        }
        for forbidden in [
            "SarifFindingFields",
            "SarifSourceSnippetCache",
            "SarifDocumentInput",
            "build_sarif_document",
            "build_sarif_result_with_snippet",
            "append_sarif_findings",
            "struct SarifCtx",
            "type SarifRuleBuilder",
            "fn sarif_",
            "fn push_sarif",
        ] {
            assert!(
                !source.contains(forbidden),
                "{source_path} must delegate SARIF-family assembly to fallow-output instead of owning `{forbidden}`"
            );
        }
    }
}

#[test]
fn output_owns_sarif_family_assembly() {
    let dead_code = read_source_without_line_comments("crates/output/src/dead_code_sarif.rs")
        .expect("read output dead-code SARIF module");
    for required in [
        "pub fn build_dead_code_sarif",
        "SarifFindingFields",
        "SarifSourceSnippetCache",
        "append_sarif_findings",
        "build_sarif_document",
    ] {
        assert!(
            dead_code.contains(required),
            "fallow-output must own dead-code SARIF assembly: {required}"
        );
    }

    let analysis = read_source_without_line_comments("crates/output/src/analysis_sarif.rs")
        .expect("read output analysis SARIF module");
    for required in [
        "pub fn build_duplication_sarif",
        "pub fn build_grouped_duplication_sarif",
        "pub fn build_health_sarif",
        "pub fn annotate_sarif_results",
    ] {
        assert!(
            analysis.contains(required),
            "fallow-output must own analysis SARIF assembly: {required}"
        );
    }
}
