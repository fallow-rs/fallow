//! `fallow watch --format json` frames carry the `workspace_diagnostics[]`
//! entries of a one-shot `fallow dead-code` run on the same project.
//!
//! Issue #6254: without them, a consumer of the watch stream cannot see why
//! the results of a frame are degraded, for example `node-modules-missing`.

use crate::common::{copy_fixture, first_watch_frame, parse_json, run_fallow_raw};

fn diagnostics(json: &serde_json::Value) -> &[serde_json::Value] {
    json["workspace_diagnostics"]
        .as_array()
        .expect("the envelope carries workspace_diagnostics[]")
}

fn has_kind(diagnostics: &[serde_json::Value], kind: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic["kind"] == kind)
}

#[test]
fn watch_json_frame_carries_the_workspace_diagnostics_of_dead_code() {
    let project = copy_fixture("basic-project");
    // `**/dist/**` is a default ignore pattern, so the run adds a
    // config-pattern note next to the discovery diagnostics.
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"ignorePatterns":["**/dist/**"]}"#,
    )
    .expect("write config");
    let root = project.path().to_str().expect("utf8 path");

    let one_shot = parse_json(&run_fallow_raw(&[
        "--root",
        root,
        "dead-code",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]));
    let expected = diagnostics(&one_shot);
    assert!(
        has_kind(expected, "node-modules-missing")
            && has_kind(expected, "ignore-patterns-entry-redundant"),
        "dead-code reports the missing node_modules and the redundant pattern: {expected:?}"
    );

    let frame = first_watch_frame(project.path(), &[]);
    assert_eq!(
        diagnostics(&frame),
        expected,
        "the watch frame carries the same diagnostics as dead-code"
    );
}
