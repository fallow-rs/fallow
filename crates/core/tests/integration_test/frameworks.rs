use super::common::{create_config, fixture_path};

#[test]
fn nextjs_page_default_export_not_flagged() {
    let root = fixture_path("nextjs-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"page.tsx".to_string()),
        "page.tsx should be treated as framework entry point, unused files: {unused_file_names:?}"
    );

    assert!(
        unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be detected as unused file, found: {unused_file_names:?}"
    );
}

#[test]
fn nextjs_unused_util_export_flagged() {
    let root = fixture_path("nextjs-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let has_unused_export = results
        .unused_exports
        .iter()
        .any(|e| e.export.export_name == "unusedUtil");
    let has_unused_file = results
        .unused_files
        .iter()
        .any(|f| f.file.path.file_name().is_some_and(|n| n == "utils.ts"));

    assert!(
        has_unused_export || has_unused_file,
        "unusedUtil should be flagged as unused export or utils.ts as unused file"
    );
}

#[test]
fn nextjs_convention_exports_are_not_flagged() {
    let root = fixture_path("nextjs-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    for expected_used in [
        "revalidate",
        "dynamic",
        "generateMetadata",
        "viewport",
        "GET",
        "runtime",
        "preferredRegion",
        "proxy",
        "config",
        "register",
        "onRequestError",
        "onRouterTransitionStart",
        "reportWebVitals",
    ] {
        assert!(
            !unused_export_names.contains(&expected_used),
            "{expected_used} should be treated as a framework-used Next.js export, found: {unused_export_names:?}"
        );
    }
}

#[test]
fn nextjs_special_file_exports_are_not_flagged() {
    let root = fixture_path("nextjs-project");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&e.export.path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                e.export.export_name.clone(),
            )
        })
        .collect();

    for (file, export) in [
        ("src/app/loading.tsx", "default"),
        ("src/app/error.tsx", "default"),
        ("src/app/not-found.tsx", "default"),
        ("src/app/not-found.tsx", "metadata"),
        ("src/app/not-found.tsx", "viewport"),
        ("src/app/dynamic/not-found.tsx", "default"),
        ("src/app/dynamic/not-found.tsx", "generateMetadata"),
        ("src/app/dynamic/not-found.tsx", "generateViewport"),
        ("src/app/template.tsx", "default"),
        ("src/app/default.tsx", "default"),
        ("src/app/default.tsx", "metadata"),
        ("src/app/default.tsx", "viewport"),
        ("src/app/global-error.tsx", "default"),
        ("src/app/global-not-found.tsx", "default"),
        ("src/app/global-not-found.tsx", "metadata"),
        ("src/app/global-not-found.tsx", "generateViewport"),
        ("src/app/forbidden.tsx", "default"),
        ("src/app/forbidden.tsx", "metadata"),
        ("src/app/forbidden.tsx", "viewport"),
        ("src/app/unauthorized.tsx", "default"),
        ("src/app/unauthorized.tsx", "generateMetadata"),
        ("src/app/unauthorized.tsx", "generateViewport"),
        ("src/mdx-components.tsx", "useMDXComponents"),
        ("src/app/sitemap.ts", "dynamic"),
        ("src/app/sitemap.ts", "revalidate"),
        ("src/app/sitemap.ts", "fetchCache"),
        ("src/app/sitemap.ts", "runtime"),
        ("src/app/sitemap.ts", "preferredRegion"),
        ("src/app/sitemap.ts", "maxDuration"),
    ] {
        assert!(
            !unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should be treated as framework-used, found: {unused_exports:?}"
        );
    }

    for (file, export) in [
        ("src/app/loading.tsx", "unusedLoadingHelper"),
        ("src/proxy.ts", "unusedProxyHelper"),
        ("src/instrumentation.ts", "unusedInstrumentationHelper"),
        ("src/instrumentation-client.ts", "unusedClientHelper"),
        ("src/mdx-components.tsx", "unusedMdxHelper"),
        ("src/app/not-found.tsx", "unusedNotFoundHelper"),
        (
            "src/app/dynamic/not-found.tsx",
            "unusedDynamicNotFoundHelper",
        ),
        ("src/app/default.tsx", "unusedDefaultHelper"),
        ("src/app/global-not-found.tsx", "unusedGlobalNotFoundHelper"),
        ("src/app/forbidden.tsx", "unusedForbiddenHelper"),
        ("src/app/unauthorized.tsx", "unusedUnauthorizedHelper"),
        ("src/app/sitemap.ts", "dynamicParams"),
        ("src/app/sitemap.ts", "unusedSitemapHelper"),
    ] {
        assert!(
            unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

/// Next.js re-exports every named export of a metadata image route into the
/// generated route handler, so a `generateStaticParams` next to the image
/// default export is read by the framework when the route sits under a dynamic
/// segment. Only the unrelated helper stays reportable.
#[test]
fn nextjs_metadata_image_route_generate_static_params_is_not_flagged() {
    let root = fixture_path("nextjs-project");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&e.export.path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                e.export.export_name.clone(),
            )
        })
        .collect();

    for file in [
        "src/app/blog/[slug]/opengraph-image.tsx",
        "src/app/blog/[slug]/twitter-image.tsx",
        "src/app/blog/[slug]/icon.tsx",
        "src/app/blog/[slug]/apple-icon.tsx",
    ] {
        for export in ["default", "size", "contentType", "generateStaticParams"] {
            assert!(
                !unused_exports
                    .iter()
                    .any(|(unused_file, unused_export)| unused_file == file
                        && unused_export == export),
                "{file}:{export} should be treated as framework-used, found: {unused_exports:?}"
            );
        }
        assert!(
            unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file
                    && unused_export == "unusedImageHelper"),
            "{file}:unusedImageHelper should still be reported, found: {unused_exports:?}"
        );
    }
}

