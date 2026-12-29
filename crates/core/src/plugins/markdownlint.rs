//! markdownlint plugin.
//!
//! Detects markdownlint projects and marks config files as always used.
//! Credits the modules that a `markdownlint-cli2` config names: the custom
//! rules, the output formatters and the markdown-it plugins.

use std::path::Path;

use super::config_parser::{
    ParsedConfigAst, is_relative_specifier, lexical_normalize, resolve_sibling_module,
};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["markdownlint", "markdownlint-cli", "markdownlint-cli2"];

/// The options files of `markdownlint-cli2`. A `.markdownlint.*` file holds
/// only rule settings and names no module. A pattern without `**` also finds a
/// file on disk, which proves that the project uses the tool.
const CONFIG_PATTERNS: &[&str] = &[
    ".markdownlint-cli2.{jsonc,yaml,cjs,mjs}",
    "**/.markdownlint-cli2.{jsonc,yaml,cjs,mjs}",
];

/// Each directory can have its own config file.
const ALWAYS_USED: &[&str] = &[
    ".markdownlint.{json,jsonc,yml,yaml,cjs,mjs}",
    ".markdownlint-cli2.{jsonc,yaml,cjs,mjs}",
    "**/.markdownlint.{json,jsonc,yml,yaml,cjs,mjs}",
    "**/.markdownlint-cli2.{jsonc,yaml,cjs,mjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["markdownlint", "markdownlint-cli", "markdownlint-cli2"];

/// The options files in the order of `markdownlint-cli2`. It reads the first
/// one that a directory has.
const OPTIONS_FILES: &[&str] = &[
    ".markdownlint-cli2.jsonc",
    ".markdownlint-cli2.yaml",
    ".markdownlint-cli2.cjs",
    ".markdownlint-cli2.mjs",
];

/// The options that hold module names: plain strings, or tuples of a name and
/// its parameters.
const MODULE_OPTIONS: &[&str] = &["customRules", "markdownItPlugins"];

/// The tool reads `outputFormatters` only in the directory where it runs, and
/// in the config file that a command names.
const ROOT_MODULE_OPTIONS: &[&str] = &["customRules", "markdownItPlugins", "outputFormatters"];

/// The `markdownlint` plugin.
pub struct MarkdownlintPlugin;

impl Plugin for MarkdownlintPlugin {
    fn name(&self) -> &'static str {
        "markdownlint"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn script_config_binaries(&self) -> &'static [&'static str] {
        &["markdownlint-cli2"]
    }

    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let config_path = root.join(ast.path);
        let config_dir = config_path.parent().unwrap_or(root);
        if is_shadowed(&config_path, config_dir) {
            return PluginResult::default();
        }
        let options = if config_dir == root {
            ROOT_MODULE_OPTIONS
        } else {
            MODULE_OPTIONS
        };
        credit_modules(ast, &config_path, options)
    }

    /// The config of `--config` gives the options of the directory where the
    /// tool runs, also when the file is in another directory.
    fn resolve_script_config(
        &self,
        ast: &ParsedConfigAst<'_, '_>,
        root: &Path,
        _project_root: &Path,
    ) -> PluginResult {
        credit_modules(ast, &root.join(ast.path), ROOT_MODULE_OPTIONS)
    }
}

fn credit_modules(
    ast: &ParsedConfigAst<'_, '_>,
    config_path: &Path,
    options: &[&str],
) -> PluginResult {
    let mut result = PluginResult::default();
    super::add_import_referenced_dependencies(&mut result, ast);
    for name in module_names(ast, options) {
        credit_module(&mut result, config_path, &name);
    }
    result
}

/// Whether the directory has an options file that the tool reads instead.
fn is_shadowed(config_path: &Path, config_dir: &Path) -> bool {
    OPTIONS_FILES
        .iter()
        .take_while(|name| !config_path.ends_with(name))
        .any(|name| crate::discover::project_read::is_probed_file_if_cached(&config_dir.join(name)))
}

fn module_names(ast: &ParsedConfigAst<'_, '_>, options: &[&str]) -> Vec<String> {
    if ast.path.extension().is_some_and(|ext| ext == "yaml") {
        return yaml_module_names(ast.source, options);
    }
    options
        .iter()
        .flat_map(|option| ast.shallow_strings(option))
        .collect()
}

