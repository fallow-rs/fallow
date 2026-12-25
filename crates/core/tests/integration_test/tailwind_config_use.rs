//! A `tailwind.config.*` file that no tool loads is an unused file.

use std::path::Path;

use super::common;

const V3: &str = r#""tailwindcss": "^3.4.17""#;
const V4: &str = r#""tailwindcss": "^4.1.0""#;
const V4_NUXT: &str = r#""tailwindcss": "^4.1.0", "@nuxtjs/tailwindcss": "^7.0.0""#;
const V4_AND_V3: &str = r#""tailwindcss": "^4.1.0", "tw3": "npm:tailwindcss@^3.4.17""#;
const NO_VERSION: &str = r#""tailwindcss": "latest""#;

fn write_project(root: &Path, tailwind: &str, files: &[(&str, &str)]) {
    let manifest = format!(
        r#"{{ "name": "app", "private": true, "main": "src/index.ts",
              "devDependencies": {{ {tailwind}, "@tailwindcss/typography": "^0.5.0" }} }}"#
    );
    let base = [
        ("package.json", manifest.as_str()),
        ("src/index.ts", "import './app.css';\n"),
        ("src/app.css", "@import \"tailwindcss\";\n"),
        ("src/old.ts", "export const old = 1;\n"),
    ];
    for (path, text) in base.iter().chain(files) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
        std::fs::write(path, text).expect("write file");
    }
}

/// The unused files and development dependencies, relative to `root`.
fn findings(root: &Path, config: &fallow_config::ResolvedConfig) -> Vec<String> {
    let results = common::analyze(config).expect("analysis should succeed");
    let files = results.unused_files.iter().map(|finding| {
        let path = finding.file.path.strip_prefix(root).expect("project file");
        path.to_string_lossy().replace('\\', "/")
    });
    let packages = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone());
    let mut all: Vec<String> = files.chain(packages).collect();
    all.sort();
    all
}

/// Only the Tailwind plugin of Fallow credits `src/old.ts` and the package here.
/// An import would credit the package from an unused file too.
const TYPOGRAPHY_CONFIG: &str =
    "module.exports = { content: ['src/**/*.ts'], plugins: ['@tailwindcss/typography'] };\n";

/// The findings when the config is not in use.
const UNUSED: [&str; 3] = [
    "@tailwindcss/typography",
    "src/old.ts",
    "tailwind.config.js",
];

/// The findings of a project with a `tailwind.config.js` and one more file.
fn findings_with(tailwind: &str, path: &str, text: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("tempdir");
    let files = [("tailwind.config.js", TYPOGRAPHY_CONFIG), (path, text)];
    write_project(dir.path(), tailwind, &files);
    findings(dir.path(), &common::create_config(dir.path().to_path_buf()))
}

