use super::common::{create_config, fixture_path};

/// Create a symlink, removing any existing entry (file, directory, or stale symlink) first.
/// This makes symlink setup idempotent across repeated test runs.
fn force_symlink(target: &std::path::Path, link: &std::path::Path) {
    if link.symlink_metadata().is_ok() {
        if link.is_dir() && !link.is_symlink() {
            let _ = std::fs::remove_dir_all(link);
        } else {
            let _ = std::fs::remove_file(link);
        }
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("symlink creation should succeed");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, link).expect("symlink creation should succeed");
}

#[test]
fn workspace_project_discovers_workspace_packages() {
    let root = fixture_path("workspace-project");

    let nm = root.join("node_modules");
    let _ = std::fs::create_dir_all(nm.join("@workspace"));
    force_symlink(&root.join("packages/shared"), &nm.join("shared"));
    force_symlink(&root.join("packages/utils"), &nm.join("@workspace/utils"));

    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be detected as unused file, found: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"deep.ts".to_string()),
        "deep.ts should NOT be unused (reachable via cross-workspace import through symlink), \
         but found in unused files: {unused_file_names:?}"
    );

    let unused_export_names: Vec<String> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.clone())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedDeep".to_string()),
        "unusedDeep should be detected as unused export, found: {unused_export_names:?}"
    );

    assert!(
        results.unresolved_imports.is_empty(),
        "should have no unresolved imports, found: {:?}",
        results
            .unresolved_imports
            .iter()
            .map(|i| &i.import.specifier)
            .collect::<Vec<_>>()
    );

    assert!(
        results.has_findings(),
        "workspace project should have issues detected"
    );
}

#[test]
fn public_packages_suppress_exported_class_and_enum_members() {
    let root = fixture_path("public-package-members");

    let mut config = create_config(root);
    config.public_packages = vec!["@workspace/public-lib".to_string()];
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    assert!(
        !unused_class_members.contains(&"WorkspaceService.externalApiMethod".to_string()),
        "public package class members are public API and should not be flagged: {unused_class_members:?}"
    );

    let unused_enum_members: Vec<String> = results
        .unused_enum_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    assert!(
        !unused_enum_members.contains(&"PublicStatus.External".to_string()),
        "public package enum members are public API and should not be flagged: {unused_enum_members:?}"
    );
}

#[test]
fn public_package_glob_suppresses_exported_members() {
    let root = fixture_path("public-package-members");
    let mut config = create_config(root);
    config.public_packages = vec!["@workspace/*".to_string()];
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(!results.unused_class_members.iter().any(|member| {
        member.member.parent_name == "WorkspaceService"
            && member.member.member_name == "externalApiMethod"
    }));
    assert!(!results.unused_enum_members.iter().any(|member| {
        member.member.parent_name == "PublicStatus" && member.member.member_name == "External"
    }));
}

#[test]
fn non_public_packages_still_report_unused_class_and_enum_members() {
    let root = fixture_path("public-package-members");

    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    assert!(
        unused_class_members.contains(&"WorkspaceService.externalApiMethod".to_string()),
        "non-public packages should still report unused class members: {unused_class_members:?}"
    );

    let unused_enum_members: Vec<String> = results
        .unused_enum_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    assert!(
        unused_enum_members.contains(&"PublicStatus.External".to_string()),
        "non-public packages should still report unused enum members: {unused_enum_members:?}"
    );
}

#[test]
fn project_state_stable_file_ids_by_path() {
    let root = fixture_path("workspace-project");
    let config = create_config(root);

    let files_a = fallow_core::discover::discover_files(&config);
    let files_b = fallow_core::discover::discover_files(&config);

    assert_eq!(files_a.len(), files_b.len());
    for (a, b) in files_a.iter().zip(files_b.iter()) {
        assert_eq!(a.id, b.id, "FileId mismatch for {:?}", a.path);
        assert_eq!(a.path, b.path);
    }

    for window in files_a.windows(2) {
        assert!(
            window[0].path <= window[1].path,
            "Files not sorted by path: {:?} > {:?}",
            window[0].path,
            window[1].path
        );
    }
}

