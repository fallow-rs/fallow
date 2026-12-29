//! Eleventy plugin.
//!
//! Eleventy loads one config file from the project root, and no module
//! imports it. Eleventy checks the names of `projectConfigPaths` in
//! `src/TemplateConfig.js` in order and loads the first file that exists.
//! Eleventy also loads these JavaScript files by file name convention:
//!
//! - global data files: `<input>/<data>/**/*.{js,cjs,mjs}`;
//! - template and directory data files: `<input>/**/*.11tydata.{js,cjs,mjs}`;
//! - JavaScript templates: `<input>/**/*.11ty.{js,cjs,mjs}`, when the
//!   template formats include `11ty.js`.
//!
//! Eleventy reads each export of a data file and of a JavaScript template,
//! so the plugin credits every export of these files.
//!
//! The input directory defaults to `.`, and the data directory defaults to
//! `_data`. The data directory is relative to the input directory. An input
//! that names a file uses the directory of that file. The plugin reads both
//! directories from the `dir` object of the `config` export, from the `dir`
//! object that the config function returns, and from the `setInputDirectory`
//! and `setDataDirectory` calls. A key of the `config` export has the highest
//! precedence, then a key of the returned object, then a `set*Directory` call
//! (`mergeConfig` in `src/TemplateConfig.js`). When the loaded config file
//! exists, its values replace the static default patterns.
//!
//! Eleventy copies the files of each `addPassthroughCopy` path to the output
//! folder. A copied script runs in the browser, so the plugin makes each
//! copied script an entry point. A copied path into `node_modules` credits
//! its package. The `html-relative` mode copies only the files that an HTML
//! page references, so the plugin does not read it.
//!
//! The includes directory defaults to `_includes`, relative to the input
//! directory. The plugin reads it from `dir.includes` and from
//! `setIncludesDirectory`. `eleventy_includes` credits the files and the
//! packages that the templates include.
//!
//! The plugin reads only the calls on a function parameter, such as the
//! `eleventyConfig` parameter of the config function or of a local plugin
//! function. A dynamic value and an extglob pattern stay unread.

use std::path::{Component, Path, PathBuf};

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingPattern, CallExpression, Declaration, Expression,
    ExpressionStatement, ObjectExpression, ObjectPropertyKind, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["@11ty/eleventy"];

/// The config file names in the order that Eleventy checks them.
const CONFIG_FILE_NAMES: &[&str] = &[
    ".eleventy.js",
    "eleventy.config.js",
    "eleventy.config.mjs",
    "eleventy.config.cjs",
];

const CONFIG_PATTERNS: &[&str] = &[".eleventy.js", "eleventy.config.{js,cjs,mjs}"];

/// Eleventy checks `.eleventy.js` first, so no other config file shadows it.
/// `resolve_config` keeps each other config file that Eleventy loads.
const ALWAYS_USED: &[&str] = &[".eleventy.js"];

const DATA_FILES: &str = "**/*.{js,cjs,mjs}";
const TEMPLATE_DATA_FILES: &str = "**/*.11tydata.{js,cjs,mjs}";
const JS_TEMPLATES: &str = "**/*.11ty.{js,cjs,mjs}";

/// The template format that makes `*.11ty.js` files templates.
const JS_TEMPLATE_FORMAT: &str = "11ty.js";

const ENTRY_PATTERNS: &[&str] = &["_data/**/*.{js,cjs,mjs}", TEMPLATE_DATA_FILES, JS_TEMPLATES];

const ALL_EXPORTS: &[&str] = &["*"];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[
    (".eleventy.js", CONFIG_EXPORTS),
    ("eleventy.config.{js,cjs,mjs}", CONFIG_EXPORTS),
    ("_data/**/*.{js,cjs,mjs}", ALL_EXPORTS),
    (TEMPLATE_DATA_FILES, ALL_EXPORTS),
    (JS_TEMPLATES, ALL_EXPORTS),
];

const CONFIG_EXPORTS: &[&str] = &["default", "config"];