#[test]
fn a_tailwind_4_config_that_nothing_loads_is_unused() {
    for (path, text) in [
        ("README.md", "The file tailwind.config.js is old.\n"),
        (
            "src/app.css",
            "@import 'tailwindcss';\n/* @config '../tailwind.config.js'; */\n",
        ),
        (
            "src/app.css",
            "@import 'tailwindcss';\n@import './tailwind.config.css';\n",
        ),
        (
            "src/index.ts",
            "import './app.css';\ntailwind.config = {};\n",
        ),
        ("components.json", r#"{ "tailwind": { "config": "" } }"#),
        ("tsconfig.json", r#"{ "include": ["tailwind.config.js"] }"#),
    ] {
        assert_eq!(findings_with(V4, path, text), UNUSED, "{path}: {text}");
    }
}

#[test]
fn a_tailwind_config_that_a_tool_can_load_is_used() {
    let none: [&str; 0] = [];
    for (path, text) in [
        (
            "components.json",
            r#"{ "tailwind": { "config": ".\\tailwind.config.js" } }"#,
        ),
        (
            "src/app.css",
            "@import 'tailwindcss';\n@config '../tailwind.config';\n",
        ),
        ("src/theme.pcss", "@config '../tailwind.config.js';\n"),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "paths": { "@config": ["./tailwind.config.js"] } } }"#,
        ),
        (
            "src/.prettierrc.json",
            r#"{ "tailwindConfig": "../tailwind.config.js" }"#,
        ),
        (
            "src/app.css",
            "@import 'tailwindcss';\n@config '../tailwind.config.js';\n",
        ),
        (
            "src/index.ts",
            "import './app.css';\nimport config from '../tailwind.config';\nconsole.log(config);\n",
        ),
        (
            "components.json",
            r#"{ "tailwind": { "config": "tailwind.config.js" } }"#,
        ),
        (".prettierrc.yaml", "tailwindConfig: ./tailwind.config.js\n"),
        (
            "postcss.config.mjs",
            "export default { plugins: { tailwindcss: { config: './tailwind.config.js' } } };\n",
        ),
        (
            ".oxfmtrc.json",
            r#"{ "sortTailwindcss": { "config": "./tailwind.config.js" } }"#,
        ),
        (
            ".vscode/settings.json",
            r#"{ "tailwindCSS.experimental.configFile": "tailwind.config.js" }"#,
        ),
    ] {
        assert_eq!(findings_with(V4, path, text), none, "{path}: {text}");
    }
    // Sass inlines partials before Tailwind runs, so `@config` in a partial
    // resolves relative to the entry stylesheet, not the partial folder.
    let sass_dir = tempfile::tempdir().expect("tempdir");
    write_project(
        sass_dir.path(),
        V4,
        &[
            ("tailwind.config.js", TYPOGRAPHY_CONFIG),
            (
                "src/index.ts",
                "import './app.css';\nimport './styles/app.scss';\n",
            ),
            ("src/styles/app.scss", "@use 'partials/tw';\n"),
            (
                "src/styles/partials/_tw.scss",
                "@config \"../../tailwind.config.js\";\n",
            ),
        ],
    );
    assert_eq!(
        findings(
            sass_dir.path(),
            &common::create_config(sass_dir.path().to_path_buf())
        ),
        none
    );
    // No entry point reaches this stylesheet.
    assert_eq!(
        findings_with(V4, "src/other.css", "@config \"../tailwind.config.js\";\n"),
        ["src/other.css"]
    );
    for (tailwind, expected) in [
        (V3, None),
        (NO_VERSION, None),
        (r#""tailwindcss": "<4""#, None),
        (V4_NUXT, Some("@nuxtjs/tailwindcss")),
        (V4_AND_V3, Some("tw3")),
    ] {
        let actual = findings_with(tailwind, "README.md", "");
        assert_eq!(actual, Vec::from_iter(expected), "{tailwind}");
    }
}

#[test]
fn a_config_belongs_to_the_workspace_that_names_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = |name: &str| {
        format!(
            r#"{{ "name": "{name}", "main": "index.ts", "devDependencies": {{ "tailwindcss": "^4.1.0" }} }}"#
        )
    };
    let (one, two) = (app("one"), app("two"));
    let files = [
        (
            "package.json",
            r#"{ "name": "root", "private": true, "workspaces": ["apps/*"], "devDependencies": { "tailwindcss": "^4.1.0" } }"#,
        ),
        ("apps/one/package.json", one.as_str()),
        ("apps/one/index.ts", "import './app.css';\n"),
        (
            "apps/one/app.css",
            "@import 'tailwindcss';\n@config './tailwind.config.ts';\n",
        ),
        (
            "apps/one/tailwind.config.ts",
            "import preset from '../../config/tailwind.config';\nexport default { presets: [preset] };\n",
        ),
        ("apps/two/package.json", two.as_str()),
        ("apps/two/index.ts", "import './app.css';\n"),
        ("apps/two/app.css", "@import 'tailwindcss';\n"),
        ("apps/two/tailwind.config.ts", "export default {};\n"),
        ("config/tailwind.config.ts", "export default {};\n"),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
        std::fs::write(path, text).expect("write file");
    }
    let actual = findings(dir.path(), &common::create_config(dir.path().to_path_buf()));
    assert_eq!(actual, ["apps/two/tailwind.config.ts"]);
}

#[test]
fn a_warm_cache_follows_a_change_outside_the_source_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_project(root, V4, &[("tailwind.config.js", TYPOGRAPHY_CONFIG)]);
    let cache = tempfile::tempdir().expect("cache folder");
    let run = || {
        findings(
            root,
            &common::create_config_with_cache(root.to_path_buf(), cache.path().to_path_buf()),
        )
    };
    assert_eq!(run(), UNUSED);
    assert_eq!(run(), UNUSED);
    let components = root.join("components.json");
    std::fs::write(
        &components,
        r#"{ "tailwind": { "config": "tailwind.config.js" } }"#,
    )
    .expect("write");
    assert!(run().is_empty());
    std::fs::remove_file(&components).expect("remove");
    assert_eq!(run(), UNUSED);
}
