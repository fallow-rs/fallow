//! Integration tests for the Eleventy plugin.

use std::path::Path;

use super::common::create_config;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
    std::fs::write(path, content).expect("write file");
}

fn unused_file_paths(root: &Path, results: &fallow_types::results::AnalysisResults) -> Vec<String> {
    results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn eleventy_config_data_files_and_templates_stay_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "eleventy-fixture",
            "private": true,
            "type": "module",
            "scripts": { "build": "eleventy" },
            "devDependencies": { "@11ty/eleventy": "3.1.8", "prismjs": "1.30.0" }
        }"#,
    );
    write(
        root,
        "eleventy.config.js",
        "import filters from './_config/filters.js';\n\
         export default function (eleventyConfig) {\n\
           eleventyConfig.addPlugin(filters);\n\
           eleventyConfig.addPassthroughCopy('./content/feed/feed-style.js');\n\
           eleventyConfig.addPassthroughCopy('node_modules/prismjs/themes/');\n\
         }\n\
         export const config = { dir: { input: 'content', data: '../site-data' } };\n",
    );
    write(
        root,
        "_config/filters.js",
        "export default function () {}\n",
    );
    write(root, "site-data/metadata.js", "export const title = 'x';\n");
    write(
        root,
        "content/blog/blog.11tydata.js",
        "export default { tags: ['posts'] };\n",
    );
    write(
        root,
        "content/feed/feed.11ty.js",
        "export default function () { return ''; }\n",
    );
    write(
        root,
        "content/feed/feed-style.js",
        "document.title = 'feed';\n",
    );
    write(root, "content/orphan.js", "export const orphan = 1;\n");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files = unused_file_paths(root, &results);
    for used in [
        "eleventy.config.js",
        "_config/filters.js",
        "site-data/metadata.js",
        "content/blog/blog.11tydata.js",
        "content/feed/feed.11ty.js",
        "content/feed/feed-style.js",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "Eleventy loads {used}. unused_files={unused_files:?}"
        );
    }
    assert!(
        unused_files.iter().any(|path| path == "content/orphan.js"),
        "a module that Eleventy does not load stays reportable. unused_files={unused_files:?}"
    );

    let unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.clone())
        .collect();
    assert!(
        unused_exports.is_empty(),
        "Eleventy reads each export of a data file. unused_exports={unused_exports:?}"
    );

    let unused_dev_deps: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    for dep in ["@11ty/eleventy", "prismjs"] {
        assert!(
            !unused_dev_deps.contains(&dep),
            "{dep} should be credited by the Eleventy plugin. unused_dev_deps={unused_dev_deps:?}"
        );
    }
}
