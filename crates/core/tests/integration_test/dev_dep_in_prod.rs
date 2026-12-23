use super::common::{create_config, fixture_path};

/// The promote-side mirror of `test-only-dependency`: a devDependency imported
/// by production code with a runtime/value import should be reported so it can
/// move to `dependencies`.
#[test]
fn dev_dependency_used_in_production_detected() {
    let root = fixture_path("dev-dep-in-prod");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let flagged: Vec<&str> = results
        .dev_dependencies_in_production
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        flagged.contains(&"yaml"),
        "yaml is value-imported from a production file and should be flagged, found: {flagged:?}"
    );

    assert!(
        flagged.contains(&"runtime-helper"),
        "a devDependency reached through an indirect npm start script should be flagged, found: {flagged:?}"
    );

    assert!(
        !flagged.contains(&"svgo"),
        "a devDependency imported only by build tooling must not be flagged, found: {flagged:?}"
    );

    assert!(
        !results
            .unused_files
            .iter()
            .any(|finding| finding.file.path.ends_with("scripts/build.ts")),
        "build tooling referenced from package.json must remain reachable for dead-code analysis"
    );

    // type-fest is imported from production code but ONLY via `import type`,
    // which is erased at build time, so it must NOT be flagged.
    assert!(
        !flagged.contains(&"type-fest"),
        "type-only production imports must not be flagged, found: {flagged:?}"
    );

    // vitest is imported only from a test file (excluded from production), so
    // it is correctly placed in devDependencies and must NOT be flagged.
    assert!(
        !flagged.contains(&"vitest"),
        "test-only imports must not be flagged (that is the demote rule's job), found: {flagged:?}"
    );

    // left-pad is a real production dependency, not a devDependency, so it is
    // out of scope for this rule.
    assert!(
        !flagged.contains(&"left-pad"),
        "production dependencies are out of scope, found: {flagged:?}"
    );
}

fn write_stub_package(root: &std::path::Path, pkg: &str, manifest: &str, files: &[(&str, &str)]) {
    let pkg_dir = root.join("node_modules").join(pkg);
    std::fs::create_dir_all(&pkg_dir).expect("create stub package dir");
    std::fs::write(pkg_dir.join("package.json"), manifest).expect("write stub package.json");
    for (name, content) in files {
        std::fs::write(pkg_dir.join(name), content).expect("write stub package file");
    }
}

fn write_css_plugin_dev_dep_packages(root: &std::path::Path) {
    for pkg in [
        "@tailwindcss/typography",
        "@tailwindcss/forms",
        "tailwindcss",
        "plugin-helper",
        "config-helper",
        "runtime-dev-dep",
        "dual-plugin",
        "ext-only-plugin",
    ] {
        write_stub_package(
            root,
            pkg,
            &format!(r#"{{"name":"{pkg}","version":"1.0.0"}}"#),
            &[],
        );
    }

    // Same-file mixed case: package ships both a JS plugin entry and theme.css.
    write_stub_package(
        root,
        "same-file-dual",
        r#"{"name":"same-file-dual","version":"1.0.0","main":"./index.js"}"#,
        &[
            ("index.js", "module.exports = {};\n"),
            ("theme.css", ".dual { color: red; }\n"),
        ],
    );

    write_stub_package(
        root,
        "reference-only",
        r#"{"name":"reference-only","version":"1.0.0"}"#,
        &[("tokens.css", "@theme { --color-brand: red; }\n")],
    );

    // Plugin package that also exposes a `style` export condition (like daisyui).
    write_stub_package(
        root,
        "style-export-plugin",
        r#"{"name":"style-export-plugin","version":"1.0.0","style":"./index.css","exports":{".":{"style":"./index.css","default":"./index.js"}}}"#,
        &[
            ("index.js", "module.exports = {};\n"),
            ("index.css", ".plugin-style { display: block; }\n"),
        ],
    );

    // External stylesheet in node_modules with a @plugin and a runtime @import.
    write_stub_package(
        root,
        "ext-runtime-dep",
        r#"{"name":"ext-runtime-dep","version":"1.0.0"}"#,
        &[("reset.css", "body { margin: 0; }\n")],
    );
    write_stub_package(
        root,
        "theme-kit",
        r#"{"name":"theme-kit","version":"1.0.0"}"#,
        &[(
            "base.css",
            "@plugin \"ext-only-plugin\";\n@import \"ext-runtime-dep/reset.css\";\n",
        )],
    );
}

fn write_css_plugin_dev_dep_fixture(root: &std::path::Path) -> &'static str {
    std::fs::create_dir_all(root.join("src")).expect("create src");
    write_css_plugin_dev_dep_packages(root);

    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "css-plugin-dev-deps",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "theme-kit": "1.0.0"
  },
  "devDependencies": {
    "@tailwindcss/typography": "0.5.20",
    "@tailwindcss/forms": "0.5.10",
    "tailwindcss": "4.3.3",
    "plugin-helper": "1.0.0",
    "config-helper": "1.0.0",
    "reference-only": "1.0.0",
    "runtime-dev-dep": "1.0.0",
    "dual-plugin": "1.0.0",
    "same-file-dual": "1.0.0",
    "style-export-plugin": "1.0.0",
    "ext-only-plugin": "1.0.0",
    "ext-runtime-dep": "1.0.0"
  }
}"#,
    )
    .expect("write package.json");

    let index_source = r#"import "./index.css";