fn yaml_module_names(source: &str, options: &[&str]) -> Vec<String> {
    let Ok(document) = fallow_config::yaml::parse(source) else {
        return Vec::new();
    };
    options
        .iter()
        .filter_map(|option| document.root().get(option)?.as_sequence())
        .flatten()
        .filter_map(|entry| {
            let name = match entry.as_sequence() {
                Some(mut tuple) => tuple.next()?.as_str(),
                None => entry.as_str(),
            };
            name.map(str::to_string)
        })
        .collect()
}

/// `markdownlint-cli2` looks for a package first and for a file relative to
/// the config next, so a name without `./` can also be a file. A relative name
/// resolves like `require`, with an extension or an `index` file.
fn credit_module(result: &mut PluginResult, config_path: &Path, name: &str) {
    if is_relative_specifier(name) {
        if let Some((path, _)) = resolve_sibling_module(config_path, name) {
            result.setup_files.push(lexical_normalize(&path));
        }
        return;
    }
    result
        .referenced_dependencies
        .push(crate::resolve::extract_package_name(name));
    let file = config_path.with_file_name(name);
    if crate::discover::project_read::is_probed_file_if_cached(&file) {
        result.setup_files.push(lexical_normalize(&file));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &[(&str, &str)] = &[
        (
            ".markdownlint-cli2.jsonc",
            r#"{
                // Comments are allowed.
                "customRules": ["rule-jsonc", "./rules/local"],
                "outputFormatters": [["formatter-jsonc", {}]],
                "markdownItPlugins": [["plugin-jsonc"]]
            }"#,
        ),
        (
            ".markdownlint-cli2.yaml",
            "customRules:\n  - rule-yaml\n  - ./rules/local.mjs\n\
             outputFormatters:\n  - [formatter-yaml, {}]\n\
             markdownItPlugins:\n  - - plugin-yaml\n",
        ),
        (
            ".markdownlint-cli2.mjs",
            r#"const options = {
                customRules: ["rule-mjs", "rules/local.mjs"],
                outputFormatters: [["formatter-mjs", { appendLink: true }]],
                markdownItPlugins: [["plugin-mjs"]],
            };
            export default options;"#,
        ),
    ];

    fn write(dir: &Path, name: &str, source: &str) {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, source).expect("write file");
    }

    #[test]
    fn credits_the_modules_that_each_config_format_names() {
        for (file, source) in FILES {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dir.path();
            write(root, file, source);
            write(root, "rules/local.mjs", "export default {};");
            let result = MarkdownlintPlugin.resolve_fixture(&root.join(file), source, root);
            let format = file.rsplit('.').next().expect("extension");
            assert!(
                [
                    format!("rule-{format}"),
                    format!("plugin-{format}"),
                    format!("formatter-{format}"),
                ]
                .iter()
                .all(|name| result.referenced_dependencies.contains(name)),
                "{file}: {:?}",
                result.referenced_dependencies
            );
            assert_eq!(
                result.setup_files,
                [root.join("rules").join("local.mjs")],
                "{file}"
            );
        }
    }

    /// The tool reads one options file for each directory, and it reads
    /// `outputFormatters` only where it runs or in the file of `--config`.
    #[test]
    fn a_config_that_the_tool_does_not_read_gives_no_credit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        for (file, source) in FILES {
            write(root, file, source);
        }
        let (mjs, source) = FILES[2];
        let shadowed = MarkdownlintPlugin.resolve_fixture(&root.join(mjs), source, root);
        assert_eq!(shadowed.referenced_dependencies, Vec::<String>::new());

        let path = root.join("docs").join(mjs);
        let nested = MarkdownlintPlugin.resolve_fixture(&path, source, root);
        assert!(
            nested
                .referenced_dependencies
                .contains(&"rule-mjs".to_string())
        );
        assert!(
            !nested
                .referenced_dependencies
                .contains(&"formatter-mjs".to_string())
        );

        let named = ParsedConfigAst::with(source, &path, |ast| {
            MarkdownlintPlugin.resolve_script_config(ast, root, root)
        });
        assert!(
            named
                .referenced_dependencies
                .contains(&"formatter-mjs".to_string())
        );
    }
}