const TOOLING_DEPENDENCIES: &[&str] = &["@11ty/eleventy"];

const DEFAULT_DATA_DIR: &str = "_data";

const DEFAULT_INCLUDES_DIR: &str = "_includes";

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
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// A project without a config file uses the default directories, so the
    /// plugin reads the include tags of its templates here.
    fn resolve_package_json(&self, _pkg: &fallow_config::PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let has_config = CONFIG_FILE_NAMES
            .iter()
            .any(|name| crate::discover::project_read::is_probed_file(&root.join(name)));
        if !has_config {
            super::eleventy_includes::credit_template_includes(
                &mut result,
                root,
                &super::eleventy_includes::TemplateDirs {
                    input: Path::new(""),
                    includes: Some(Path::new(DEFAULT_INCLUDES_DIR)),
                    formats: None,
                },
            );
        }
        result
    }

    fn config_base(&self) -> super::registry::ConfigBase {
        super::registry::ConfigBase::WorkingDirectory
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;

        let mut result = PluginResult::default();
        if is_shadowed_config(config_path) {
            return result;
        }
        if let Ok(relative) = config_path.strip_prefix(root) {
            result
                .always_used_files
                .push(globset::escape(&config_parser::path_to_config_string(
                    relative,
                )));
        }
        super::add_import_referenced_dependencies(&mut result, ast);

        let settings = read_settings(ast);
        if let Some(dirs) = template_dirs(&settings, root) {
            credit_convention_files(&mut result, &settings, &dirs);
            super::eleventy_includes::credit_template_includes(
                &mut result,
                root,
                &super::eleventy_includes::TemplateDirs {
                    input: &dirs.input,
                    includes: dirs.includes.as_deref(),
                    formats: settings.formats.as_deref(),
                },
            );
        }
        for copied in &settings.passthrough {
            credit_passthrough(&mut result, copied, root);
        }
        result
    }
}

/// True when a config file that Eleventy checks first exists in the same
/// directory. Eleventy then does not load this file.
fn is_shadowed_config(config_path: &Path) -> bool {
    let (Some(dir), Some(name)) = (config_path.parent(), config_path.file_name()) else {
        return false;
    };
    let Some(position) = CONFIG_FILE_NAMES.iter().position(|known| name == *known) else {
        return false;
    };
    CONFIG_FILE_NAMES[..position]
        .iter()
        .any(|earlier| crate::discover::project_read::is_probed_file(&dir.join(earlier)))
}

/// The values that the plugin reads from an Eleventy config file.
#[derive(Debug, Default, PartialEq, Eq)]
struct EleventySettings {
    input: Option<String>,
    data: Option<String>,
    includes: Option<String>,
    /// `false` only when the static template formats leave out `11ty.js`.
    js_templates: bool,
    /// The template formats, or `None` when the config does not set them
    /// or sets a value that the plugin cannot read.
    formats: Option<Vec<String>>,
    passthrough: Vec<String>,
}

/// The `dir` and `templateFormats` values of one config object.
#[derive(Debug, Default)]
struct ObjectSettings {
    input: Option<String>,
    data: Option<String>,
    includes: Option<String>,
    formats: Option<TemplateFormats>,
}

impl ObjectSettings {
    fn from_object(object: &ObjectExpression<'_>) -> Self {
        Self {
            input: config_parser::object_nested_string(object, &["dir", "input"]),
            data: config_parser::object_nested_string(object, &["dir", "data"]),
            includes: config_parser::object_nested_string(object, &["dir", "includes"]),
            formats: config_parser::property_expr(object, "templateFormats")
                .map(TemplateFormats::from_expression),
        }
    }
}

/// A template format list. `Dynamic` is a value that the plugin cannot read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplateFormats {
    Static(Vec<String>),
    Dynamic,
}