#[test]
fn nextjs_config_referenced_dependencies_are_not_flagged_unused() {
    let root = fixture_path("nextjs-config-deps");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"@acme/ui"),
        "@acme/ui should be treated as used via next.config transpilePackages: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn nextjs_page_extensions_replace_default_route_patterns() {
    let root = fixture_path("nextjs-page-extensions");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        unused_files.iter().any(|path| path == "pages/Unused.tsx"),
        "a file without a configured page extension should not be a route, unused files: {unused_files:?}"
    );
    for path in [
        "pages/index.page.tsx",
        "pages/Header.tsx",
        "app/docs/page.mdx",
    ] {
        assert!(
            !unused_files.iter().any(|unused| unused == path),
            "{path} should not be reported, unused files: {unused_files:?}"
        );
    }

    // A colocated component under `pages/` is not a route, so Next.js never
    // reads its `getStaticProps`.
    let unused_exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .strip_prefix(&root)
                    .unwrap_or(&e.export.path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                e.export.export_name.clone(),
            )
        })
        .collect();
    assert!(
        unused_exports
            .iter()
            .any(|(file, export)| file == "pages/Header.tsx" && export == "getStaticProps"),
        "getStaticProps of a non-route file should be unused, unused exports: {unused_exports:?}"
    );
}

/// The root run also reads the next.config of a workspace app. That config
/// must replace the defaults of the workspace only, and keep the root routes.
#[test]
fn nextjs_page_extensions_of_a_workspace_keep_root_routes() {
    let root = fixture_path("nextjs-page-extensions-workspace");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        unused_files
            .iter()
            .any(|path| path == "apps/web/pages/Unused.tsx"),
        "a workspace file without a configured page extension should not be a route, unused files: {unused_files:?}"
    );
    for path in [
        "app/page.tsx",
        "apps/web/pages/index.page.tsx",
        "apps/web/pages/Header.tsx",
    ] {
        assert!(
            !unused_files.iter().any(|unused| unused == path),
            "{path} should not be reported, unused files: {unused_files:?}"
        );
    }
}

#[test]
fn issue_613_opennext_cloudflare_config_is_framework_used() {
    let root = fixture_path("issue-613-opennext-cloudflare");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "dashboard/open-next.config.ts"),
        "nested OpenNext config should be treated as framework-used, unused files: {unused_files:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@opennextjs/aws"),
        "@opennextjs/aws should be treated as used through open-next.config.ts imports: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_613_opennext_cloudflare_script_activates_config_handling() {
    let root = fixture_path("issue-613-opennext-cloudflare-script");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "dashboard/open-next.config.ts"),
        "opennextjs-cloudflare scripts should activate nested config handling, unused files: {unused_files:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@opennextjs/aws"),
        "@opennextjs/aws should be treated as used through script-activated open-next.config.ts imports: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_613_opennext_cloudflare_workspace_script_activates_config_handling() {
    let root = fixture_path("issue-613-opennext-cloudflare-workspace-script");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "apps/site/dashboard/open-next.config.ts"),
        "workspace opennextjs-cloudflare scripts should activate nested config handling, unused files: {unused_files:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@opennextjs/aws"),
        "@opennextjs/aws should be treated as used through workspace open-next.config.ts imports: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a workspace control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_613_plain_nextjs_does_not_claim_opennext_config() {
    let root = fixture_path("issue-613-plain-nextjs-opennext-config");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        unused_files
            .iter()
            .any(|path| path == "open-next.config.ts"),
        "plain Next.js projects should not activate OpenNext Cloudflare config handling: {unused_files:?}"
    );
}

#[test]
fn issue_623_nextjs_react_compiler_dependency_is_not_flagged_unused() {
    let root = fixture_path("issue-623-next-react-compiler");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "React Compiler dependency should be used via next.config reactCompiler: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_623_nextjs_disabled_react_compiler_dependency_is_flagged_unused() {
    let root = fixture_path("issue-623-next-react-compiler-disabled");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "disabled React Compiler config should not credit the dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_623_vite_react_compiler_dependency_is_not_flagged_unused() {
    let root = fixture_path("issue-623-vite-react-compiler");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "React Compiler dependency should be used via Vite Babel plugin config: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_623_vite_no_react_compiler_config_dependency_is_flagged_unused() {
    let root = fixture_path("issue-623-vite-react-compiler-control");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "Vite projects without explicit React Compiler plugin config should not credit the dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_751_vite_react_compiler_preset_dependency_is_not_flagged_unused() {
    let root = fixture_path("issue-751-vite-react-compiler-preset");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "React Compiler dependency should be credited via reactCompilerPreset(): {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn issue_751_electron_react_compiler_preset_dependency_is_not_flagged_unused() {
    let root = fixture_path("issue-751-electron-react-compiler-preset");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"babel-plugin-react-compiler"),
        "React Compiler dependency should be credited via renderer.plugins reactCompilerPreset(): {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"left-pad"),
        "left-pad should remain unused as a control dependency: {unused_dep_names:?}"
    );
}

#[test]
fn turborepo_generator_config_is_used_without_globbing_generator_directory() {
    let tmp = tempfile::tempdir().expect("failed to create temp dir");
    let root = tmp.path().to_path_buf();
    std::fs::create_dir_all(root.join("turbo/generators")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "turborepo-generator-fixture",
            "devDependencies": {
                "@turbo/gen": "*",
                "turbo": "*"
            }
        }"#,
    )
    .unwrap();
    std::fs::write(root.join("turbo.json"), "{}").unwrap();
    std::fs::write(
        root.join("turbo/generators/config.ts"),
        r#"
            import type { PlopTypes } from "@turbo/gen";
            import { registerGenerator } from "./helper";

            export default function generator(plop: PlopTypes.NodePlopAPI): void {
                registerGenerator(plop);
            }
        "#,
    )
    .unwrap();
    std::fs::write(
        root.join("turbo/generators/helper.ts"),
        "export function registerGenerator(_plop: unknown): void {}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("turbo/generators/orphan.ts"),
        "export const orphan = true;\n",
    )
    .unwrap();

    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "turbo/generators/config.ts"),
        "generator config should be treated as a Turborepo config file, unused files: {unused_files:?}"
    );
    assert!(
        !unused_files
            .iter()
            .any(|path| path == "turbo/generators/helper.ts"),
        "helper should be reachable through the generator config import, unused files: {unused_files:?}"
    );
    assert!(
        unused_files
            .iter()
            .any(|path| path == "turbo/generators/orphan.ts"),
        "unimported generator files should not be kept alive by directory globbing, unused files: {unused_files:?}"
    );
}

