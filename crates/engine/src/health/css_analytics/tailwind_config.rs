//! The theme tokens that a Tailwind `@config` file reads.
//!
//! Tailwind 4 loads a configuration file only when a stylesheet names it with
//! `@config`. A plugin, a preset or a function in that file can read a `@theme`
//! token that no source file names. The Nuxt module for Tailwind also loads the
//! file by its name. A literal `theme` can name a token only as
//! text, for example `var(--color-brand)`.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use fallow_extract::JsText;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, AssignmentOperator, AssignmentTarget, BindingPattern,
    Declaration, ExportDefaultDeclarationKind, Expression, ImportDeclaration,
    ImportDeclarationSpecifier, ObjectPropertyKind, Program, Statement, UnaryOperator,
    VariableDeclaration,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::CssTokenSets;
use super::tailwind_directives::TailwindDirectives;
use crate::health::package_json::project_uses_nuxt_tailwind;

/// The theme reads of one configuration file.
#[derive(Debug, PartialEq, Eq)]
enum ConfigThemeReads {
    /// The file can read any token, or Fallow cannot read the file.
    Unknown,
    /// The file reads only the tokens that these strings name.
    Named(Vec<String>),
}

impl CssTokenSets {
    pub(super) fn record_tailwind_directives(&mut self, directives: TailwindDirectives, rel: &str) {
        self.has_opaque_theme_reader |= directives.has_plugin;
        self.tailwind_configs.extend(
            directives
                .configs
                .into_iter()
                .map(|path| (rel.to_owned(), path)),
        );
    }

    /// Credit the theme tokens that the loaded Tailwind config files read.
    pub(super) fn record_tailwind_configs(&mut self, root: &Path) {
        let mut configs: Vec<(PathBuf, String)> = std::mem::take(&mut self.tailwind_configs)
            .into_iter()
            .map(|(stylesheet, path)| {
                let stylesheet = root.join(stylesheet);
                (stylesheet.parent().unwrap_or(root).to_path_buf(), path)
            })
            .collect();
        if project_uses_nuxt_tailwind(root) {
            configs.extend(
                ["js", "cjs", "mjs", "ts", "mts", "cts"]
                    .into_iter()
                    .map(|extension| format!("./tailwind.config.{extension}"))
                    .filter(|name| root.join(name).is_file())
                    .map(|name| (root.to_path_buf(), name)),
            );
        }
        for (base, path) in configs {
            match config_theme_reads(root, &base, &path) {
                ConfigThemeReads::Unknown => self.has_opaque_theme_reader = true,
                ConfigThemeReads::Named(texts) => {
                    for text in texts {
                        self.theme_var_reads
                            .extend(custom_property_names(&text).map(str::to_owned));
                        // A theme prefix changes the name to `--tw-color-brand`.
                        self.apply_tokens.insert(text);
                    }
                }
            }
        }
    }
}

/// The theme reads of the file that `@config "<specifier>"` in the directory
/// `base` loads. Only a relative path inside `root` is read.
fn config_theme_reads(root: &Path, base: &Path, specifier: &str) -> ConfigThemeReads {
    config_file(root, base, specifier)
        .and_then(|path| {
            let source = std::fs::read_to_string(&path).ok()?;
            named_theme_reads(&path, &source)
        })
        .map_or(ConfigThemeReads::Unknown, ConfigThemeReads::Named)
}

/// The file that Tailwind loads for `specifier`. `None` when Fallow does not know
/// the file or does not read it.
fn config_file(root: &Path, base: &Path, specifier: &str) -> Option<PathBuf> {
    // Tailwind reads the index file of a directory path such as `./config/`.
    let names_directory = matches!(specifier.rsplit('/').next(), Some("" | "." | ".."));
    if !specifier.starts_with('.') || names_directory {
        return None;
    }
    let mut target = PathBuf::new();
    for component in base.join(specifier).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                target.pop();
            }
            other => target.push(other.as_os_str()),
        }
    }
    // Tailwind adds these extensions in this order.
    let file = ["", ".js", ".json", ".node", ".ts"]
        .into_iter()
        .find_map(|extension| {
            let mut path = target.clone().into_os_string();
            path.push(extension);
            let path = PathBuf::from(path);
            path.is_file().then_some(path)
        })?;
    // A symbolic link can point to a file outside the project.
    let is_in_project = file
        .canonicalize()
        .ok()?
        .starts_with(root.canonicalize().ok()?);
    is_in_project.then_some(file)
}

