//! A script starts a tool in the package that owns the config, and the tool
//! reads the relative paths of the config from that directory. The root run
//! reads such a config when only the root manifest declares the tool, so its
//! paths must start at the package, not at the root of the repository.

use std::path::Path;

use super::common::create_config;

struct Tool {
    dependency: &'static str,
    config: &'static str,
    source: &'static str,
    /// The file that the config names, relative to the package.
    named: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool {
        dependency: "@adonisjs/core",
        config: ".adonisrc.json",
        source: r#"{ "preloads": ["./code/named"] }"#,
        named: "code/named.ts",
    },
    Tool {
        dependency: "cypress",
        config: "cypress.config.js",
        source: "module.exports = { e2e: { supportFile: './code/named.js' } };",
        named: "code/named.js",
    },
    Tool {
        dependency: "drizzle-orm",
        config: "drizzle.config.ts",
        source: "export default { schema: './code/named.ts' };",
        named: "code/named.ts",
    },
    Tool {
        dependency: "@11ty/eleventy",
        config: "eleventy.config.js",
        source: "module.exports = () => ({ dir: { input: 'code' } });",
        named: "code/_data/named.js",
    },
    Tool {
        dependency: "expo-router",
        config: "app.json",
        source: r#"{ "expo": { "name": "a", "plugins": ["expo-router"] } }"#,
        named: "app/named.tsx",
    },
    Tool {
        dependency: "@graphql-codegen/cli",
        config: "codegen.ts",
        source: "export default { documents: 'code/named.ts', generates: {} };",
        named: "code/named.ts",
    },
    Tool {
        dependency: "jasmine",
        config: "spec/support/jasmine.json",
        source: r#"{ "spec_dir": "code", "spec_files": ["named.js"] }"#,
        named: "code/named.js",
    },
    Tool {
        dependency: "rolldown",
        config: "rolldown.config.js",
        source: "export default { input: './code/named.js' };",
        named: "code/named.js",
    },
    Tool {
        dependency: "rollup",
        config: "rollup.config.js",
        source: "export default { input: 'code/named.js' };",
        named: "code/named.js",
    },
    Tool {
        dependency: "@rsbuild/core",
        config: "rsbuild.config.ts",
        source: "export default { source: { entry: { index: './code/named.ts' } } };",
        named: "code/named.ts",
    },
    Tool {
        dependency: "@rspack/core",
        config: "rspack.config.js",
        source: "module.exports = { entry: './code/named.js' };",
        named: "code/named.js",
    },
    Tool {
        dependency: "typeorm",
        config: "ormconfig.js",
        source: "module.exports = { migrations: ['code/named.js'] };",
        named: "code/named.js",
    },
    Tool {
        dependency: "webpack",
        config: "webpack.config.js",
        source: "module.exports = { entry: './code/named.js' };",
        named: "code/named.js",
    },
    Tool {
        dependency: "@angular/core",
        config: "angular.json",
        source: r#"{ "projects": { "a": { "architect": { "build": {
            "options": { "main": "code/named.js" } } } } } }"#,
        named: "code/named.js",
    },
];

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, contents).expect("write file");
}

fn root_manifest(root: &Path, dependency: &str) {
    write(
        root,
        "package.json",
        &format!(
            r#"{{ "name": "repo", "private": true, "workspaces": ["packages/*"],
                "devDependencies": {{ "{dependency}": "*" }} }}"#
        ),
    );
}

