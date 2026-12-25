use super::common::{create_config, fixture_path};

#[test]
fn html_entry_makes_referenced_script_reachable() {
    let root = fixture_path("html-entry");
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
        !unused_file_names.contains(&"entry.ts".to_string()),
        "entry.ts should be reachable via HTML <script src>, unused files: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"helper.ts".to_string()),
        "helper.ts should be transitively reachable via HTML entry, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_entry_makes_referenced_stylesheet_reachable() {
    let root = fixture_path("html-entry");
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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via HTML <link href>, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_entry_does_not_suppress_unused_exports() {
    let root = fixture_path("html-entry");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        unused_export_names.contains(&"unused"),
        "unused export should still be detected, got: {unused_export_names:?}"
    );
}

#[test]
fn html_files_not_reported_as_unused() {
    let root = fixture_path("html-entry");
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
        !unused_file_names.iter().any(|f| std::path::Path::new(f)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html"))),
        "HTML files should be excluded from unused-file detection, got: {unused_file_names:?}"
    );
}

#[test]
fn html_entry_no_unresolved_imports() {
    let root = fixture_path("html-entry");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let html_unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .filter(|u| u.import.path.to_string_lossy().ends_with(".html"))
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        html_unresolved.is_empty(),
        "HTML asset references should resolve, got unresolved: {html_unresolved:?}"
    );
}

#[test]
fn html_root_relative_script_is_reachable() {
    let root = fixture_path("html-root-relative");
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
        !unused_file_names.contains(&"entry.ts".to_string()),
        "entry.ts should be reachable via root-relative HTML script src, unused files: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"helper.ts".to_string()),
        "helper.ts should be transitively reachable, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_root_relative_stylesheet_is_reachable() {
    let root = fixture_path("html-root-relative");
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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via root-relative HTML link href, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_root_relative_no_unresolved_imports() {
    let root = fixture_path("html-root-relative");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let html_unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .filter(|u| u.import.path.to_string_lossy().ends_with(".html"))
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        html_unresolved.is_empty(),
        "root-relative HTML asset references should resolve, got unresolved: {html_unresolved:?}"
    );
}

#[test]
fn html_workspace_root_relative_script_is_reachable() {
    let root = fixture_path("html-workspace-root-relative");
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
        !unused_file_names.contains(&"main.ts".to_string()),
        "main.ts should be reachable via workspace root-relative HTML script src, unused files: {unused_file_names:?}"
    );

    assert!(
        !unused_file_names.contains(&"utils.ts".to_string()),
        "utils.ts should be transitively reachable, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_workspace_root_relative_stylesheet_is_reachable() {
    let root = fixture_path("html-workspace-root-relative");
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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via workspace root-relative HTML link href, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_workspace_root_relative_no_unresolved_imports() {
    let root = fixture_path("html-workspace-root-relative");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let html_unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .filter(|u| u.import.path.to_string_lossy().ends_with(".html"))
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        html_unresolved.is_empty(),
        "workspace root-relative HTML asset references should resolve, got unresolved: {html_unresolved:?}"
    );
}

#[test]
fn html_public_root_relative_assets_are_reachable() {
    let root = fixture_path("issue-915-public-root-html-assets");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    for expected in [
        "public/js/key.pressed.js",
        "public/style/animations.css",
        "public/style/index.css",
        "public/style/screens.css",
    ] {
        assert!(
            !unused_paths.iter().any(|path| path.ends_with(expected)),
            "{expected} should be reachable via root-relative HTML asset reference, unused files: {unused_paths:?}"
        );
    }

    let html_unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .filter(|finding| {
            finding
                .import
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("index.html")
        })
        .map(|finding| finding.import.specifier.as_str())
        .collect();

    for resolved in [
        "/js/key.pressed.js",
        "/style/animations.css",
        "/style/index.css",
        "/style/screens.css",
    ] {
        assert!(
            !html_unresolved.contains(&resolved),
            "{resolved} should resolve from public, got unresolved: {html_unresolved:?}"
        );
    }

    assert!(
        html_unresolved.contains(&"/missing.js"),
        "missing public assets should still report unresolved, got: {html_unresolved:?}"
    );
}

#[test]
fn html_inline_script_body_creates_no_asset_refs() {
    let root = fixture_path("html-inline-script-body");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let html_unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(
        html_unresolved.is_empty(),
        "markup inside an inline script body is not an asset reference, got unresolved: {html_unresolved:?}"
    );

    let unused_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        !unused_paths
            .iter()
            .any(|path| path.ends_with("assets/base.css")),
        "base.css should stay reachable via the real <link href>, unused files: {unused_paths:?}"
    );
    assert!(
        unused_paths
            .iter()
            .any(|path| path.ends_with("templates/widget.js")),
        "a string inside an inline script body must not make widget.js reachable, unused files: {unused_paths:?}"
    );
}