/// The strings of the theme, or `None` when the file can read other tokens.
fn named_theme_reads(path: &Path, source: &str) -> Option<Vec<String>> {
    let source_type = oxc_span::SourceType::from_path(path).ok()?;
    fallow_extract::parse_bounded(source, || {
        let allocator = oxc_allocator::Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        ConfigModule::default().read(&parsed.program)
    })
    .flatten()
}

/// The members of `tailwindcss/defaultTheme` that contain only literal values.
/// Another member can be a function that reads the theme, for example
/// `backgroundColor`.
const LITERAL_DEFAULT_THEME_MEMBERS: &[&str] = &[
    "animation",
    "borderRadius",
    "boxShadow",
    "fontFamily",
    "fontSize",
    "fontWeight",
    "keyframes",
    "letterSpacing",
    "lineHeight",
    "screens",
    "spacing",
];

/// A value from the data modules of Tailwind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TailwindData {
    /// Only literal values: `tailwindcss/colors` or a literal member of the
    /// default theme.
    Literal,
    /// The complete `tailwindcss/defaultTheme`.
    DefaultTheme,
}

impl TailwindData {
    fn of_module(specifier: &str) -> Option<Self> {
        match specifier.trim_end_matches(".js") {
            "tailwindcss/colors" => Some(Self::Literal),
            "tailwindcss/defaultTheme" => Some(Self::DefaultTheme),
            _ => None,
        }
    }

    fn member(self, name: &str) -> Option<Self> {
        match self {
            Self::Literal => Some(Self::Literal),
            Self::DefaultTheme => LITERAL_DEFAULT_THEME_MEMBERS
                .contains(&name)
                .then_some(Self::Literal),
        }
    }
}

#[derive(Default)]
struct ConfigModule<'b, 'a> {
    /// The top-level constants.
    constants: FxHashMap<&'b str, &'b Expression<'a>>,
    tailwind_data: FxHashMap<&'b str, TailwindData>,
    /// The constants that the theme uses. Each constant is read one time.
    read_constants: FxHashSet<&'b str>,
    strings: Vec<String>,
}

impl<'b, 'a> ConfigModule<'b, 'a> {
    fn read(mut self, program: &'b Program<'a>) -> Option<Vec<String>> {
        let mut exported = None;
        for statement in &program.body {
            let export = match statement {
                Statement::VariableDeclaration(declaration) => {
                    self.add_constants(declaration)?;
                    None
                }
                Statement::ExportDeclaration(export) => {
                    if let Declaration::VariableDeclaration(declaration) = &export.declaration {
                        self.add_constants(declaration)?;
                    }
                    None
                }
                Statement::ImportDeclaration(import) => {
                    self.add_import(import);
                    None
                }
                Statement::ExportDefaultDeclaration(export) => Some(default_export(export)?),
                Statement::ExpressionStatement(statement) => {
                    Some(module_exports(&statement.expression)?)
                }
                Statement::EmptyStatement(_)
                | Statement::FunctionDeclaration(_)
                | Statement::TSTypeAliasDeclaration(_)
                | Statement::TSInterfaceDeclaration(_) => None,
                // Another statement can change the exported object.
                _ => return None,
            };
            if export.is_some() && std::mem::replace(&mut exported, export).is_some() {
                return None;
            }
        }
        self.read_config(exported?)?;
        Some(self.strings)
    }