#[test]
fn tap_test_files_are_not_flagged_unused() {
    let root = fixture_path("tap-project");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .to_string()
        })
        .collect();

    assert!(
        !unused_files.iter().any(|path| path == "test/basic.test.js"),
        "tap test file should be treated as a test entry point, unused files: {unused_files:?}"
    );
}

#[test]
fn tsd_test_files_are_not_flagged_unused() {
    let root = fixture_path("tsd-project");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .to_string()
        })
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|path| path == "test/types/index.test-d.ts"),
        "tsd test file should be treated as a configured test entry point, unused files: {unused_files:?}"
    );
}

#[test]
fn path_alias_not_flagged_as_unlisted() {
    let root = fixture_path("path-aliases");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unlisted_names.contains(&"@/utils"),
        "@/utils should not be flagged as unlisted dependency, found: {unlisted_names:?}"
    );
}

#[test]
fn path_aliases_mixed_exports_no_false_positive_unused_files() {
    let root = fixture_path("path-aliases-mixed-exports");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"types.ts".to_string()),
        "types.ts has used exports and should not be an unused file: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"helpers.ts".to_string()),
        "helpers.ts has used exports and should not be an unused file: {unused_file_names:?}"
    );

    assert!(
        unused_file_names.contains(&"orphan.ts".to_string()),
        "orphan.ts should be detected as unused file: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedExport"),
        "unusedExport should be detected: {unused_export_names:?}"
    );
    assert!(
        unused_export_names.contains(&"unusedHelper"),
        "unusedHelper should be detected: {unused_export_names:?}"
    );
    assert!(
        !unused_export_names.contains(&"usedExport"),
        "usedExport should NOT be in unused exports: {unused_export_names:?}"
    );
    assert!(
        !unused_export_names.contains(&"usedHelper"),
        "usedHelper should NOT be in unused exports: {unused_export_names:?}"
    );
}

#[test]
fn css_apply_marks_tailwind_as_used() {
    let root = fixture_path("css-apply-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"tailwindcss"),
        "tailwindcss should not be unused, it's referenced via @apply in CSS: {unused_dep_names:?}"
    );

    let unused_files: Vec<&str> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|f| f.to_str())
        .collect();
    assert!(
        unused_files.contains(&"unused.css"),
        "unused.css should be detected as unused: {unused_files:?}"
    );
}

#[test]
fn css_package_subpath_imports_resolve_from_node_modules() {
    let root = fixture_path("css-package-subpath-import");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("tailwindcss/theme.css")),
        "CSS package subpath import should resolve via node_modules: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("tailwindcss/utilities.css")),
        "CSS package subpath import should resolve via node_modules: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("shadcn/tailwind.css")),
        "CSS package subpath import should resolve through package.json exports style condition: \
         {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("components/button.css")),
        "CSS local subpath import should still resolve relative to the importing file: \
         {unresolved_specs:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"tailwindcss"),
        "tailwindcss imported via CSS package subpaths must not be unused: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"shadcn"),
        "shadcn imported via package.json exports style condition must not be unused: \
         {unused_dep_names:?}"
    );

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|f| f.to_str())
        .map(String::from)
        .collect();
    assert!(
        !unused_file_names.contains(&"button.css".to_string()),
        "local CSS subpath imports should keep nested CSS files reachable: {unused_file_names:?}"
    );
}

#[test]
fn tailwind_plugin_directive_marks_plugin_targets_used() {
    let root = fixture_path("tailwind-plugin-directive");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@tailwindcss/typography"),
        "@tailwindcss/typography should be credited via @plugin: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"daisyui"),
        "daisyui should be credited via @plugin: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"unused-plugin"),
        "unreferenced dependencies should still be reported: {unused_dep_names:?}"
    );

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|f| f.to_str())
        .map(String::from)
        .collect();
    assert!(
        !unused_file_names.contains(&"tailwind-local-plugin.js".to_string()),
        "relative @plugin target should be reachable: {unused_file_names:?}"
    );
    assert!(
        unused_file_names.contains(&"unused.css".to_string()),
        "unreferenced CSS files should still be reported: {unused_file_names:?}"
    );

    let unused_exports: Vec<(&str, &str)> = results
        .unused_exports
        .iter()
        .map(|e| {
            (
                e.export
                    .path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or(""),
                e.export.export_name.as_str(),
            )
        })
        .collect();
    assert!(
        !unused_exports.contains(&("tailwind-local-plugin.js", "default")),
        "relative @plugin target should consume the plugin default export: {unused_exports:?}"
    );
}

#[test]
fn iconify_static_icon_strings_credit_icon_set_packages() {
    let root = fixture_path("issue-608-iconify-credits");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@iconify-json/jam"),
        "@iconify-json/jam should be credited via the `jam:` icon string: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@iconify-json/ic"),
        "@iconify-json/ic should be credited via the `ic:` icon string: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"unused-dep"),
        "an unreferenced dependency should still be reported: {unused_dep_names:?}"
    );
}

#[test]
fn nuxt_ui_script_icon_strings_credit_icon_set_packages() {
    let root = fixture_path("issue-955-nuxt-ui-iconify-script");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@iconify-json/simple-icons"),
        "@iconify-json/simple-icons should be credited via the Nuxt UI icon string: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"@iconify-json/simple"),
        "shorter matching Iconify collections should not be credited by a longer icon string: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"unused-dep"),
        "an unrelated dependency should still be reported: {unused_dep_names:?}"
    );
}

#[test]
fn pandacss_config_is_not_flagged_unused() {
    let root = fixture_path("pandacss-config");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|f| f.to_str())
        .map(String::from)
        .collect();
    assert!(
        !unused_file_names.contains(&"panda.config.ts".to_string()),
        "panda.config.ts should not be flagged unused when @pandacss/dev is a dependency: {unused_file_names:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@pandacss/dev"),
        "@pandacss/dev should not be unused (it's tooling referenced by the config): {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@pandacss/preset-panda"),
        "@pandacss/preset-panda should not be unused (it's imported by panda.config.ts): {unused_dep_names:?}"
    );
}