#[test]
fn root_absolute_stylesheet_link_is_a_runtime_url() {
    let root = fixture_path("html-runtime-stylesheet-url");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        [
            "./missing.css",
            "./sfc-missing.css",
            "./template-missing.css",
            "/inline-only.css",
            "/missing-entry.js",
            "/preload.js",
            "/shared.css",
        ],
        "a root-absolute stylesheet link that no file holds is served at \
         runtime, also from a template in an SFC script block or an inline \
         script; relative links, module scripts, modulepreload links and \
         inline imports must still resolve"
    );

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        !unused_files
            .iter()
            .any(|path| path.ends_with("public/served.css")),
        "a root-absolute stylesheet link that resolves keeps its edge: {unused_files:?}"
    );
}

#[test]
fn html_subpackage_public_root_relative_assets_are_reachable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("apps/web/public")).unwrap();
    std::fs::create_dir_all(root.join("apps/web/pages")).unwrap();
    std::fs::create_dir_all(root.join("apps/web/src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"private": true, "workspaces": ["apps/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/package.json"),
        r#"{"name": "web", "main": "index.html", "devDependencies": {"vite": "^6.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/index.html"),
        concat!(
            "<!doctype html>\n<html><head>\n",
            "  <script src=\"/theme-init.js\"></script>\n",
            "  <script src=\"/theme-init.js?v=1\"></script>\n",
            "  <link rel=\"stylesheet\" href=\"/reset.css\">\n",
            "  <script src=\"/missing.js\"></script>\n",
            "</head><body>\n",
            "  <script type=\"module\" src=\"/src/main.ts\"></script>\n",
            "</body></html>\n",
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/pages/about.html"),
        concat!(
            "<!doctype html><html><head>\n",
            "  <script src=\"/theme-init.js?v=2\"></script>\n",
            "  <script src=\"/about-missing.js\"></script>\n",
            "</head></html>\n",
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/public/theme-init.js"),
        "console.log('init');\n",
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/public/reset.css"),
        "body { margin: 0; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/public/orphan.css"),
        "body { color: red; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/public/orphan.js"),
        "export const dead = 1;\n",
    )
    .unwrap();
    std::fs::write(root.join("apps/web/src/main.ts"), "console.log('app');\n").unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| f.file.path.to_string_lossy().replace('\\', "/"))
        .collect();
    for expected in ["apps/web/public/theme-init.js", "apps/web/public/reset.css"] {
        assert!(
            !unused_paths.iter().any(|path| path.ends_with(expected)),
            "{expected} must be reachable from subpackage HTML, unused files: {unused_paths:?}"
        );
    }
    for orphan in ["apps/web/public/orphan.js", "apps/web/public/orphan.css"] {
        assert!(
            unused_paths.iter().any(|path| path.ends_with(orphan)),
            "unreferenced subpackage public asset {orphan} must remain unused, unused files: {unused_paths:?}"
        );
    }

    let html_unresolved: Vec<(String, &str)> = results
        .unresolved_imports
        .iter()
        .filter(|u| u.import.path.to_string_lossy().ends_with(".html"))
        .map(|u| {
            (
                u.import.path.to_string_lossy().replace('\\', "/"),
                u.import.specifier.as_str(),
            )
        })
        .collect();
    for resolved in [
        "/theme-init.js",
        "/theme-init.js?v=1",
        "/theme-init.js?v=2",
        "/reset.css",
    ] {
        assert!(
            !html_unresolved.iter().any(|(_, spec)| *spec == resolved),
            "{resolved} must resolve against apps/web/public/, got unresolved: {html_unresolved:?}"
        );
    }
    assert!(
        html_unresolved
            .iter()
            .any(|(path, spec)| path.ends_with("apps/web/index.html") && *spec == "/missing.js"),
        "missing subpackage public script must stay unresolved, got: {html_unresolved:?}"
    );
    assert!(
        html_unresolved.iter().any(|(path, spec)| {
            path.ends_with("apps/web/pages/about.html") && *spec == "/about-missing.js"
        }),
        "nested HTML must be analyzed and report its missing script, got: {html_unresolved:?}"
    );
}

/// A browser resolves the string URL of `new Worker("worker.js")` against the
/// URL of the document, not the URL of the script. The worker of a page
/// script, of a module that a page script imports, of an inline script and a
/// root-absolute shared worker stay credited. The file with the same name
/// next to the script stays unused, and a missing worker is not an
/// `unresolved-import`. See issue #6321.
#[test]
fn html_page_credits_worker_string_url_against_document() {
    let root = fixture_path("html-worker-string-url");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused: Vec<String> = results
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
    unused.sort();
    assert_eq!(unused, vec!["js/worker.js", "unused.js"]);

    let unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.as_str())
        .collect();
    assert!(unresolved.is_empty(), "unresolved imports: {unresolved:?}");
}

