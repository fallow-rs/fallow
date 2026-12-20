use super::common::{create_config, fixture_path};

#[test]
fn strapi_convention_files_are_entry_points() {
    // Strapi loads config, bootstrap, API, extension, middleware and policy
    // files by path at boot. No module imports them.
    let root = fixture_path("strapi-plugin");
    let mut config = create_config(root.clone());
    config.runtime = config
        .runtime
        .with(fallow_config::ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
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

    assert!(
        results.unused_exports.is_empty(),
        "Strapi reads the default export of each loaded file: {:?}",
        results.unused_exports
    );

    // Strapi reads only the top level of a convention directory.
    let mut unused_files = unused_files;
    unused_files.sort();
    assert_eq!(
        unused_files,
        vec![
            "src/api/article/services/old/dead.ts".to_string(),
            "src/utils/orphan.ts".to_string(),
        ],
        "only the files that Strapi does not load should report"
    );
}