import Widget from "./Widget.vue";
import { helper } from "runtime-dev-dep";
import dual from "dual-plugin";

export const app = [Widget, helper, dual];
"#;
    std::fs::write(root.join("src/index.ts"), index_source).expect("write index.ts");
    std::fs::write(
        root.join("src/index.css"),
        r#"@import "tailwindcss";
@import "same-file-dual/theme.css";
@import "theme-kit/base.css";
@plugin "@tailwindcss/typography";
@plugin "./local-plugin.js";
@plugin "dual-plugin";
@plugin "same-file-dual";
@plugin "style-export-plugin";
@config "./admin.config.js";
@config "./missing.config.js";
"#,
    )
    .expect("write index.css");
    std::fs::write(
        root.join("src/local-plugin.js"),
        "import { createUtility } from \"plugin-helper\";\nexport default function localPlugin() { return createUtility(); }\n",
    )
    .expect("write local-plugin.js");
    for (name, source) in [
        (
            "admin.config.js",
            "import { preset } from \"config-helper\";\nexport default preset;\n",
        ),
        ("stray.config.js", "export default {};\n"),
        ("tokens.css", "@import \"reference-only/tokens.css\";\n"),
    ] {
        std::fs::write(root.join("src").join(name), source).expect("write directive target");
    }
    std::fs::write(
        root.join("src/Widget.vue"),
        "<template><div /></template>\n<style>\n@plugin \"@tailwindcss/forms\";\n@reference \"./tokens.css\";\n</style>\n",
    )
    .expect("write Widget.vue");
    index_source
}

/// CSS `@plugin`, `@config` and `@reference` at-rules load packages and local
/// files at build time only. Dev dependencies used solely through them must not
/// be reported as `dev-dependencies-in-production` (#6626, #7323).
#[test]
fn css_plugin_directive_dev_dependencies_are_build_time() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dir.path();
    let index_source = write_css_plugin_dev_dep_fixture(root);

    let mut config = create_config(root.to_path_buf());
    config.runtime = config
        .runtime
        .with_value(fallow_config::ResolvedConfigFlags::NO_CACHE, false);

    for pass in ["cold", "warm", "resolver-cache-hit"] {
        if pass == "resolver-cache-hit" {
            // Altering a non-import export forces a graph rebuild from the cached
            // resolver payload instead of reusing the serialized ModuleGraph.
            std::fs::write(
                root.join("src/index.ts"),
                format!("{index_source}export const rebuildMarker = 1;\n"),
            )
            .expect("update index.ts");
        }
        let results = crate::run(&config).expect("analysis should succeed");

        let flagged: Vec<&str> = results
            .dev_dependencies_in_production
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect();
        for build_time_pkg in [
            "@tailwindcss/typography",
            "@tailwindcss/forms",
            "plugin-helper",
            "config-helper",
            "reference-only",
            "style-export-plugin",
            "ext-only-plugin",
        ] {
            assert!(
                !flagged.contains(&build_time_pkg),
                "[{pass}] build-time devDependency {build_time_pkg} must not be flagged: {flagged:?}"
            );
        }
        for runtime_pkg in [
            "runtime-dev-dep",
            "dual-plugin",
            "same-file-dual",
            "ext-runtime-dep",
        ] {
            assert!(
                flagged.contains(&runtime_pkg),
                "[{pass}] positive control: runtime devDependency {runtime_pkg} must still be flagged: {flagged:?}"
            );
        }

        let unused_dev: Vec<&str> = results
            .unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect();
        for pkg in [
            "@tailwindcss/typography",
            "@tailwindcss/forms",
            "plugin-helper",
            "config-helper",
            "reference-only",
            "style-export-plugin",
            "ext-only-plugin",
        ] {
            assert!(
                !unused_dev.contains(&pkg),
                "[{pass}] {pkg} must stay credited as a used devDependency: {unused_dev:?}"
            );
        }

        let unused_files: Vec<_> = results
            .unused_files
            .iter()
            .filter_map(|f| f.file.path.file_name())
            .collect();
        assert_eq!(unused_files, ["stray.config.js"], "[{pass}]");
        let unresolved: Vec<_> = results
            .unresolved_imports
            .iter()
            .map(|i| i.import.specifier.as_str())
            .collect();
        assert_eq!(unresolved, ["./missing.config.js"], "[{pass}]");
        assert!(
            !results.unused_exports.iter().any(|e| {
                e.export.path.ends_with("src/local-plugin.js") && e.export.export_name == "default"
            }),
            "[{pass}] local @plugin target default export must stay used"
        );
    }
}