fn unused_files(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis succeeds");
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            let path = &finding.file.path;
            let relative = path.strip_prefix(root).unwrap_or(path);
            relative.to_string_lossy().replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

#[test]
fn a_nested_config_names_files_of_its_own_package() {
    let mut failures = Vec::new();
    for tool in TOOLS {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        root_manifest(root, tool.dependency);
        write(root, "packages/a/package.json", r#"{ "name": "a" }"#);
        write(root, &format!("packages/a/{}", tool.config), tool.source);
        write(root, &format!("packages/a/{}", tool.named), "export {};");
        write(root, "packages/a/other/orphan.js", "export {};");
        // The same path at the root belongs to no config.
        write(root, tool.named, "export {};");
        let expected = [tool.named, "packages/a/other/orphan.js"];
        let files = unused_files(root);
        if files != expected {
            failures.push(format!("{}: {files:?}", tool.dependency));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_nested_config_does_not_name_a_file_of_the_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    root_manifest(root, "webpack");
    let config = "module.exports = { entry: './code/named.js' };";
    write(root, "packages/a/package.json", r#"{ "name": "a" }"#);
    write(root, "packages/a/webpack.config.js", config);
    write(root, "packages/a/code/named.js", "export {};");
    write(root, "code/named.js", "export {};");
    assert_eq!(unused_files(root), ["code/named.js"]);

    // A config at the root still names the files of the root.
    write(root, "webpack.config.js", config);
    assert_eq!(unused_files(root), Vec::<String>::new());
}

#[test]
fn a_nested_config_keeps_the_directory_of_its_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    root_manifest(root, "webpack");
    // `packages/b` is an Nx project with no manifest of its own.
    write(root, "packages/a/package.json", r#"{ "name": "a" }"#);
    write(root, "packages/b/project.json", r#"{ "name": "b" }"#);
    write(
        root,
        "packages/a/webpack.config.js",
        "module.exports = { entry: ['../shared/named.js', 'packages/named.js'] };",
    );
    write(
        root,
        "packages/b/webpack.config.js",
        "module.exports = { entry: './code/named.js' };",
    );
    for file in [
        "packages/shared/named.js",
        "packages/shared/orphan.js",
        "packages/a/packages/named.js",
        "packages/b/code/named.js",
        "packages/b/code/orphan.js",
    ] {
        write(root, file, "export {};");
    }
    assert_eq!(
        unused_files(root),
        ["packages/b/code/orphan.js", "packages/shared/orphan.js"]
    );
}

#[test]
fn a_leading_slash_in_a_nested_vite_alias_starts_at_the_package() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    root_manifest(root, "vite");
    write(root, "packages/a/package.json", r#"{ "name": "a" }"#);
    write(
        root,
        "packages/a/vite.config.js",
        "export default { resolve: { alias: { '@': '/code' } } };",
    );
    write(
        root,
        "packages/a/index.html",
        "<script type=\"module\" src=\"/code/main.js\"></script>",
    );
    write(root, "packages/a/code/main.js", "import '@/named.js';");
    write(root, "packages/a/code/named.js", "export {};");
    write(root, "code/named.js", "export {};");
    assert_eq!(unused_files(root), ["code/named.js"]);
}

#[test]
fn a_nested_config_can_set_a_base_outside_its_package() {
    let context = |directory: &str, entry: &str, exposed: &str| {
        format!(
            "const path = require('node:path');
            const {{ ModuleFederationPlugin }} = require('webpack').container;
            module.exports = {{
              context: path.resolve(__dirname, '{directory}'),
              entry: '{entry}',
              plugins: [new ModuleFederationPlugin({{
                name: 'a', exposes: {{ './x': '{exposed}' }},
              }})],
            }};"
        )
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    root_manifest(root, "webpack");
    write(root, "packages/a/package.json", r#"{ "name": "a" }"#);
    write(root, "packages/b/package.json", r#"{ "name": "b" }"#);
    write(
        root,
        "packages/a/webpack.config.js",
        &context(
            "../..",
            "./packages/a/code/entry.js",
            "./packages/a/code/exposed.js",
        ),
    );
    write(
        root,
        "packages/b/webpack.config.js",
        &context("../shared", "./entry.js", "./exposed.js"),
    );
    for file in [
        "packages/a/code/entry.js",
        "packages/a/code/exposed.js",
        "packages/a/code/orphan.js",
        "packages/shared/entry.js",
        "packages/shared/exposed.js",
        "packages/shared/orphan.js",
    ] {
        write(root, file, "export {};");
    }
    assert_eq!(
        unused_files(root),
        ["packages/a/code/orphan.js", "packages/shared/orphan.js"]
    );
}

struct Layout {
    name: &'static str,
    manifest: &'static str,
    /// `$ROOT` in the contents is the absolute path of the repository.
    files: &'static [(&'static str, &'static str)],
    unused: &'static [&'static str],
}

const LAYOUTS: &[Layout] = &[
    Layout {
        name: "an alias of an ancestor directory",
        manifest: r#"{ "devDependencies": { "webpack": "*" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/webpack.config.js",
                "const path = require('node:path');
                module.exports = {
                  entry: './main.js',
                  resolve: { alias: {
                    '@root': path.resolve(__dirname, '../..'),
                    '@packages': path.resolve(__dirname, '..'),
                  } },
                };",
            ),
            (
                "packages/a/main.js",
                "import '@root/code/named.js'; import '@packages/shared/named.js';",
            ),
            ("code/named.js", "export {};"),
            ("packages/shared/named.js", "export {};"),
        ],
        unused: &[],
    },
    Layout {
        name: "an absolute path of another package",
        manifest: r#"{ "devDependencies": { "webpack": "*", "@graphql-codegen/cli": "*" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/webpack.config.js",
                "const { ModuleFederationPlugin } = require('webpack').container;
                module.exports = {
                  entry: '$ROOT/packages/shared/entry.js',
                  plugins: [new ModuleFederationPlugin({
                    name: 'a', exposes: { './x': '$ROOT/packages/shared/exposed.js' },
                  })],
                };",
            ),
            (
                "packages/a/codegen.yml",
                "documents: '$ROOT/packages/shared/document.js'\ngenerates: {}\n",
            ),
            ("packages/shared/entry.js", "export {};"),
            ("packages/shared/exposed.js", "export {};"),
            ("packages/shared/document.js", "export {};"),
        ],
        unused: &[],
    },
    Layout {
        name: "a root script that names the config",
        manifest: r#"{ "devDependencies": { "webpack": "*" },
            "scripts": { "build": "webpack --config packages/a/webpack.config.js" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/webpack.config.js",
                "module.exports = { entry: './code/named.js' };",
            ),
            ("packages/a/code/named.js", "export {};"),
            ("code/named.js", "export {};"),
        ],
        unused: &["packages/a/code/named.js"],
    },
    Layout {
        name: "a package script that names a config with a sibling entry",
        manifest: r#"{ "devDependencies": { "webpack": "*" } }"#,
        files: &[
            (
                "packages/a/package.json",
                r#"{ "scripts": { "build": "webpack --config config/staging.js" } }"#,
            ),
            (
                "packages/a/config/staging.js",
                "module.exports = { mode: 'production', entry: '../shared/named.js' };",
            ),
            ("packages/shared/named.js", "export {};"),
        ],
        unused: &[],
    },
    Layout {
        name: "a Vite root outside the package",
        manifest: r#"{ "devDependencies": { "vite": "*" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/vite.config.js",
                "export default { root: '../..', resolve: { alias: { '@': '/code' } } };",
            ),
            (
                "index.html",
                "<script type=\"module\" src=\"/client.js\"></script>",
            ),
            ("client.js", "import '@/named.js';"),
            ("packages/a/code/named.js", "export {};"),
            ("code/named.js", "export {};"),
        ],
        unused: &["packages/a/code/named.js"],
    },
    Layout {
        name: "an excluded document of a sibling package",
        manifest: r#"{ "main": "index.ts", "devDependencies": { "@graphql-codegen/cli": "*" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/codegen.yml",
                "documents: ['../shared/*.ts', '!../shared/no.ts']\ngenerates: {}\n",
            ),
            ("index.ts", "export {};"),
            ("packages/shared/yes.ts", "export {};"),
            ("packages/shared/no.ts", "export {};"),
        ],
        unused: &["packages/shared/no.ts"],
    },
    Layout {
        name: "files that Tailwind CSS only scans",
        manifest: r#"{ "devDependencies": { "tailwindcss": "*" } }"#,
        files: &[
            ("packages/a/package.json", "{}"),
            (
                "packages/a/tailwind.config.js",
                "module.exports = { content: ['code/**/*.js', '../shared/**/*.js'] };",
            ),
            ("packages/a/code/scanned.js", "export {};"),
            ("packages/shared/scanned.js", "export {};"),
        ],
        unused: &["packages/a/code/scanned.js", "packages/shared/scanned.js"],
    },
    Layout {
        name: "a package directory with glob characters",
        manifest: r#"{ "devDependencies": { "webpack": "*" } }"#,
        files: &[
            ("packages/[a]/package.json", "{}"),
            (
                "packages/[a]/webpack.config.js",
                "module.exports = { entry: './code/named.js' };",
            ),
            ("packages/[a]/code/named.js", "export {};"),
            ("packages/a/code/named.js", "export {};"),
        ],
        unused: &["packages/a/code/named.js"],
    },
];

#[test]
fn a_nested_config_resolves_each_path_from_the_directory_of_the_tool() {
    let mut failures = Vec::new();
    for layout in LAYOUTS {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let absolute = root.to_string_lossy().replace('\\', "/");
        write(root, "package.json", &workspace_manifest(layout.manifest));
        for (path, contents) in layout.files {
            write(root, path, &contents.replace("$ROOT", &absolute));
        }
        let files = unused_files(root);
        if files != layout.unused {
            failures.push(format!("{}: {files:?}", layout.name));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn workspace_manifest(fields: &str) -> String {
    let fields = fields.trim_start_matches('{');
    format!(r#"{{ "name": "repo", "private": true, "workspaces": ["packages/*"], {fields}"#)
}
