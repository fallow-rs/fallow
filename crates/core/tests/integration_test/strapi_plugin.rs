use super::common::{create_config, fixture_path};

#[test]
fn strapi_convention_files_are_entry_points() {
    // Strapi loads config, bootstrap, API, extension, middleware and policy
    // files by path at boot. No module imports them.
    let root = fixture_path("strapi-plugin");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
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

    assert!(
        results.unused_dependencies.is_empty(),
        "framework-loaded packages should not report: {:?}",
        results.unused_dependencies
    );

    assert_eq!(
        unused_files,
        vec!["src/utils/orphan.ts".to_string()],
        "only the non-convention file should report"
    );
}
