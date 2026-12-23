use super::common::{create_config, fixture_path};

#[test]
fn issue_2075_sass_partials_resolve_after_tsconfig_alias_expansion() {
    let root = fixture_path("issue-2075-sass-alias-partial");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unresolved_imports.is_empty(),
        "all aliased Sass partials and controls should resolve: {:?}",
        results.unresolved_imports
    );

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|issue| issue.file.path.file_name())
        .filter_map(|name| name.to_str())
        .map(ToString::to_string)
        .collect();
    assert!(
        !unused_file_names.contains(&"_tokens.scss".to_string()),
        "the aliased SCSS partial should be reachable: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_sfc-tokens.scss".to_string()),
        "the partial imported from an SFC style block should be reachable: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_sass-tokens.sass".to_string()),
        "the aliased indented-Sass partial should be reachable: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_index.scss".to_string()),
        "the aliased Sass directory partial should be reachable: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_precedence.scss".to_string()),
        "SCSS partial candidates should be probed before the next extension: {unused_file_names:?}"
    );
    assert!(
        unused_file_names.contains(&"precedence.sass".to_string()),
        "the lower-precedence direct Sass candidate should remain unreachable: {unused_file_names:?}"
    );
}

#[test]
fn issue_2075_ts_imports_do_not_use_sass_partial_alias_fallback() {
    let root = fixture_path("issue-2075-ts-alias-control");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results
            .unresolved_imports
            .iter()
            .any(|issue| issue.import.specifier == "@/styles/tokens"),
        "a JS/TS-context alias must not gain Sass partial resolution"
    );
    assert!(
        results.unused_files.iter().any(|issue| {
            issue.file.path.file_name().and_then(|name| name.to_str()) == Some("_tokens.scss")
        }),
        "the Sass partial must remain unreachable from a JS/TS-context alias"
    );
}

#[test]
fn scss_partial_files_resolved_via_underscore_convention() {
    let root = fixture_path("scss-partial-project");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|n| n.to_str())
        .map(ToString::to_string)
        .collect();
    assert!(
        !unused_file_names.contains(&"_variables.scss".to_string()),
        "_variables.scss should be used via @use: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_mixins.scss".to_string()),
        "_mixins.scss should be used via @use: {unused_file_names:?}"
    );

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.iter().any(|s| s.contains("variables")),
        "variables should be resolved: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs.iter().any(|s| s.contains("mixins")),
        "mixins should be resolved: {unresolved_specs:?}"
    );

    let unlisted: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|u| u.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted.contains(&"variables"),
        "'variables' should not be an unlisted dep: {unlisted:?}"
    );

    assert!(
        !unused_file_names.contains(&"_index.scss".to_string()),
        "_index.scss should be used via @use 'components': {unused_file_names:?}"
    );
    assert!(
        !unresolved_specs.iter().any(|s| s.contains("components")),
        "components should be resolved via _index.scss: {unresolved_specs:?}"
    );
}

#[test]
fn angular_style_preprocessor_include_paths_resolve_bare_scss_imports() {
    let root = fixture_path("angular-scss-include-paths");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();

    assert!(
        !unresolved_specs.iter().any(|s| s.contains("variables")),
        "@import 'variables' should resolve via includePaths: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs.iter().any(|s| s.contains("mixins")),
        "@use 'mixins' should resolve via includePaths: {unresolved_specs:?}"
    );

    let unused_file_names: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|n| n.to_str())
        .map(ToString::to_string)
        .collect();
    assert!(
        !unused_file_names.contains(&"_variables.scss".to_string()),
        "_variables.scss should be reachable via includePaths: {unused_file_names:?}"
    );
    assert!(
        !unused_file_names.contains(&"_mixins.scss".to_string()),
        "_mixins.scss should be reachable via includePaths: {unused_file_names:?}"
    );
}