impl TemplateFormats {
    /// Eleventy accepts an array or a comma-separated string.
    fn from_expression(expression: &Expression<'_>) -> Self {
        match expression.without_parentheses() {
            Expression::StringLiteral(literal) => literal
                .value
                .as_str()
                .map_or(Self::Dynamic, |value| Self::Static(split_formats(value))),
            Expression::ArrayExpression(array) => {
                let mut formats = Vec::new();
                for element in &array.elements {
                    let ArrayExpressionElement::StringLiteral(literal) = element else {
                        return Self::Dynamic;
                    };
                    let Some(value) = literal.value.as_str() else {
                        return Self::Dynamic;
                    };
                    formats.extend(split_formats(value));
                }
                Self::Static(formats)
            }
            _ => Self::Dynamic,
        }
    }

    fn from_argument(argument: Option<&Argument<'_>>) -> Self {
        argument
            .and_then(Argument::as_expression)
            .map_or(Self::Dynamic, Self::from_expression)
    }

    fn has_js_templates(&self) -> bool {
        match self {
            Self::Static(formats) => formats.iter().any(|format| format == JS_TEMPLATE_FORMAT),
            Self::Dynamic => true,
        }
    }
}

/// The formats that `formats` and each `addTemplateFormats` call give, or
/// `None` when the config does not set them or one value is dynamic.
fn static_formats(
    formats: Option<&TemplateFormats>,
    added: &[TemplateFormats],
) -> Option<Vec<String>> {
    let TemplateFormats::Static(base) = formats? else {
        return None;
    };
    let mut all = base.clone();
    for formats in added {
        let TemplateFormats::Static(more) = formats else {
            return None;
        };
        all.extend(more.iter().cloned());
    }
    Some(all)
}

fn split_formats(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|format| !format.is_empty())
        .map(str::to_owned)
        .collect()
}

fn read_settings(ast: &config_parser::ParsedConfigAst<'_, '_>) -> EleventySettings {
    ast.read(|program| {
        let exported = exported_config_object(program).map_or_default(ObjectSettings::from_object);
        let returned =
            config_parser::find_config_object(program).map_or_default(ObjectSettings::from_object);
        let mut parameters = ParameterCollector::default();
        parameters.visit_program(program);
        let mut calls = ConfigCallCollector::new(parameters.names);
        calls.visit_program(program);

        // `setTemplateFormats` replaces the formats of the config objects,
        // and the `config` export wins over the returned object.
        let formats = calls.set_formats.or(exported.formats).or(returned.formats);
        let static_formats = static_formats(formats.as_ref(), &calls.added_formats);
        let js_templates = formats
            .as_ref()
            .is_none_or(TemplateFormats::has_js_templates)
            || calls
                .added_formats
                .iter()
                .any(TemplateFormats::has_js_templates);
        Some(EleventySettings {
            input: exported.input.or(returned.input).or(calls.input),
            data: exported.data.or(returned.data).or(calls.data),
            includes: exported.includes.or(returned.includes).or(calls.includes),
            js_templates,
            formats: static_formats,
            passthrough: calls.passthrough,
        })
    })
    .unwrap_or_else(|| EleventySettings {
        js_templates: true,
        ..EleventySettings::default()
    })
}

/// The object of the `config` export: `export const config = { ... }`,
/// `export { options as config }`, `module.exports.config = { ... }` or
/// `exports.config = { ... }`.
fn exported_config_object<'a>(program: &'a Program<'a>) -> Option<&'a ObjectExpression<'a>> {
    program.body.iter().find_map(|statement| match statement {
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::VariableDeclaration(variables) => {
                variables.declarations.iter().find_map(|declarator| {
                    (declarator.id.get_identifier_name()? == "config")
                        .then(|| object_expression(declarator.init.as_ref()?))
                        .flatten()
                })
            }
            _ => None,
        },
        Statement::ExportNamedDeclaration(export) => {
            export.specifiers.iter().find_map(|specifier| {
                if specifier.exported.name() != "config" {
                    return None;
                }
                top_level_object(program, specifier.local.name().as_str())
            })
        }
        Statement::ExpressionStatement(statement) => commonjs_config(statement),
        _ => None,
    })
}