#[test]
fn project_state_workspace_queries() {
    use fallow_config::discover_workspaces;

    let root = fixture_path("workspace-project");
    let config = create_config(root.clone());
    let files = fallow_core::discover::discover_files(&config);
    let workspaces = discover_workspaces(&root);
    let project = fallow_core::project::ProjectState::new(files, workspaces);

    let names: Vec<&str> = project
        .workspaces()
        .iter()
        .map(|ws| ws.name.as_str())
        .collect();
    for expected in ["app", "shared", "@workspace/utils"] {
        assert!(
            names.contains(&expected),
            "workspace {expected} should be discovered: {names:?}"
        );
    }

    let app_ws = project
        .workspaces()
        .iter()
        .find(|ws| ws.name == "app")
        .unwrap();
    assert!(
        project
            .files()
            .iter()
            .any(|file| file.path.starts_with(&app_ws.root)),
        "app workspace should have at least one file"
    );

    for file in project.files() {
        let by_id = project
            .file_by_id(file.id)
            .expect("every discovered file should resolve by its FileId");
        assert_eq!(by_id.path, file.path);
    }
}

#[test]
fn workspace_exports_map_resolves_subpath_imports() {
    let root = fixture_path("workspace-exports-map");

    let nm = root.join("node_modules");
    let _ = std::fs::create_dir_all(nm.join("@workspace"));
    force_symlink(&root.join("packages/ui"), &nm.join("@workspace/ui"));

    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be detected as unused file, found: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be reachable via exports map subpath import, unused: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"helpers.ts".to_string()),
        "helpers.ts should be reachable via dist→src fallback from exports map, unused: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"internal.ts".to_string()),
        "internal.ts should be reachable via import from utils.ts, unused: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    assert!(
        unused_export_names.contains(&"unusedInternal"),
        "unusedInternal should be unused (internal.ts is not an entry point), found: {unused_export_names:?}"
    );

    assert!(
        !unused_export_names.contains(&"internalHelper"),
        "internalHelper should be used (imported by utils.ts)"
    );

    assert!(
        results.unresolved_imports.is_empty(),
        "should have no unresolved imports, found: {:?}",
        results
            .unresolved_imports
            .iter()
            .map(|i| &i.import.specifier)
            .collect::<Vec<_>>()
    );
}

#[test]
fn workspace_missing_dist_exports_resolve_to_source() {
    let root = fixture_path("workspace-missing-dist-exports");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("packages/toolkit/src/orphan.ts")),
        "unrelated workspace source file should still be unused"
    );
    for terminal in [
        "packages/toolkit/src/blocked.ts",
        "packages/toolkit/src/private.ts",
    ] {
        assert!(
            results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with(terminal)),
            "{terminal} should stay unused because blocked or unexported package subpaths must not fall back to source"
        );
    }
    for reachable in [
        "packages/toolkit/src/index.ts",
        "packages/toolkit/src/query/index.ts",
        "packages/toolkit/src/query/react/index.ts",
    ] {
        assert!(
            !results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with(reachable)),
            "{reachable} should be reachable through workspace exports fallback"
        );
    }

    let unresolved_specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        unresolved_specifiers.contains(&"@reduxjs/toolkit/missing"),
        "workspace export with no source target should remain unresolved: {unresolved_specifiers:?}"
    );
    assert!(
        unresolved_specifiers.contains(&"@reduxjs/toolkit/blocked"),
        "workspace export blocked by package map should remain unresolved: {unresolved_specifiers:?}"
    );
    assert!(
        unresolved_specifiers.contains(&"@reduxjs/toolkit/private"),
        "workspace subpath omitted from exports should remain unresolved: {unresolved_specifiers:?}"
    );
    assert!(
        !unresolved_specifiers.contains(&"@reduxjs/toolkit/query/react"),
        "mapped workspace export should resolve: {unresolved_specifiers:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@reduxjs/toolkit"),
        "declared workspace dependency should receive usage credit: {unused_dep_names:?}"
    );

    let unlisted = results
        .unlisted_dependencies
        .iter()
        .find(|dep| dep.dep.package_name == "@reduxjs/toolkit")
        .expect("undeclared workspace import should report as unlisted");
    assert!(
        unlisted
            .dep
            .imported_from
            .iter()
            .any(|site| site.path.ends_with("examples/undeclared/src/index.ts")),
        "unlisted dependency should point at undeclared workspace import sites: {:?}",
        unlisted.dep.imported_from
    );
    assert!(
        !unlisted
            .dep
            .imported_from
            .iter()
            .any(|site| site.path.ends_with("examples/app/src/index.ts")),
        "declared app workspace should not contribute unlisted sites: {:?}",
        unlisted.dep.imported_from
    );
}