#[test]
fn scss_bare_specifiers_resolve_from_node_modules() {
    let root = fixture_path("scss-node-modules-resolution");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();

    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("bootstrap/scss/functions")),
        "@import 'bootstrap/scss/functions' should resolve via node_modules: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("bootstrap/scss/variables")),
        "@import 'bootstrap/scss/variables' should resolve via node_modules: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("bootstrap/scss/mixins")),
        "@use 'bootstrap/scss/mixins' should resolve via node_modules: {unresolved_specs:?}"
    );
    assert!(
        !unresolved_specs
            .iter()
            .any(|s| s.contains("animate.css/animate.min")),
        "@import 'animate.css/animate.min' should resolve via node_modules \
         (CSS extension append): {unresolved_specs:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"bootstrap"),
        "bootstrap imported via SCSS must not be reported as unused: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"animate.css"),
        "animate.css imported via SCSS must not be reported as unused: {unused_dep_names:?}"
    );
}

#[test]
fn external_package_scss_subpaths_credit_nested_style_dependencies() {
    let root = fixture_path("external-style-package-deps");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dep_names.contains(&"@acme/style-lib"),
        "external SCSS entrypoint owner package must be treated as used: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"bootstrap"),
        "bootstrap imported inside external SCSS must not be reported as unused: {unused_dep_names:?}"
    );
    assert!(
        !unused_dep_names.contains(&"@vuepic/vue-datepicker"),
        "@vuepic/vue-datepicker imported via external SCSS must not be reported as unused: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"unused-package"),
        "real unused dependencies should still be reported: {unused_dep_names:?}"
    );
}

#[test]
fn angular_material_scss_package_entrypoint_resolves_external_relative_graph() {
    let root = fixture_path("angular-material-scss-entrypoint");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        !unresolved_specs.contains(&"@angular/material"),
        "Angular Material Sass entrypoint should resolve: {unresolved_specs:?}"
    );

    let unused_dep_names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dep_names.contains(&"@angular/material"),
        "Angular Material imported via SCSS must not be reported as unused: {unused_dep_names:?}"
    );
    assert!(
        unused_dep_names.contains(&"unused-package"),
        "real unused dependencies should still be reported: {unused_dep_names:?}"
    );

    let unlisted_dep_names: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        !unlisted_dep_names.contains(&"@angular/cdk"),
        "external package internals should not create unlisted deps: {unlisted_dep_names:?}"
    );
}

#[test]
fn scss_bare_import_does_not_collide_with_sibling_tsx() {
    let root = fixture_path("scss-bare-import-tsx-collision");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.circular_dependencies.is_empty(),
        "expected no circular dependencies, got: {:?}",
        results
            .circular_dependencies
            .iter()
            .map(|c| c
                .cycle
                .files
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );

    let unresolved_specs: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        unresolved_specs.is_empty(),
        "expected no unresolved imports, got: {unresolved_specs:?}"
    );

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .filter_map(|f| f.file.path.file_name())
        .filter_map(|n| n.to_str())
        .map(ToString::to_string)
        .collect();
    assert!(
        !unused_files.contains(&"Widget.scss".to_string()),
        "Widget.scss must be reachable via Helper.scss `@use 'Widget'`: {unused_files:?}"
    );
}

