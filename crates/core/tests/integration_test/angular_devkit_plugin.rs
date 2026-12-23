use super::common::{create_config, fixture_path};

/// The Angular CLI loads the files that a schematics, migrations or builders
/// collection names (issue #7377). A file that no collection names stays
/// unused, and so does the target of a `collection.json` with other content.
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
        ["libs/store/data/item.ts", "libs/store/schematics/dead.ts"]
    );
}