fn analyze_dev_dep_in_prod(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    for (rel_path, content) in files {
        let full_path = root.join(rel_path);
        std::fs::create_dir_all(full_path.parent().expect("parent dir"))
            .expect("create parent dirs");
        std::fs::write(&full_path, content).expect("write fixture file");
    }
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");
    results
        .dev_dependencies_in_production
        .into_iter()
        .map(|d| d.dep.package_name)
        .collect()
}

/// Issue #6654 reproduction: SvelteKit bundles devDependencies into its output,
/// so a private SvelteKit app without `@sveltejs/package` reports no finding.
#[test]
fn sveltekit_self_contained_repro_has_no_dev_dep_in_prod_finding() {
    let flagged = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "repro",
  "private": true,
  "type": "module",
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const value = box(0);\n</script>\n\n<p>{$value}</p>\n",
        ),
    ]);
    assert!(
        flagged.is_empty(),
        "SvelteKit app bundles devDependencies; expected no finding, got: {flagged:?}"
    );
}

#[test]
fn nuxt_and_nitro_self_contained_have_no_dev_dep_in_prod_finding() {
    let nuxt_flagged = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "nuxt-app",
  "private": true,
  "dependencies": { "nuxt": "^3.15.0" },
  "devDependencies": { "dayjs": "^1.11.0" }
}"#,
        ),
        (
            "pages/index.vue",
            "<script setup lang=\"ts\">\nimport dayjs from \"dayjs\";\nexport const now = dayjs();\n</script>\n<template><div /></template>\n",
        ),
    ]);
    assert!(
        nuxt_flagged.is_empty(),
        "Nuxt app produces self-contained .output; expected no finding, got: {nuxt_flagged:?}"
    );

    let nitro_flagged = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "nitro-app",
  "private": true,
  "dependencies": { "nitropack": "^2.10.0" },
  "devDependencies": { "yaml": "^2.5.0" }
}"#,
        ),
        (
            "routes/health.ts",
            "import { parse } from \"yaml\";\nexport default () => parse(\"ok: true\");\n",
        ),
    ]);
    assert!(
        nitro_flagged.is_empty(),
        "Nitro app produces self-contained .output; expected no finding, got: {nitro_flagged:?}"
    );
}

#[test]
fn nextjs_static_export_has_no_dev_dep_in_prod_finding() {
    let flagged = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "next-static",
  "private": true,
  "dependencies": { "next": "^15.0.0", "react": "^19.0.0" },
  "devDependencies": { "clsx": "^2.1.0" }
}"#,
        ),
        ("next.config.ts", "export default { output: \"export\" };\n"),
        (
            "app/page.tsx",
            "import clsx from \"clsx\";\nexport default function Page() { return clsx(\"a\"); }\n",
        ),
    ]);
    assert!(
        flagged.is_empty(),
        "Next.js static export (`output: \"export\"`) is self-contained; got: {flagged:?}"
    );
}

#[test]
fn astro_static_output_has_no_dev_dep_in_prod_finding() {
    let default_static = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "astro-static-default",
  "private": true,
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "marked": "^15.0.0" }
}"#,
        ),
        (
            "src/pages/index.astro",
            "---\nimport { marked } from \"marked\";\nconst html = marked(\"hi\");\n---\n<div>{html}</div>\n",
        ),
    ]);
    assert!(
        default_static.is_empty(),
        "Astro default static output is self-contained; got: {default_static:?}"
    );

    let explicit_static = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "astro-static-explicit",
  "private": true,
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "marked": "^15.0.0" }
}"#,
        ),
        (
            "astro.config.mjs",
            "import { defineConfig } from \"astro/config\";\nexport default defineConfig({ output: \"static\" });\n",
        ),
        (
            "src/pages/index.astro",
            "---\nimport { marked } from \"marked\";\nconst html = marked(\"hi\");\n---\n<div>{html}</div>\n",
        ),
    ]);
    assert!(
        explicit_static.is_empty(),
        "Astro explicit static output without adapter is self-contained; got: {explicit_static:?}"
    );
}

