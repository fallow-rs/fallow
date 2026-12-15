//! The next steps probe git refs only through the engine.

use super::read_source_without_line_comments;

#[test]
fn next_step_workspace_ref_probing_routes_through_engine() {
    for source_path in [
        "crates/engine/src/programmatic/next_steps.rs",
        "crates/cli/src/combined/report_probes.rs",
        "crates/cli/src/report/suggestions.rs",
    ] {
        let source = read_source_without_line_comments(source_path).expect("read source");
        assert!(
            source_path.ends_with("suggestions.rs")
                || source.contains(if source_path.starts_with("crates/engine/") {
                    "crate::repo_refs::default_workspace_ref"
                } else {
                    "fallow_engine::repo_refs::default_workspace_ref"
                }),
            "{source_path} must use engine-owned repo-ref probing"
        );
        for forbidden in [
            "Command::new(\"git\")",
            "std::process::Command::new(\"git\")",
            "fn git_ref_exists",
            "fn run_git",
            "symbolic-ref",
            "origin/master",
        ] {
            assert!(
                !source.contains(forbidden),
                "{source_path} must not own git-ref probing helper `{forbidden}`"
            );
        }
    }
}