#[test]
fn workspace_package_without_exports_resolves_missing_dist_to_source() {
    let root = fixture_path("workspace-no-exports-missing-dist");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved_specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specifiers.contains(&"@example/lib"),
        "workspace package without exports should resolve to source: {unresolved_specifiers:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@example/lib"),
        "declared workspace dependency should receive usage credit: {unused_dep_names:?}"
    );

    assert!(
        !results
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("packages/lib/src/index.ts")),
        "workspace source entry should be reachable"
    );
    assert!(
        results
            .unused_files
            .iter()
            .any(|f| f.file.path.ends_with("packages/lib/src/orphan.ts")),
        "unrelated workspace source file should remain unused"
    );
}

#[test]
fn workspace_nested_exports_resolves_dist_to_source() {
    let root = fixture_path("workspace-nested-exports");

    let nm = root.join("node_modules");
    let _ = std::fs::create_dir_all(nm.join("@workspace"));
    force_symlink(&root.join("packages/ui"), &nm.join("@workspace/ui"));

    let mut config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();

    assert!(
        !unused_file_names.contains(&"index.ts".to_string()),
        "index.ts should be reachable via exports map root entry, unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be reachable via dist/esm/utils.mjs→src/utils.ts fallback, \
         unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"Button.ts".to_string()),
        "Button.ts should be reachable via dist/esm/components/Button.mjs→src/components/Button.ts \
         fallback, unused: {unused_file_names:?}"
    );

    assert!(
        results.unused_exports.is_empty(),
        "the package exports its root and both subpaths: {:?}",
        results.unused_exports
    );

    // Include entry exports to check which names the app imports through each subpath.
    config.force_include_entry_exports();
    let checked = crate::run(&config).expect("analysis with entry exports should succeed");
    let unused_export_names: Vec<&str> = checked
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedComponent"),
        "the app does not import unusedComponent from the root entry"
    );
    assert!(
        unused_export_names.contains(&"unusedUtil"),
        "unusedUtil should be unused (utils.ts export not imported by app), \
         found: {unused_export_names:?}"
    );
    assert!(
        unused_export_names.contains(&"unusedButtonHelper"),
        "unusedButtonHelper should be unused (Button.ts export not imported by app), \
         found: {unused_export_names:?}"
    );

    assert!(
        !unused_export_names.contains(&"Card"),
        "Card should be used (imported by app)"
    );
    assert!(
        !unused_export_names.contains(&"formatColor"),
        "formatColor should be used (imported by app)"
    );
    assert!(
        !unused_export_names.contains(&"Button"),
        "Button should be used (imported by app)"
    );

    assert!(
        results.unresolved_imports.is_empty(),
        "should have no unresolved imports, found: {:?}",
        results
            .unresolved_imports
            .iter()
            .map(|i| &i.import.specifier)
            .collect::<Vec<_>>()
    );
}

#[test]
fn workspace_package_export_star_barrel_chain_marks_leaf_export_used() {
    let root = fixture_path("workspace-nested-barrel-exports");

    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|e| {
            format!(
                "{}:{}",
                e.export.path.to_string_lossy().replace('\\', "/"),
                e.export.export_name
            )
        })
        .collect();

    assert!(
        !unused_exports
            .iter()
            .any(|entry| entry.ends_with("foo/bar/baz/qux.tsx:PaletteColorSwatch")),
        "PaletteColorSwatch should be used through the workspace package export barrel chain, found: {unused_exports:?}"
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "workspace package export should resolve without node_modules, found: {:?}",
        results
            .unresolved_imports
            .iter()
            .map(|i| &i.import.specifier)
            .collect::<Vec<_>>()
    );
}