#[test]
fn vite_pure_client_spa_has_no_dev_dep_in_prod_finding() {
    let spa = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-spa",
  "private": true,
  "scripts": { "build": "vite build" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<!doctype html><script type=\"module\" src=\"/src/main.ts\"></script>\n",
        ),
        (
            "vite.config.ts",
            "import { defineConfig } from \"vite\";\nexport default defineConfig({ base: \"/\" });\n",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        spa.is_empty(),
        "Pure client Vite SPA is self-contained; got: {spa:?}"
    );

    let custom_root_spa = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-custom-root-spa",
  "private": true,
  "scripts": { "build": "vite build" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "client/index.html",
            "<!doctype html><script type=\"module\" src=\"/src/main.ts\"></script>\n",
        ),
        ("vite.config.ts", "export default { root: \"client\" };\n"),
        (
            "client/src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        custom_root_spa.is_empty(),
        "Vite SPA with custom root and index.html is self-contained; got: {custom_root_spa:?}"
    );
}

#[test]
fn nextjs_without_static_export_keeps_dev_dep_in_prod_finding() {
    for (label, config_source, extra_dev_dep) in [
        ("default nextjs", "export default {};\n", ""),
        (
            "standalone nextjs",
            "export default { output: \"standalone\" };\n",
            "",
        ),
        (
            "dynamic output nextjs",
            "export default { output: process.env.STATIC ? \"export\" : undefined };\n",
            "",
        ),
        (
            "nextjs with vite devDep",
            "export default {};\n",
            r#", "vite": "^6.0.0""#,
        ),
    ] {
        let pkg = format!(
            r#"{{
  "name": "next-server",
  "private": true,
  "dependencies": {{ "next": "^15.0.0", "react": "^19.0.0" }},
  "devDependencies": {{ "yaml": "^2.5.0"{extra_dev_dep} }}
}}"#
        );
        let flagged = analyze_dev_dep_in_prod(&[
            ("package.json", &pkg),
            ("next.config.ts", config_source),
            ("index.html", "<!doctype html>\n"),
            (
                "app/page.tsx",
                "import { parse } from \"yaml\";\nexport default function Page() { return String(parse(\"a: 1\")); }\n",
            ),
        ]);
        assert!(
            flagged.contains(&"yaml".to_string()),
            "[{label}] Next.js without static export must keep finding, got: {flagged:?}"
        );
    }
}

#[test]
fn astro_ssr_and_adapter_keep_dev_dep_in_prod_finding() {
    for (label, config_source) in [
        ("output server", "export default { output: \"server\" };\n"),
        ("output hybrid", "export default { output: \"hybrid\" };\n"),
        (
            "static with adapter",
            "import node from \"@astrojs/node\";\nexport default { output: \"static\", adapter: node({ mode: \"standalone\" }) };\n",
        ),
        (
            "spread config",
            "import base from \"./base.mjs\";\nexport default { ...base };\n",
        ),
    ] {
        let flagged = analyze_dev_dep_in_prod(&[
            (
                "package.json",
                r#"{
  "name": "astro-ssr",
  "private": true,
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "yaml": "^2.5.0", "vite": "^6.0.0" }
}"#,
            ),
            ("astro.config.mjs", config_source),
            ("index.html", "<!doctype html>\n"),
            (
                "src/pages/index.astro",
                "---\nimport { parse } from \"yaml\";\nconst x = parse(\"a: 1\");\n---\n<div>{x}</div>\n",
            ),
        ]);
        assert!(
            flagged.contains(&"yaml".to_string()),
            "[{label}] Astro SSR/adapter/spread must keep finding, got: {flagged:?}"
        );
    }
}

