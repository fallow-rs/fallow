//! A package script such as `tsc -p types/` type-checks the files that the
//! `include` and `files` of `types/tsconfig.json` select. These files have
//! no importer, so they must be entry points (issue #5627). A project that
//! emits into an `outDir` and a project in a directory with a named
//! `package.json` add no entry points. A `package.json` without a `name`
//! only sets the module format. A project with an `include` pattern or a
//! `files` path outside its config directory checks a part of the package
//! source and adds no entry points at all (issue #5672). A pattern that
//! leaves the config directory and comes back into it stays inside.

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
            "files-escape/check.ts",
            "lib-build/src/built.ts",
            "packages/pkg/src/pkg.ts",
            "src/core/stale.ts",
            "src/orphan.ts",
            "types/deep/snapshots/snap.ts",
            "types/fixtures/stale.ts",
            "types/notes.js",
        ],
        "files that a type-check project selects must be entry points; \
         excluded files, files of a build or package project, and files \
         of a project that reaches outside its config directory must stay unused"
    );
}

#[test]
fn tsc_project_of_package_source_adds_no_entry_points() {
    let root = fixture_path("tsc-project-directory");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_members: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|m| (m.member.parent_name.as_str(), m.member.member_name.as_str()))
        .collect();
    assert!(
        unused_members.contains(&("Engine", "start")),
        "a file of a project that also includes ../shared is package source, \
         not an entry point, so its unused class members must report: {unused_members:?}"
    );

    let unused_exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|export| export.export.export_name.as_str())
        .collect();
    assert!(
        unused_exports.contains(&"unusedEngineFlag"),
        "an export of package source that no module imports must report: {unused_exports:?}"
    );
}
