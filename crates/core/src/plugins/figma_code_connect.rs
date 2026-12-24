//! Figma Code Connect plugin.
//!
//! `figma connect` reads the Code Connect files that the globs in
//! `figma.config.json` match. No source file imports them, so the plugin marks
//! them as used.
//!
//! The globs can be broad. The default glob of the `react` parser matches each
//! `.tsx` and `.jsx` file. The tool then keeps the templates, which start with
//! a directive such as `// url=`, and the files with a `figma.connect()` call.
//! Version 1 publishes the files with a call, and version 2 migrates them. The
//! plugin gives the same filter to entry-point discovery as a
//! [`MarkedFileRule`], so an unused component that the globs match stays
//! reportable.

use std::path::Path;

use super::config_parser::ParsedConfigAst;
use super::marked_files::{BasedGlob, CallMark, MarkedFileRule, TemplateMark};
use super::{Plugin, PluginResult, project_glob};
use crate::discover::project_read::{config_project_root, is_probed_file, read_project_file};
use crate::scripts;

const PACKAGE: &str = "@figma/code-connect";

const ENABLERS: &[&str] = &[PACKAGE];

const CONFIG_FILE: &str = "figma.config.json";

const CONFIG_PATTERNS: &[&str] = &[CONFIG_FILE];

const TOOLING_DEPENDENCIES: &[&str] = &[PACKAGE];

/// The command of the package. A script can also run it by the package name.
const COMMAND: &str = "figma";

/// The default globs of the templates, which need no parser.
const TEMPLATE_GLOBS: &[&str] = &["**/*.figma.{ts,js}", "**/*.figma.template.{ts,js}"];

/// A glob that matches each template, for one walk of the directory.
const TEMPLATE_WALK: &str = "**/*.figma.*";

const TEMPLATE: TemplateMark = TemplateMark {
    suffixes: &[
        ".figma.ts",
        ".figma.js",
        ".figma.template.ts",
        ".figma.template.js",
    ],
    directives: &["url=", "component=", "source="],
};

/// The parser that reads the `figma.connect()` calls.
#[derive(Clone, Copy)]
enum Parser {
    React,
    Html,
    /// A parser of another language, or none. It reads no script file.
    Other,
}

impl Parser {
    fn from_name(name: &str) -> Self {
        match name {
            "react" => Self::React,
            "html" => Self::Html,
            _ => Self::Other,
        }
    }

    /// The tool uses the nearest `package.json` when the config names no
    /// parser: `react` with a React dependency, else `html`.
    fn of_project(dir: &Path, project_root: &Path) -> Self {
        dir.ancestors()
            .take_while(|dir| dir.starts_with(project_root))
            .find_map(|dir| read_project_file(project_root, &dir.join("package.json")))
            .map_or(Self::Other, |manifest| {
                let is_react = fallow_config::PackageJson::parse(&manifest)
                    .is_ok_and(|manifest| manifest.has_dependency("react"));
                if is_react { Self::React } else { Self::Html }
            })
    }

    fn default_globs(self) -> Vec<&'static str> {
        let globs: &[&str] = match self {
            Self::React => &["**/*.{tsx,jsx}"],
            Self::Html => &["**/*.ts"],
            Self::Other => &[],
        };
        [globs, TEMPLATE_GLOBS].concat()
    }

    const fn call(self) -> CallMark {
        CallMark {
            callee: "figma.connect",
            extensions: match self {
                Self::React => &["tsx", "jsx"],
                Self::Html => &["ts"],
                Self::Other => &[],
            },
        }
    }
}

pub struct FigmaCodeConnectPlugin;

impl Plugin for FigmaCodeConnectPlugin {
    fn name(&self) -> &'static str {
        "figma-code-connect"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// The tool also runs without a config file and then uses its default
    /// globs. It does not search the directories above. But a run in a
    /// directory above, with a config there, can read the files of the package,
    /// so that config applies when no script of the package runs the tool.
    fn resolve_package_json(&self, pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let project_root = config_project_root(root);
        let runs_here = pkg
            .scripts
            .iter()
            .flatten()
            .flat_map(|(_, script)| scripts::parse_script(script))
            .any(|command| command.binary == COMMAND || command.binary == PACKAGE);
        let config = root
            .ancestors()
            .take_while(|dir| dir.starts_with(&project_root) && (!runs_here || *dir == root))
            .map(|dir| dir.join(CONFIG_FILE))
            .find(|config| is_probed_file(config));
        let Some(config) = config else {
            let rule = MarkedFileRule {
                unless_config_below: Some((root.to_path_buf(), CONFIG_FILE)),
                ..default_rule(root, Parser::of_project(root, &project_root))
            };
            // A template does not import the package, unlike a file with a call.
            let is_used = project_glob::expand(root, TEMPLATE_WALK, &project_root)
                .paths
                .iter()
                .any(|path| rule.selects_template(&project_root, path));
            return connect_result(rule, is_used);
        };
        if config.parent() == Some(root) {
            // The registry reads this config.
            return PluginResult::default();
        }
        read_project_file(&project_root, &config)
            .map(|source| resolve_source(&source, &config, &project_root))
            .unwrap_or_default()
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        self.resolve_config_in_project(ast, root, root)
    }

