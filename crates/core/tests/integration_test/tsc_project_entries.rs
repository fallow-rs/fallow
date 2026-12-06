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

/// A file of a `tsc -p` project that a module from outside the project
/// imports by name is a module of the program, so its unused exports and
/// class members report (issue #5673). Unlike a fixture file, its default
/// export also needs an importer. A file that such a checked file imports by
/// name reports too. A file that a fixture pattern also seeds keeps its
/// default export used, as a fixture file does. A project file that no module
/// imports, a file that only another file of the project imports, and a
/// file that only a dynamic import loads keep public exports.
#[test]
fn tsc_project_file_with_a_named_importer_checks_its_exports() {
    let root = fixture_path("tsc-project-imported-files");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let mut unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| &finding.export)
        .chain(results.unused_types.iter().map(|finding| &finding.export))
        .map(|export| {
            let path = export
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&export.path)
                .to_string_lossy()
                .replace('\\', "/");
            format!("{path}:{}", export.export_name)
        })
        .collect();
    unused_exports.sort();
    assert_eq!(
        unused_exports,
        vec![
            "scripts/format.ts:unusedFormatFlag",
            "scripts/releaseUtils.ts:default",
            "scripts/releaseUtils.ts:unusedReleaseHelper",
            "scripts/types.ts:UnusedReleaseType",
        ],
        "a project file with a named importer outside the project must report \
         its unused exports; a project file with no importer, with only an \
         importer of the project, or with a dynamic importer keeps public exports"
    );

    let unused_members: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|m| (m.member.parent_name.as_str(), m.member.member_name.as_str()))
        .collect();
    assert_eq!(
        unused_members,
        vec![("Releaser", "unusedStep")],
        "a class of an imported project file must report its unused members"
    );
    assert!(
        results.unused_files.is_empty(),
        "every project file stays reachable: {:?}",
        results.unused_files
    );
}

/// `tsrs` is a native port of the TypeScript compiler with the same `-p`
/// and `-b` flags. A `tsrs -p types` script type-checks the files of
/// `types/tsconfig.json`, so these files are entry points (issue #5898).
#[test]
fn tsrs_project_files_become_entry_points() {
    let root = fixture_path("tsrs-project-directory");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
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
    assert_eq!(
        unused_files,
        vec!["src/orphan.ts"],
        "the files that a `tsrs -p` project selects must be entry points"
    );
}
