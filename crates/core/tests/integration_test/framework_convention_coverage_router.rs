use super::common::{create_config, fixture_path};
use super::framework_convention_coverage_common::{
    collect_unused_exports, collect_unused_files, has_unused_export,
};

fn collect_unresolved_imports(
    root: &std::path::Path,
    results: &fallow_core::results::AnalysisResults,
) -> Vec<(String, String)> {
    results
        .unresolved_imports
        .iter()
        .map(|import| {
            (
                import
                    .import
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&import.import.path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                import.import.specifier.clone(),
            )
        })
        .collect()
}

fn assert_bundle_boundary_modules_are_traversed(
    root: &std::path::Path,
    results: &fallow_core::results::AnalysisResults,
) {
    let unresolved = collect_unresolved_imports(root, results);

    for specifier in ["../.client/analytics", "../.server/db"] {
        assert!(
            !unresolved
                .iter()
                .any(|(path, spec)| path == "app/routes/_index.tsx" && spec == specifier),
            "{specifier} should resolve through .client/.server discovery, found: {unresolved:?}"
        );
    }

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    for dep in ["@prisma/client", "browser-analytics"] {
        assert!(
            !unused_dep_names.contains(&dep),
            "{dep} is imported from .client/.server code and should be marked used: {unused_dep_names:?}"
        );
    }
}

