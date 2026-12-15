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
"#,
    )
    .expect("write index.css");
    std::fs::write(
        root.join("src/local-plugin.js"),
        "import { createUtility } from \"plugin-helper\";\nexport default function localPlugin() { return createUtility(); }\n",
    )
    .expect("write local-plugin.js");
    std::fs::write(
        root.join("src/Widget.vue"),
        "<template><div /></template>\n<style>\n@plugin \"@tailwindcss/forms\";\n</style>\n",
    )
    .expect("write Widget.vue");
    index_source
}

/// CSS `@plugin` at-rules load packages and local JS plugins at build time only.
/// Dev dependencies used solely through `@plugin` must not be reported as
/// `dev-dependencies-in-production` (#6626).
#[test]
fn css_plugin_directive_dev_dependencies_are_build_time() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root = dir.path();
    let index_source = write_css_plugin_dev_dep_fixture(root);

    let mut config = create_config(root.to_path_buf());
    config.no_cache = false;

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
            "style-export-plugin",
            "ext-only-plugin",
        ] {
            assert!(
                !flagged.contains(&build_time_pkg),
                "[{pass}] build-time @plugin devDependency {build_time_pkg} must not be flagged: {flagged:?}"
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
            "style-export-plugin",
            "ext-only-plugin",
        ] {
            assert!(
                !unused_dev.contains(&pkg),
                "[{pass}] {pkg} must stay credited as a used devDependency: {unused_dev:?}"
            );
        }

        assert!(
            !results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with("src/local-plugin.js")),
            "[{pass}] local @plugin target must stay reachable"
        );
        assert!(
            !results.unused_exports.iter().any(|e| {
                e.export.path.ends_with("src/local-plugin.js") && e.export.export_name == "default"
            }),
            "[{pass}] local @plugin target default export must stay used"
        );
    }
}