#[test]
fn vite_library_ssr_and_external_keep_dev_dep_in_prod_finding() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "build.lib",
            r#"{"name":"vite-lib","private":true,"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default { build: { lib: { entry: \"src/main.ts\" } } };\n",
        ),
        (
            "build.ssr",
            r#"{"name":"vite-ssr","private":true,"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default { build: { ssr: \"src/main.ts\" } };\n",
        ),
        (
            "ssr block",
            r#"{"name":"vite-ssr-block","private":true,"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default { ssr: { noExternal: [\"foo\"] } };\n",
        ),
        (
            "environments.ssr",
            r#"{"name":"vite-env-ssr","private":true,"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default { environments: { ssr: {} } };\n",
        ),
        (
            "rollupOptions.external",
            r#"{"name":"vite-external","private":true,"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default { build: { rollupOptions: { external: [\"yaml\"] } } };\n",
        ),
        (
            "vite build --ssr script",
            r#"{"name":"vite-ssr-script","private":true,"scripts":{"build":"vite build --ssr src/main.ts"},"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default {};\n",
        ),
        (
            "node server start script",
            r#"{"name":"vite-node-start","private":true,"scripts":{"start":"node src/main.ts"},"devDependencies":{"vite":"^6.0.0","yaml":"^2.5.0"}}"#,
            "export default {};\n",
        ),
    ];

    for (label, pkg_json, vite_config) in cases {
        let flagged = analyze_dev_dep_in_prod(&[
            ("package.json", pkg_json),
            (
                "index.html",
                "<!doctype html><script type=\"module\" src=\"/src/main.ts\"></script>\n",
            ),
            ("vite.config.ts", vite_config),
            (
                "src/main.ts",
                "import { parse } from \"yaml\";\nexport const x = parse(\"a: 1\");\n",
            ),
        ]);
        assert!(
            flagged.contains(&"yaml".to_string()),
            "[{label}] non-SPA Vite build must keep finding, got: {flagged:?}"
        );
    }
}

#[test]
fn published_package_sveltekit_lib_and_nuxt_module_keep_dev_dep_in_prod_finding() {
    let published_sveltekit = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "published-svelte-pkg",
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const value = box(0);\n</script>\n<p>{$value}</p>\n",
        ),
    ]);
    assert!(
        published_sveltekit.contains(&"svelte-toolbelt".to_string()),
        "published SvelteKit package must keep finding, got: {published_sveltekit:?}"
    );

    let private_svelte_package_lib = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "internal-svelte-lib",
  "private": true,
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "@sveltejs/package": "^2.0.0", "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const value = box(0);\n</script>\n<p>{$value}</p>\n",
        ),
    ]);
    assert!(
        private_svelte_package_lib.contains(&"svelte-toolbelt".to_string()),
        "SvelteKit library using @sveltejs/package must keep finding, got: {private_svelte_package_lib:?}"
    );

    let nuxt_module = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "my-nuxt-module",
  "private": true,
  "main": "src/module.ts",
  "dependencies": { "@nuxt/kit": "^3.15.0" },
  "devDependencies": { "yaml": "^2.5.0" }
}"#,
        ),
        (
            "src/module.ts",
            "import { parse } from \"yaml\";\nexport default () => parse(\"a: 1\");\n",
        ),
    ]);
    assert!(
        nuxt_module.contains(&"yaml".to_string()),
        "Nuxt module authoring project must keep finding, got: {nuxt_module:?}"
    );
}

#[test]
fn plain_node_server_and_mixed_monorepo_keep_dev_dep_in_prod_finding() {
    let plain_node = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "plain-node-server",
  "private": true,
  "main": "src/server.ts",
  "scripts": { "start": "node src/server.ts" },
  "devDependencies": { "vite": "^6.0.0", "yaml": "^2.5.0" }
}"#,
        ),
        (
            "src/server.ts",
            "import { parse } from \"yaml\";\nexport const cfg = parse(\"port: 3000\");\n",
        ),
    ]);
    assert!(
        plain_node.contains(&"yaml".to_string()),
        "plain Node server (even with vite devDep) must keep finding, got: {plain_node:?}"
    );

    let mixed_monorepo = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "mixed-monorepo",
  "private": true,
  "workspaces": ["apps/*"],
  "main": "src/server.ts",
  "devDependencies": { "yaml": "^2.5.0", "next": "^15.0.0" }
}"#,
        ),
        (
            "src/server.ts",
            "import { parse } from \"yaml\";\nexport const cfg = parse(\"port: 3000\");\n",
        ),
        (
            "apps/web/package.json",
            r#"{
  "name": "@repo/web",
  "private": true,
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0", "next": "^15.0.0" },
  "devDependencies": { "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "apps/web/next.config.ts",
            "export default { output: \"export\" };\n",
        ),
        (
            "apps/web/src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const v = box(0);\n</script>\n<p>{$v}</p>\n",
        ),
    ]);
    assert!(
        mixed_monorepo.contains(&"yaml".to_string()),
        "self-contained workspace must not suppress root Node server finding, got: {mixed_monorepo:?}"
    );
}

