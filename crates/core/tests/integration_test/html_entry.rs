use super::common::{create_config, fixture_path};

#[test]
fn html_entry_makes_referenced_script_reachable() {
    let root = fixture_path("html-entry");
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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via HTML <link href>, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_entry_does_not_suppress_unused_exports() {
    let root = fixture_path("html-entry");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via root-relative HTML link href, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_root_relative_no_unresolved_imports() {
    let root = fixture_path("html-root-relative");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
        !unused_file_names.contains(&"global.css".to_string()),
        "global.css should be reachable via workspace root-relative HTML link href, unused files: {unused_file_names:?}"
    );
}

#[test]
fn html_workspace_root_relative_no_unresolved_imports() {
    let root = fixture_path("html-workspace-root-relative");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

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
