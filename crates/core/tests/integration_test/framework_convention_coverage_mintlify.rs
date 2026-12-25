use super::common::{create_config, fixture_path};
use super::framework_convention_coverage_common::collect_unused_files;

#[test]
fn mintlify_docs_root_is_credited_and_cli_dependency_is_tooling() {
    let root = fixture_path("mintlify-docs-project");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files = collect_unused_files(&root, &results);

    for docs_page in [
        "apps/docs/introduction.mdx",
        "apps/docs/guides/quickstart.mdx",
        "apps/docs/custom.css",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == docs_page),
            "{docs_page} should be credited as Mintlify docs content, unused files: {unused_files:?}"
        );
    }

    let mut unused_dependencies: Vec<String> = Vec::new();
    unused_dependencies.extend(
        results
            .unused_dependencies
            .iter()
            .map(|finding| finding.dep.package_name.clone()),
    );
    unused_dependencies.extend(
        results
            .unused_dev_dependencies
            .iter()
            .map(|finding| finding.dep.package_name.clone()),
    );
    unused_dependencies.extend(
        results
            .unused_optional_dependencies
            .iter()
            .map(|finding| finding.dep.package_name.clone()),
    );
    assert!(
        !unused_dependencies.iter().any(|name| name == "mint"),
        "mint CLI should be credited as Mintlify tooling, unused deps: {unused_dependencies:?}"
    );

    for orphan in ["apps/web/src/orphan.mdx", "apps/web/src/orphan.css"] {
        assert!(
            unused_files.iter().any(|path| path == orphan),
            "{orphan} outside the docs root must stay governed by normal analysis, unused files: {unused_files:?}"
        );
    }
}

#[test]
fn mintlify_docs_root_keeps_css_module_classes_checked() {
    let root = fixture_path("mintlify-docs-project");
    let results = crate::run(&create_config(root)).expect("analysis should succeed");
    let unused_exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|finding| {
            (
                finding.export.path.to_string_lossy().replace('\\', "/"),
                finding.export.export_name.clone(),
            )
        })
        .collect();

    assert!(
        unused_exports.iter().any(|(path, name)| {
            path.ends_with("apps/docs/snippets/badge.module.css") && name == "unusedBadge"
        }),
        "a CSS Module under the docs root is not a global stylesheet, so its unread class must stay reported: {unused_exports:?}"
    );
}

#[test]
fn mintlify_scripts_of_a_workspace_package_stay_checked() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    for folder in ["apps/docs/scripts", "site/examples/basic"] {
        std::fs::create_dir_all(root.join(folder)).expect("create folder");
    }
    let docs_json = r#"{"$schema":"https://mintlify.com/docs.json","navigation":[]}"#;
    for (path, text) in [
        (
            "package.json",
            r#"{"name":"repo","private":true,"workspaces":["apps/*","site/examples/*"]}"#,
        ),
        (
            "apps/docs/package.json",
            r#"{"name":"docs","private":true,"main":"index.js"}"#,
        ),
        ("apps/docs/index.js", "export const ok = 1;\n"),
        ("apps/docs/docs.json", docs_json),
        ("apps/docs/scripts/old.js", "console.log(1);\n"),
        ("site/docs.json", docs_json),
        ("site/custom.js", "console.log(1);\n"),
        (
            "site/examples/basic/package.json",
            r#"{"name":"basic","private":true,"main":"index.js"}"#,
        ),
        ("site/examples/basic/index.js", "export const ok = 1;\n"),
        ("site/examples/basic/dead.js", "console.log(1);\n"),
    ] {
        std::fs::write(root.join(path), text).expect("write fixture");
    }

    let results = crate::run(&create_config(root.clone())).expect("analysis should succeed");
    let mut unused_files = collect_unused_files(&root, &results);
    unused_files.sort();
    assert_eq!(
        unused_files,
        vec![
            "apps/docs/scripts/old.js".to_string(),
            "site/examples/basic/dead.js".to_string(),
        ]
    );
}
