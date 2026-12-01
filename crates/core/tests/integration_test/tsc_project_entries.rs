//! A package script such as `tsc -p types/` type-checks the files that the
//! `include` and `files` of `types/tsconfig.json` select. These files have
//! no importer, so they must be entry points (issue #5627). A project that
//! emits into an `outDir`, a project in a directory with a named
//! `package.json`, and a pattern outside the config directory add no entry
//! points. A `package.json` without a `name` only sets the module format.

use super::common::{create_config, fixture_path};

#[test]
fn tsc_project_files_become_entry_points() {
    let root = fixture_path("tsc-project-directory");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort();
    assert_eq!(
        unused_files,
        vec![
            "checks/other.ts",
            "decl-build/src/declared.ts",
            "lib-build/src/built.ts",
            "packages/pkg/src/pkg.ts",
            "src/orphan.ts",
            "types/deep/snapshots/snap.ts",
            "types/fixtures/stale.ts",
            "types/notes.js",
        ],
        "files that a type-check project selects must be entry points; \
         excluded files, files of a build or package project, and files \
         outside the config directory must stay unused"
    );
}