#[test]
fn react_router_route_config_root_and_route_exports_are_covered() {
    let root = fixture_path("react-router-conventions");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_bundle_boundary_modules_are_traversed(&root, &results);

    let unused_files = collect_unused_files(&root, &results);
    assert!(
        !unused_files.iter().any(|path| path == "app/routes.ts"),
        "app/routes.ts should be treated as framework-used, unused files: {unused_files:?}"
    );

    let unused_exports = collect_unused_exports(&root, &results);
    for (path, export) in [
        ("app/routes.ts", "default"),
        ("app/root.tsx", "Layout"),
        ("app/root.tsx", "clientLoader"),
        ("app/root.tsx", "clientAction"),
        ("app/root.tsx", "HydrateFallback"),
        ("app/routes/_index.tsx", "middleware"),
        ("app/routes/_index.tsx", "clientMiddleware"),
        ("app/routes/_index.tsx", "shouldRevalidate"),
    ] {
        assert!(
            !has_unused_export(&unused_exports, path, export),
            "{path}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }

    for (path, export) in [
        ("app/routes.ts", "unusedRouteConfigHelper"),
        ("app/root.tsx", "unusedRootHelper"),
        ("app/routes/_index.tsx", "unusedRouteHelper"),
    ] {
        assert!(
            has_unused_export(&unused_exports, path, export),
            "{path}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn react_router_generated_route_type_imports_are_not_unresolved() {
    let root = fixture_path("react-router-conventions");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");
    let unresolved = collect_unresolved_imports(&root, &results);

    assert!(
        !unresolved
            .iter()
            .any(|(path, spec)| path == "app/root.tsx" && spec == "./+types/root"),
        "React Router generated type import should not be unresolved, found: {unresolved:?}"
    );
    assert!(
        unresolved
            .iter()
            .any(|(path, spec)| path == "app/root.tsx" && spec == "./+types/runtime"),
        "runtime imports under ./+types/ should still be reported, found: {unresolved:?}"
    );
}

#[test]
fn remix_root_and_client_data_exports_are_covered() {
    let root = fixture_path("remix-conventions");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");
    assert_bundle_boundary_modules_are_traversed(&root, &results);

    let unused_exports = collect_unused_exports(&root, &results);
    for (path, export) in [
        ("app/root.tsx", "Layout"),
        ("app/root.tsx", "clientLoader"),
        ("app/root.tsx", "clientAction"),
        ("app/root.tsx", "shouldRevalidate"),
        ("app/root.tsx", "HydrateFallback"),
        ("app/routes/_index.tsx", "clientLoader"),
        ("app/routes/_index.tsx", "clientAction"),
        ("app/routes/_index.tsx", "shouldRevalidate"),
        ("app/routes/_index.tsx", "HydrateFallback"),
    ] {
        assert!(
            !has_unused_export(&unused_exports, path, export),
            "{path}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }

    for (path, export) in [
        ("app/root.tsx", "unusedRootHelper"),
        ("app/routes/_index.tsx", "unusedRouteHelper"),
    ] {
        assert!(
            has_unused_export(&unused_exports, path, export),
            "{path}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn remix_markdown_route_modules_are_entry_points() {
    let root = fixture_path("remix-markdown-routes");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_files = collect_unused_files(&root, &results);
    unused_files.sort();
    assert_eq!(
        unused_files,
        [
            "app/routes/docs/deep/route.mdx",
            "app/routes/docs/unused.mdx",
            "app/routes/draft.mdx"
        ]
    );
}

#[test]
fn remix_generated_route_type_imports_are_not_unresolved() {
    let root = fixture_path("remix-conventions");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");
    let unresolved = collect_unresolved_imports(&root, &results);

    assert!(
        !unresolved
            .iter()
            .any(|(path, spec)| path == "app/root.tsx" && spec == "./+types/root"),
        "Remix generated type import should not be unresolved, found: {unresolved:?}"
    );
}

#[test]
fn react_router_route_config_discovers_modules_outside_routes_dir() {
    let root = fixture_path("react-router-config-routes");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files = collect_unused_files(&root, &results);
    for expected_used_file in [
        "app/routes.ts",
        "app/root.tsx",
        "app/marketing/home.tsx",
        "app/account/layout.tsx",
        "app/account/login.tsx",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == expected_used_file),
            "{expected_used_file} should be treated as framework-used, unused files: {unused_files:?}"
        );
    }
    assert!(
        unused_files.iter().any(|path| path == "app/not-routed.tsx"),
        "plain file outside the route config should stay unused, unused files: {unused_files:?}"
    );

    let unused_exports = collect_unused_exports(&root, &results);
    for (path, export) in [
        ("app/routes.ts", "default"),
        ("app/root.tsx", "Layout"),
        ("app/root.tsx", "HydrateFallback"),
        ("app/marketing/home.tsx", "loader"),
        ("app/account/layout.tsx", "handle"),
        ("app/account/login.tsx", "action"),
    ] {
        assert!(
            !has_unused_export(&unused_exports, path, export),
            "{path}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }

    for (path, export) in [
        ("app/routes.ts", "unusedRouteConfigHelper"),
        ("app/root.tsx", "unusedRootHelper"),
        ("app/marketing/home.tsx", "unusedHomeHelper"),
        ("app/account/layout.tsx", "unusedLayoutHelper"),
        ("app/account/login.tsx", "unusedLoginHelper"),
    ] {
        assert!(
            has_unused_export(&unused_exports, path, export),
            "{path}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn react_router_route_config_follows_imported_route_arrays() {
    let root = fixture_path("react-router-split-route-config");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files = collect_unused_files(&root, &results);
    for expected_used_file in [
        "app/direct.tsx",
        "app/marketing/home.tsx",
        "app/marketing/about.tsx",
        "app/account/layout.tsx",
        "app/account/login.tsx",
        "app/admin/page.tsx",
        "app/sections/page.tsx",
        "app/(app)/items/[id]/page.tsx",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == expected_used_file),
            "{expected_used_file} should be treated as framework-used, unused files: {unused_files:?}"
        );
    }
    assert!(
        unused_files.iter().any(|path| path == "app/not-routed.tsx"),
        "plain file outside the route config should stay unused, unused files: {unused_files:?}"
    );
}

#[test]
fn react_router_custom_app_directory_keeps_src_routes_alive() {
    let root = fixture_path("react-router-src-app");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files = collect_unused_files(&root, &results);
    for expected_used_file in [
        "react-router.config.ts",
        "src/routes.ts",
        "src/root.tsx",
        "src/marketing/home.tsx",
        "src/account/layout.tsx",
        "src/account/login.tsx",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == expected_used_file),
            "{expected_used_file} should be treated as framework-used, unused files: {unused_files:?}"
        );
    }

    let unused_exports = collect_unused_exports(&root, &results);
    for (path, export) in [
        ("src/routes.ts", "default"),
        ("src/root.tsx", "Layout"),
        ("src/marketing/home.tsx", "loader"),
        ("src/account/layout.tsx", "handle"),
        ("src/account/login.tsx", "action"),
    ] {
        assert!(
            !has_unused_export(&unused_exports, path, export),
            "{path}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }

    for (path, export) in [
        ("src/routes.ts", "unusedRouteConfigHelper"),
        ("src/root.tsx", "unusedRootHelper"),
        ("src/marketing/home.tsx", "unusedHomeHelper"),
        ("src/account/layout.tsx", "unusedLayoutHelper"),
        ("src/account/login.tsx", "unusedLoginHelper"),
    ] {
        assert!(
            has_unused_export(&unused_exports, path, export),
            "{path}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn react_router_flat_routes_custom_root_is_framework_used() {
    let root = fixture_path("react-router-flat-routes-root");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_files = collect_unused_files(&root, &results);
    unused_files.sort();
    assert_eq!(
        unused_files,
        [
            "app/file-routes/docs/unused.mdx",
            "app/file-routes/draft.mdx"
        ],
        "only the route modules of the custom root are entry points"
    );

    let unused_exports = collect_unused_exports(&root, &results);
    for (path, export) in [
        ("app/routes.ts", "default"),
        ("app/file-routes/home.tsx", "loader"),
    ] {
        assert!(
            !has_unused_export(&unused_exports, path, export),
            "{path}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }
    for (path, export) in [
        ("app/routes.ts", "unusedRouteConfigHelper"),
        ("app/file-routes/home.tsx", "unusedHomeHelper"),
    ] {
        assert!(
            has_unused_export(&unused_exports, path, export),
            "{path}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

fn collect_unused_dependency_names(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.clone())
        .collect()
}

#[test]
fn react_router_default_entry_server_credits_isbot() {
    let root = fixture_path("react-router-default-entry-server");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_deps = collect_unused_dependency_names(&results);
    assert!(
        !unused_deps.iter().any(|name| name == "isbot"),
        "the default server entry imports isbot, unused dependencies: {unused_deps:?}"
    );
}

#[test]
fn react_router_authored_entry_server_does_not_credit_isbot() {
    let root = fixture_path("react-router-authored-entry-server");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_deps = collect_unused_dependency_names(&results);
    assert!(
        unused_deps.iter().any(|name| name == "isbot"),
        "an authored server entry without an isbot import leaves isbot unused: {unused_deps:?}"
    );
}

fn collect_unused_exports_with_entry_exports(fixture: &str) -> Vec<(String, String)> {
    let root = fixture_path(fixture);
    let mut config = create_config(root.clone());
    config.runtime = config
        .runtime
        .with(fallow_config::ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis should succeed");
    collect_unused_exports(&root, &results)
}

#[test]
fn react_router_entry_server_exports_are_framework_used() {
    let unused = collect_unused_exports_with_entry_exports("react-router-entry-server-exports");

    for export in [
        "default",
        "streamTimeout",
        "handleError",
        "handleDataRequest",
        "instrumentations",
        "unstable_instrumentations",
    ] {
        assert!(
            !has_unused_export(&unused, "app/entry.server.tsx", export),
            "React Router reads `{export}` from entry.server, found: {unused:?}"
        );
    }
    assert!(
        has_unused_export(&unused, "app/entry.server.tsx", "strayServerHelper"),
        "a non-convention entry.server export stays reported, found: {unused:?}"
    );
}

#[test]
fn remix_entry_server_exports_are_framework_used() {
    let unused = collect_unused_exports_with_entry_exports("remix-entry-server-exports");

    for export in [
        "default",
        "streamTimeout",
        "handleError",
        "handleDataRequest",
    ] {
        assert!(
            !has_unused_export(&unused, "app/entry.server.tsx", export),
            "Remix reads `{export}` from entry.server, found: {unused:?}"
        );
    }
    assert!(
        has_unused_export(&unused, "app/entry.server.tsx", "strayServerHelper"),
        "a non-convention entry.server export stays reported, found: {unused:?}"
    );
}

/// React Router writes a `+types` directory beside each route module, so a
/// nested route can import the types of a parent layout route with
/// `../+types/layout`.
#[test]
fn react_router_parent_route_type_imports_are_not_unresolved() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    let write = |relative: &str, content: &str| {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("file has a parent")).expect("parent dir");
        std::fs::write(path, content).expect("write file");
    };
    write(
        "package.json",
        r#"{ "name": "parent-route-types", "devDependencies": { "@react-router/dev": "^7.0.0" } }"#,
    );
    write(
        "app/routes.ts",
        "export default [{ path: \"/settings\", file: \"settings/layout.tsx\" }];\n",
    );
    write(
        "app/settings/layout.tsx",
        "export default function Layout() { return null; }\n",
    );
    write(
        "app/settings/[tab]/page.tsx",
        r#"import type { Route } from "../+types/layout";
import type { Missing } from "../+types-missing/layout";
import { runtimeValue } from "../+types/runtime";
export default function Page(props: Route.ComponentProps & Missing) {
  return runtimeValue(props);
}
"#,
    );

    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unresolved: Vec<String> = collect_unresolved_imports(&root, &results)
        .into_iter()
        .filter(|(path, _)| path == "app/settings/[tab]/page.tsx")
        .map(|(_, spec)| spec)
        .collect();
    unresolved.sort();

    assert_eq!(
        unresolved,
        vec!["../+types-missing/layout", "../+types/runtime"],
        "only the type-only import of the generated parent route types is \
         silenced; a runtime import and another directory stay reported"
    );
}