#[test]
fn vite_aliases_from_config_resolve_internal_modules() {
    let root = fixture_path("vite-alias-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"@/utils/messages"),
        "vite alias import should resolve, found unresolved: {unresolved_specs:?}"
    );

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
        !unused_file_names.contains(&"messages.ts".to_string()),
        "messages.ts should be reachable via vite alias import: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedMessage"),
        "reachable aliased module should still report unused exports: {unused_export_names:?}"
    );
}

#[test]
fn vite_array_aliases_from_config_resolve_internal_modules() {
    let root = fixture_path("vite-array-alias-project");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"@/auth.js"),
        "vite array alias import should resolve, found unresolved: {unresolved_specs:?}"
    );

    let unused_file_paths: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.strip_prefix(&root).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        !unused_file_paths.contains(&"src/auth.js".to_string()),
        "src/auth.js should be reachable via vite array alias import: {unused_file_paths:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedAuthHelper"),
        "reachable aliased module should still report unused exports: {unused_export_names:?}"
    );
}

/// An alias replacement can call a same-file path helper with one literal
/// argument. The helper body is a path expression that the parser reads.
#[test]
fn vite_alias_replacement_through_local_path_helper_resolves() {
    let root = fixture_path("vite-alias-helper-replacement");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|u| u.dep.package_name.as_str())
        .collect();
    for alias in ["local-widget", "local-format"] {
        assert!(
            !unlisted_names.contains(&alias),
            "alias {alias} must not be an unlisted dependency: {unlisted_names:?}"
        );
    }

    let unused_file_paths: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.strip_prefix(&root).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    for file in ["src/widget.ts", "src/format.ts"] {
        assert!(
            !unused_file_paths.contains(&file.to_string()),
            "{file} must be reachable through the alias: {unused_file_paths:?}"
        );
    }
}

/// A Vite alias can use a regular expression as its `find` value. An anchored
/// literal key and a `^prefix/(.*)$` capture with a `/$1` replacement map to
/// the prefix alias model, so the replacement files are reachable.
#[test]
fn vite_alias_with_regex_find_resolves() {
    let root = fixture_path("vite-alias-regex-find");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|u| u.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted_names.contains(&"virtual-logger"),
        "regex alias key must not be an unlisted dependency: {unlisted_names:?}"
    );
    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved.contains(&"@/format"),
        "regex capture alias must resolve: {unresolved:?}"
    );
    assert!(
        !unresolved.contains(&"~/pad"),
        "regex slash prefix alias must resolve: {unresolved:?}"
    );

    let unused_file_paths: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.strip_prefix(&root).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    for file in [
        "src/node-module-shim.ts",
        "src/logger.ts",
        "src/format.ts",
        "src/lib/pad.ts",
    ] {
        assert!(
            !unused_file_paths.contains(&file.to_string()),
            "{file} must be reachable through the regex alias: {unused_file_paths:?}"
        );
    }
    assert!(
        unused_file_paths.contains(&"src/orphan.ts".to_string()),
        "control file must stay unused: {unused_file_paths:?}"
    );
}

#[test]
fn webpack_aliases_from_config_resolve_internal_modules() {
    let root = fixture_path("webpack-alias-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unlisted_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|u| u.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted_names.contains(&"@components/Button"),
        "webpack alias import should not be treated as an unlisted dependency: {unlisted_names:?}"
    );
    assert!(
        !unlisted_names.contains(&"@utils/messages"),
        "webpack alias import should not be treated as an unlisted dependency: {unlisted_names:?}"
    );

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
        !unused_file_names.contains(&"app.ts".to_string()),
        "app.ts should be reachable via webpack context + entry descriptor: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"Button.ts".to_string()),
        "Button.ts should be reachable via webpack alias import: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"messages.ts".to_string()),
        "messages.ts should be reachable via webpack alias import: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedMessage"),
        "reachable aliased module should still report unused exports: {unused_export_names:?}"
    );
}

#[test]
fn webpack_descriptor_without_context_resolves_relative_entry() {
    let root = fixture_path("webpack-no-context-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"app.ts".to_string()),
        "descriptor entry './src/app.ts' should resolve without an accompanying context: \
         {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"greet.ts".to_string()),
        "module imported transitively from a resolved descriptor entry should be reachable: \
         {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedGreet"),
        "reachable module should still report its unused exports: {unused_export_names:?}"
    );
}

#[test]
fn sveltekit_aliases_from_config_resolve_internal_modules() {
    let root = fixture_path("sveltekit-alias-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"$utils/greeting"),
        "sveltekit alias import should resolve, found unresolved: {unresolved_specs:?}"
    );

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
        !unused_file_names.contains(&"greeting.ts".to_string()),
        "greeting.ts should be reachable via sveltekit alias import: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedGreeting"),
        "reachable aliased module should still report unused exports: {unused_export_names:?}"
    );
}

#[test]
fn nuxt_custom_dirs_and_aliases_reduce_false_positives() {
    let root = fixture_path("nuxt-custom-dirs");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"@shared/utils"),
        "nuxt alias import should resolve, found unresolved: {unresolved_specs:?}"
    );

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
        !unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be reachable via nuxt alias import: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"useGreeting.ts".to_string()),
        "custom nuxt auto-import dir should keep composable alive: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"FancyCard.vue".to_string()),
        "custom nuxt component dir should keep component alive: {unused_file_names:?}"
    );

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedShared"),
        "reachable nuxt aliased module should still report unused exports: {unused_export_names:?}"
    );
}

#[test]
fn nuxt_src_dir_config_reduces_false_positives() {
    let root = fixture_path("nuxt-src-dir");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"@shared/utils"),
        "nuxt srcDir alias import should resolve, found unresolved: {unresolved_specs:?}"
    );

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
    for expected_used in [
        "utils.ts",
        "useGreeting.ts",
        "FancyCard.vue",
        "app.vue",
        "app.config.ts",
        "error.vue",
    ] {
        assert!(
            !unused_file_names.contains(&expected_used.to_string()),
            "{expected_used} should be kept alive by Nuxt srcDir support: {unused_file_names:?}"
        );
    }

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unusedShared"),
        "reachable nuxt srcDir aliased module should still report unused exports: {unused_export_names:?}"
    );
}

