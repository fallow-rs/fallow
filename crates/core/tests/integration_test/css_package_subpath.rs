use super::common::create_config;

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
    let results = crate::run(&config).expect("analysis should succeed");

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
    let results = crate::run(&config).expect("analysis should succeed");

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
    let results = crate::run(&config).expect("analysis should succeed");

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

/// The unlisted dependencies of a project whose only import is `statement` in
/// `src/<importer>`. The packages `kit` and `nested` are installed.
fn unlisted_for_installed_stylesheet(
    importer: &str,
    statement: &str,
    manifest: &str,
) -> Vec<(String, u32)> {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    let write = |path: &str, contents: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, contents).expect("file");
    };
    write("package.json", manifest);
    write("src/index.ts", &format!("import './{importer}';\n"));
    write(&format!("src/{importer}"), &format!("\n{statement}\n"));
    write(
        "node_modules/kit/package.json",
        r#"{"name":"kit","style":"kit.css"}"#,
    );
    write("node_modules/kit/kit.css", "@import 'nested/nested.css';\n");
    write("node_modules/nested/package.json", r#"{"name":"nested"}"#);
    write("node_modules/nested/nested.css", "a { color: red }\n");

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    results
        .unlisted_dependencies
        .iter()
        .flat_map(|issue| {
            issue
                .dep
                .imported_from
                .iter()
                .map(|site| (issue.dep.package_name.clone(), site.line))
        })
        .collect()
}

/// Each import loads the stylesheet of an installed package, so the target is
/// a file and not a package name.
#[test]
fn stylesheet_of_an_installed_package_needs_a_declaration() {
    let undeclared = r#"{"name":"app","main":"src/index.ts"}"#;
    for (importer, statement) in [
        ("a.css", "@import 'kit';"),
        ("a.css", "@import 'kit/kit.css';"),
        ("a.scss", "@import 'kit/kit.css';"),
        ("a.ts", "import 'kit/kit.css';"),
        ("a.vue", "<style>@import 'kit/kit.css';</style>"),
    ] {
        assert_eq!(
            unlisted_for_installed_stylesheet(importer, statement, undeclared),
            [("kit".to_string(), 2)],
            "{importer}: {statement}"
        );
    }
}

#[test]
fn stylesheet_of_an_installed_package_that_a_manifest_lists_has_no_finding() {
    for manifest in [
        r#"{"name":"app","main":"src/index.ts","devDependencies":{"kit":"1"}}"#,
        r#"{"name":"kit","main":"src/index.ts"}"#,
    ] {
        assert_eq!(
            unlisted_for_installed_stylesheet("a.css", "@import 'kit/kit.css';", manifest),
            [],
            "{manifest}"
        );
    }
}

/// A package name can end in `.css`. A file next to the stylesheet wins, then a
/// declared package. A name that no manifest declares stays unresolved, also
/// when the package is installed.
#[test]
fn css_import_of_a_package_name_that_ends_in_css_credits_the_package() {
    for installed in [true, false] {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let write = |path: &str, contents: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, contents).expect("write file");
        };
        write(
            "package.json",
            r#"{ "name": "app", "private": true, "main": "src/index.ts",
                "workspaces": ["packages/*"],
                "dependencies": { "animate.css": "4.0.0", "normalize.css": "8.0.0",
                    "local.css": "1.0.0", "theme.css": "workspace:*" } }"#,
        );
        write(
            "packages/theme/package.json",
            r#"{ "name": "theme.css", "style": "./index.css", "exports": "./index.css" }"#,
        );
        write("packages/theme/index.css", ".theme {}\n");
        write(
            "src/index.ts",
            "import './a.css';\nimport App from './App.vue';\nconsole.log(App);\n",
        );
        write(
            "src/a.css",
            "@import \"normalize.css\";\n@import \"theme.css\";\n@import \"local.css\";\n\
             @import \"gone.css\";\n@import \"transitive.css\";\n",
        );
        write(
            "src/App.vue",
            "<template><p>x</p></template>\n<style>@import \"animate.css\";</style>\n",
        );
        write("src/local.css", ".local {}\n");
        if installed {
            for name in [
                "animate.css",
                "normalize.css",
                "local.css",
                "transitive.css",
            ] {
                write(
                    &format!("node_modules/{name}/package.json"),
                    &format!(r#"{{ "name": "{name}", "main": "main.css" }}"#),
                );
                write(&format!("node_modules/{name}/main.css"), "a {}\n");
            }
        }

        let results =
            crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

        let mut unresolved: Vec<&str> = results
            .unresolved_imports
            .iter()
            .map(|finding| finding.import.specifier.as_str())
            .collect();
        unresolved.sort_unstable();
        assert_eq!(
            unresolved,
            ["./gone.css", "./transitive.css"],
            "installed: {installed}"
        );
        let unused: Vec<&str> = results
            .unused_dependencies
            .iter()
            .map(|finding| finding.dep.package_name.as_str())
            .collect();
        assert_eq!(unused, ["local.css"], "installed: {installed}");
        assert!(results.unused_files.is_empty(), "installed: {installed}");
        assert!(results.unlisted_dependencies.is_empty());
    }
}