/// The object that a top-level `const name = { ... }` holds.
fn top_level_object<'a>(program: &'a Program<'a>, name: &str) -> Option<&'a ObjectExpression<'a>> {
    program.body.iter().find_map(|statement| {
        let Statement::VariableDeclaration(variables) = statement else {
            return None;
        };
        variables.declarations.iter().find_map(|declarator| {
            (declarator.id.get_identifier_name()? == name)
                .then(|| object_expression(declarator.init.as_ref()?))
                .flatten()
        })
    })
}

fn commonjs_config<'a>(statement: &'a ExpressionStatement<'a>) -> Option<&'a ObjectExpression<'a>> {
    let Expression::AssignmentExpression(assignment) = &statement.expression else {
        return None;
    };
    let member = assignment.left.as_member_expression()?;
    if member.static_property_name()? != "config" {
        return None;
    }
    let is_exports = match member.object() {
        Expression::Identifier(id) => id.name == "exports",
        Expression::StaticMemberExpression(target) => {
            target.property.name == "exports"
                && matches!(&target.object, Expression::Identifier(id) if id.name == "module")
        }
        _ => false,
    };
    is_exports
        .then(|| object_expression(&assignment.right))
        .flatten()
}

fn object_expression<'a>(expression: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

/// Collects the name of the first parameter of each function. Eleventy
/// passes its config API as that parameter, to the config function and to
/// each plugin function.
#[derive(Default)]
struct ParameterCollector {
    names: FxHashSet<String>,
}

impl ParameterCollector {
    fn add(&mut self, params: &oxc_ast::ast::FormalParameters<'_>) {
        if let Some(param) = params.items.first()
            && let BindingPattern::BindingIdentifier(identifier) = &param.pattern
        {
            self.names.insert(identifier.name.to_string());
        }
    }
}

impl<'a> Visit<'a> for ParameterCollector {
    fn visit_function(
        &mut self,
        function: &oxc_ast::ast::Function<'a>,
        flags: oxc_syntax::scope::ScopeFlags,
    ) {
        self.add(&function.params);
        walk::walk_function(self, function, flags);
    }

    fn visit_arrow_function_expression(
        &mut self,
        arrow: &oxc_ast::ast::ArrowFunctionExpression<'a>,
    ) {
        self.add(&arrow.params);
        walk::walk_arrow_function_expression(self, arrow);
    }
}

/// Collects the config API calls on a function parameter.
#[derive(Default)]
struct ConfigCallCollector {
    receivers: FxHashSet<String>,
    input: Option<String>,
    data: Option<String>,
    includes: Option<String>,
    set_formats: Option<TemplateFormats>,
    added_formats: Vec<TemplateFormats>,
    passthrough: Vec<String>,
}

impl ConfigCallCollector {
    fn new(receivers: FxHashSet<String>) -> Self {
        Self {
            receivers,
            ..Self::default()
        }
    }

    /// True when the call chain of `expression` starts at a config API
    /// parameter, as in `eleventyConfig.a().b()`.
    fn is_config_receiver(&self, mut expression: &Expression<'_>) -> bool {
        loop {
            match expression.without_parentheses() {
                Expression::Identifier(identifier) => {
                    return self.receivers.contains(identifier.name.as_str());
                }
                Expression::CallExpression(call) => match &call.callee {
                    Expression::StaticMemberExpression(member) => expression = &member.object,
                    _ => return false,
                },
                _ => return false,
            }
        }
    }

