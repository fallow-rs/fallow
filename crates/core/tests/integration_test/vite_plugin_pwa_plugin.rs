//! Integration tests for the vite-plugin-pwa plugin.

use super::common::{create_config, fixture_path};

#[test]
fn inject_manifest_service_worker_is_an_entry_point() {
    let root = fixture_path("vite-plugin-pwa-inject-manifest");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(&root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    for path in ["service-worker/app-sw.ts", "service-worker/precache.ts"] {
        assert!(
            !unused_paths.contains(&path.to_string()),
            "vite-plugin-pwa builds {path} into the service worker, unused files: {unused_paths:?}"
        );
    }
    assert!(
        unused_paths.contains(&"service-worker/unused.ts".to_string()),
        "the service worker does not import unused.ts: {unused_paths:?}"
    );
}