#[test]
fn production_only_install_script_or_dockerfile_keeps_dev_dep_in_prod_finding() {
    let script_guard = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "sveltekit-prod-script",
  "private": true,
  "scripts": { "deploy:install": "npm ci --omit=dev" },
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const v = box(0);\n</script>\n<p>{$v}</p>\n",
        ),
    ]);
    assert!(
        script_guard.contains(&"svelte-toolbelt".to_string()),
        "package script with --omit=dev must keep finding, got: {script_guard:?}"
    );

    let dockerfile_guard = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "sveltekit-prod-docker",
  "private": true,
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "svelte-toolbelt": "^0.9.0" }
}"#,
        ),
        (
            "Dockerfile",
            "FROM node:22-alpine\nRUN --mount=type=cache,id=pnpm,target=/pnpm/store pnpm install --frozen-lockfile --prod\n",
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { box } from \"svelte-toolbelt\";\n  const v = box(0);\n</script>\n<p>{$v}</p>\n",
        ),
    ]);
    assert!(
        dockerfile_guard.contains(&"svelte-toolbelt".to_string()),
        "Dockerfile with pnpm install --prod must keep finding, got: {dockerfile_guard:?}"
    );
}

#[test]
fn nuxt_module_with_nitropack_and_hoisted_sveltekit_root_keep_finding() {
    // No `main` field so this directly exercises the cross-plugin framework
    // veto: `routes/check.ts` makes Nitro report `SelfContained`, while
    // `src/module.ts` makes Nuxt emit `ExternalRuntime`.
    let nuxt_module_with_nitro = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "my-nuxt-module",
  "private": true,
  "dependencies": { "@nuxt/kit": "^3.15.0", "nitropack": "^2.10.0" },
  "devDependencies": { "yaml": "^2.5.0" }
}"#,
        ),
        ("src/module.ts", "export default () => {};\n"),
        (
            "routes/check.ts",
            "import { parse } from \"yaml\";\nexport default () => parse(\"a: 1\");\n",
        ),
    ]);
    assert!(
        nuxt_module_with_nitro.contains(&"yaml".to_string()),
        "Nuxt module veto must beat nitropack dependency, got: {nuxt_module_with_nitro:?}"
    );

    let hoisted_sveltekit_root = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "node-root-with-hoisted-kit",
  "private": true,
  "main": "src/server.ts",
  "devDependencies": { "@sveltejs/kit": "^2.0.0", "yaml": "^2.5.0" }
}"#,
        ),
        (
            "src/server.ts",
            "import { parse } from \"yaml\";\nexport const cfg = parse(\"port: 3000\");\n",
        ),
    ]);
    assert!(
        hoisted_sveltekit_root.contains(&"yaml".to_string()),
        "Node root with main and hoisted @sveltejs/kit must keep finding, got: {hoisted_sveltekit_root:?}"
    );

    let indirect_server_root = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "node-root-indirect-start",
  "private": true,
  "scripts": { "start": "npm run api", "api": "node src/server.ts" },
  "dependencies": { "@sveltejs/kit": "^2.0.0", "svelte": "^5.0.0" },
  "devDependencies": { "yaml": "^2.5.0" }
}"#,
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n  import { parse } from \"yaml\";\n  export const v = parse(\"ok: true\");\n</script>\n",
        ),
        (
            "src/server.ts",
            "import { parse } from \"yaml\";\nexport const cfg = parse(\"port: 3000\");\n",
        ),
    ]);
    assert!(
        indirect_server_root.contains(&"yaml".to_string()),
        "indirect Node start script must keep finding, got: {indirect_server_root:?}"
    );
}

#[test]
fn ambiguous_and_conflicting_nextjs_configs_keep_finding_and_as_const_works() {
    let conditional_cfg = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "next-conditional-const",
  "private": true,
  "dependencies": { "next": "^15.0.0", "react": "^19.0.0" },
  "devDependencies": { "clsx": "^2.1.0" }
}"#,
        ),
        (
            "next.config.js",
            "const cfg = process.env.STATIC ? { output: \"export\" } : {};\nexport default cfg;\n",
        ),
        (
            "app/page.tsx",
            "import clsx from \"clsx\";\nexport default function Page() { return clsx(\"a\"); }\n",
        ),
    ]);
    assert!(
        conditional_cfg.contains(&"clsx".to_string()),
        "conditional Next.js config alias must fail closed, got: {conditional_cfg:?}"
    );

    let conflicting_configs = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "next-conflicting-configs",
  "private": true,
  "dependencies": { "next": "^15.0.0", "react": "^19.0.0" },
  "devDependencies": { "clsx": "^2.1.0" }
}"#,
        ),
        ("next.config.js", "module.exports = {};\n"),
        ("next.config.ts", "export default { output: \"export\" };\n"),
        (
            "app/page.tsx",
            "import clsx from \"clsx\";\nexport default function Page() { return clsx(\"a\"); }\n",
        ),
    ]);
    assert!(
        conflicting_configs.contains(&"clsx".to_string()),
        "conflicting next.config.js and next.config.ts must fail closed, got: {conflicting_configs:?}"
    );

    let as_const = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "next-as-const",
  "private": true,
  "dependencies": { "next": "^15.0.0", "react": "^19.0.0" },
  "devDependencies": { "clsx": "^2.1.0" }
}"#,
        ),
        (
            "next.config.ts",
            "export default { output: \"export\" as const };\n",
        ),
        (
            "app/page.tsx",
            "import clsx from \"clsx\";\nexport default function Page() { return clsx(\"a\"); }\n",
        ),
    ]);
    assert!(
        as_const.is_empty(),
        "Next.js `output: \"export\" as const` is static export; got: {as_const:?}"
    );
}