#[test]
fn tsconfig_references_discovers_workspaces() {
    use fallow_config::discover_workspaces;

    let root = fixture_path("tsconfig-references");
    let workspaces = discover_workspaces(&root);

    assert!(
        workspaces.len() >= 2,
        "Expected at least 2 workspaces from tsconfig references, got: {workspaces:?}"
    );
    assert!(
        workspaces.iter().any(|ws| ws.name == "@project/core"),
        "Should discover @project/core from package.json name: {workspaces:?}"
    );
    assert!(
        workspaces.iter().any(|ws| ws.name == "ui"),
        "Should discover ui from directory name (no package.json): {workspaces:?}"
    );
}

#[test]
fn tsconfig_references_analysis_detects_unused() {
    let root = fixture_path("tsconfig-references");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string()
        })
        .collect();

    assert!(
        unused_file_names.contains(&"unused.ts".to_string()),
        "unused.ts should be detected as unused file: {unused_file_names:?}"
    );
    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be detected as unused file: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"index.ts".to_string()),
        "index.ts should not be unused: {unused_file_names:?}"
    );
}

#[test]
fn shallow_nested_package_scripts_become_entry_points_without_workspace_config() {
    let root = fixture_path("shallow-package-scripts");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();

    assert!(
        !unused_file_names.contains(&"generate.mjs".to_string()),
        "generate.mjs should be treated as a package.json script entry point: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"helper.mjs".to_string()),
        "helper.mjs should be reachable from generate.mjs: {unused_file_names:?}"
    );
    assert!(
        unused_file_names.contains(&"orphan.mjs".to_string()),
        "orphan.mjs should remain unused: {unused_file_names:?}"
    );
}

/// A monorepo analyzed pre-build, where a workspace package's tsconfig `paths`
/// map a sibling-package specifier to `../*/dist/index.d.ts` (unbuilt output).
/// The TypeScript plugin registers `@fix757/` as a path alias, so the consumer's
/// `@fix757/utils` import matches `matches_plugin_alias`; before the fix, the
/// alias fallback failed (the dist target does not exist) and the import was
/// reported as `unresolved-import` plus `unused-dependency` for `@fix757/utils`.
/// The workspace package fallback must still resolve it against the package's
/// source tree. See issue #757.
#[test]
fn workspace_tsconfig_path_alias_to_unbuilt_dist_resolves_to_source() {
    let root = fixture_path("issue-757-workspace-dist-path-alias");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|i| i.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved.contains(&"@fix757/utils"),
        "`@fix757/utils` should resolve to the workspace source despite the tsconfig \
         path alias pointing at unbuilt dist, unresolved: {unresolved:?}"
    );
    assert!(
        !unresolved.contains(&"@fix757/utils/string"),
        "`@fix757/utils/string` subpath should resolve to the workspace source, \
         unresolved: {unresolved:?}"
    );

    let mut unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    unused_deps.extend(
        results
            .unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str()),
    );
    assert!(
        !unused_deps.contains(&"@fix757/utils"),
        "`@fix757/utils` should be credited as used (its import now resolves), \
         unused deps: {unused_deps:?}"
    );

    let unlisted: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted.contains(&"@fix757/utils"),
        "`@fix757/utils` should not surface as an unlisted dependency, unlisted: {unlisted:?}"
    );

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert!(
        !unused_files.contains(&"index.ts".to_string()),
        "utils/src/index.ts should be reachable via the import, unused: {unused_files:?}"
    );
    assert!(
        !unused_files.contains(&"string.ts".to_string()),
        "utils/src/string.ts should be reachable via the subpath import, unused: {unused_files:?}"
    );
}

