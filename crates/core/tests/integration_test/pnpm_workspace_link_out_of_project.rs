use super::common::create_config;

/// A `pnpm-workspace.yaml` that links out of the project is not read for
/// catalog analysis, so its catalog gives no finding, whether the target
/// exists or not.
#[test]
fn a_pnpm_workspace_file_that_links_out_of_the_project_is_not_read() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().join("project");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(&outside).expect("create outside");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"link-out","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write entry");
    std::os::unix::fs::symlink(
        outside.join("pnpm-workspace.yaml"),
        root.join("pnpm-workspace.yaml"),
    )
    .expect("create link");

    let entries = |root: &std::path::Path| -> Vec<String> {
        let results = fallow_core::analyze(&create_config(root.to_path_buf()))
            .expect("analysis should succeed");
        results
            .unused_catalog_entries
            .iter()
            .map(|finding| finding.entry.entry_name.clone())
            .collect()
    };
    let missing = entries(&root);
    std::fs::write(
        outside.join("pnpm-workspace.yaml"),
        "catalog:\n  outside-entry: ^1.0.0\n",
    )
    .expect("write outside file");
    let present = entries(&root);

    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(present, missing, "the answer must not depend on the target");
}