/// Dart Sass loads `pkg:bootstrap/...`, and webpack loads `~bootstrap/...`,
/// from the package `bootstrap`.
#[test]
fn sass_package_prefixes_credit_the_package() {
    for prefix in ["pkg:", "~"] {
        for installed in [false, true] {
            for importer in ["src/a.scss", "src/A.vue"] {
                let name = format!("{prefix} installed={installed} {importer}");
                let project = tempfile::tempdir().expect("project");
                let root = project.path();
                let write = |path: &str, contents: &str| {
                    let path = root.join(path);
                    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
                    std::fs::write(path, contents).expect("file");
                };
                write(
                    "package.json",
                    r#"{"name":"app","main":"src/index.ts","dependencies":{"bootstrap":"5","@scope/ui":"1","left":"1"}}"#,
                );
                let rules = format!(
                    "@use '{prefix}bootstrap/scss/functions';\n@forward \"{prefix}@scope/ui/theme\";\n@import '{prefix}other/scss/mixins';\n"
                );
                if importer == "src/A.vue" {
                    write(
                        importer,
                        &format!(
                            "<template><p /></template>\n<style lang=\"scss\">\n{rules}</style>\n"
                        ),
                    );
                } else {
                    write(importer, &rules);
                }
                let file = importer.trim_start_matches("src/");
                write("src/index.ts", &format!("import './{file}';\n"));
                if installed {
                    write("node_modules/bootstrap/scss/_functions.scss", "$a: 1;\n");
                    write(
                        "node_modules/bootstrap/package.json",
                        r#"{"name":"bootstrap"}"#,
                    );
                    write("node_modules/@scope/ui/_theme.scss", "$a: 1;\n");
                    write(
                        "node_modules/@scope/ui/package.json",
                        r#"{"name":"@scope/ui"}"#,
                    );
                    write("node_modules/other/scss/_mixins.scss", "$a: 1;\n");
                    write("node_modules/other/package.json", r#"{"name":"other"}"#);
                }

                let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");

                let unresolved: Vec<&str> = results
                    .unresolved_imports
                    .iter()
                    .map(|issue| issue.import.specifier.as_str())
                    .collect();
                assert_eq!(unresolved, [""; 0], "{name}");
                let unlisted: Vec<&str> = results
                    .unlisted_dependencies
                    .iter()
                    .map(|issue| issue.dep.package_name.as_str())
                    .collect();
                assert_eq!(unlisted, ["other"], "{name}");
                let unused: Vec<&str> = results
                    .unused_dependencies
                    .iter()
                    .map(|issue| issue.dep.package_name.as_str())
                    .collect();
                assert_eq!(unused, ["left"], "{name}");
            }
        }
    }
}

/// A stylesheet reads the Sass names of a workspace package without a link in
/// `node_modules`. A script and a plain CSS file do not.
#[test]
fn sass_partials_of_an_uninstalled_workspace_package_resolve() {
    for (package, manifest, importer, resolves) in [
        ("@acme/styles", "", "src/a.scss", true),
        ("@acme/styles", "", "src/A.vue", true),
        (
            "@acme/styles",
            r#","exports":{"./plain":"./plain.scss"}"#,
            "src/a.scss",
            true,
        ),
        ("styles", "", "src/a.scss", true),
        ("@acme/styles", "", "src/a.css", false),
        ("@acme/styles", "", "src/a.ts", false),
    ] {
        let name = format!("{package}{manifest} {importer}");
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let write = |path: &str, contents: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, contents).expect("file");
        };
        write(
            "package.json",
            &format!(
                r#"{{"name":"app","main":"src/index.ts","workspaces":["packages/*"],"dependencies":{{"{package}":"workspace:*"}}}}"#
            ),
        );
        write(
            "packages/styles/package.json",
            &format!(r#"{{"name":"{package}"{manifest}}}"#),
        );
        for file in [
            "_theme.scss",
            "grid/_index.scss",
            "_unused.scss",
            "theme.ts",
        ] {
            write(&format!("packages/styles/{file}"), "\n");
        }
        let rules =
            |keyword: &str| format!("{keyword} '{package}/theme';\n{keyword} '{package}/grid';\n");
        write(
            importer,
            &match importer {
                "src/A.vue" => format!("<style lang=\"scss\">\n{}</style>\n", rules("@use")),
                "src/a.scss" => rules("@use"),
                _ => rules(if importer == "src/a.css" {
                    "@import"
                } else {
                    "import"
                }),
            },
        );
        let file = importer.trim_start_matches("src/").trim_end_matches(".ts");
        write("src/index.ts", &format!("import './{file}';\n"));

        let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");

        let unused: Vec<String> = results
            .unused_files
            .iter()
            .filter_map(|issue| {
                let path = issue.file.path.strip_prefix(root).ok()?;
                Some(path.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        let is_unused = |path: &str| unused.iter().any(|unused| unused == path);
        assert!(
            is_unused("packages/styles/_unused.scss"),
            "{name}: {unused:?}"
        );
        for partial in ["_theme.scss", "grid/_index.scss"] {
            assert_eq!(
                is_unused(&format!("packages/styles/{partial}")),
                !resolves,
                "{name}: {unused:?}"
            );
        }
        assert_eq!(results.unresolved_imports.is_empty(), resolves, "{name}");
        assert!(results.unused_dependencies.is_empty(), "{name}");
    }
}

/// Only a Sass import reads the Sass names of a workspace package. An `@plugin`
/// loads a script, and a plain `<style>` block is CSS.
#[test]
fn plugin_and_plain_style_imports_do_not_use_sass_partials() {
    for (importer, source, loads_script) in [
        (
            "A.vue",
            "<style>\n@plugin \"@acme/styles/theme\";\n</style>\n",
            true,
        ),
        (
            "A.vue",
            "<style lang=\"scss\">\n@plugin \"@acme/styles/theme\";\n</style>\n",
            true,
        ),
        ("a.scss", "@plugin \"@acme/styles/theme\";\n", true),
        (
            "A.vue",
            "<style>\n@import \"@acme/styles/grid\";\n</style>\n",
            false,
        ),
    ] {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        for (path, contents) in [
            (
                "package.json",
                r#"{"name":"app","main":"src/index.ts","workspaces":["packages/*"],"dependencies":{"@acme/styles":"workspace:*"}}"#,
            ),
            ("src/index.ts", &format!("import './{importer}';\n")),
            (&format!("src/{importer}"), source),
            ("packages/styles/package.json", r#"{"name":"@acme/styles"}"#),
            ("packages/styles/_theme.scss", "\n"),
            ("packages/styles/_grid.scss", "\n"),
            ("packages/styles/src/theme.ts", "export default {};\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, contents).expect("file");
        }

        let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");

        let is_unused = |path: &str| {
            results
                .unused_files
                .iter()
                .any(|issue| issue.file.path == root.join(path))
        };
        for partial in ["_theme.scss", "_grid.scss"] {
            assert!(
                is_unused(&format!("packages/styles/{partial}")),
                "{source}: {partial}"
            );
        }
        assert_eq!(
            !is_unused("packages/styles/src/theme.ts"),
            loads_script,
            "{source}"
        );
        assert_eq!(
            results.unresolved_imports.is_empty(),
            loads_script,
            "{source}"
        );
    }
}

/// A tsconfig alias of the project or of one package does not send a stylesheet
/// import to a script, also when no stylesheet has the name.
#[test]
fn stylesheet_imports_through_a_tsconfig_alias_never_load_a_script() {
    for package in ["", "packages/app/"] {
        for (importer, rule) in [
            ("a.css", "@import \"{}\";"),
            ("a.scss", "@use \"{}\";"),
            ("A.vue", "<style>@import \"{}\";</style>"),
            ("A.vue", "<style lang=\"scss\">@use \"{}\";</style>"),
        ] {
            let project = tempfile::tempdir().expect("project");
            let write = |path: &str, contents: &str| {
                let path = project.path().join(path);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
                std::fs::write(path, contents).expect("file");
            };
            write(
                "package.json",
                r#"{"name":"root","private":true,"main":"src/index.ts","workspaces":["packages/*"]}"#,
            );
            if !package.is_empty() {
                write(
                    "packages/app/package.json",
                    r#"{"name":"app","main":"src/index.ts"}"#,
                );
            }
            write(
                &format!("{package}tsconfig.json"),
                r#"{"compilerOptions":{"paths":{"@styles/*":["./styles/*"]}}}"#,
            );
            let imports = ["file", "dir", "entry", "built.js", "ok"]
                .map(|name| rule.replace("{}", &format!("@styles/{name}")));
            write(&format!("{package}src/{importer}"), &imports.join("\n"));
            write(
                &format!("{package}src/index.ts"),
                &format!("import './{importer}';\n"),
            );
            let scripts = [
                "built.ts",
                "dir/index.ts",
                "entry/lib.ts",
                "file.ts",
                "ok.ts",
            ];
            for file in scripts.into_iter().chain(["ok.css"]) {
                write(&format!("{package}styles/{file}"), "\n");
            }
            write(
                &format!("{package}styles/entry/package.json"),
                r#"{"main":"./lib.ts"}"#,
            );

            let root = project.path().to_path_buf();
            let results = crate::run(&create_config(root.clone())).expect("analysis");

            let mut unused: Vec<_> = results
                .unused_files
                .iter()
                .filter_map(|issue| {
                    let styles = root.join(format!("{package}styles"));
                    let file = issue.file.path.strip_prefix(styles).ok()?;
                    Some(file.to_string_lossy().replace('\\', "/"))
                })
                .collect();
            unused.sort();
            assert_eq!(unused, scripts, "{package}{rule}");
            assert_eq!(results.unresolved_imports.len(), 4, "{package}{rule}");
        }
    }
}

/// An alias gives a stylesheet import the file names of its syntax: a Sass
/// import reads partials, a plain CSS import does not, and neither selects a
/// script with the same name.
#[test]
fn stylesheet_imports_through_an_alias_use_the_names_of_their_syntax() {
    const SASS: &str = "<style lang=\"scss\">\n@use \"{}\";\n</style>\n";
    const CSS: &str = "<style>\n@import \"{}\";\n</style>\n";
    const SASS_FILE: &str = "@use \"{}\";\n";
    const CSS_FILE: &str = "@import \"{}\";\n";
    for (importer, rule, specifier, selected) in [
        // A tsconfig `paths` alias.
        ("A.vue", CSS, "@paths/partial", None),
        ("a.css", CSS_FILE, "@paths/partial", None),
        ("A.vue", SASS, "@paths/partial", Some("_partial.scss")),
        ("A.vue", CSS, "@paths/plain", Some("plain.css")),
        ("a.css", CSS_FILE, "@paths/plain", Some("plain.css")),
        // A Vite alias to a directory.
        ("A.vue", CSS, "@dir/plain", Some("plain.css")),
        ("A.vue", CSS, "@dir/partial", None),
        // A Vite alias that starts with a slash goes before the project root,
        // which has a file with the same path.
        ("a.css", CSS_FILE, "/shared/plain.css", Some("plain.css")),
        ("a.css", CSS_FILE, "/shared/decoy.css", None),
        // No alias matches, so the project root applies.
        (
            "a.css",
            CSS_FILE,
            "/packages/styles/plain.css",
            Some("plain.css"),
        ),
        // A Vite alias to a package.
        ("A.vue", SASS, "@old/styles/partial", Some("_partial.scss")),
        ("a.scss", SASS_FILE, "old/partial", Some("_partial.scss")),
        ("a.scss", SASS_FILE, "old/missing", None),
        // A Vite alias to an installed package without the stylesheet.
        ("a.scss", SASS_FILE, "installed/missing", None),
        ("a.scss", SASS_FILE, "installed/missing.scss", None),
        // A dependency alias of a workspace package.
        ("a.scss", SASS_FILE, "styles/partial", Some("_partial.scss")),
        ("a.scss", SASS_FILE, "styles/exact.scss", Some("exact.scss")),
        ("a.scss", SASS_FILE, "styles", Some("_index.scss")),
        ("a.scss", SASS_FILE, "styles/script", None),
        ("a.scss", SASS_FILE, "styles/order", Some("order.sass")),
        ("A.vue", CSS, "styles/plain", Some("plain.css")),
        // A name that starts with an underscore is not always a partial.
        (
            "a.scss",
            SASS_FILE,
            "../packages/styles/_dir",
            Some("_dir/_index.scss"),
        ),
        // A stylesheet import never loads a script.
        ("a.css", CSS_FILE, "../packages/styles/script", None),
        // A relative path to a file with three syntaxes.
        (
            "a.scss",
            SASS_FILE,
            "../packages/styles/three",
            Some("three.scss"),
        ),
        (
            "a.css",
            CSS_FILE,
            "../packages/styles/three",
            Some("three.css"),
        ),
    ] {
        let name = format!("{importer}: {}", rule.replace("{}", specifier));
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let write = |path: &str, contents: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, contents).expect("file");
        };
        write(
            "package.json",
            r#"{"name":"app","main":"src/index.ts","workspaces":["packages/*"],"dependencies":{"styles":"workspace:@acme/styles@*","@acme/styles":"workspace:*","some-package":"1"},"devDependencies":{"vite":"5"}}"#,
        );
        write(
            "node_modules/some-package/package.json",
            r#"{"name":"some-package"}"#,
        );
        write(
            "tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@paths/*":["./packages/styles/*"]}}}"#,
        );
        write(
            "vite.config.ts",
            "export default { resolve: { alias: { '@dir': '/packages/styles', '/shared': '/packages/styles', '@old/styles': '@acme/styles', old: '@acme/styles', installed: 'some-package' } } };\n",
        );
        write("src/index.ts", &format!("import './{importer}';\n"));
        write(&format!("src/{importer}"), &rule.replace("{}", specifier));
        write("shared/plain.css", "\n");
        write("shared/decoy.css", "\n");
        write("packages/styles/package.json", r#"{"name":"@acme/styles"}"#);
        let files = [
            "_dir/_index.scss",
            "_index.scss",
            "_partial.scss",
            "exact.scss",
            "order.sass",
            "order/_index.scss",
            "plain.css",
            "plain.ts",
            "script.ts",
            "three.css",
            "three.scss",
            "three.ts",
        ];
        for file in files {
            write(&format!("packages/styles/{file}"), "\n");
        }

        let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");

        let used: Vec<&str> = files
            .into_iter()
            .filter(|file| {
                let path = root.join("packages/styles").join(file);
                !results
                    .unused_files
                    .iter()
                    .any(|issue| issue.file.path == path)
            })
            .collect();
        assert_eq!(used, Vec::from_iter(selected), "{name}");
        assert_eq!(
            results.unresolved_imports.is_empty(),
            selected.is_some(),
            "{name}"
        );
    }
}

/// A bare name in a stylesheet is a file next to it, and then a package. A name
/// that is neither stays a missing file.
#[test]
fn bare_names_in_a_stylesheet_are_files_and_then_packages() {
    let project = tempfile::tempdir().expect("project");
    let write = |path: &str, contents: &str| {
        let path = project.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, contents).expect("file");
    };
    write(
        "package.json",
        r##"{"name":"root","private":true,"main":"src/index.ts","imports":{"#map.css":"./src/map.css"},
            "dependencies":{"brand.css":"1","both.css":"1","brand.js":"1","kit":"1","path.css":"1",
            "broken.css":"1","installed":"1"}}"##,
    );
    write(
        "node_modules/broken.css/package.json",
        r#"{"name":"broken.css","style":"gone.css"}"#,
    );
    write(
        "node_modules/installed/package.json",
        r#"{"name":"installed"}"#,
    );
    write(
        "node_modules/installed/tailwind.js",
        "module.exports = {};\n",
    );
    write("node_modules/installed/theme.css", "\n");
    write("src/index.ts", "import './a.css';\n");
    write(
        "src/a.css",
        r##"@import "brand.css"; @import "both.css"; @import "gone.css"; @reference "#map.css";
            @config "config/admin.js"; @config "local.config.js"; @config "gone.config.js";
            @config "brand.js"; @config "kit/tailwind.js"; @config "installed/tailwind.js";
            @reference "installed/theme.css"; @import "./path.css"; @import "broken.css";"##,
    );
    for file in [
        "both.css",
        "map.css",
        "config/admin.js",
        "local.config.js",
        "installed/tailwind.js",
        "installed/theme.css",
        "stray.config.js",
    ] {
        write(&format!("src/{file}"), "\n");
    }

    let results = crate::run(&create_config(project.path().to_path_buf())).expect("analysis");

    let mut unused: Vec<_> = results
        .unused_files
        .iter()
        .filter_map(|issue| issue.file.path.file_name()?.to_str())
        .collect();
    unused.sort_unstable();
    // Tailwind 4 reads the two files of the installed package instead.
    assert_eq!(unused, ["stray.config.js", "tailwind.js", "theme.css"]);
    let mut unresolved: Vec<_> = results
        .unresolved_imports
        .iter()
        .map(|issue| issue.import.specifier.as_str())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        ["./broken.css", "./gone.css", "./path.css", "gone.config.js"]
    );
    let mut dependencies: Vec<_> = results
        .unused_dependencies
        .iter()
        .map(|issue| issue.dep.package_name.as_str())
        .collect();
    dependencies.sort_unstable();
    assert_eq!(dependencies, ["both.css", "broken.css", "path.css"]);
}