#[test]
fn nuxt_default_scan_keeps_nested_plugin_index_but_not_nested_helpers() {
    let root = fixture_path("nuxt-default-scan");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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

    for expected_unused in ["useHidden.ts", "format.ts", "helper.ts"] {
        assert!(
            unused_file_names.contains(&expected_unused.to_string()),
            "{expected_unused} should stay unused because Nuxt does not scan nested helpers by default: {unused_file_names:?}"
        );
    }

    for expected_used in [
        "index.ts",
        "format-shared-greeting.ts",
        "shared-greeting.ts",
    ] {
        assert!(
            !unused_file_names.contains(&expected_used.to_string()),
            "{expected_used} should stay reachable via Nuxt default scanning: {unused_file_names:?}"
        );
    }
}

#[test]
fn nuxt_convention_dirs_credit_only_the_files_nuxt_scans() {
    let root = fixture_path("nuxt-convention-dir-depth");
    let config = create_config(root.clone());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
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

    for expected_unused in [
        "plugins/foo/helper.ts",
        "plugins/foo/deep/index.ts",
        "middleware/admin/guard.ts",
        "modules/kit/internal/helper.ts",
        "layers/base/plugins/nested/helper.ts",
        "layers/base/middleware/nested/guard.ts",
    ] {
        assert!(
            unused.contains(&expected_unused.to_string()),
            "{expected_unused} is not a Nuxt convention file, so it is unused: {unused:?}"
        );
    }

    for expected_used in [
        "plugins/bar.ts",
        "plugins/foo/index.ts",
        "plugins/foo/explicit.ts",
        "middleware/auth.ts",
        "middleware/admin/index.ts",
        "modules/local.ts",
        "modules/kit/index.ts",
        "modules/kit/runtime/plugin.ts",
        "layers/base/plugins/layer.ts",
        "layers/base/middleware/layer-auth.ts",
    ] {
        assert!(
            !unused.contains(&expected_used.to_string()),
            "{expected_used} is scanned or registered by Nuxt: {unused:?}"
        );
    }
}

#[test]
fn nuxt_content_config_is_credited_when_module_registered() {
    let root = fixture_path("nuxt-content-config");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"content.config.ts".to_string()),
        "content.config.ts should be credited as an entry by @nuxt/content: {unused_file_names:?}"
    );

    let content_config_unused_export = results.unused_exports.iter().any(|e| {
        e.export
            .path
            .file_name()
            .is_some_and(|name| name == "content.config.ts")
    });
    assert!(
        !content_config_unused_export,
        "content.config.ts default export should stay alive"
    );

    assert!(
        unused_file_names.contains(&"unused.ts".to_string()),
        "an unrelated orphan file should still be reported unused: {unused_file_names:?}"
    );
}

#[test]
fn nuxt_runtime_conventions_report_dead_named_exports_without_unused_file_noise() {
    let root = fixture_path("nuxt-runtime-conventions");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    for expected_used in ["RootBadge.vue", "bootstrap.ts", "auth.ts", "logger.ts"] {
        assert!(
            !unused_file_names.contains(&expected_used.to_string()),
            "{expected_used} should be kept alive by Nuxt runtime conventions: {unused_file_names:?}"
        );
    }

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
    for (file, export) in [
        ("RootBadge.vue", "deadNamed"),
        ("bootstrap.ts", "deadPluginHelper"),
        ("auth.ts", "deadMiddlewareHelper"),
        ("logger.ts", "deadServerMiddlewareHelper"),
    ] {
        assert!(
            unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn nuxt_configured_runtime_paths_reduce_false_positives_and_keep_dead_exports_visible() {
    let root = fixture_path("nuxt-config-runtime-paths");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    for expected_used in [
        "FeatureCard.vue",
        "plain-plugin.ts",
        "object-plugin.ts",
        "auth.ts",
    ] {
        assert!(
            !unused_file_names.contains(&expected_used.to_string()),
            "{expected_used} should be kept alive by configured Nuxt runtime paths: {unused_file_names:?}"
        );
    }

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
    for (file, export) in [
        ("FeatureCard.vue", "deadFeatureNamed"),
        ("plain-plugin.ts", "deadPlainPluginHelper"),
        ("object-plugin.ts", "deadObjectPluginHelper"),
        ("auth.ts", "deadAppMiddlewareHelper"),
    ] {
        assert!(
            unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn nuxt_css_tilde_alias_keeps_app_assets_alive() {
    let root = fixture_path("nuxt-css-alias");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    assert!(
        !unused_files
            .iter()
            .any(|p| p.ends_with("app/assets/main.css")),
        "app/assets/main.css should be kept alive by nuxt.config.ts css entry: {unused_files:?}"
    );
}

#[test]
fn nuxt_convention_exports_preserve_defaults_but_report_dead_helpers() {
    let root = fixture_path("nuxt-convention-exports");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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

    for (file, export) in [
        ("app.vue", "default"),
        ("app.config.ts", "default"),
        ("index.vue", "default"),
        ("default.vue", "default"),
        ("FancyCard.vue", "default"),
        ("client.ts", "default"),
        ("hello.ts", "default"),
        ("custom.ts", "default"),
    ] {
        assert!(
            !unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should be framework-used in Nuxt, found: {unused_exports:?}"
        );
    }

    for (file, export) in [
        ("app.vue", "unusedAppHelper"),
        ("app.config.ts", "unusedConfigHelper"),
        ("index.vue", "unusedPageHelper"),
        ("default.vue", "unusedLayoutHelper"),
        ("FancyCard.vue", "unusedCardHelper"),
        ("client.ts", "unusedPluginHelper"),
        ("hello.ts", "unusedRouteHelper"),
        ("custom.ts", "unusedModuleHelper"),
    ] {
        assert!(
            unused_exports
                .iter()
                .any(|(unused_file, unused_export)| unused_file == file && unused_export == export),
            "{file}:{export} should still be reported as unused, found: {unused_exports:?}"
        );
    }
}

#[test]
fn wrangler_config_main_entries_keep_worker_files_alive() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::create_dir_all(root.join("worker")).expect("worker dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "wrangler-main-fixture",
            "private": true,
            "devDependencies": { "wrangler": "4.0.0" }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("wrangler.jsonc"),
        r#"{
            "main": "src/worker.tsx",
            "env": {
                "preview": { "main": "worker/entry.ts" }
            }
        }"#,
    )
    .expect("wrangler config");
    std::fs::write(
        root.join("src/worker.tsx"),
        "export default { fetch() { return new Response('ok'); } };\n",
    )
    .expect("worker");
    std::fs::write(
        root.join("worker/entry.ts"),
        "export default { fetch() { return new Response('preview'); } };\n",
    )
    .expect("preview worker");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = true;\n").expect("orphan");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files.iter().any(|path| path == "src/worker.tsx"),
        "wrangler top-level main should be an entry point: {unused_files:?}"
    );
    assert!(
        !unused_files.iter().any(|path| path == "worker/entry.ts"),
        "wrangler env main should be an entry point: {unused_files:?}"
    );
    assert!(
        unused_files.iter().any(|path| path == "src/orphan.ts"),
        "plain orphan files should still be reported: {unused_files:?}"
    );
}

#[test]
fn wrangler_config_precedence_only_keeps_selected_main_alive() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "wrangler-precedence-fixture",
            "private": true,
            "devDependencies": { "wrangler": "4.0.0" }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("wrangler.toml"),
        r#"
            name = "demo"
            main = "src/legacy.ts"
        "#,
    )
    .expect("wrangler toml");
    std::fs::write(
        root.join("wrangler.jsonc"),
        r#"{
            "main": "src/worker.tsx"
        }"#,
    )
    .expect("wrangler jsonc");
    std::fs::write(
        root.join("src/worker.tsx"),
        "export default { fetch() { return new Response('ok'); } };\n",
    )
    .expect("worker");
    std::fs::write(
        root.join("src/legacy.ts"),
        "export default { fetch() { return new Response('dead'); } };\n",
    )
    .expect("legacy worker");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files.iter().any(|path| path == "src/worker.tsx"),
        "selected wrangler.jsonc main should be an entry point: {unused_files:?}"
    );
    assert!(
        unused_files.iter().any(|path| path == "src/legacy.ts"),
        "lower-precedence wrangler.toml main should not be kept alive: {unused_files:?}"
    );
}

