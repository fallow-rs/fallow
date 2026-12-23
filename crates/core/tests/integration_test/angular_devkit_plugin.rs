use super::common::{create_config, fixture_path};

/// The Angular CLI loads the files that a schematics, migrations or builders
/// collection names (issue #7377). A file that no collection names stays
/// unused, and so does the target of a collection that no `package.json` names.
#[test]
fn files_of_devkit_collections_are_entry_points() {
    let root = fixture_path("angular-devkit-collections");
    let results = crate::run(&create_config(root.clone())).expect("analysis should succeed");

    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort();
    assert_eq!(
        unused_files,
        [
            "libs/store/data/item.ts",
            "libs/store/legacy/old.ts",
            "libs/store/schematics/dead.ts"
        ]
    );
}

/// The manifest of a workspace package names the collection, so the file name
/// does not matter, and only that package declares the devkit. The export after
/// `#` is the one that the CLI calls.
#[test]
fn a_workspace_manifest_names_its_collection() {
    let mut config = create_config(fixture_path("angular-devkit-workspace"));
    config.force_include_entry_exports();
    let results = crate::run(&config).expect("analysis should succeed");

    let names: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.file_name().unwrap())
        .collect();
    assert_eq!(names, ["dead.ts"]);
    let exports: Vec<_> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    assert_eq!(exports, ["stale"]);
}
