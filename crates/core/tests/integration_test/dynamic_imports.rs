use super::common::{create_config, fixture_path};

#[test]
fn dynamic_import_makes_module_reachable() {
    let root = fixture_path("dynamic-imports");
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
        !unused_file_names.contains(&"lazy.ts".to_string()),
        "lazy.ts should be reachable via dynamic import, unused files: {unused_file_names:?}"
    );

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be unused, found: {unused_file_names:?}"
    );
}

#[test]
fn dynamic_import_literal_edges_match_static_imports() {
    let root = fixture_path("dynamic-import-literals");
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
        !unused_file_names.contains(&"notes.ts".to_string()),
        "parent-relative literal dynamic import should keep notes.ts reachable: {unused_file_names:?}"
    );
    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "unreferenced files should still be reported: {unused_file_names:?}"
    );

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|import| import.import.specifier.as_str())
        .collect();
    assert!(
        unresolved_specs.contains(&"./missing"),
        "missing literal dynamic import should be reported unresolved: {unresolved_specs:?}"
    );

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted_names.contains(&"@some/package"),
        "listed package used through literal dynamic import should not be unlisted: {unlisted_names:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@some/package"),
        "literal dynamic package import should credit dependency usage: {unused_dep_names:?}"
    );
}

#[test]
fn vitest_vi_mock_makes_auto_mock_reachable() {
    let root = fixture_path("vitest-auto-mocks");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files.contains(&"src/services/__mocks__/api.ts".to_string()),
        "auto mock should be reachable via vi.mock(), unused files: {unused_files:?}"
    );
    assert!(
        unused_files.contains(&"src/services/__mocks__/unused.ts".to_string()),
        "unreferenced mock siblings should still be unused, found: {unused_files:?}"
    );
    assert!(
        unused_files.contains(&"src/services/orphan.ts".to_string()),
        "ordinary orphan files should still be unused, found: {unused_files:?}"
    );

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .filter_map(|export| {
            let path = export
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&export.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (path == "src/services/__mocks__/api.ts").then(|| export.export.export_name.clone())
        })
        .collect();
    assert!(
        unused_exports.is_empty(),
        "auto mock exports should be credited as namespace-used, found: {unused_exports:?}"
    );
}

#[test]
fn vitest_vi_do_mock_credits_manual_mock_sibling() {
    let root = fixture_path("vitest-do-mocks");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files.contains(&"src/services/__mocks__/api.ts".to_string()),
        "manual mock referenced only through vi.doMock() must be credited, unused files: {unused_files:?}"
    );
    assert!(
        !unused_files.contains(&"src/services/api.ts".to_string()),
        "doMock target must stay credited, unused files: {unused_files:?}"
    );
    assert!(
        unused_files.contains(&"src/services/__mocks__/unused.ts".to_string()),
        "unreferenced mock siblings should still be unused, found: {unused_files:?}"
    );
}

#[test]
fn vitest_vi_mock_factory_credits_target_and_skips_auto_mock_synthesis() {
    let root = fixture_path("issue-311-vi-mock-factory-target");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert!(
        !unused_files.contains(&"src/bar/foo.ts".to_string()),
        "vi.mock target must be credited as referenced even when paired with a factory; \
         found unused_files: {unused_files:?}"
    );

    let unresolved_specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|imp| imp.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specifiers
            .iter()
            .any(|s| s.contains("__mocks__")),
        "factory-form vi.mock must NOT synthesize a `__mocks__/<file>` import; \
         found unresolved_imports: {unresolved_specifiers:?}"
    );

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .filter_map(|export| {
            let path = export
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&export.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (path == "src/bar/foo.ts").then(|| export.export.export_name.clone())
        })
        .collect();
    assert_eq!(
        unused_exports,
        vec![
            "useRegenerateSlotTextMutation".to_string(),
            "stillUnused".to_string(),
        ],
        "factory-form vi.mock should keep the target file reachable without blanket-crediting its exports"
    );
}

#[test]
fn vitest_vi_mock_without_sibling_does_not_surface_unresolved_import() {
    let root = fixture_path("issue-378-vi-mock-no-sibling");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|imp| imp.import.specifier.as_str())
        .collect();
    assert!(
        unresolved.is_empty(),
        "vi.mock auto-mock synthesis with no on-disk sibling must not surface as `unresolved-import`, got: {unresolved:?}"
    );

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert!(
        !unused_files.contains(&"src/utils/exportElementAsPng.ts".to_string()),
        "alias-resolved vi.mock target must still be credited as referenced, got unused_files: {unused_files:?}"
    );
    assert!(
        !unused_files.contains(&"src/utils/sibling.ts".to_string()),
        "relative vi.mock target must still be credited as referenced, got unused_files: {unused_files:?}"
    );
}