#[test]
fn content_collections_config_and_tooling_deps_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "content-collections-fixture",
            "private": true,
            "devDependencies": {
                "@content-collections/core": "0.9.0",
                "@content-collections/vite": "0.9.0",
                "@content-collections/markdown": "0.9.0"
            }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("content-collections.ts"),
        "import { defineCollection, defineConfig } from '@content-collections/core';\n\
         const posts = defineCollection({ name: 'posts', directory: 'posts', include: '*.md' });\n\
         export default defineConfig({ collections: [posts] });\n",
    )
    .expect("content collections config");
    std::fs::write(root.join("orphan.ts"), "export const orphan = true;\n").expect("orphan");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|file| file.file.path.file_name())
        .filter_map(|file| file.to_str())
        .map(String::from)
        .collect();
    let unused_dev_deps: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_files.contains(&"content-collections.ts".to_string()),
        "content-collections.ts should be framework-used: {unused_files:?}"
    );
    assert!(
        unused_files.contains(&"orphan.ts".to_string()),
        "unrelated files should still be reported: {unused_files:?}"
    );
    assert!(
        !unused_dev_deps.contains(&"@content-collections/vite"),
        "@content-collections/vite should be a tooling dependency: {unused_dev_deps:?}"
    );
    assert!(
        !unused_dev_deps.contains(&"@content-collections/markdown"),
        "@content-collections/markdown should be a tooling dependency: {unused_dev_deps:?}"
    );
}

#[test]
fn content_collections_mjs_config_is_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "content-collections-mjs-fixture",
            "private": true,
            "devDependencies": {
                "@content-collections/core": "0.9.0",
                "@content-collections/vite": "0.9.0"
            }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("content-collections.mjs"),
        "import { defineCollection, defineConfig } from '@content-collections/core';\n\
         const posts = defineCollection({ name: 'posts', directory: 'posts', include: '*.md' });\n\
         export default defineConfig({ collections: [posts] });\n",
    )
    .expect("content collections mjs config");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|file| file.file.path.file_name())
        .filter_map(|file| file.to_str())
        .map(String::from)
        .collect();

    assert!(
        !unused_files.contains(&"content-collections.mjs".to_string()),
        "content-collections.mjs should be framework-used: {unused_files:?}"
    );
}

#[test]
fn content_collections_framework_integration_only_activates_plugin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "content-collections-framework-only-fixture",
            "private": true,
            "devDependencies": {
                "@content-collections/vite": "0.9.0"
            }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("content-collections.ts"),
        "export default { collections: [] };\n",
    )
    .expect("content collections config");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|file| file.file.path.file_name())
        .filter_map(|file| file.to_str())
        .map(String::from)
        .collect();

    assert!(
        !unused_files.contains(&"content-collections.ts".to_string()),
        "@content-collections/vite alone should activate the plugin: {unused_files:?}"
    );
}