/// Sass passes an import with a `.css` path, a `url()` or a condition on to the CSS
/// step of the bundler. That step appends only `.css`, reads a file next to the
/// stylesheet before a package, and applies the bundler aliases.
#[test]
fn css_imports_of_a_stylesheet_select_the_file_that_the_build_loads() {
    let project = tempfile::tempdir().expect("project");
    let write = |path: &str, contents: &str| {
        let path = project.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, contents).expect("file");
    };
    write(
        "package.json",
        r#"{"name":"root","private":true,"main":"src/index.ts",
            "dependencies":{"kit.css":"1","aliased.css":"1"},"devDependencies":{"vite":"8"}}"#,
    );
    write(
        "vite.config.js",
        "export default { resolve: { alias: { 'aliased.css': '/src/alias-target.css' } } };\n",
    );
    write(
        "tsconfig.json",
        r#"{"compilerOptions":{"paths":{"mapped.css":["./src/path-target.css"]}}}"#,
    );
    for package in ["kit.css", "aliased.css"] {
        write(
            &format!("node_modules/{package}/package.json"),
            &format!(r#"{{"name":"{package}","style":"a.css"}}"#),
        );
        write(&format!("node_modules/{package}/a.css"), "\n");
    }
    write("src/index.ts", "import './a.css';\nimport './a.scss';\n");
    write(
        "src/a.css",
        r#"@import "plain"; @import "./sass-only"; @import "aliased.css"; @import "mapped.css";"#,
    );
    write(
        "src/a.scss",
        r#"@import "media" screen; @import url("./url"); @import "first", "second";
            @import "./kit.css"; @import"compact"; @import "//cdn.example/a.css";"#,
    );
    for file in [
        "plain.css",
        "plain.scss",
        "sass-only.scss",
        "alias-target.css",
        "path-target.css",
        "media.css",
        "media.scss",
        "url.css",
        "url.scss",
        "_first.scss",
        "_second.scss",
        "_compact.scss",
    ] {
        write(&format!("src/{file}"), "\n");
    }

    let results = crate::run(&create_config(project.path().to_path_buf())).expect("analysis");

    let mut unused: Vec<_> = results
        .unused_files
        .iter()
        .filter_map(|issue| issue.file.path.file_name()?.to_str())
        .collect();
    unused.sort_unstable();
    assert_eq!(
        unused,
        ["media.scss", "plain.scss", "sass-only.scss", "url.scss"]
    );
    let mut unresolved: Vec<_> = results
        .unresolved_imports
        .iter()
        .map(|issue| issue.import.specifier.as_str())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(unresolved, ["./kit.css", "./sass-only"]);
    let mut dependencies: Vec<_> = results
        .unused_dependencies
        .iter()
        .map(|issue| issue.dep.package_name.as_str())
        .collect();
    dependencies.sort_unstable();
    assert_eq!(dependencies, ["kit.css"]);
    assert!(results.unlisted_dependencies.is_empty());
}