#[test]
fn workspace_declaration_exports_with_dotted_names_resolve_to_source() {
    let root = fixture_path("workspace-declaration-dotted-exports");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved_specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        unresolved_specifiers.is_empty(),
        "declaration export targets should map back to source: {unresolved_specifiers:?}"
    );

    for reachable in [
        "packages/lib/src/feature.port.ts",
        "packages/lib/src/helper.mts",
    ] {
        assert!(
            !results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with(reachable)),
            "{reachable} should be reachable through the declaration export target"
        );
    }
}

/// A `<workspace-package>/package.json` import names a file that discovery
/// does not collect. Without `node_modules`, the import must still credit the
/// workspace dependency, the same as an installed workspace package. An
/// `exports` map without a `./package.json` key blocks the import, as in Node.
#[cfg_attr(miri, ignore)]
#[test]
fn workspace_package_json_import_credits_the_workspace_dependency() {
    let root = fixture_path("workspace-package-json-import");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|i| i.import.specifier.as_str())
        .collect();
    assert_eq!(
        unresolved,
        ["@fx/blocked/package.json"],
        "only the subpath that the exports map blocks stays unresolved"
    );

    let unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    for credited in ["@fx/lib", "@fx/plain"] {
        assert!(
            !unused_deps.contains(&credited),
            "{credited} is imported through its package.json, got: {unused_deps:?}"
        );
    }
}

/// `require('..')` from a package subdirectory names the package root. When
/// `main` points at build output that is not on disk, the import uses the
/// source entry, the same as `require('../')`.
#[cfg_attr(miri, ignore)]
#[test]
fn relative_package_root_dot_dot_resolves_to_the_source_entry() {
    let root = fixture_path("relative-package-root-dot-dot");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|i| i.import.specifier.as_str())
        .collect();
    assert!(
        unresolved.is_empty(),
        "require('..') must resolve to the package source, got: {unresolved:?}"
    );
}

/// A deep import into the `outDir` of a workspace package (`lib/build/util`)
/// names build output that is not on disk. The tsconfig `rootDir` and
/// `outDir` of the package map the import to its source file, the same as
/// for the `main` field. The `nodes` package has no `rootDir` and sets
/// `outDir` in a config with an array `extends`. TypeScript 6 then uses the
/// folder of the config as `rootDir`.
#[cfg_attr(miri, ignore)]
#[test]
fn workspace_output_subpath_resolves_through_tsconfig_output_map() {
    let root = fixture_path("workspace-dist-subpath-tsconfig-output");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|i| i.import.specifier.as_str())
        .collect();
    assert!(
        unresolved.is_empty(),
        "output subpaths must resolve to source, got: {unresolved:?}"
    );
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        unused_files.is_empty(),
        "imported source files must be used, got: {unused_files:?}"
    );
}

/// `require('..')` names a package root whose `main` points at unbuilt output
/// in a custom `outDir`. The tsconfig output map of the package maps `main`
/// to the source entry.
#[cfg_attr(miri, ignore)]
#[test]
fn relative_package_root_resolves_main_through_tsconfig_output_map() {
    let root = fixture_path("relative-package-root-tsconfig-output");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|i| i.import.specifier.as_str())
        .collect();
    assert!(
        unresolved.is_empty(),
        "require('..') must resolve to the source entry, got: {unresolved:?}"
    );
}

