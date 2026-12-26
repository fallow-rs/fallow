//! A workspace app without `"private": true` whose manifest offers nothing
//! to an external consumer stays in the repository and may use dependencies
//! declared in ancestor manifests.

use std::fs;
use std::path::{Path, PathBuf};

use super::common::create_config;

fn write_file(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, contents).expect("write fixture file");
}

#[test]
fn an_app_without_private_uses_the_packages_of_its_ancestors() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");

    write_file(
        &root,
        "package.json",
        r#"{
            "name": "mono",
            "private": true,
            "workspaces": ["apps/*", "apps/tool/packages/*", "libraries/*"],
            "dependencies": {
                "root-lib": "1.0.0"
            }
        }"#,
    );

    write_file(
        &root,
        "apps/api/package.json",
        r#"{
            "name": "api",
            "version": "1.0.0",
            "scripts": {
                "start": "node src/main.js"
            }
        }"#,
    );
    write_file(
        &root,
        "apps/api/src/main.js",
        "import { value } from 'root-lib';\nconsole.log(value);\n",
    );

    write_file(
        &root,
        "apps/tool/package.json",
        r#"{
            "name": "tool",
            "private": true,
            "main": "src/index.js",
            "dependencies": {
                "build-kit": "1.0.0"
            }
        }"#,
    );
    write_file(&root, "apps/tool/src/index.js", "export const tool = 1;\n");

    write_file(
        &root,
        "apps/tool/packages/cli/package.json",
        r#"{
            "name": "cli",
            "version": "1.0.0",
            "scripts": {
                "start": "node src/main.js"
            }
        }"#,
    );
    write_file(
        &root,
        "apps/tool/packages/cli/src/main.js",
        "import { run } from 'build-kit';\nrun();\n",
    );

    write_file(
        &root,
        "libraries/pub/package.json",
        r#"{
            "name": "pub",
            "version": "1.0.0",
            "main": "src/index.js"
        }"#,
    );
    write_file(
        &root,
        "libraries/pub/src/index.js",
        "import { value } from 'root-lib';\nexport const pub = value;\n",
    );

    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis succeeds");

    let mut unlisted_sites: Vec<PathBuf> = results
        .unlisted_dependencies
        .iter()
        .flat_map(|dep| dep.dep.imported_from.iter().map(|site| site.path.clone()))
        .collect();
    unlisted_sites.sort();

    assert_eq!(
        unlisted_sites,
        vec![root.join("libraries/pub/src/index.js")],
        "only the publishable library must declare its own packages: {:?}",
        results.unlisted_dependencies
    );
    assert!(
        results.unused_dependencies.is_empty(),
        "cli must credit tool's build-kit declaration: {:?}",
        results.unused_dependencies
    );
}