    fn add_import(&mut self, import: &'b ImportDeclaration<'a>) {
        let Some(data) = TailwindData::of_module(&import.source.value.text()) else {
            return;
        };
        for specifier in import.specifiers.iter().flatten() {
            let data = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    data.member(&specifier.imported.name())
                }
                _ => Some(data),
            };
            if let Some(data) = data {
                self.tailwind_data
                    .insert(specifier.local().name.as_str(), data);
            }
        }
    }

    /// Record the constants of a declaration. `None` when a value can change
    /// the exported object, for example `Object.assign(config, other)`.
    fn add_constants(&mut self, declaration: &'b VariableDeclaration<'a>) -> Option<()> {
        for declarator in &declaration.declarations {
            let init = declarator.init.as_ref();
            if init.is_some_and(|init| !is_inert(init)) {
                return None;
            }
            match &declarator.id {
                BindingPattern::BindingIdentifier(identifier) => {
                    if let Some(init) = init.filter(|_| declaration.kind.is_const()) {
                        self.constants.insert(identifier.name.as_str(), init);
                    }
                }
                BindingPattern::ObjectPattern(pattern) if pattern.rest.is_none() => {
                    let data = init.and_then(required_tailwind_data);
                    for property in &pattern.properties {
                        let BindingPattern::BindingIdentifier(local) = &property.value else {
                            return None;
                        };
                        let name = property.key.static_name()?;
                        if let Some(data) = data.and_then(|data| data.member(name.as_str()?)) {
                            self.tailwind_data.insert(local.name.as_str(), data);
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    /// Read the exported configuration object. Only `theme`, `plugins` and
    /// `presets` can read a token.
    fn read_config(&mut self, exported: &'b Expression<'a>) -> Option<()> {
        let mut config = exported.get_inner_expression();
        // The number of steps stops a constant that names itself.
        for _ in 0..=self.constants.len() {
            let Expression::Identifier(identifier) = config else {
                break;
            };
            config = self
                .constants
                .get(identifier.name.as_str())?
                .get_inner_expression();
        }
        let Expression::ObjectExpression(object) = config else {
            return None;
        };
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return None;
            };
            match property.key.static_name()?.as_str()? {
                "theme" => self.read_value(&property.value)?,
                "plugins" | "presets" => match property.value.get_inner_expression() {
                    Expression::ArrayExpression(list) if list.elements.is_empty() => {}
                    _ => return None,
                },
                _ if is_inert(&property.value) => {}
                _ => return None,
            }
        }
        Some(())
    }

    /// Record the strings of a literal theme value. `None` for a value that is
    /// not literal, such as a function.
    fn read_value(&mut self, value: &'b Expression<'a>) -> Option<()> {
        let value = value.get_inner_expression();
        if let Some(data) = self.tailwind_data_of(value) {
            return (data == TailwindData::Literal).then_some(());
        }
        match value {
            Expression::StringLiteral(literal) => self.read_string(&literal.value.text()),
            // `var(--${name})` names a token that no text contains.
            Expression::TemplateLiteral(template) if template.expressions.is_empty() => template
                .quasis
                .iter()
                .try_for_each(|quasi| self.read_string(&quasi.value.cooked.as_ref()?.text())),
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => Some(()),
            Expression::UnaryExpression(unary) => self.read_value(&unary.argument),
            Expression::ArrayExpression(list) => {
                list.elements.iter().try_for_each(|element| match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        self.read_value(&spread.argument)
                    }
                    ArrayExpressionElement::Elision(_) => Some(()),
                    element => self.read_value(element.as_expression()?),
                })
            }
            Expression::ObjectExpression(object) => {
                object
                    .properties
                    .iter()
                    .try_for_each(|property| match property {
                        ObjectPropertyKind::ObjectProperty(property) => {
                            property.key.static_name()?;
                            self.read_value(&property.value)
                        }
                        ObjectPropertyKind::MethodProperty(_) => None,
                        ObjectPropertyKind::SpreadProperty(spread) => {
                            self.read_value(&spread.argument)
                        }
                    })
            }
            // A member reads a part of the object, so all strings of the object count.
            Expression::StaticMemberExpression(member) => self.read_value(&member.object),
            Expression::ComputedMemberExpression(member) if is_inert(&member.expression) => {
                self.read_value(&member.object)
            }
            Expression::Identifier(identifier) => {
                let name = identifier.name.as_str();
                if name == "undefined" || self.read_constants.contains(name) {
                    return Some(());
                }
                let constant = *self.constants.get(name)?;
                self.read_constants.insert(name);
                self.read_value(constant)
            }
            _ => None,
        }
    }

    /// The Tailwind data that `value` names, for example `colors` or
    /// `defaultTheme.fontFamily`.
    fn tailwind_data_of(&self, value: &Expression<'a>) -> Option<TailwindData> {
        match value.get_inner_expression() {
            Expression::Identifier(identifier) => {
                self.tailwind_data.get(identifier.name.as_str()).copied()
            }
            Expression::StaticMemberExpression(member) => self
                .tailwind_data_of(&member.object)?
                .member(member.property.name.as_str()),
            other => required_tailwind_data(other),
        }
    }

    /// `theme(colors.brand)` in a string reads a token by its JavaScript name.
    /// Fallow does not translate that name, so the string can read any token.
    fn read_string(&mut self, text: &str) -> Option<()> {
        if text.contains("theme(") {
            return None;
        }
        if text.contains("--") {
            self.strings.push(text.to_owned());
        }
        Some(())
    }
}

/// Whether the evaluation of `value` changes no object. A `require` of a module
/// is inert, because the module has no access to the constants of the file.
fn is_inert(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::Identifier(_)
        | Expression::ImportMeta(_)
        | Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_) => true,
        Expression::TemplateLiteral(template) => template.expressions.iter().all(is_inert),
        Expression::UnaryExpression(unary) => {
            unary.operator != UnaryOperator::Delete && is_inert(&unary.argument)
        }
        Expression::BinaryExpression(binary) => is_inert(&binary.left) && is_inert(&binary.right),
        Expression::LogicalExpression(logical) => {
            is_inert(&logical.left) && is_inert(&logical.right)
        }
        Expression::ConditionalExpression(condition) => {
            is_inert(&condition.test)
                && is_inert(&condition.consequent)
                && is_inert(&condition.alternate)
        }
        Expression::ArrayExpression(list) => list.elements.iter().all(|element| match element {
            ArrayExpressionElement::SpreadElement(spread) => is_inert(&spread.argument),
            ArrayExpressionElement::Elision(_) => true,
            element => element.as_expression().is_some_and(is_inert),
        }),
        Expression::ObjectExpression(object) => {
            object.properties.iter().all(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    property.key.static_name().is_some() && is_inert(&property.value)
                }
                ObjectPropertyKind::MethodProperty(property) => {
                    property.key.static_name().is_some()
                }
                ObjectPropertyKind::SpreadProperty(spread) => is_inert(&spread.argument),
            })
        }
        Expression::StaticMemberExpression(member) => is_inert(&member.object),
        Expression::ComputedMemberExpression(member) => {
            is_inert(&member.object) && is_inert(&member.expression)
        }
        other => required_module(other).is_some(),
    }
}