#[cfg_attr(miri, ignore = "creates temp directories on disk")]
#[test]
fn ignore_workspaces_omits_workspaces_from_discovery_graph_and_catalog_checks() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("apps/web/src")).unwrap();
    std::fs::create_dir_all(root.join("services/api/src")).unwrap();
    std::fs::create_dir_all(root.join("services/worker/src")).unwrap();
    std::fs::create_dir_all(root.join("infra/cdk/src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"name":"mono","private":true,"workspaces":["apps/*","services/*","infra/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - 'apps/*'\n  - 'services/*'\n  - 'infra/*'\ncatalog:\n  express: ^5.0.0\n",
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/package.json"),
        r#"{"name":"@acme/web","main":"src/index.ts","dependencies":{"@acme/api":"workspace:*"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/src/index.ts"),
        "import { apiClient } from '@acme/api';\nexport const run = () => apiClient;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("services/api/package.json"),
        r#"{"name":"@acme/api","main":"src/index.ts","dependencies":{"express":"catalog:"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("services/api/src/index.ts"),
        "export const apiClient = 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("services/api/src/dead-api.ts"),
        "export const deadApi = 2;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("services/worker/package.json"),
        r#"{"name":"@acme/worker","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("services/worker/src/index.ts"),
        "export const start = () => 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("services/worker/src/dead-worker.ts"),
        "export const deadWorker = 3;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("infra/cdk/package.json"),
        r#"{"name":"@acme/cdk","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("infra/cdk/src/index.ts"),
        "export const stack = 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("infra/cdk/src/dead-cdk.ts"),
        "export const deadCdk = 4;\n",
    )
    .unwrap();

    let mut config = fallow_config::FallowConfig {
        ignore_workspaces: vec![
            "services/*".to_owned(),
            "!services/worker".to_owned(),
            "@acme/cdk".to_owned(),
        ],
        ..Default::default()
    }
    .resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    config.rules.unused_catalog_entries = fallow_config::Severity::Error;

    let discovered_files = fallow_core::discover::discover_files(&config);
    let discovered_paths: Vec<String> = discovered_files
        .iter()
        .map(|f| {
            f.path
                .strip_prefix(root)
                .unwrap_or(&f.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert!(
        discovered_paths
            .iter()
            .all(|p| !p.starts_with("services/api/") && !p.starts_with("infra/cdk/")),
        "ignored workspaces must not enter discovery: {discovered_paths:?}"
    );
    assert!(
        discovered_paths
            .iter()
            .any(|p| p == "services/worker/src/dead-worker.ts"),
        "re-included workspace must still be discovered: {discovered_paths:?}"
    );

    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(
        unused_files,
        vec!["services/worker/src/dead-worker.ts"],
        "only non-ignored workspaces should report unused files"
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "importing an ignored workspace must not report unresolved-import: {:?}",
        results.unresolved_imports
    );
    assert!(
        results.unused_dependencies.is_empty(),
        "declared dependency on an ignored workspace must stay credited: {:?}",
        results.unused_dependencies
    );
    assert!(
        results.unused_catalog_entries.is_empty(),
        "catalog entries must not false-positive when workspaces are ignored: {:?}",
        results.unused_catalog_entries
    );
}

#[test]
#[cfg(unix)]
fn ignore_workspaces_blocks_symlinked_workspace_and_symlinked_source_and_refreshes_on_rename() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("packages/app/src")).unwrap();
    std::fs::create_dir_all(root.join("real/api/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"@app/web","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/src/index.ts"),
        "export const ok = 1;\n",
    )
    .unwrap();
    std::fs::write(root.join("real/api/package.json"), r#"{"name":"@app/api"}"#).unwrap();
    std::fs::write(
        root.join("real/api/src/index.ts"),
        "export const secret = 1;\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(root.join("real/api"), root.join("packages/api")).unwrap();
    std::os::unix::fs::symlink(
        root.join("real/api/src/index.ts"),
        root.join("packages/app/src/linked.ts"),
    )
    .unwrap();

    let config = fallow_config::FallowConfig {
        ignore_workspaces: vec!["@app/api".to_owned()],
        ..Default::default()
    }
    .resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let rel_paths = |files: &[fallow_types::discover::DiscoveredFile]| -> Vec<String> {
        files
            .iter()
            .map(|f| {
                f.path
                    .strip_prefix(root)
                    .unwrap_or(&f.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    };

    let before = rel_paths(&fallow_core::discover::discover_files(&config));
    assert_eq!(
        before,
        vec!["packages/app/src/index.ts"],
        "canonical workspace target and symlink pointing into it must both be excluded"
    );

    // Rename the ignored package on disk and reuse the same ResolvedConfig.
    std::fs::write(
        root.join("real/api/package.json"),
        r#"{"name":"@app/current"}"#,
    )
    .unwrap();
    let after = rel_paths(&fallow_core::discover::discover_files(&config));
    assert!(
        after.iter().any(|p| p == "real/api/src/index.ts"),
        "standalone discovery must refresh ignoreWorkspaces after a package rename: {after:?}"
    );
}
