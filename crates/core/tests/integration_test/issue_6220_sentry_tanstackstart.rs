use crate::common::{create_config, fixture_path};

#[test]
fn sentry_tanstackstart_server_instrumentation_files_are_entry_points() {
    let root = fixture_path("issue-6220-sentry-tanstackstart");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");
    let unused_files: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    for used in [
        "/instrument.server.mts",
        "/src/instrument.server.ts",
        "/src/sentry-options.ts",
    ] {
        assert!(
            !unused_files.iter().any(|path| path.ends_with(used)),
            "{used} is loaded by the Sentry TanStack Start server build: {unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|path| path.ends_with("/src/instrument.client.ts")),
        "only the server instrumentation file is an entry point: {unused_files:?}"
    );
}
