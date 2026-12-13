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

#[test]
fn eleventy_template_includes_credit_files_and_packages() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{
            "name": "eleventy-includes-fixture",
            "private": true,
            "type": "module",
            "devDependencies": {
                "@11ty/eleventy": "3.1.8",
                "prismjs": "1.30.0",
                "@scope/anchors": "1.0.0",
                "@scope/content": "1.0.0",
                "commented-out": "1.0.0"
            }
        }"#,
    );
    write(
        root,
        "eleventy.config.js",
        "export default function () {}\n\
         export const config = { dir: { input: 'content', includes: '../_includes' } };\n",
    );
    write(
        root,
        "content/index.njk",
        "{% include 'node_modules/@scope/content/a.css' %}\n",
    );
    write(
        root,
        "_includes/layouts/base.njk",
        "<style>{% include \"css/index.css\" %}</style>\n\
         {# <style>{% include \"node_modules/commented-out/a.css\" %}</style> #}\n\
         <script type=\"module\">{%- include \"node_modules/@scope/anchors/a.js\" -%}</script>\n\
         {% include \"partials/inline.js\" %}\n\
         {% raw %}{% include \"css/raw-example.css\" %}{% endraw %}\n\
         {% include \"css/\" + name %}\n",
    );
    write(
        root,
        "_includes/layouts/post.liquid",
        "<style>{% include 'node_modules/prismjs/themes/prism.css' %}</style>\n",
    );
    write(root, "css/index.css", "@import './nested.css';\n");
    write(root, "css/nested.css", "a { color: red; }\n");
    write(root, "css/raw-example.css", "a { color: blue; }\n");
    write(root, "css/orphan.css", "a { color: green; }\n");
    write(
        root,
        "_includes/partials/inline.js",
        "document.title = 'x';\n",
    );

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_files = unused_file_paths(root, &results);
    for used in [
        "css/index.css",
        "css/nested.css",
        "_includes/partials/inline.js",
    ] {
        assert!(
            !unused_files.iter().any(|path| path == used),
            "a template includes {used}. unused_files={unused_files:?}"
        );
    }
    for unused in ["css/orphan.css", "css/raw-example.css"] {
        assert!(
            unused_files.iter().any(|path| path == unused),
            "no template includes {unused}. unused_files={unused_files:?}"
        );
    }

    let unused_dev_deps: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    for dep in ["prismjs", "@scope/anchors", "@scope/content"] {
        assert!(
            !unused_dev_deps.contains(&dep),
            "a template includes a file of {dep}. unused_dev_deps={unused_dev_deps:?}"
        );
    }
    assert!(
        unused_dev_deps.contains(&"commented-out"),
        "an include in a template comment credits nothing. unused_dev_deps={unused_dev_deps:?}"
    );
}

#[test]
fn eleventy_template_includes_without_a_config_file_use_the_default_dirs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "eleventy-no-config", "private": true, "scripts": { "build": "eleventy" },
            "devDependencies": { "@11ty/eleventy": "3.1.8" } }"#,
    );
    write(
        root,
        "index.njk",
        "<style>{% include \"paint.css\" %}</style>\n",
    );
    write(root, "_includes/paint.css", "a { color: red; }\n");
    write(root, "orphan.css", "a { color: blue; }\n");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);
    assert!(
        !unused_files
            .iter()
            .any(|path| path == "_includes/paint.css"),
        "index.njk includes _includes/paint.css. unused_files={unused_files:?}"
    );
    assert!(
        unused_files.iter().any(|path| path == "orphan.css"),
        "no template includes orphan.css. unused_files={unused_files:?}"
    );
}

#[test]
fn eleventy_includes_dir_outside_the_project_keeps_the_data_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "eleventy-external-includes", "private": true, "type": "module",
            "devDependencies": { "@11ty/eleventy": "3.1.8" } }"#,
    );
    write(
        root,
        "eleventy.config.js",
        "export const config = { dir: { input: 'src', data: 'meta', includes: '../../common' } };\n",
    );
    write(root, "src/meta/site.js", "export default { title: 'x' };\n");

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused_files = unused_file_paths(root, &results);
    assert!(
        !unused_files.iter().any(|path| path == "src/meta/site.js"),
        "Eleventy loads the data file src/meta/site.js. unused_files={unused_files:?}"
    );
}