    /// `addPassthroughCopy("path")` copies one path, an array copies each
    /// path, and the object form `addPassthroughCopy({ "path": "target" })`
    /// copies each key.
    fn collect_passthrough(&mut self, call: &CallExpression<'_>) {
        if call.arguments.get(1).is_some_and(is_html_relative_mode) {
            return;
        }
        match call.arguments.first() {
            Some(Argument::StringLiteral(literal)) => {
                self.passthrough
                    .extend(literal.value.as_str().map(str::to_owned));
            }
            Some(Argument::ArrayExpression(array)) => {
                for element in &array.elements {
                    if let ArrayExpressionElement::StringLiteral(literal) = element {
                        self.passthrough
                            .extend(literal.value.as_str().map(str::to_owned));
                    }
                }
            }
            Some(Argument::ObjectExpression(object)) => {
                for property in &object.properties {
                    if let ObjectPropertyKind::ObjectProperty(property) = property
                        && let Some(key) = property.key.static_name()
                    {
                        self.passthrough.extend(key.as_str().map(str::to_owned));
                    }
                }
            }
            _ => {}
        }
    }
}

impl<'a> Visit<'a> for ConfigCallCollector {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &call.callee
            && self.is_config_receiver(&member.object)
        {
            match member.property.name.as_str() {
                "setInputDirectory" => {
                    if let Some(value) = string_argument(call) {
                        self.input = Some(value);
                    }
                }
                "setDataDirectory" => {
                    if let Some(value) = string_argument(call) {
                        self.data = Some(value);
                    }
                }
                "setIncludesDirectory" => {
                    if let Some(value) = string_argument(call) {
                        self.includes = Some(value);
                    }
                }
                "setTemplateFormats" => {
                    self.set_formats = Some(TemplateFormats::from_argument(call.arguments.first()));
                }
                "addTemplateFormats" => {
                    self.added_formats
                        .push(TemplateFormats::from_argument(call.arguments.first()));
                }
                "addPassthroughCopy" => self.collect_passthrough(call),
                _ => {}
            }
        }
        walk::walk_call_expression(self, call);
    }
}

fn is_html_relative_mode(argument: &Argument<'_>) -> bool {
    let Argument::ObjectExpression(options) = argument else {
        return false;
    };
    config_parser::property_string(options, "mode").as_deref() == Some("html-relative")
}

fn string_argument(call: &CallExpression<'_>) -> Option<String> {
    match call.arguments.first()? {
        Argument::StringLiteral(literal) => literal.value.as_str().map(str::to_owned),
        _ => None,
    }
}

/// The root-relative input, data and includes directories.
struct Dirs {
    input: PathBuf,
    data: PathBuf,
    /// `None` when the includes directory is outside the root.
    includes: Option<PathBuf>,
}

/// The configured directories, or `None` when the input or the data
/// directory is outside the root. The data and includes directories are
/// relative to the input directory.
fn template_dirs(settings: &EleventySettings, root: &Path) -> Option<Dirs> {
    let input = match settings.input.as_deref() {
        None => PathBuf::new(),
        Some(input) => {
            let input = root_relative(root, Path::new(input))?;
            // An input that names a file uses the directory of that file.
            if !input.as_os_str().is_empty()
                && crate::discover::project_read::is_probed_file(&root.join(&input))
            {
                input.parent().map_or_default(Path::to_path_buf)
            } else {
                input
            }
        }
    };
    let data = settings.data.as_deref().unwrap_or(DEFAULT_DATA_DIR);
    let data = root_relative(root, &input.join(data))?;
    let includes = settings.includes.as_deref().unwrap_or(DEFAULT_INCLUDES_DIR);
    let includes = root_relative(root, &input.join(includes));
    Some(Dirs {
        input,
        data,
        includes,
    })
}

/// Make the data files and the JavaScript templates of the configured
/// directories entry points, in place of the static defaults.
fn credit_convention_files(result: &mut PluginResult, settings: &EleventySettings, dirs: &Dirs) {
    let Dirs { input, data, .. } = dirs;
    result.replace_entry_patterns = true;
    result.accumulate_config_entry_patterns = true;
    let mut patterns = vec![under(data, DATA_FILES), under(input, TEMPLATE_DATA_FILES)];
    if settings.js_templates {
        patterns.push(under(input, JS_TEMPLATES));
    }
    for pattern in patterns {
        result.push_entry_export_credit(pattern.clone(), ALL_EXPORTS.iter().copied());
        result.push_entry_pattern(pattern);
    }
}