/// A manual mock repeats the exports of its own module on purpose, so the
/// pair is not a duplicate export (issue #4855). An unrelated file with the
/// same export stays a duplicate of the module, and a mock whose own module
/// is absent from the group stays a duplicate of the other file.
#[test]
fn manual_mock_and_its_module_are_not_duplicate_exports() {
    let root = fixture_path("vitest-manual-mock-duplicate-exports");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let mut groups: Vec<(String, Vec<String>)> = results
        .duplicate_exports
        .iter()
        .map(|dup| {
            let mut paths: Vec<String> = dup
                .export
                .locations
                .iter()
                .map(|loc| {
                    loc.path
                        .strip_prefix(&root)
                        .unwrap_or(&loc.path)
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            paths.sort();
            (dup.export.export_name.clone(), paths)
        })
        .collect();
    groups.sort();

    let paths = |list: &[&str]| list.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(
        groups,
        vec![
            (
                "formatAmount".to_string(),
                paths(&["src/legacy/format.ts", "src/lib/parse.ts"])
            ),
            (
                "now".to_string(),
                paths(&["src/shared/__mocks__/time.ts", "src/time.ts"])
            ),
        ]
    );
}

#[test]
fn dynamic_import_pattern_makes_files_reachable() {
    let root = fixture_path("dynamic-import-patterns");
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
        !unused_file_names.contains(&"en.ts".to_string()),
        "en.ts should be reachable via template literal import pattern, unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"fr.ts".to_string()),
        "fr.ts should be reachable via template literal import pattern, unused: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"home.ts".to_string()),
        "home.ts should be reachable via concat import pattern, unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"about.ts".to_string()),
        "about.ts should be reachable via concat import pattern, unused: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be reachable via static dynamic import"
    );

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be detected as unused file, found: {unused_file_names:?}"
    );
}

#[test]
fn conditional_dynamic_import_reaches_both_branches() {
    let root = fixture_path("dynamic-import-conditional");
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

    for reachable in ["m.mjs", "x.mjs", "y.mjs"] {
        assert!(
            !unused_file_names.contains(&reachable.to_string()),
            "{reachable} should be reachable through the dynamic import, unused: {unused_file_names:?}"
        );
    }
    assert!(
        unused_file_names.contains(&"orphan.mjs".to_string()),
        "a genuinely-unreferenced file should still be reported, found: {unused_file_names:?}"
    );

    // The destructured `a` and the conditional-branch `run` (via `backend.run()`)
    // are consumed, so only the orphan's export remains dead.
    let unused_exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                e.export.export_name.clone(),
            )
        })
        .collect();
    assert!(
        !unused_exports
            .iter()
            .any(|(file, _)| matches!(file.as_str(), "m.mjs" | "x.mjs" | "y.mjs")),
        "exports of dynamically-imported modules should be credited, unused: {unused_exports:?}"
    );
}

#[test]
fn fully_dynamic_import_does_not_fabricate_reachability() {
    let root = fixture_path("dynamic-import-runtime-var");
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
        unused_file_names.contains(&"real.mjs".to_string()),
        "a runtime-variable import (import(someVar)) must not reach arbitrary files, unused: {unused_file_names:?}"
    );
}

#[test]
fn vite_glob_makes_files_reachable() {
    let root = fixture_path("vite-glob");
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
        !unused_file_names.contains(&"Button.ts".to_string()),
        "Button.ts should be reachable via import.meta.glob, unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"Modal.ts".to_string()),
        "Modal.ts should be reachable via import.meta.glob, unused: {unused_file_names:?}"
    );

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be unused (not matched by glob), found: {unused_file_names:?}"
    );
}

#[test]
fn webpack_context_makes_files_reachable() {
    let root = fixture_path("webpack-context");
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
        !unused_file_names.contains(&"arrow.ts".to_string()),
        "arrow.ts should be reachable via require.context, unused: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"star.ts".to_string()),
        "star.ts should be reachable via require.context, unused: {unused_file_names:?}"
    );

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be unused (not in icons/), found: {unused_file_names:?}"
    );
}

#[test]
fn member_read_on_awaited_dynamic_import_credits_that_export() {
    let root = fixture_path("dynamic-import-direct-member");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|export| {
            let path = export
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&export.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            format!("{path}:{}", export.export.export_name)
        })
        .collect();
    unused_exports.sort();

    assert_eq!(
        unused_exports,
        vec![
            "src/a.ts:KA".to_string(),
            "src/a.ts:unusedA".to_string(),
            "src/b.ts:unusedB".to_string(),
            "src/b.ts:usedB".to_string(),
        ],
        "a member read directly on an awaited dynamic import should credit only that export"
    );
}

