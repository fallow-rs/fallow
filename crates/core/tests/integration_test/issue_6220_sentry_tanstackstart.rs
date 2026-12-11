use crate::common::{create_config, fixture_path};

#[test]
fn sentry_tanstackstart_server_instrumentation_file_is_an_entry_point() {
    let root = fixture_path("issue-6220-sentry-tanstackstart");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");
    let unused_files: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    let is_unused = |suffix: &str| unused_files.iter().any(|path| path.ends_with(suffix));

    assert!(
        !is_unused("/instrument.server.mts") && !is_unused("/src/sentry-options.ts"),
        "the SDK loads the root instrumentation file and its imports: {unused_files:?}"
    );
    assert!(
        is_unused("/src/instrument.server.ts"),
        "the SDK loads only the first match, so the src/ file stays unused: {unused_files:?}"
    );
    assert!(
        is_unused("/src/instrument.client.ts"),
        "only the server instrumentation file is an entry point: {unused_files:?}"
    );
}
