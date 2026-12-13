//! Eleventy plugin.
//!
//! Eleventy loads its config file from the project root, and no module
//! imports it. The config file names come from `projectConfigPaths` in
//! `src/TemplateConfig.js`. Eleventy also loads these JavaScript files by
//! file name convention:
//!
//! - global data files: `<input>/<data>/**/*.{js,cjs,mjs}`;
//! - template and directory data files: `**/*.11tydata.{js,cjs,mjs}`;
//! - JavaScript templates: `**/*.11ty.{js,cjs,mjs}`.
//!
//! The input directory defaults to `.`, and the data directory defaults to
//! `_data`. The data directory is relative to the input directory. The plugin
//! reads both from the `dir` object of the `config` export, from the `dir`
//! object that the config function returns, and from the
//! `setInputDirectory` and `setDataDirectory` calls. Eleventy gives a key of
//! the `config` export the highest precedence, then a key of the returned
//! object, then a `set*Directory` call (`mergeConfig` in
//! `src/TemplateConfig.js`).
//!
//! Eleventy copies the files of each `addPassthroughCopy` path to the output
//! folder. A copied script runs in the browser, so the plugin makes each
//! copied script an entry point. A copied path into `node_modules` credits
//! its package.

use std::path::Path;

use oxc_ast::ast::{
    Argument, CallExpression, Declaration, Expression, ExpressionStatement, ObjectExpression,
    ObjectPropertyKind, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};

use super::{Plugin, PluginResult, UsedExportRule, config_parser};

const ENABLERS: &[&str] = &["@11ty/eleventy"];

const CONFIG_PATTERNS: &[&str] = &[".eleventy.js", "eleventy.config.{js,cjs,mjs}"];

const DATA_EXTENSIONS: &str = "{js,cjs,mjs}";

const ENTRY_PATTERNS: &[&str] = &[
    "_data/**/*.{js,cjs,mjs}",
    "**/*.11tydata.{js,cjs,mjs}",
    "**/*.11ty.{js,cjs,mjs}",
];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[
    (".eleventy.js", CONFIG_EXPORTS),
    ("eleventy.config.{js,cjs,mjs}", CONFIG_EXPORTS),
];

const CONFIG_EXPORTS: &[&str] = &["default", "config"];

const DATA_EXPORTS: &[&str] = &["default"];

/// A JavaScript template exports its content as `default` or `render`, and
/// its front matter as `data`.
const TEMPLATE_EXPORTS: &[&str] = &["default", "render", "data"];

const TOOLING_DEPENDENCIES: &[&str] = &["@11ty/eleventy"];

const DEFAULT_INPUT_DIR: &str = ".";
const DEFAULT_DATA_DIR: &str = "_data";

pub struct EleventyPlugin;

impl Plugin for EleventyPlugin {
    fn name(&self) -> &'static str {
        "eleventy"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("_data/**/*.{js,cjs,mjs}", DATA_EXPORTS),
            ("**/*.11tydata.{js,cjs,mjs}", DATA_EXPORTS),
            ("**/*.11ty.{js,cjs,mjs}", TEMPLATE_EXPORTS),
        ]
    }

    fn resolve_config(&self, config_path: &Path, source: &str, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, source, config_path);

        let settings = read_settings(source, config_path);
        credit_data_dir(&mut result, &settings, config_path, root);
        for copied in &settings.passthrough {
            credit_passthrough(&mut result, copied, config_path, root);
        }
        result
    }
}

/// The values that the plugin reads from an Eleventy config file.
#[derive(Debug, Default, PartialEq, Eq)]
struct EleventySettings {
    input: Option<String>,
    data: Option<String>,
    passthrough: Vec<String>,
}

/// A directory assignment from one source, before precedence applies.
#[derive(Debug, Default)]
struct DirAssignment {
    input: Option<String>,
    data: Option<String>,
}

impl DirAssignment {
    fn from_object(object: &ObjectExpression<'_>) -> Self {
        Self {
            input: config_parser::object_nested_string(object, &["dir", "input"]),
            data: config_parser::object_nested_string(object, &["dir", "data"]),
        }
    }
}

fn read_settings(source: &str, config_path: &Path) -> EleventySettings {
    config_parser::extract_from_source(source, config_path, |program| {
        let exported = exported_config_object(program)
            .map(DirAssignment::from_object)
            .unwrap_or_default();
        let returned = config_parser::find_config_object(program)
            .map(DirAssignment::from_object)
            .unwrap_or_default();
        let mut calls = ConfigCallCollector::default();
        calls.visit_program(program);
        Some(EleventySettings {
            input: exported.input.or(returned.input).or(calls.dirs.input),
            data: exported.data.or(returned.data).or(calls.dirs.data),
            passthrough: calls.passthrough,
        })
    })
    .unwrap_or_default()
}