#[test]
fn promise_all_array_destructuring_credits_each_dynamic_import() {
    let root = fixture_path("dynamic-import-promise-all");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused: Vec<String> = results
        .unused_exports
        .iter()
        .map(|e| {
            format!(
                "{}:{}",
                e.export.path.file_name().unwrap().to_string_lossy(),
                e.export.export_name
            )
        })
        .collect();
    unused.sort();

    // `c` is destructured by name, `d` is a namespace binding. A rest element
    // keeps the whole module of `e` alive. A hole leaves `f` unbound, so the
    // import of `f` only loads the module.
    assert_eq!(
        unused,
        vec!["c.ts:unusedC", "d.ts:unusedD", "f.ts:unusedF", "f.ts:usedF",],
        "only exports that no Promise.all element reads should be unused"
    );
}

#[test]
fn dynamic_import_assigned_to_outer_binding_credits_member_reads() {
    let root = fixture_path("dynamic-import-assigned-binding");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .filter_map(|export| {
            let path = export
                .export
                .path
                .strip_prefix(&root)
                .unwrap_or(&export.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (path == "src/tool.ts").then(|| export.export.export_name.clone())
        })
        .collect();
    assert_eq!(
        unused_exports,
        vec!["unusedTool".to_string()],
        "`tool = await import(...)` must credit the members read through `tool`, \
         and keep the unread export reported"
    );
}

#[test]
fn escaping_dynamic_import_namespace_credits_whole_module() {
    let root = fixture_path("dynamic-import-escaping-namespace");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                e.export.export_name.clone(),
            )
        })
        .collect();
    unused.sort();

    let expected: Vec<(String, String)> = [
        ("adapter.mjs", "unusedAdapterHelper"),
        ("awaited-side-effect.mjs", "awaitedSideEffectValue"),
        ("caught-side-effect.mjs", "caughtSideEffectValue"),
        ("side-effect.mjs", "sideEffectValue"),
        ("then-side-effect.mjs", "thenSideEffectValue"),
        ("unread-promise.mjs", "unreadPromiseValue"),
    ]
    .iter()
    .map(|(file, name)| ((*file).to_string(), (*name).to_string()))
    .collect();

    assert_eq!(
        unused, expected,
        "a loader with a nested `return import()` credits the accessed names, an \
         `import()` whose value escapes credits the whole module, and only a \
         discarded `import()` or an unread promise binding credits nothing"
    );
}

#[test]
fn higher_order_dynamic_import_loader_preserves_named_exports() {
    let root = fixture_path("dynamic-import-higher-order-loader");
    let results = crate::run(&create_config(root)).expect("analysis should succeed");
    let mut unused: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|finding| {
            (
                finding
                    .export
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string(),
                finding.export.export_name.clone(),
            )
        })
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        [
            ("discarded.ts".to_string(), "dead".to_string()),
            ("discarded.ts".to_string(), "used".to_string()),
            ("precise.ts".to_string(), "dead".to_string()),
            ("unread.ts".to_string(), "dead".to_string()),
            ("unread.ts".to_string(), "used".to_string()),
            ("view.ts".to_string(), "dead".to_string()),
        ],
        "unknown higher-order callers can consume named exports, while ordinary loaders remain precise"
    );
}

#[test]
fn import_phase_graph_keeps_sources_and_narrows_deferred_namespaces() {
    use fallow_core::graph::ImportedNameRef::{Namespace, SideEffect};
    use fallow_types::extract::ImportLoadKind::{Dynamic, PathReference};

    let output = crate::common::trace(&create_config(fixture_path("import-phases"))).unwrap();
    let graph = output.graph.as_ref().unwrap().graph_for_test();
    let entry = graph
        .modules()
        .iter()
        .find(|m| m.path.ends_with("index.js"))
        .unwrap();
    let mut edges = Vec::new();
    for (target, symbols) in graph.outgoing_symbol_edges(entry.file_id) {
        let module = graph.module(target).unwrap();
        assert!(module.is_reachable());
        let file = module.path.file_name().unwrap().to_str().unwrap();
        for symbol in symbols {
            edges.push((file, symbol.imported_name, symbol.load_kind()));
        }
    }
    edges.sort_by_key(|edge| edge.0);
    assert_eq!(
        edges,
        [
            ("dynamic-source.js", SideEffect, PathReference),
            ("lazy.js", Namespace, Dynamic),
            ("mod.js", Namespace, Dynamic),
            ("static-source.js", SideEffect, PathReference),
        ]
    );
    let mut unused: Vec<_> = output
        .results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    unused.sort_unstable();
    assert_eq!(unused, ["default", "extra", "spare", "untouched"]);
}