/// `pattern` below the root-relative directory `dir`.
fn under(dir: &Path, pattern: &str) -> String {
    if dir.as_os_str().is_empty() {
        pattern.to_owned()
    } else {
        format!(
            "{}/{pattern}",
            globset::escape(&config_parser::path_to_config_string(dir))
        )
    }
}

/// The lexical form of `path` relative to `root`. Eleventy reads a relative
/// path against the working directory, which is the project root. `None`
/// for a path outside the root.
pub(super) fn root_relative(root: &Path, path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            other => normalized.push(other),
        }
    }
    normalized.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// Make a copied script an entry point, or credit the package of a copied
/// path into `node_modules`.
fn credit_passthrough(result: &mut PluginResult, copied: &str, root: &Path) {
    if is_glob(copied) {
        // A glob keeps its characters, so it gets no lexical normalization.
        let pattern = copied.trim_start_matches("./");
        if let Some(package) = node_modules_package(Path::new(pattern)) {
            result.referenced_dependencies.push(package);
        } else if !pattern.starts_with("../") && !Path::new(pattern).is_absolute() {
            result.push_entry_pattern(pattern.to_owned());
        }
        return;
    }
    let Some(relative) = root_relative(root, Path::new(copied)) else {
        return;
    };
    if let Some(package) = node_modules_package(&relative) {
        result.referenced_dependencies.push(package);
        return;
    }
    if relative.as_os_str().is_empty() {
        return;
    }
    let escaped = globset::escape(&config_parser::path_to_config_string(&relative));
    if copied.ends_with('/') || crate::discover::project_read::is_probed_dir(&root.join(&relative))
    {
        result.push_entry_pattern(format!("{escaped}/**"));
    } else {
        result.push_entry_pattern(escaped);
    }
}

fn is_glob(value: &str) -> bool {
    value.contains(['*', '?', '[', '{'])
}