#[test]
fn astro_as_const_cjs_and_explicit_config_flag() {
    let as_const_static = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "astro-as-const",
  "private": true,
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "marked": "^15.0.0" }
}"#,
        ),
        (
            "astro.config.ts",
            "export default { output: \"static\" as const };\n",
        ),
        (
            "src/pages/index.astro",
            "---\nimport { marked } from \"marked\";\nconst html = marked(\"hi\");\n---\n<div>{html}</div>\n",
        ),
    ]);
    assert!(
        as_const_static.is_empty(),
        "Astro `output: \"static\" as const` is self-contained; got: {as_const_static:?}"
    );

    let cjs_server = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "astro-cjs-server",
  "private": true,
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "marked": "^15.0.0" }
}"#,
        ),
        (
            "astro.config.cjs",
            "module.exports = { output: \"server\" };\n",
        ),
        (
            "src/pages/index.astro",
            "---\nimport { marked } from \"marked\";\nconst html = marked(\"hi\");\n---\n<div>{html}</div>\n",
        ),
    ]);
    assert!(
        cjs_server.contains(&"marked".to_string()),
        "astro.config.cjs server output must keep finding, got: {cjs_server:?}"
    );

    let explicit_config = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "astro-custom-config",
  "private": true,
  "scripts": { "build": "astro build -c config/ssr.mjs" },
  "dependencies": { "astro": "^5.0.0" },
  "devDependencies": { "marked": "^15.0.0" }
}"#,
        ),
        ("config/ssr.mjs", "export default { output: \"server\" };\n"),
        (
            "src/pages/index.astro",
            "---\nimport { marked } from \"marked\";\nconst html = marked(\"hi\");\n---\n<div>{html}</div>\n",
        ),
    ]);
    assert!(
        explicit_config.contains(&"marked".to_string()),
        "astro build -c custom config must fail closed, got: {explicit_config:?}"
    );
}

#[test]
fn vite_ambiguous_and_cjs_configs_fail_closed() {
    let merge_config_ssr = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-merge-ssr",
  "private": true,
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "vite.config.ts",
            "import { mergeConfig } from \"vite\";\nexport default mergeConfig({}, { build: { ssr: \"src/main.ts\" } });\n",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        merge_config_ssr.contains(&"clsx".to_string()),
        "mergeConfig with SSR override must fail closed, got: {merge_config_ssr:?}"
    );

    let computed_key_ssr = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-computed-key",
  "private": true,
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "vite.config.ts",
            "const key = \"ssr\";\nexport default { build: { [key]: \"src/main.ts\" } };\n",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        computed_key_ssr.contains(&"clsx".to_string()),
        "computed build key must fail closed, got: {computed_key_ssr:?}"
    );

    let cjs_ssr = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-cjs-ssr",
  "private": true,
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "vite.config.cjs",
            "module.exports = { build: { ssr: \"src/main.ts\" } };\n",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        cjs_ssr.contains(&"clsx".to_string()),
        "vite.config.cjs with build.ssr must keep finding, got: {cjs_ssr:?}"
    );
}

