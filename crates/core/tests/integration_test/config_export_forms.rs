//! A tool config exports its object in many equivalent forms. Each form must
//! credit the same files and packages, and nothing else.

use std::path::Path;

use super::common::create_config;

struct Tool {
    file: &'static str,
    /// The config object, which names `src/used.js` or the package `used-dep`.
    config: &'static str,
    dev_dependencies: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool {
        file: "webpack.config.js",
        config: "{ entry: './src/used.js', module: { rules: [{ test: /x/, loader: 'used-dep' }] } }",
        dev_dependencies: r#""webpack": "5.98.0""#,
    },
    Tool {
        file: "vite.config.js",
        config: "{ build: { rollupOptions: { input: './src/used.js' } }, optimizeDeps: { include: ['used-dep'] } }",
        dev_dependencies: r#""vite": "7.0.0""#,
    },
    Tool {
        file: "jest.config.js",
        config: "{ setupFiles: ['./src/used.js'], preset: 'used-dep' }",
        dev_dependencies: r#""jest": "30.0.0""#,
    },
];

/// The reader of this config accepts only literal values.
const LITERAL_TOOL: Tool = Tool {
    file: "docusaurus.config.js",
    config: "{ clientModules: ['./src/used.js'], plugins: ['used-dep'] }",
    dev_dependencies: r#""@docusaurus/core": "3.9.0""#,
};

/// The forms, with `CONFIG` in the place of the config object.
const LITERAL_FORMS: &[&str] = &[
    "module.exports = CONFIG;",
    "const config = CONFIG; export { config as default };",
    "exports = module.exports = CONFIG;",
    "function make() { return CONFIG; } module.exports = make();",
    "const make = () => (CONFIG); export default make();",
    "module.exports = Object.assign({}, CONFIG, { cache: false });",
];

/// The forms that name a part of the config.
const NAMED_FORMS: &[&str] = &[
    "const base = CONFIG; const make = (o) => ({ ...base, mode: o.mode }); module.exports = make({ mode: 'x' });",
    "const base = CONFIG; module.exports = Object.assign(base, { cache: false });",
    "const base = { cache: false }; const config = Object.assign({}, base, CONFIG); export default config;",
];

/// The forms that export a list, for the tools that build each config of it.
const LIST_FORMS: &[&str] = &[
    "const configs = [CONFIG]; export default configs;",
    "const configs = [CONFIG]; module.exports = configs;",
    "const configs = [CONFIG]; export { configs as default };",
    "const configs = []; configs.push(CONFIG); module.exports = configs;",
    "const make = () => { const config = CONFIG; return config; }; module.exports = [make(), make()];",
];

/// Programs that hold the config object but do not export it.
const CONTROLS: &[&str] = &[
    "const other = CONFIG; const config = {}; export { config as default };",
    "function other() { return CONFIG; } function make() { return {}; } module.exports = make();",
    "const other = Object.assign({}, CONFIG); module.exports = {};",
    "const other = [CONFIG]; const configs = [{}]; module.exports = configs;",
];

/// The unused files and the unused packages of a project with one config.
fn unused(tool: &Tool, form: &str) -> (Vec<String>, Vec<String>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let write = |path: &str, contents: &str| {
        std::fs::write(root.join(path), contents).expect("write file");
    };
    std::fs::create_dir(root.join("src")).expect("create src");
    write(
        "package.json",
        &format!(
            r#"{{ "name": "export-forms", "private": true, "devDependencies": {{ {},
                "used-dep": "1.0.0", "unused-dep": "1.0.0" }} }}"#,
            tool.dev_dependencies
        ),
    );
    write("src/used.js", "console.log('used');");
    write("src/unused.js", "console.log('unused');");
    write(tool.file, &form.replace("CONFIG", tool.config));
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis succeeds");
    let mut files: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| file_name(&finding.file.path))
        .collect();
    files.sort();
    let mut packages: Vec<_> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect();
    packages.sort();
    (files, packages)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned())
}

fn expect_unused(tool: &Tool, forms: &[&str], files: &[&str], packages: &[&str]) {
    for form in forms {
        let (unused_files, unused_packages) = unused(tool, form);
        assert_eq!(unused_files, files, "files of {}: {form}", tool.file);
        assert_eq!(
            unused_packages, packages,
            "packages of {}: {form}",
            tool.file
        );
    }
}

#[test]
fn each_export_form_credits_only_what_the_config_names() {
    for tool in TOOLS {
        expect_unused(tool, LITERAL_FORMS, &["unused.js"], &["unused-dep"]);
        expect_unused(tool, NAMED_FORMS, &["unused.js"], &["unused-dep"]);
    }
    expect_unused(
        &LITERAL_TOOL,
        LITERAL_FORMS,
        &["unused.js"],
        &["unused-dep"],
    );
    expect_unused(&TOOLS[0], LIST_FORMS, &["unused.js"], &["unused-dep"]);
}

#[test]
fn a_config_that_the_file_does_not_export_gives_no_credit() {
    for tool in TOOLS.iter().chain([&LITERAL_TOOL]) {
        expect_unused(
            tool,
            CONTROLS,
            &["unused.js", "used.js"],
            &["unused-dep", "used-dep"],
        );
    }
}