/// The object of `export const config = { ... }` or
/// `module.exports.config = { ... }`.
fn exported_config_object<'a>(program: &'a Program<'a>) -> Option<&'a ObjectExpression<'a>> {
    program.body.iter().find_map(|statement| match statement {
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(variables) => {
                variables.declarations.iter().find_map(|declarator| {
                    let name = declarator.id.get_identifier_name()?;
                    if name != "config" {
                        return None;
                    }
                    object_expression(declarator.init.as_ref()?)
                })
            }
            _ => None,
        },
        Statement::ExpressionStatement(statement) => module_exports_config(statement),
        _ => None,
    })
}

fn module_exports_config<'a>(
    statement: &'a ExpressionStatement<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let Expression::AssignmentExpression(assignment) = &statement.expression else {
        return None;
    };
    let member = assignment.left.as_member_expression()?;
    if member.static_property_name()? != "config" {
        return None;
    }
    let Expression::StaticMemberExpression(target) = member.object() else {
        return None;
    };
    let is_module_exports = target.property.name == "exports"
        && matches!(&target.object, Expression::Identifier(id) if id.name == "module");
    is_module_exports
        .then(|| object_expression(&assignment.right))
        .flatten()
}

fn object_expression<'a>(expression: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// Collects the `set*Directory` and `addPassthroughCopy` calls of the config.
#[derive(Default)]
struct ConfigCallCollector {
    dirs: DirAssignment,
    passthrough: Vec<String>,
}

impl<'a> Visit<'a> for ConfigCallCollector {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &call.callee {
            match member.property.name.as_str() {
                "setInputDirectory" => {
                    if let Some(value) = string_argument(call) {
                        self.dirs.input = Some(value);
                    }
                }
                "setDataDirectory" => {
                    if let Some(value) = string_argument(call) {
                        self.dirs.data = Some(value);
                    }
                }
                "addPassthroughCopy" => self.collect_passthrough(call),
                _ => {}
            }
        }
        walk::walk_call_expression(self, call);
    }
}