    fn resolve_config_in_project(
        &self,
        ast: &ParsedConfigAst<'_, '_>,
        root: &Path,
        project_root: &Path,
    ) -> PluginResult {
        resolve_source(ast.source, &root.join(ast.path), project_root)
    }
}

/// The files that the config at `config_path` selects.
fn resolve_source(source: &str, config_path: &Path, project_root: &Path) -> PluginResult {
    let base = config_path.parent().unwrap_or(project_root);
    let config: serde_json::Value =
        fallow_config::jsonc::parse_to_value(source).unwrap_or_default();
    let options = &config["codeConnect"];
    let parser = options["parser"]
        .as_str()
        .map_or_else(|| Parser::of_project(base, project_root), Parser::from_name);
    let mut rule = default_rule(base, parser);
    // An empty list matches no file, and only an absent key gives the default
    // globs.
    if let Some(include) = options.get("include") {
        rule.include = include_globs(base, &strings(include));
    }
    rule.exclude = strings(&options["exclude"])
        .into_iter()
        .filter_map(|pattern| BasedGlob::new(base, pattern))
        .collect();
    connect_result(rule, true)
}

/// The files that a run in `base` uses without `include` and `exclude`.
fn default_rule(base: &Path, parser: Parser) -> MarkedFileRule {
    MarkedFileRule {
        include: include_globs(base, &parser.default_globs()),
        exclude: Vec::new(),
        call: parser.call(),
        template: TEMPLATE,
        unless_config_below: None,
    }
}

fn include_globs(base: &Path, patterns: &[&str]) -> Vec<BasedGlob> {
    patterns
        .iter()
        .filter_map(|pattern| BasedGlob::new(base, pattern))
        .collect()
}

/// The strings of an option that holds one string or a list.
fn strings(option: &serde_json::Value) -> Vec<&str> {
    option.as_array().map_or_else(
        || option.as_str().into_iter().collect(),
        |list| list.iter().filter_map(serde_json::Value::as_str).collect(),
    )
}

