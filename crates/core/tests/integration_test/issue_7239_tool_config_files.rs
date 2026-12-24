use std::path::Path;

use super::common::create_config;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, contents) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
}

fn unused_files(results: &fallow_types::results::AnalysisResults, root: &Path) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            let path = file.file.path.strip_prefix(root).expect("inside the root");
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

/// Oxlint reads the config nearest to each file. A root config on its own,
/// without a package script, proves that the project uses the tool. A script can
/// name a Markdownlint config in a folder that has no source file.
#[test]
fn lint_configs_count_in_each_directory_and_credit_the_tool() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        &[
            (
                "package.json",
                r#"{ "name": "lint", "private": true, "main": "src/index.js",
                    "scripts": {
                        "lint": "markdownlint-cli2 --config config/.markdownlint-cli2.jsonc a.md"
                    },
                    "devDependencies": {
                        "markdownlint-cli2": "1.0.0", "oxlint": "1.0.0",
                        "formatter": "1.0.0", "unused-formatter": "1.0.0"
                    } }"#,
            ),
            ("src/index.js", "console.log(1);"),
            (".oxlintrc.json", "{}"),
            (".markdownlint-cli2.jsonc", "{}"),
            (
                "config/.markdownlint-cli2.jsonc",
                r#"{ "outputFormatters": [["formatter"]] }"#,
            ),
            (
                "src/.markdownlint-cli2.jsonc",
                r#"{ "outputFormatters": [["unused-formatter"]] }"#,
            ),
            ("tools/oxlint.config.ts", "export default {};"),
            ("tools/oxlint.old.config.ts", "export default {};"),
        ],
    );
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    assert_eq!(unused_files(&results, root), ["tools/oxlint.old.config.ts"]);
    let unused: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert_eq!(unused, ["unused-formatter"]);
}

/// `vitepress build site` loads the config and the theme of any directory. A
/// Markdown page can use a theme component that no source file imports.
#[test]
fn a_vitepress_site_in_any_directory_loads_its_config_and_theme() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        &[
            (
                "package.json",
                r#"{ "name": "site", "private": true, "main": "src/index.js",
                    "devDependencies": { "vitepress": "1.0.0" } }"#,
            ),
            ("src/index.js", "console.log(1);"),
            (
                "site/.vitepress/config.ts",
                "import { nav } from './nav';\nexport default { nav };",
            ),
            ("site/.vitepress/nav.ts", "export const nav = [];"),
            ("site/.vitepress/theme/index.ts", "export default {};"),
            (
                "site/.vitepress/theme/Card.vue",
                "<template><i /></template>",
            ),
            ("site/.vitepress/unused.ts", "export const unused = 1;"),
        ],
    );
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    assert_eq!(unused_files(&results, root), ["site/.vitepress/unused.ts"]);
    assert!(results.unused_exports.is_empty());
}

/// `mixinsDir` loads the files directly in the folder. `mixinsFiles` loads the
/// files that its globs match, without the files of a `!` glob.
#[test]
fn postcss_mixins_options_load_only_the_files_that_they_match() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        &[
            (
                "package.json",
                r#"{ "name": "mix", "private": true, "main": "src/index.js",
                    "devDependencies": { "postcss": "1.0.0", "postcss-mixins": "1.0.0" } }"#,
            ),
            ("src/index.js", "console.log(1);"),
            (
                "postcss.config.js",
                "module.exports = { plugins: [require('postcss-mixins')({\n\
                 mixinsDir: './dir',\n\
                 mixinsFiles: ['./files/*.css', '!./*/skipped.css', './exact/a.css'],\n\
                 })] };",
            ),
            ("dir/a.js", "module.exports = {};"),
            ("dir/skipped.css", ".a {}"),
            ("dir/deep/unused.js", "module.exports = {};"),
            ("files/a.css", ".a {}"),
            ("files/skipped.css", ".a {}"),
            ("files/deep/unused.css", ".a {}"),
            ("exact/a.css", ".a {}"),
            ("exact/a.css.unused.css", ".a {}"),
        ],
    );
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    assert_eq!(
        unused_files(&results, root),
        [
            "dir/deep/unused.js",
            "dir/skipped.css",
            "exact/a.css.unused.css",
            "files/deep/unused.css",
            "files/skipped.css",
        ]
    );
}