#[test]
fn fumadocs_source_config_content_roots_and_virtual_imports_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let docs = root.join("packages/docs");

    std::fs::create_dir_all(docs.join("src/lib")).expect("src lib");
    std::fs::create_dir_all(docs.join(".source")).expect("source dir");
    std::fs::create_dir_all(docs.join("content/docs")).expect("docs content");
    std::fs::create_dir_all(docs.join("content/blog")).expect("blog content");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "fumadocs-monorepo-fixture",
            "private": true,
            "workspaces": ["packages/*"]
        }"#,
    )
    .expect("root package json");
    std::fs::write(
        docs.join("package.json"),
        r#"{
            "name": "@fixture/docs",
            "private": true,
            "main": "src/index.ts",
            "devDependencies": {
                "fumadocs-mdx": "1.0.0",
                "@acme/fumadocs-preset": "1.0.0",
                "left-pad": "1.0.0"
            }
        }"#,
    )
    .expect("docs package json");
    std::fs::write(
        docs.join("source.config.ts"),
        r"
            import { defineCollections, defineConfig } from 'fumadocs-mdx/config';
            import { withPreset } from '@acme/fumadocs-preset';

            const docs = defineCollections({ type: 'doc', dir: 'content/docs' });

            export default defineConfig(withPreset({
                collections: [
                    docs,
                    { type: 'doc', dir: './content/blog' },
                ],
            }));
        ",
    )
    .expect("source config");
    std::fs::write(
        docs.join("src/index.ts"),
        "import './lib/source';\nexport const app = true;\n",
    )
    .expect("entry");
    std::fs::write(
        docs.join("src/lib/source.ts"),
        "import { loader } from '../../.source/index';\nimport { server } from 'fumadocs-mdx:collections/server';\nexport { loader, server };\n",
    )
    .expect("source lib");
    std::fs::write(
        docs.join(".source/index.ts"),
        "export const loader = { load() { return null; } };\n",
    )
    .expect("generated source");
    std::fs::write(docs.join("content/docs/index.mdx"), "# Docs\n").expect("docs mdx");
    std::fs::write(docs.join("content/blog/post.mdx"), "# Blog\n").expect("blog mdx");
    std::fs::write(docs.join("orphan.ts"), "export const orphan = true;\n").expect("orphan");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|unresolved| unresolved.import.specifier.as_str())
        .collect();
    let unlisted_deps: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    let unused_dev_deps: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();

    for path in [
        "packages/docs/source.config.ts",
        "packages/docs/.source/index.ts",
        "packages/docs/content/docs/index.mdx",
        "packages/docs/content/blog/post.mdx",
    ] {
        assert!(
            !unused_files.iter().any(|unused| unused == path),
            "{path} should be treated as used by the Fumadocs plugin: {unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|unused| unused == "packages/docs/orphan.ts"),
        "plain orphan files should still be reported: {unused_files:?}"
    );
    assert!(
        !unresolved_specs.contains(&"fumadocs-mdx:collections/server"),
        "Fumadocs generated virtual import should not be unresolved: {unresolved_specs:?}"
    );
    assert!(
        !unlisted_deps.contains(&"fumadocs-mdx:collections"),
        "Fumadocs generated virtual import should not be unlisted: {unlisted_deps:?}"
    );
    assert!(
        !unused_dev_deps.contains(&"fumadocs-mdx"),
        "source.config import should credit fumadocs-mdx: {unused_dev_deps:?}"
    );
    assert!(
        !unused_dev_deps.contains(&"@acme/fumadocs-preset"),
        "source.config import should credit preset packages: {unused_dev_deps:?}"
    );
    assert!(
        unused_dev_deps.contains(&"left-pad"),
        "unrelated dev dependencies should still be reported: {unused_dev_deps:?}"
    );
}

#[test]
fn wrangler_plain_json_config_main_keeps_worker_alive() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "wrangler-plain-json-fixture",
            "private": true,
            "devDependencies": { "wrangler": "4.0.0" }
        }"#,
    )
    .expect("package json");
    std::fs::write(
        root.join("wrangler.json"),
        r#"{ "main": "src/worker.tsx" }"#,
    )
    .expect("wrangler config");
    std::fs::write(
        root.join("src/worker.tsx"),
        "export default { fetch() { return new Response('ok'); } };\n",
    )
    .expect("worker");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused_files.iter().any(|path| path == "src/worker.tsx"),
        "wrangler.json main should be an entry point: {unused_files:?}"
    );
}

#[test]
fn sveltekit_3_framework_loaded_files_are_entry_points() {
    let root = fixture_path("sveltekit-3-project");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    for convention in [
        "src/params.ts",
        "src/env.ts",
        "src/instrumentation.server.ts",
        "src/service-worker/index.ts",
        "src/routes/api/remote.ts",
    ] {
        assert!(
            !unused_files.iter().any(|path| path.ends_with(convention)),
            "{convention} is loaded by SvelteKit 3, not imported: {unused_files:?}"
        );
    }

    let unused_exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    for framework_read in ["params", "variables", "health", "QUERY"] {
        assert!(
            !unused_exports.contains(&framework_read),
            "{framework_read} is read by SvelteKit 3, not imported: {unused_exports:?}"
        );
    }

    let unused_dependencies: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dependencies.contains(&"@sveltejs/adapter-node"),
        "the adapter is referenced from vite.config.ts in SvelteKit 3: {unused_dependencies:?}"
    );
}

#[test]
fn css_package_subpath_imports_credit_uninstalled_declared_dependencies() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src/components")).expect("components dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "css-uninstalled-package-subpath-fixture",
            "private": true,
            "main": "src/main.ts",
            "dependencies": {
                "@fontsource/inter": "5.2.8",
                "tailwindcss": "4.1.13",
                "unused-css-pkg": "1.0.0"
            }
        }"#,
    )
    .expect("package json");
    std::fs::write(root.join("src/main.ts"), "import './styles.css';\n").expect("main.ts");
    std::fs::write(
        root.join("src/styles.css"),
        "@import '@fontsource/inter/400.css';\n\
         @import 'tailwindcss/theme.css' layer(theme);\n\
         @import 'components/button.css';\n\
         @import 'components/missing.css';\n",
    )
    .expect("styles.css");
    std::fs::write(
        root.join("src/components/button.css"),
        ".btn { color: red; }\n",
    )
    .expect("button.css");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert_eq!(
        unresolved_specs,
        vec!["components/missing.css"],
        "only the broken undeclared local CSS subpath should be unresolved: {unresolved_specs:?}"
    );

    let unlisted_deps: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        unlisted_deps.is_empty(),
        "broken relative CSS subpaths must not become unlisted dependencies: {unlisted_deps:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert_eq!(
        unused_dep_names,
        vec!["unused-css-pkg"],
        "declared CSS package subpath imports should credit their packages without node_modules: \
         {unused_dep_names:?}"
    );

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|f| f.to_str())
        .map(String::from)
        .collect();
    assert!(
        !unused_files.contains(&"button.css".to_string()),
        "local relative CSS subpath should stay reachable: {unused_files:?}"
    );
}