/// `is_used` tells whether the project shows that it runs the tool. That
/// credits the package, also without an import of it.
fn connect_result(rule: MarkedFileRule, is_used: bool) -> PluginResult {
    let mut result = PluginResult::default();
    if is_used {
        result.referenced_dependencies.push(PACKAGE.to_string());
    }
    result.marked_files.push(rule);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::{DiscoveredFile, FileId, discover_marked_entry_points};
    use crate::plugins::AggregatedPluginResult;

    const CONNECT: &str = "import figma from '@figma/code-connect'\n\
        figma.connect(Button, 'https://figma.com/x', { example: () => <Button /> })\n";

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, source) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, source).expect("write file");
        }
        dir
    }

    /// The files below `root` that entry-point discovery keeps for `result`.
    fn names(root: &Path, result: PluginResult) -> Vec<String> {
        let mut paths = project_glob::expand(root, "**/*", root).paths;
        paths.retain(|path| path.is_file());
        let mut files = Vec::new();
        let mut modules = Vec::new();
        for (index, path) in (0..).zip(paths) {
            let id = FileId(index);
            let source = std::fs::read_to_string(&path).expect("read file");
            modules.push(fallow_extract::parse_source_to_module(
                id, &path, &source, 0, false,
            ));
            files.push(DiscoveredFile {
                id,
                path,
                size_bytes: source.len() as u64,
            });
        }
        let plugins = AggregatedPluginResult {
            marked_files: (result.marked_files.into_iter())
                .map(|rule| (rule, String::new()))
                .collect(),
            ..AggregatedPluginResult::default()
        };
        let mut names: Vec<String> = discover_marked_entry_points(&plugins, root, &files, &modules)
            .iter()
            .filter_map(|entry| entry.path.strip_prefix(root).ok())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn only_included_files_with_a_connect_call_are_used() {
        let dir = project(&[
            ("src/Button.figma.tsx", CONNECT),
            ("src/Button.tsx", "export const Button = () => <button />\n"),
            ("src/Dead.figma.tsx", "// figma.connect(Dead, 'url')\n"),
            ("src/Inline.tsx", CONNECT),
            ("docs/Card.figma.tsx", CONNECT),
            ("other/Card.figma.tsx", CONNECT),
        ]);
        let root = dir.path();
        let config = r#"{
            "codeConnect": {
                "parser": "react",
                "include": [
                    "src/**/*.figma.tsx", "/lib/.././src//**/*.tsx", "docs/**/*.tsx",
                    "other/*.tsx/", "other/**/../*.tsx", "other/\\*.tsx"
                ],
                "exclude": ["/docs/**"]
            }
        }"#;
        let result =
            FigmaCodeConnectPlugin.resolve_fixture(&root.join("figma.config.json"), config, root);
        assert_eq!(
            names(root, result),
            ["src/Button.figma.tsx", "src/Inline.tsx"]
        );
    }

    /// The parser is `react` when the nearest manifest has a React dependency,
    /// else `html`.
    #[test]
    fn default_globs_follow_the_parser() {
        let dir = project(&[
            (
                "package.json",
                r#"{ "peerDependencies": { "react": "19" } }"#,
            ),
            ("src/Button.figma.tsx", CONNECT),
            (
                "src/Card.figma.ts",
                "// A card\n// url=https://figma.com/x\nexport default { id: 'card' }\n",
            ),
            ("src/Stale.figma.ts", "export default { id: 'stale' }\n"),
            ("src/button.ts", "figma.connect('url', {})\n"),
            ("src/dead.ts", "export const dead = 1\n"),
        ]);
        let root = dir.path();
        let used = |config: &str| {
            let path = root.join("figma.config.json");
            names(
                root,
                FigmaCodeConnectPlugin.resolve_fixture(&path, config, root),
            )
        };
        let react = ["src/Button.figma.tsx", "src/Card.figma.ts"];
        assert_eq!(used("{}"), react);
        assert_eq!(used(r#"{ "codeConnect": { "parser": "react" } }"#), react);
        assert_eq!(
            used(r#"{ "codeConnect": { "parser": "html" } }"#),
            ["src/Card.figma.ts", "src/button.ts"]
        );
        assert_eq!(
            used(r#"{ "codeConnect": { "parser": "swift" } }"#),
            ["src/Card.figma.ts"]
        );
        assert_eq!(
            used(r#"{ "codeConnect": { "include": [] } }"#),
            Vec::<String>::new()
        );
    }

    /// Without a config next to the manifest, a config in a sub-directory or
    /// above the package decides for its files.
    #[test]
    fn a_run_without_a_config_leaves_the_files_of_another_config() {
        let config = r#"{ "codeConnect": { "exclude": ["**/old/**"] } }"#;
        let files = [
            ("package.json", r#"{ "dependencies": { "react": "19" } }"#),
            ("Button.figma.tsx", CONNECT),
            ("packages/a/Card.figma.tsx", CONNECT),
            ("packages/a/old/Card.figma.tsx", CONNECT),
        ];
        let resolve = |root: &Path, package: &str, script: &str| {
            let manifest = serde_json::json!({ "scripts": { "design": script } }).to_string();
            let manifest = fallow_config::PackageJson::parse(&manifest).expect("parse manifest");
            let result = crate::discover::project_read::with_project_root(root, || {
                FigmaCodeConnectPlugin.resolve_package_json(&manifest, &root.join(package))
            });
            names(root, result)
        };

        let dir = project(&[&files[..], &[("packages/a/figma.config.json", config)]].concat());
        assert_eq!(resolve(dir.path(), "", ""), ["Button.figma.tsx"]);

        let dir = project(&[&files[..], &[("figma.config.json", config)]].concat());
        assert_eq!(
            resolve(dir.path(), "packages/a", "echo 'figma connect'"),
            ["Button.figma.tsx", "packages/a/Card.figma.tsx"]
        );
        assert_eq!(
            resolve(dir.path(), "packages/a", "npx figma connect publish"),
            ["packages/a/Card.figma.tsx", "packages/a/old/Card.figma.tsx"]
        );
    }
}
