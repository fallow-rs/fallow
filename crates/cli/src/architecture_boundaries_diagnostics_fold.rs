//! Output routes compose diagnostics from stage-owned lists.

use super::read_source_without_line_comments;

/// Issues #2366, #2392, and #2396: only the session may fold its own discovery
/// diagnostics with the filtered process-registry leg. Output routes receive
/// the diagnostics owned by the stage they serialize and must not re-read the
/// process registry, otherwise call order can leak stale analysis-stage state.
#[test]
fn diagnostics_outputs_use_stage_owned_lists_after_the_session_fold() {
    let registry = read_source_without_line_comments("crates/config/src/workspace/diagnostics.rs")
        .expect("read diagnostics registry");
    assert!(
        registry.contains("pub fn registry_diagnostics_to_fold(")
            && registry.contains("!diagnostic.kind.is_source_walk_recorded()"),
        "the registry owns the fold leg and the walk-recorded filter it applies"
    );

    let session = read_source_without_line_comments("crates/engine/src/session.rs")
        .expect("read engine session");
    assert!(
        session.contains("registry_diagnostics_to_fold("),
        "the engine session's live read must use the filtered registry leg"
    );

    for (path, site, owned_marker) in [
        (
            "crates/cli/src/report/json.rs",
            "the CLI audit family's dead-code section",
            "analysis_diagnostics.to_vec()",
        ),
        (
            "crates/cli/src/combined/output.rs",
            "the CLI combined root fold",
            "result.workspace_diagnostics.as_slice()",
        ),
        (
            "crates/api/src/runtime_json.rs",
            "the programmatic combined root fold",
            "dead_code.output.workspace_diagnostics.clone()",
        ),
    ] {
        let source = read_source_without_line_comments(path).expect("read fold site");
        assert!(
            !source.contains("registry_diagnostics_to_fold("),
            "{site} ({path}) must not re-read process-global diagnostics"
        );
        assert!(
            source.contains(owned_marker),
            "{site} ({path}) must compose diagnostics from stage-owned lists"
        );
    }
}