fn relative_unused_files(
    root: &std::path::Path,
    results: &fallow_types::results::AnalysisResults,
) -> Vec<String> {
    let mut unused: Vec<String> = results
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
    unused.sort();
    unused
}

/// A nested HTML page credits the scripts, stylesheets, and inline module
/// imports that it loads, while an unreferenced sibling remains unused.
/// Regression test for issue #6645.
#[test]
fn nested_html_page_credits_referenced_scripts_and_stylesheets() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tools/view")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "repro", "private": true, "type": "module" }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.js"), "export const a = 1;\n").unwrap();
    std::fs::write(
        root.join("tools/view/index.html"),
        concat!(
            "<!doctype html><html><head>",
            "<link rel=\"stylesheet\" href=\"./style.css\">",
            "</head><body>",
            "<script type=\"module\" src=\"./app.js\"></script>",
            "<script src=\"./classic.js\"></script>",
            "<script type=\"module\">import './inline-dep.js';</script>",
            "</body></html>\n",
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("tools/view/about.html"),
        "<!doctype html><html><body><script type=\"module\" src=\"./about.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(root.join("tools/view/app.js"), "console.log('app');\n").unwrap();
    std::fs::write(
        root.join("tools/view/classic.js"),
        "console.log('classic');\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tools/view/inline-dep.js"),
        "console.log('inline');\n",
    )
    .unwrap();
    std::fs::write(root.join("tools/view/about.js"), "console.log('about');\n").unwrap();
    std::fs::write(root.join("tools/view/style.css"), "body { margin: 0; }\n").unwrap();
    std::fs::write(
        root.join("tools/view/orphan.js"),
        "export const dead = 1;\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        relative_unused_files(root, &results),
        vec!["tools/view/orphan.js"]
    );
}

/// A nested HTML page credits its script even when `package.json` owns the
/// package entry points via `main`, while a stale root `index.html` stays
/// unseeded (issue #6503 and issue #6645).
#[test]
fn nested_html_page_works_with_package_main_without_seeding_stale_root_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tools/view")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "lib", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.js"), "export const a = 1;\n").unwrap();
    std::fs::write(
        root.join("index.html"),
        "<!doctype html><html><body><script type=\"module\" src=\"./src/stale.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(root.join("src/stale.js"), "console.log('stale');\n").unwrap();
    std::fs::write(
        root.join("tools/view/index.html"),
        "<!doctype html><html><body><script type=\"module\" src=\"./app.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(root.join("tools/view/app.js"), "console.log('app');\n").unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(relative_unused_files(root, &results), vec!["src/stale.js"]);
}

/// HTML pages in build output, fixture, test, or ignored directories stay
/// unseeded so they do not hide unused source files.
#[test]
fn ignored_build_and_fixture_html_pages_stay_unseeded() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    for sub in [
        "src",
        "dist",
        "fixtures/demo",
        "tests/pages",
        "ignored-pages",
    ] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }

    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "repro", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{ "ignorePatterns": ["ignored-pages/**"] }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.js"), "export const a = 1;\n").unwrap();
    std::fs::write(
        root.join("dist/index.html"),
        "<script type=\"module\" src=\"../src/only-in-dist.js\"></script>\n",
    )
    .unwrap();
    std::fs::write(
        root.join("fixtures/demo/package.json"),
        r#"{ "name": "demo-fixture", "private": true }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("fixtures/demo/index.html"),
        "<script type=\"module\" src=\"../../src/only-in-fixture.js\"></script>\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tests/pages/demo.html"),
        "<script type=\"module\" src=\"../../src/only-in-test.js\"></script>\n",
    )
    .unwrap();
    std::fs::write(
        root.join("ignored-pages/index.html"),
        "<script type=\"module\" src=\"../src/only-in-ignored.js\"></script>\n",
    )
    .unwrap();

    for name in [
        "src/only-in-dist.js",
        "src/only-in-fixture.js",
        "src/only-in-test.js",
        "src/only-in-ignored.js",
    ] {
        std::fs::write(root.join(name), "console.log('unused');\n").unwrap();
    }

    let config = fallow_config::FallowConfig::load(&root.join(".fallowrc.json"))
        .expect("load config")
        .resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        relative_unused_files(root, &results),
        vec![
            "src/only-in-dist.js",
            "src/only-in-fixture.js",
            "src/only-in-ignored.js",
            "src/only-in-test.js",
        ]
    );
}