/// The package that a path into `node_modules` names, for example
/// `@scope/pkg` for `node_modules/@scope/pkg/dist/style.css`.
pub(super) fn node_modules_package(path: &Path) -> Option<String> {
    let mut segments = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(segment) => segment.to_str(),
            _ => None,
        })
        .skip_while(|segment| *segment != "node_modules")
        .skip(1);
    let first = segments.next()?;
    if first.starts_with('@') {
        let second = segments.next()?;
        Some(format!("{first}/{second}"))
    } else {
        Some(first.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(source: &str) -> EleventySettings {
        config_parser::ParsedConfigAst::with(
            source,
            Path::new("/project/eleventy.config.js"),
            read_settings,
        )
    }

    fn resolve(source: &str) -> PluginResult {
        EleventyPlugin.resolve_fixture(
            Path::new("/project/eleventy.config.js"),
            source,
            Path::new("/project"),
        )
    }

    fn sorted_entry_patterns(result: &PluginResult) -> Vec<String> {
        let mut patterns: Vec<String> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .collect();
        patterns.sort();
        patterns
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
    fn reads_each_form_of_the_config_export() {
        for source in [
            "module.exports = function () {};\nmodule.exports.config = { dir: { input: 'site' } };",
            "module.exports = function () {};\nexports.config = { dir: { input: 'site' } };",
            "const options = { dir: { input: 'site' } };\nexport { options as config };\nexport default function () {}",
        ] {
            assert_eq!(settings(source).input.as_deref(), Some("site"), "{source}");
        }
    }

    #[test]
    fn calls_on_other_receivers_are_not_config_calls() {
        let read = settings(
            r#"
            const other = { setInputDirectory() {}, addPassthroughCopy() {} };
            export default function (c) {
                c.setInputDirectory("content");
                other.setInputDirectory("archive");
                other.addPassthroughCopy("unused.js");
            }
            "#,
        );
        assert_eq!(read.input.as_deref(), Some("content"));
        assert!(read.passthrough.is_empty());
    }

    #[test]
    fn configured_dirs_replace_the_static_patterns() {
        let result =
            resolve(r#"export const config = { dir: { input: "content", data: "../_data" } };"#);
        assert!(result.replace_entry_patterns);
        assert_eq!(
            sorted_entry_patterns(&result),
            vec![
                "_data/**/*.{js,cjs,mjs}",
                "content/**/*.11ty.{js,cjs,mjs}",
                "content/**/*.11tydata.{js,cjs,mjs}",
            ]
        );
    }

    #[test]
    fn default_dirs_use_the_root() {
        let result = resolve("export default function (c) {}");
        assert_eq!(
            sorted_entry_patterns(&result),
            vec![
                "**/*.11ty.{js,cjs,mjs}",
                "**/*.11tydata.{js,cjs,mjs}",
                "_data/**/*.{js,cjs,mjs}",
            ]
        );
    }

    #[test]
    fn a_data_dir_equal_to_the_input_dir_keeps_every_script_of_it() {
        let result = resolve(r#"export const config = { dir: { data: "." } };"#);
        assert!(sorted_entry_patterns(&result).contains(&"**/*.{js,cjs,mjs}".to_owned()));
    }

    #[test]
    fn template_formats_without_js_templates_drop_the_template_pattern() {
        for source in [
            r#"export const config = { templateFormats: ["njk", "md"] };"#,
            r#"export const config = { templateFormats: "njk,md" };"#,
            r#"export default (c) => { c.setTemplateFormats(["njk"]); };"#,
        ] {
            assert!(!settings(source).js_templates, "{source}");
        }
        for source in [
            r#"export const config = { templateFormats: ["njk", "11ty.js"] };"#,
            "export const config = { templateFormats: FORMATS };",
            r#"export default (c) => { c.setTemplateFormats("njk"); c.addTemplateFormats("11ty.js"); };"#,
        ] {
            assert!(settings(source).js_templates, "{source}");
        }
    }

    #[test]
    fn passthrough_copies_become_entries_or_package_credits() {
        let result = resolve(
            r#"
            export default function (c) {
                c.addPassthroughCopy({ "./public/": "/" })
                    .addPassthroughCopy("./content/feed/pretty-atom-feed.js")
                    .addPassthroughCopy(["js/**/*.mjs"])
                    .addPassthroughCopy("node_modules/@scope/pkg/dist/a.js")
                    .addPassthroughCopy("./node_modules/prismjs/themes/")
                    .addPassthroughCopy("node_modules/pkg/../other/foo.js");
            }
            "#,
        );
        let patterns: Vec<String> = sorted_entry_patterns(&result)
            .into_iter()
            .filter(|pattern| !pattern.contains("11ty") && !pattern.starts_with("_data"))
            .collect();
        assert_eq!(
            patterns,
            vec![
                "content/feed/pretty-atom-feed.js",
                "js/**/*.mjs",
                "public/**"
            ]
        );
        let mut packages = result.referenced_dependencies;
        packages.sort();
        assert_eq!(packages, vec!["@scope/pkg", "other", "prismjs"]);
    }

    #[test]
    fn html_relative_passthrough_copies_only_referenced_files() {
        let read = settings(
            r#"export default (c) => { c.addPassthroughCopy("**/*.js", { mode: "html-relative" }); };"#,
        );
        assert!(read.passthrough.is_empty());
    }

    #[test]
    fn a_shadowed_config_file_gives_no_result() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("eleventy.config.js"), "export default {};").expect("write");
        let cjs = root.join("eleventy.config.cjs");
        std::fs::write(&cjs, "require('./old.cjs');").expect("write");
        let result = EleventyPlugin.resolve_fixture(&cjs, "require('./old.cjs');", root);
        assert!(result.always_used_files.is_empty());
        assert!(result.entry_patterns.is_empty());

        let js = root.join("eleventy.config.js");
        let result = EleventyPlugin.resolve_fixture(&js, "export default {};", root);
        assert_eq!(result.always_used_files, vec!["eleventy.config.js"]);
    }
}