fn default_export<'b, 'a>(
    export: &'b oxc_ast::ast::ExportDefaultDeclaration<'a>,
) -> Option<&'b Expression<'a>> {
    match &export.declaration {
        ExportDefaultDeclarationKind::FunctionDeclaration(_)
        | ExportDefaultDeclarationKind::ClassDeclaration(_)
        | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => None,
        declaration => declaration.as_expression(),
    }
}

/// The value of `module.exports = <value>`.
fn module_exports<'b, 'a>(expression: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::AssignmentExpression(assignment) = expression else {
        return None;
    };
    let AssignmentTarget::StaticMemberExpression(member) = &assignment.left else {
        return None;
    };
    (assignment.operator == AssignmentOperator::Assign
        && member.property.name == "exports"
        && member.object.is_specific_id("module"))
    .then_some(&assignment.right)
}

/// The specifier of `require("<specifier>")`.
fn required_module<'b>(value: &'b Expression<'_>) -> Option<Cow<'b, str>> {
    let Expression::CallExpression(call) = value.get_inner_expression() else {
        return None;
    };
    match call.arguments.as_slice() {
        [Argument::StringLiteral(specifier)] if call.callee.is_specific_id("require") => {
            Some(specifier.value.text())
        }
        _ => None,
    }
}

fn required_tailwind_data(value: &Expression<'_>) -> Option<TailwindData> {
    TailwindData::of_module(&required_module(value)?)
}

/// The names of the custom properties in `text`, without the leading dashes.
fn custom_property_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')))
        .filter_map(|word| word.strip_prefix("--"))
        .filter(|name| !name.is_empty())
}