/// A nested HTML page marked as `supportEntry` stays excluded in production
/// mode unless an explicit runtime `entry` also seeds it.
#[test]
fn support_entry_html_stays_excluded_in_production_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tools/view")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "repro", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.js"), "export const a = 1;\n").unwrap();
    std::fs::write(
        root.join("tools/view/index.html"),
        "<!doctype html><html><body><script type=\"module\" src=\"./app.js\"></script></body></html>\n",
    )
    .unwrap();
    std::fs::write(root.join("tools/view/app.js"), "console.log('app');\n").unwrap();

    let support_only = fallow_config::FallowConfig {
        support_entry: vec!["tools/view/index.html".to_owned()],
        ..Default::default()
    };
    let mut prod_config = support_only.clone().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    prod_config.runtime = prod_config
        .runtime
        .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, true);
    let prod_results = crate::run(&prod_config).expect("production analysis should succeed");
    assert_eq!(
        relative_unused_files(root, &prod_results),
        vec!["tools/view/app.js"],
        "supportEntry HTML must stay excluded in --production mode"
    );

    let default_config = support_only.resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let default_results = crate::run(&default_config).expect("default analysis should succeed");
    assert!(
        relative_unused_files(root, &default_results).is_empty(),
        "supportEntry HTML credits its script in default mode"
    );

    let mut with_runtime_override = fallow_config::FallowConfig {
        entry: vec!["tools/view/index.html".to_owned()],
        support_entry: vec!["tools/view/index.html".to_owned()],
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
    with_runtime_override.runtime = with_runtime_override
        .runtime
        .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, true);
    let override_results =
        crate::run(&with_runtime_override).expect("override analysis should succeed");
    assert!(
        relative_unused_files(root, &override_results).is_empty(),
        "explicit runtime entry overrides supportEntry in --production mode"
    );
}

/// A deeply nested non-workspace package whose own `package.json` declares
/// entry fields keeps its stale `index.html` unseeded, while a nested
/// tool-only `package.json` with no entry fields still seeds its `index.html`.
#[test]
fn deep_nested_package_with_main_keeps_stale_index_html_unseeded() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    for sub in ["src", "tools/legacy/lib/src", "tools/static/view"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }

    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "root", "private": true, "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.js"), "export const a = 1;\n").unwrap();

    std::fs::write(
        root.join("tools/legacy/lib/package.json"),
        r#"{ "name": "legacy-lib", "private": true, "main": "src/index.js" }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tools/legacy/lib/src/index.js"),
        "export const legacy = 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tools/legacy/lib/index.html"),
        "<script type=\"module\" src=\"./dead.js\"></script>\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tools/legacy/lib/dead.js"),
        "console.log('dead');\n",
    )
    .unwrap();

    std::fs::write(
        root.join("tools/static/view/package.json"),
        r#"{ "name": "static-view", "private": true, "scripts": { "dev": "vite" } }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tools/static/view/index.html"),
        "<script type=\"module\" src=\"./app.js\"></script>\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tools/static/view/app.js"),
        "console.log('app');\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let unused = relative_unused_files(root, &results);

    assert!(
        unused.contains(&"tools/legacy/lib/dead.js".to_owned()),
        "stale index.html next to a package.json with main must stay unseeded, got: {unused:?}"
    );
    assert!(
        !unused.contains(&"tools/static/view/app.js".to_owned()),
        "nested static tool with a tool-only package.json must credit its script, got: {unused:?}"
    );
}

/// Fallow does not index a `.tsrx` file, but the dev server serves it. A
/// directory, a missing file and a path above the page do not resolve.
#[test]
fn html_root_relative_script_resolves_to_an_existing_file_outside_the_index() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let page = "<script type=\"module\" src=\"/src/main.tsrx\"></script>\n\
                <script type=\"module\" src=\"/src/main.tsrx?v=1\"></script>\n\
                <script type=\"module\" src=\"/src/gone.tsrx\"></script>\n\
                <script type=\"module\" src=\"/src\"></script>\n";
    for (path, contents) in [
        (
            "package.json",
            r#"{ "name": "root", "private": true, "scripts": { "dev": "vite" },
                "workspaces": ["apps/*"], "devDependencies": { "vite": "8.0.0" } }"#,
        ),
        ("index.html", page),
        ("src/main.tsrx", ""),
        (
            "apps/web/package.json",
            r#"{ "name": "web", "private": true, "scripts": { "dev": "vite" } }"#,
        ),
        (
            "apps/web/index.html",
            "<script type=\"module\" src=\"/app.tsrx\"></script>\n\
             <script type=\"module\" src=\"/../other.tsrx\"></script>\n",
        ),
        ("apps/web/app.tsrx", ""),
        ("apps/other.tsrx", ""),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    let mut unresolved: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.specifier.as_str())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(unresolved, ["/../other.tsrx", "/src", "/src/gone.tsrx"]);
}