#[test]
fn vite_script_wrappers_and_firebase_browser_sdk() {
    let custom_config_script = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-custom-config",
  "private": true,
  "scripts": { "build": "vite build -c config/server.ts" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "config/server.ts",
            "export default { build: { ssr: \"src/main.ts\" } };\n",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        custom_config_script.contains(&"clsx".to_string()),
        "vite build -c custom config must fail closed, got: {custom_config_script:?}"
    );

    let pnpm_vite_ssr = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-pnpm-ssr",
  "private": true,
  "scripts": { "build:ssr": "pnpm vite build --ssr src/main.ts" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        pnpm_vite_ssr.contains(&"clsx".to_string()),
        "pnpm vite build --ssr must keep finding, got: {pnpm_vite_ssr:?}"
    );

    let indirect_start_server = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-indirect-start",
  "private": true,
  "scripts": { "start": "npm run api", "api": "node src/server.js" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "src/main.ts",
            "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
        ),
        ("src/server.js", "console.log(\"server\");\n"),
    ]);
    assert!(
        indirect_start_server.contains(&"clsx".to_string()),
        "indirect server start script must keep finding, got: {indirect_start_server:?}"
    );

    let firebase_browser_spa = analyze_dev_dep_in_prod(&[
        (
            "package.json",
            r#"{
  "name": "vite-firebase-spa",
  "private": true,
  "dependencies": { "firebase": "^11.0.0" },
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
        ),
        (
            "index.html",
            "<script type=\"module\" src=\"/src/main.ts\"></script>",
        ),
        (
            "src/main.ts",
            "import { initializeApp } from \"firebase/app\";\nimport clsx from \"clsx\";\nconsole.log(initializeApp, clsx(\"a\"));\n",
        ),
    ]);
    assert!(
        firebase_browser_spa.is_empty(),
        "Vite client SPA importing browser firebase SDK must stay exempted, got: {firebase_browser_spa:?}"
    );
}

#[test]
fn warm_cache_tracks_index_html_and_dockerfile_changes() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "vite-cache-toggle",
  "private": true,
  "devDependencies": { "vite": "^6.0.0", "clsx": "^2.1.0" }
}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("index.html"),
        "<script type=\"module\" src=\"/src/main.ts\"></script>",
    )
    .expect("write index.html");
    std::fs::write(
        root.join("src/main.ts"),
        "import clsx from \"clsx\";\nconsole.log(clsx(\"a\"));\n",
    )
    .expect("write main.ts");

    let run_with_cache = |no_cache: bool| -> Vec<String> {
        let mut config = create_config(root.clone());
        config.runtime = config
            .runtime
            .with_value(fallow_config::ResolvedConfigFlags::NO_CACHE, no_cache);
        crate::run(&config)
            .expect("analysis should succeed")
            .dev_dependencies_in_production
            .into_iter()
            .map(|d| d.dep.package_name)
            .collect()
    };

    assert!(
        run_with_cache(false).is_empty(),
        "initial SPA run should be empty"
    );

    std::fs::remove_file(root.join("index.html")).expect("remove index.html");
    let warm_without_html = run_with_cache(false);
    let cold_without_html = run_with_cache(true);
    assert_eq!(warm_without_html, cold_without_html);
    assert!(
        warm_without_html.contains(&"clsx".to_string()),
        "removing index.html must re-enable finding on warm cache, got: {warm_without_html:?}"
    );

    std::fs::write(
        root.join("index.html"),
        "<script type=\"module\" src=\"/src/main.ts\"></script>",
    )
    .expect("restore index.html");
    std::fs::write(
        root.join("Dockerfile"),
        "FROM node:22\nRUN --mount=type=cache,target=/root/.npm [\"npm\",\"ci\",\"--omit=dev\"]\n",
    )
    .expect("write Dockerfile");
    let warm_with_docker = run_with_cache(false);
    let cold_with_docker = run_with_cache(true);
    assert_eq!(warm_with_docker, cold_with_docker);
    assert!(
        warm_with_docker.contains(&"clsx".to_string()),
        "adding Dockerfile --omit=dev must re-enable finding on warm cache, got: {warm_with_docker:?}"
    );
}

#[test]
fn nitro_v3_requires_app_evidence_for_bundled_output() {
    let manifest = r#"{
        "name": "nitro-app",
        "private": true,
        "scripts": { "start": "nitro preview" },
        "devDependencies": { "nitro": "^3.0.0", "yaml": "^2.5.0" }
    }"#;
    let entry = (
        "index.ts",
        "import { parse } from 'yaml'; export const data = parse('ok: true');",
    );
    let config = ("nitro.config.mjs", "export default {};");
    let package = ("package.json", manifest);
    assert_eq!(analyze_dev_dep_in_prod(&[package, entry]), ["yaml"]);
    assert!(analyze_dev_dep_in_prod(&[package, entry, config]).is_empty());

    for command in ["nitro start", "pnpm exec nitro serve"] {
        let runtime = manifest.replace("nitro preview", command);
        let files = [("package.json", runtime.as_str()), entry, config];
        assert_eq!(analyze_dev_dep_in_prod(&files), ["yaml"], "{command}");
    }
}