impl ConfigCallCollector {
    /// `addPassthroughCopy("path")` copies one path. The object form
    /// `addPassthroughCopy({ "path": "target" })` copies each key.
    fn collect_passthrough(&mut self, call: &CallExpression<'_>) {
        match call.arguments.first() {
            Some(Argument::StringLiteral(literal)) => {
                if let Some(value) = literal.value.as_str() {
                    self.passthrough.push(value.to_owned());
                }
            }
            Some(Argument::ObjectExpression(object)) => {
                for property in &object.properties {
                    if let ObjectPropertyKind::ObjectProperty(property) = property
                        && let Some(key) = property.key.static_name()
                        && let Some(key) = key.as_str()
                    {
                        self.passthrough.push(key.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
}

fn string_argument(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first()? {
        Argument::StringLiteral(literal) => literal.value.as_str().map(str::to_owned),
        _ => None,
    }
}

/// Make the global data files of a configured data directory entry points.
/// The static patterns already cover the default `_data` directory.
fn credit_data_dir(
    result: &mut PluginResult,
    settings: &EleventySettings,
    config_path: &Path,
    root: &Path,
) {
    if settings.input.is_none() && settings.data.is_none() {
        return;
    }
    let input = settings.input.as_deref().unwrap_or(DEFAULT_INPUT_DIR);
    let data = settings.data.as_deref().unwrap_or(DEFAULT_DATA_DIR);
    // Eleventy reads `dir.input` relative to the working directory, which is
    // the project root, and `dir.data` relative to the input directory.
    let Some(data_dir) = config_parser::normalize_config_path(
        root.join(strip_leading_slash(input))
            .join(strip_leading_slash(data)),
        config_path,
        root,
    ) else {
        return;
    };
    let pattern = format!("{}/**/*.{DATA_EXTENSIONS}", globset::escape(&data_dir));
    result.used_exports.push(UsedExportRule::new(
        pattern.clone(),
        DATA_EXPORTS.iter().copied(),
    ));
    result.push_entry_pattern(pattern);
}

/// Eleventy reads a leading `/` of a directory as relative to the project
/// root, not as a file system path.
fn strip_leading_slash(value: &str) -> &str {
    value.trim_start_matches('/')
}

/// Make a copied script an entry point, or credit the package of a copied
/// path into `node_modules`.
fn credit_passthrough(result: &mut PluginResult, copied: &str, config_path: &Path, root: &Path) {
    if let Some(package) = node_modules_package(copied) {
        result.referenced_dependencies.push(package);
        return;
    }
    let Some(normalized) =
        config_parser::normalize_config_path(root.join(copied), config_path, root)
    else {
        return;
    };
    if is_glob(copied) {
        result.push_entry_pattern(normalized);
        return;
    }
    let escaped = globset::escape(&normalized);
    let names_file = Path::new(&normalized).extension().is_some() && !copied.ends_with('/');
    if names_file {
        result.push_entry_pattern(escaped);
    } else {
        result.push_entry_pattern(format!("{escaped}/**"));
    }
}

fn is_glob(value: &str) -> bool {
    value.contains(['*', '?', '[', '{'])
}

/// The package that a path into `node_modules` names, for example
/// `@scope/pkg` for `node_modules/@scope/pkg/dist/style.css`.
fn node_modules_package(copied: &str) -> Option<String> {
    let mut segments = copied
        .split(['/', '\\'])
        .skip_while(|segment| *segment != "node_modules")
        .skip(1);
    let first = segments.next().filter(|segment| !segment.is_empty())?;
    if first.starts_with('@') {
        let second = segments.next().filter(|segment| !segment.is_empty())?;
        Some(format!("{first}/{second}"))
    } else {
        Some(first.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(source: &str) -> EleventySettings {
        read_settings(source, Path::new("/project/eleventy.config.js"))
    }

    fn resolve(source: &str) -> PluginResult {
        EleventyPlugin.resolve_config(
            Path::new("/project/eleventy.config.js"),
            source,
            Path::new("/project"),
        )
    }

    fn entry_patterns(result: &PluginResult) -> Vec<String> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .collect()
    }

    #[test]
    fn config_export_wins_over_returned_dir_and_set_directory_calls() {
        let read = settings(
            r#"
            export default function (eleventyConfig) {
                eleventyConfig.setInputDirectory("from-call");
                eleventyConfig.setDataDirectory("call-data");
                return { dir: { input: "from-return" } };
            }
            export const config = { dir: { input: "content", data: "../_data" } };
            "#,
        );
        assert_eq!(read.input.as_deref(), Some("content"));
        assert_eq!(read.data.as_deref(), Some("../_data"));
    }

    #[test]
    fn returned_dir_wins_over_set_directory_calls() {
        let read = settings(
            r#"
            module.exports = function (eleventyConfig) {
                eleventyConfig.setInputDirectory("from-call");
                eleventyConfig.setDataDirectory("call-data");
                return { dir: { input: "src" } };
            };
            "#,
        );
        assert_eq!(read.input.as_deref(), Some("src"));
        assert_eq!(read.data.as_deref(), Some("call-data"));
    }

    #[test]
    fn reads_the_commonjs_config_export() {
        let read = settings(
            r#"
            module.exports = function () {};
            module.exports.config = { dir: { input: "site" } };
            "#,
        );
        assert_eq!(read.input.as_deref(), Some("site"));
    }

    #[test]
    fn data_dir_resolves_against_the_input_dir() {
        let result =
            resolve(r#"export const config = { dir: { input: "content", data: "../_data" } };"#);
        assert_eq!(entry_patterns(&result), vec!["_data/**/*.{js,cjs,mjs}"]);

        let result = resolve(r#"export const config = { dir: { input: "src" } };"#);
        assert_eq!(entry_patterns(&result), vec!["src/_data/**/*.{js,cjs,mjs}"]);
    }

    #[test]
    fn default_dirs_add_no_config_entry() {
        let result = resolve("export default function (c) {}");
        assert!(entry_patterns(&result).is_empty());
    }

    #[test]
    fn passthrough_copies_become_entries_or_package_credits() {
        let result = resolve(
            r#"
            export default function (c) {
                c.addPassthroughCopy({ "./public/": "/" })
                    .addPassthroughCopy("./content/feed/pretty-atom-feed.js")
                    .addPassthroughCopy("js/**/*.mjs")
                    .addPassthroughCopy("node_modules/@scope/pkg/dist/a.js")
                    .addPassthroughCopy("./node_modules/prismjs/themes/");
            }
            "#,
        );
        let mut entries = entry_patterns(&result);
        entries.sort();
        assert_eq!(
            entries,
            vec![
                "content/feed/pretty-atom-feed.js",
                "js/**/*.mjs",
                "public/**"
            ]
        );
        let mut packages = result.referenced_dependencies;
        packages.sort();
        assert_eq!(
            packages,
            vec!["@scope/pkg".to_string(), "prismjs".to_string()]
        );
    }

    #[test]
    fn passthrough_directory_without_trailing_slash_copies_its_files() {
        let result = resolve(r#"export default (c) => { c.addPassthroughCopy("assets"); };"#);
        assert_eq!(entry_patterns(&result), vec!["assets/**"]);
    }
}