#[test]
fn css_package_subpath_imports_report_missing_subpath_in_installed_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let local_inter = root.join("packages/inter");

    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::create_dir_all(local_inter.join("src")).expect("local inter src");
    std::fs::create_dir_all(root.join("node_modules/@fontsource/inter")).expect("installed pkg");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "css-installed-broken-subpath-fixture",
            "private": true,
            "workspaces": ["packages/*"],
            "main": "src/main.ts",
            "dependencies": {
                "@fontsource/inter": "5.2.8"
            }
        }"#,
    )
    .expect("package json");
    // A local workspace of the same name must not mask a missing subpath inside
    // an installed external copy in node_modules.
    std::fs::write(
        local_inter.join("package.json"),
        r#"{
            "name": "@fontsource/inter",
            "version": "1.0.0",
            "exports": {
                "./999-missing.css": {
                    "style": "./src/999-missing.css"
                }
            }
        }"#,
    )
    .expect("local workspace package json");
    std::fs::write(
        local_inter.join("src/999-missing.css"),
        "@font-face { font-family: 'Local'; }\n",
    )
    .expect("local 999-missing.css");
    std::fs::write(
        root.join("node_modules/@fontsource/inter/package.json"),
        r#"{"name": "@fontsource/inter", "version": "5.2.8"}"#,
    )
    .expect("installed package json");
    std::fs::write(
        root.join("node_modules/@fontsource/inter/400.css"),
        "@font-face { font-family: 'Inter'; }\n",
    )
    .expect("400.css");
    std::fs::write(root.join("src/main.ts"), "import './styles.css';\n").expect("main.ts");
    std::fs::write(
        root.join("src/styles.css"),
        "@import '@fontsource/inter/400.css';\n\
         @import '@fontsource/inter/999-missing.css';\n",
    )
    .expect("styles.css");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert_eq!(
        unresolved_specs,
        vec!["@fontsource/inter/999-missing.css"],
        "missing subpath inside an installed CSS package must stay unresolved even when a \
         same-name workspace exists: {unresolved_specs:?}"
    );
}

#[test]
fn css_workspace_package_subpath_imports_resolve_without_node_modules() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let ui = root.join("packages/ui");
    let styles = root.join("packages/styles");
    let web = root.join("packages/web");

    std::fs::create_dir_all(root.join(".git")).expect(".git dir");
    std::fs::create_dir_all(ui.join("src")).expect("ui src");
    std::fs::create_dir_all(styles.join("src")).expect("styles src");
    std::fs::create_dir_all(web.join("src")).expect("web src");
    std::fs::write(root.join(".gitignore"), "dist/\n").expect(".gitignore");
    std::fs::write(
        root.join("package.json"),
        r#"{
            "name": "css-workspace-subpath-fixture",
            "private": true,
            "workspaces": ["packages/*"],
            "dependencies": {
                "@fontsource/jetbrains-mono": "5.2.8"
            }
        }"#,
    )
    .expect("root package json");
    std::fs::write(
        ui.join("package.json"),
        r#"{
            "name": "@acme/ui",
            "version": "1.0.0",
            "exports": {
                "./tokens.css": {
                    "style": "./src/tokens.css"
                },
                "./generated.css": {
                    "style": "./dist/generated.css"
                }
            }
        }"#,
    )
    .expect("ui package json");
    std::fs::write(ui.join("src/tokens.css"), ":root { --brand: #111; }\n").expect("tokens.css");
    // Workspace without an exports map, containing both a same-stem TypeScript
    // file and an actual stylesheet so `.css` imports must reach the stylesheet
    // rather than `src/palette.ts` or `src/only-ts.ts`.
    std::fs::write(
        styles.join("package.json"),
        r#"{
            "name": "@acme/styles",
            "version": "1.0.0",
            "main": "src/palette.ts"
        }"#,
    )
    .expect("styles package json");
    std::fs::write(
        styles.join("src/palette.ts"),
        "export const palette = true;\nexport * from './only-ts';\n",
    )
    .expect("palette.ts");
    std::fs::write(styles.join("src/only-ts.ts"), "export const tsOnly = 1;\n").expect("only-ts");
    std::fs::write(styles.join("palette.css"), ":root { --accent: #09f; }\n").expect("palette.css");
    std::fs::write(
        styles.join("unused-palette.css"),
        ":root { --unused: #999; }\n",
    )
    .expect("unused-palette.css");
    std::fs::write(
        web.join("package.json"),
        r#"{
            "name": "@acme/web",
            "private": true,
            "main": "src/main.ts",
            "dependencies": {
                "@acme/ui": "workspace:*",
                "@acme/styles": "workspace:*"
            }
        }"#,
    )
    .expect("web package json");
    std::fs::write(web.join("src/main.ts"), "import './styles.css';\n").expect("web main.ts");
    std::fs::write(
        web.join("src/styles.css"),
        "@import '@acme/ui/tokens.css';\n\
         @import '@acme/ui/generated.css';\n\
         @import '@acme/ui/missing.css';\n\
         @import '@acme/styles/palette.css';\n\
         @import '@acme/styles/only-ts.css';\n\
         @import '@fontsource/jetbrains-mono/400.css';\n",
    )
    .expect("web styles.css");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert_eq!(
        unresolved_specs,
        vec!["@acme/ui/missing.css", "@acme/styles/only-ts.css"],
        "missing workspace subpaths and TS-only stems must be unresolved while gitignored style \
         exports and real stylesheets resolve: {unresolved_specs:?}"
    );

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
        vec!["packages/styles/unused-palette.css"],
        "workspace CSS subpath without exports should mark palette.css reachable instead of \
         binding to src/palette.ts: {unused_files:?}"
    );

    let unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_deps.contains(&"@acme/ui")
            && !unused_deps.contains(&"@acme/styles")
            && !unused_deps.contains(&"@fontsource/jetbrains-mono"),
        "workspace and root-declared CSS subpath imports should credit their packages: \
         {unused_deps:?}"
    );
}
