use std::borrow::Cow;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::DynamicImportInfo;
use crate::function_body::BodyRef;
use crate::js_text::JsText;
use fallow_types::extract::{DeclarationScope, ImportInfo, ImportLoadKind, ImportedName};

use super::super::helpers::is_meta_url_arg;
use super::super::{ModuleInfoExtractor, PackageResolutionHelper};
use super::visit_module_require::{REQUIRE, is_this_file_create_require_call};
use super::{
    StaticPackageLoopBindings, for_of_binding_name, object_values_or_entries_argument_name,
};

/// The object of a `<object>.resolve` callee.
fn resolve_callee_object<'b, 'a>(expr: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::StaticMemberExpression(member) = expr else {
        return None;
    };
    (member.property.name == "resolve").then_some(&member.object)
}

fn is_require_identifier(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::Identifier(object) if object.name == REQUIRE)
}

/// Whether `expr` is `import.meta.resolve`. Code cannot rebind `import.meta`,
/// so no shadow check applies.
fn is_import_meta_resolve_callee(expr: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = expr else {
        return false;
    };
    matches!(member.object, Expression::ImportMeta(_)) && member.property.name == "resolve"
}

/// The value of a string literal or of a template literal without expressions.
fn static_string_argument<'a>(argument: &'a Argument<'_>) -> Option<Cow<'a, str>> {
    match argument {
        Argument::StringLiteral(lit) => Some(lit.value.text()),
        Argument::TemplateLiteral(tpl) if tpl.expressions.is_empty() => tpl
            .quasis
            .first()
            .and_then(|quasi| quasi.value.cooked)
            .map(JsText::text),
        _ => None,
    }
}

/// Whether the program has top-level import or export syntax, the rule that
/// TypeScript uses to treat a file as a module and not as a script.
/// `export as namespace` alone does not make a module file.
pub(super) fn program_has_module_syntax(program: &Program<'_>) -> bool {
    program.body.iter().any(|statement| match statement {
        Statement::TSNamespaceExportDeclaration(_) => false,
        Statement::TSImportEqualsDeclaration(decl) => matches!(
            decl.module_reference,
            TSModuleReference::ExternalModuleReference(_)
        ),
        _ => statement.is_module_declaration(),
    })
}

/// How TypeScript treats the program's top-level declarations in the global
/// scope.
///
/// A module file (top-level import or export, see
/// [`program_has_module_syntax`]) has [`DeclarationScope::Global`] when it
/// carries a top-level `declare global` or string-named `declare module`
/// block, and [`DeclarationScope::Module`] otherwise. A script file (no
/// top-level import or export) has [`DeclarationScope::AmbientScript`] when it
/// has no directives, no runtime statements, and at least one ambient or
/// global type declaration; otherwise it has [`DeclarationScope::Global`].
pub(super) fn program_declaration_scope(
    program: &Program<'_>,
    is_module_file: bool,
) -> DeclarationScope {
    if is_module_file {
        let has_global_block = program.body.iter().any(|statement| {
            matches!(
                statement,
                Statement::TSGlobalDeclaration(_) | Statement::TSExternalModuleDeclaration(_)
            )
        });
        return if has_global_block {
            DeclarationScope::Global
        } else {
            DeclarationScope::Module
        };
    }
    if program_is_ambient_script(program) {
        DeclarationScope::AmbientScript
    } else {
        DeclarationScope::Global
    }
}

fn program_is_ambient_script(program: &Program<'_>) -> bool {
    if !program.directives.is_empty() {
        return false;
    }
    let mut has_declaration = false;
    for statement in &program.body {
        if matches!(statement, Statement::EmptyStatement(_)) {
            continue;
        }
        if !statement_is_ambient_declaration(statement) {
            return false;
        }
        has_declaration = true;
    }
    has_declaration
}

fn statement_is_ambient_declaration(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::TSNamespaceExportDeclaration(_)
        | Statement::TSGlobalDeclaration(_)
        | Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_) => true,
        Statement::TSExternalModuleDeclaration(module) => module.declare,
        Statement::VariableDeclaration(var) => var.declare,
        Statement::FunctionDeclaration(func) => func.declare,
        Statement::ClassDeclaration(class) => class.declare,
        Statement::TSEnumDeclaration(enumd) => enumd.declare,
        Statement::TSNamespaceDeclaration(namespace) => namespace_is_purely_ambient(namespace),
        _ => false,
    }
}

/// Whether a `namespace` declaration emits no JavaScript: either it carries
/// `declare`, or every statement in its body is an interface, a type alias, or
/// a nested non-instantiated namespace. TypeScript emits a runtime IIFE for a
/// non-`declare` namespace that holds `declare` members or an empty `;`.
fn namespace_is_purely_ambient(namespace: &TSNamespaceDeclaration<'_>) -> bool {
    if namespace.declare {
        return true;
    }
    match &namespace.body {
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            namespace_is_purely_ambient(inner)
        }
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            block.directives.is_empty() && block.body.iter().all(namespace_stmt_is_non_instantiated)
        }
    }
}

fn namespace_stmt_is_non_instantiated(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::TSInterfaceDeclaration(_) | Statement::TSTypeAliasDeclaration(_) => true,
        Statement::TSNamespaceDeclaration(inner) => {
            !inner.declare && namespace_is_purely_ambient(inner)
        }
        Statement::ExportDeclaration(export) => match &export.declaration {
            Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_) => true,
            Declaration::TSNamespaceDeclaration(inner) => {
                !inner.declare && namespace_is_purely_ambient(inner)
            }
            _ => false,
        },
        _ => false,
    }
}

impl ModuleInfoExtractor {
    /// Record the `path` and `types` triple-slash directives of the program.
    ///
    /// A `types` directive loads the type declarations of a package, like
    /// `import type {} from "pkg"`. A type-only side-effect import credits the
    /// package and keeps the `import type` rules for the dependency checks.
    pub(super) fn record_triple_slash_references(&mut self, program: &Program<'_>) {
        self.triple_slash_reference_paths = triple_slash_reference_paths(program);
        for directive in triple_slash_type_references(program) {
            self.push_import(
                ImportInfo::new(directive.package, ImportedName::SideEffect, String::new())
                    .with_spans(
                        directive.span,
                        directive.value_span,
                        oxc_span::Span::default(),
                    )
                    .with_type_only(true),
            );
        }
    }
}

/// End byte offset of the leading comment zone before the first directive or
/// statement. TypeScript only honors triple-slash directives in this zone.
fn leading_comment_end(program: &Program<'_>) -> u32 {
    [
        program
            .directives
            .first()
            .map(|directive| directive.span.start),
        program.body.first().map(|statement| statement.span().start),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(program.span.end)
}

/// The `path` values of every leading `/// <reference path="..." />` directive
/// in the program, in source order. `types`, `lib` and `no-default-lib`
/// directives name packages or compiler settings, not files, and are skipped.
fn triple_slash_reference_paths(program: &Program<'_>) -> Vec<String> {
    let leading_end = leading_comment_end(program);
    program
        .comments
        .iter()
        .take_while(|comment| comment.span.end <= leading_end)
        .filter(|comment| comment.is_line())
        .filter_map(|comment| {
            reference_directive_path(comment.content_span().source_text(program.source_text))
        })
        .collect()
}

/// The `types` value that names the Node.js type declarations.
const NODE_TYPES_REFERENCE: &str = "node";

/// A package named by a `/// <reference types="..." />` directive.
struct TypeReferenceDirective {
    package: String,
    /// Span of the whole directive comment.
    span: Span,
    /// Span of the `types` value.
    value_span: Span,
}

/// Every package that a `/// <reference types="..." />` directive at the top
/// of the program names, in source order.
///
/// TypeScript reads a triple-slash directive only in the comments before the
/// first statement or directive prologue, so a directive after code is an
/// ordinary comment. A `types` value that starts with `.` or `/` names a
/// file, not a package, and is skipped.
///
/// `types="node"` is skipped too. TypeScript resolves it to `@types/node`,
/// which the dependency checks always credit as an ambient type package. No
/// manifest lists a package named `node`, so an import of it would only add a
/// false unlisted dependency when `@types/node` comes from a hoisted install.
fn triple_slash_type_references(program: &Program<'_>) -> Vec<TypeReferenceDirective> {
    let leading_end = leading_comment_end(program);
    program
        .comments
        .iter()
        .take_while(|comment| comment.span.end <= leading_end)
        .filter(|comment| comment.is_line())
        .filter_map(|comment| {
            let content_span = comment.content_span();
            let content = content_span.source_text(program.source_text);
            let (value, offset) = reference_directive_attribute(content, "types")?;
            if value.starts_with('.') || value.starts_with('/') || value == NODE_TYPES_REFERENCE {
                return None;
            }
            let start = content_span.start + u32::try_from(offset).ok()?;
            let end = start + u32::try_from(value.len()).ok()?;
            Some(TypeReferenceDirective {
                package: value.to_string(),
                span: comment.span,
                value_span: Span::new(start, end),
            })
        })
        .collect()
}

/// Parse the content of a line comment (the text after `//`) as a
/// `/ <reference path="..." />` directive and return its `path` value.
fn reference_directive_path(content: &str) -> Option<String> {
    reference_directive_attribute(content, "path").map(|(path, _)| path.to_string())
}

/// Parse the content of a line comment (the text after `//`) as a
/// `/ <reference ... />` directive. Return the trimmed, non-empty value of
/// the `name` attribute and its byte offset in `content`.
fn reference_directive_attribute<'c>(content: &'c str, name: &str) -> Option<(&'c str, usize)> {
    let rest = content.strip_prefix('/')?.trim_start();
    let attributes = rest.strip_prefix("<reference")?;
    if !attributes.starts_with(char::is_whitespace) {
        return None;
    }
    let mut search = attributes;
    while let Some(index) = search.find(name) {
        let preceded_by_space = search[..index]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        let after = &search[index + name.len()..];
        if preceded_by_space && let Some(value) = after.trim_start().strip_prefix('=') {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let value = &value[quote.len_utf8()..];
            let end = value.find(quote)?;
            let raw = &value[..end];
            let leading = raw.len() - raw.trim_start().len();
            let attribute = raw.trim();
            if attribute.is_empty() {
                return None;
            }
            let offset = content.len() - value.len() + leading;
            return Some((attribute, offset));
        }
        search = after;
    }
    None
}

/// The package that a resolution specifier names: everything before the
/// first `/`, or before the second `/` for a scoped package. A subpath, such
/// as `pkg/lib/tsc`, resolves inside the package, so it names `pkg` too.
pub(super) fn package_from_resolution_specifier(specifier: &str) -> Option<String> {
    if !is_package_resolution_specifier(specifier) {
        return None;
    }
    package_name_from_specifier(specifier)
}

/// The package of a specifier that names the package root: a bare package
/// name or `<pkg>/package.json`.
///
/// A path alias, such as `@/lib/x` or `src/lib/x` with a `baseUrl`, can look
/// like a package subpath. A resolve call does not go through the resolver,
/// so only a root specifier is sure enough to be an unlisted-dependency site.
fn package_root_from_resolution_specifier(specifier: &str) -> Option<String> {
    let package_name = package_from_resolution_specifier(specifier)?;
    let suffix = specifier
        .strip_prefix(package_name.as_str())
        .unwrap_or_default();
    (suffix.is_empty() || suffix == "/package.json").then_some(package_name)
}

fn is_package_resolution_specifier(specifier: &str) -> bool {
    if specifier.is_empty()
        || specifier.starts_with('.')
        || specifier.starts_with('/')
        || specifier.starts_with('#')
        || specifier.starts_with('$')
        || specifier.contains('\\')
        || specifier.contains(' ')
        || specifier.contains('?')
        || specifier.contains('!')
        || specifier.contains(':')
    {
        return false;
    }
    specifier
        .bytes()
        .any(|b| b.is_ascii_alphabetic() || b == b'@')
}

fn package_name_from_specifier(specifier: &str) -> Option<String> {
    if specifier.starts_with('@') {
        let mut parts = specifier.split('/');
        let scope = parts.next()?;
        let package = parts.next()?;
        if package.is_empty() {
            return None;
        }
        return Some(format!("{scope}/{package}"));
    }

    specifier
        .split('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// Every string value that `expr` can have, when each value is a string
/// literal: a literal, or a `?:`, `||` or `??` expression whose branches are
/// such values, as in `const c = native ? 'pkg' : '@scope/pkg-wasm'`.
///
/// The test of a `?:` expression does not matter. A branch with any other
/// value makes the result unknown, so the function gives `None`.
fn string_literal_alternatives(expr: &Expression<'_>) -> Option<Vec<String>> {
    match expr.without_parentheses() {
        Expression::StringLiteral(lit) => Some(vec![lit.value.text().into_owned()]),
        Expression::ConditionalExpression(cond) => {
            let mut values = string_literal_alternatives(&cond.consequent)?;
            values.extend(string_literal_alternatives(&cond.alternate)?);
            Some(values)
        }
        Expression::LogicalExpression(logical)
            if matches!(
                logical.operator,
                LogicalOperator::Or | LogicalOperator::Coalesce
            ) =>
        {
            let mut values = string_literal_alternatives(&logical.left)?;
            values.extend(string_literal_alternatives(&logical.right)?);
            Some(values)
        }
        _ => None,
    }
}

fn package_values_from_raw_values(values: &[String]) -> Vec<String> {
    values
        .iter()
        .filter_map(|value| package_from_resolution_specifier(value))
        .collect()
}

fn static_object_string_property_values(
    obj: &ObjectExpression<'_>,
) -> FxHashMap<String, Vec<String>> {
    let mut values = FxHashMap::default();
    collect_static_object_string_property_values(obj, &mut values);
    values
}

fn collect_static_object_string_property_values(
    obj: &ObjectExpression<'_>,
    values: &mut FxHashMap<String, Vec<String>>,
) {
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else {
            continue;
        };
        let Some(key_name) = prop.key.static_name() else {
            continue;
        };
        match &prop.value {
            Expression::StringLiteral(lit) => {
                values
                    .entry(key_name.text().into_owned())
                    .or_default()
                    .push(lit.value.text().into_owned());
            }
            Expression::ObjectExpression(child) => {
                collect_static_object_string_property_values(child, values);
            }
            _ => {}
        }
    }
}

/// The path segment that leads to the installed binaries of a package manager.
const NODE_MODULES_BIN: &str = "node_modules/.bin/";

/// The binary names in each `node_modules/.bin/<name>` path segment of `text`.
///
/// The segment must start the text or follow a character that cannot be part
/// of a directory name, such as `/`, a space or a quote. The name ends at the
/// first character that a binary name does not use, such as `/`, a space or a
/// quote. A segment without a name gives nothing.
fn bin_names_in_text(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(NODE_MODULES_BIN)
        .filter(|(start, _)| {
            text[..*start]
                .chars()
                .next_back()
                .is_none_or(|prev| !is_bin_name_char(prev))
        })
        .filter_map(|(start, _)| {
            let rest = &text[start + NODE_MODULES_BIN.len()..];
            let end = rest
                .find(|ch: char| !is_bin_name_char(ch))
                .unwrap_or(rest.len());
            let name = &rest[..end];
            (!name.is_empty()).then_some(name)
        })
}

fn is_bin_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '+' | '@')
}

/// The static part of a `new URL()` path: the full text of a string literal,
/// or the text of a template literal up to the last `/` before the first
/// `${}`. A template such as `./node_modules/pkg/${name}.svg` gives
/// `./node_modules/pkg/`, so only a complete package name is used.
fn static_new_url_path<'a>(arg: &'a Argument<'_>) -> Option<Cow<'a, str>> {
    match arg {
        Argument::StringLiteral(path) => Some(path.value.text()),
        Argument::TemplateLiteral(tpl) => {
            let first = tpl.quasis.first()?.value.raw.as_str();
            if tpl.expressions.is_empty() {
                return Some(Cow::Borrowed(first));
            }
            let end = first.rfind('/')? + 1;
            Some(Cow::Borrowed(&first[..end]))
        }
        _ => None,
    }
}

impl ModuleInfoExtractor {
    /// Credit the package that `new URL("./node_modules/<pkg>/...", import.meta.url)`
    /// locates. The path is a string literal or a template literal. The path names a file or a directory of the installed package,
    /// so the code uses the package without an import.
    pub(super) fn record_new_url_package_reference(&mut self, expr: &NewExpression<'_>) {
        if let Expression::Identifier(callee) = &expr.callee
            && callee.name == "URL"
            && expr.arguments.len() == 2
            && is_meta_url_arg(&expr.arguments[1])
            && let Some(path) = expr.arguments.first().and_then(static_new_url_path)
            && (path.starts_with("./")
                || path.starts_with("../")
                || path.starts_with("node_modules/"))
            && let Some(package_name) = crate::node_modules_path::package(&path)
        {
            self.push_package_path_references(vec![package_name]);
        }
    }

    /// Whether `callee` is `require.resolve` on the `require` of the module.
    ///
    /// A parameter or a declaration named `require` in a nested scope, such
    /// as `function f(require) { require.resolve('./x') }`, is some other
    /// function, so its calls reference nothing. A module-level
    /// `const require = createRequire(...)` stays the module `require`: it
    /// resolves relative to the same file. In a nested scope, only a binding
    /// of `createRequire(<this file>)` stays the module `require`; the scope
    /// does not record it as a shadow. The inline call and a binding with
    /// another name are the same function, and a shadow of the name `require`
    /// does not affect them.
    fn is_module_require_resolve(&self, callee: &Expression<'_>) -> bool {
        resolve_callee_object(callee).is_some_and(|object| {
            (is_require_identifier(object) && !self.nested_scope_shadows(REQUIRE))
                || self.is_this_file_require(object)
        })
    }

    /// The specifier of a `require.resolve("<specifier>")` call.
    pub(super) fn required_file_specifier<'b>(
        &self,
        expr: &'b Expression<'_>,
    ) -> Option<Cow<'b, str>> {
        let Expression::CallExpression(call) = expr.get_inner_expression() else {
            return None;
        };
        self.is_module_require_resolve(&call.callee)
            .then(|| call.arguments.first().and_then(static_string_argument))
            .flatten()
    }

    pub(super) fn record_static_package_values(&mut self, name: &str, init: &Expression<'_>) {
        if let Some(values) = string_literal_alternatives(init) {
            self.static_string_bindings.insert(name.to_string(), values);
            return;
        }
        match init {
            Expression::ArrayExpression(array) => {
                let values: Vec<String> = array
                    .elements
                    .iter()
                    .filter_map(|element| match element {
                        ArrayExpressionElement::StringLiteral(lit) => {
                            Some(lit.value.text().into_owned())
                        }
                        _ => None,
                    })
                    .collect();
                if !values.is_empty() {
                    self.static_string_arrays.insert(name.to_string(), values);
                }
            }
            Expression::ObjectExpression(obj) => {
                let values = static_object_string_property_values(obj);
                if !values.is_empty() {
                    self.static_object_property_values
                        .insert(name.to_string(), values);
                }
            }
            _ => {}
        }
    }

    pub(super) fn try_record_package_path_reference(&mut self, call: &CallExpression<'_>) {
        if (self.is_module_require_resolve(&call.callee)
            || is_import_meta_resolve_callee(&call.callee))
            && let Some(arg) = call.arguments.first()
        {
            let references = self.package_references_from_argument(arg);
            self.push_package_path_references(references);
            self.try_record_package_resolve_site(call);
            self.try_record_package_resolve_specifier(arg, call.span);
        }

        if let Expression::Identifier(callee) = &call.callee
            && let Some(helper) = self
                .package_resolution_function_args
                .get(callee.name.as_str())
                .copied()
            && !self.package_resolution_helper_is_shadowed(callee.name.as_str(), helper.scope_depth)
            && let Some(arg) = call.arguments.get(helper.arg_index)
        {
            let references = self.package_references_from_argument(arg);
            self.push_package_path_references(references);
        }
    }

    /// Whether a nested binding deeper than `scope_depth` shadows `name`.
    fn package_resolution_helper_is_shadowed(&self, name: &str, scope_depth: usize) -> bool {
        self.scoped_direct_object_binding_roots
            .iter()
            .enumerate()
            .skip(scope_depth)
            .any(|(index, roots)| {
                roots.contains(name)
                    && !self
                        .direct_object_binding_branch_scopes
                        .iter()
                        .any(|branch| branch.index == index)
            })
    }

    /// Record a `const` that holds a function, such as
    /// `const root = (name) => import.meta.resolve(name)`, as a resolver
    /// function when it resolves one of its parameters.
    pub(super) fn record_package_resolution_const(&mut self, name: &str, init: &Expression<'_>) {
        match init.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => self
                .record_package_resolution_function_arg(
                    name,
                    &arrow.params,
                    BodyRef::arrow(&arrow.body),
                ),
            Expression::FunctionExpression(function) => {
                if let Some(body) = function.body.as_deref() {
                    self.record_package_resolution_function_arg(
                        name,
                        &function.params,
                        BodyRef::Block(body),
                    );
                }
            }
            _ => {}
        }
    }

    /// Record `name` as a resolver function when its body resolves one of its
    /// parameters.
    pub(super) fn record_package_resolution_function_arg(
        &mut self,
        name: &str,
        params: &FormalParameters<'_>,
        body: BodyRef<'_, '_>,
    ) {
        if let Some(arg_index) = package_resolution_arg_index(
            params,
            body,
            &self.package_resolution_function_args,
            &self.create_require_aliases,
            &self.module_require_aliases,
        ) {
            self.package_resolution_function_args.insert(
                name.to_string(),
                PackageResolutionHelper {
                    arg_index,
                    scope_depth: self.scoped_direct_object_binding_roots.len(),
                },
            );
        }
    }

    /// Record the site of a direct `require.resolve('pkg')` call.
    ///
    /// The argument is a string literal or a template literal without
    /// expressions, so the call names the package at a known location. The
    /// specifier must name the package root, see
    /// [`package_root_from_resolution_specifier`]. A call
    /// with a second argument (the `paths` option) resolves from other
    /// directories and gets no site. Names from resolver functions, loop
    /// bindings and static tables also get no site: they only credit the
    /// dependency.
    fn try_record_package_resolve_site(&mut self, call: &CallExpression<'_>) {
        if call.arguments.len() != 1 {
            return;
        }
        let Some(package_name) = call
            .arguments
            .first()
            .and_then(static_string_argument)
            .and_then(|specifier| package_root_from_resolution_specifier(&specifier))
        else {
            return;
        };
        self.package_resolve_sites.push((package_name, call.span));
    }

    /// Record the raw non-relative literal specifier of a direct
    /// `require.resolve(...)` or `import.meta.resolve(...)` call, keeping
    /// subpaths and options arguments for package-level policy checks.
    fn try_record_package_resolve_specifier(&mut self, arg: &Argument<'_>, span: Span) {
        let Some(specifier) = static_string_argument(arg) else {
            return;
        };
        if specifier.is_empty()
            || specifier == "."
            || specifier == ".."
            || specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier.starts_with('\\')
        {
            return;
        }
        self.package_resolve_specifiers
            .push((specifier.into_owned(), span));
    }

    /// Record `require.resolve('./file')` as a reference to a project file.
    ///
    /// The call returns a path, and code hands that path to a consumer that
    /// static analysis cannot follow, such as a webpack module replacement or
    /// a worker. That consumer uses the whole module, so the edge credits every
    /// export. The call does not load the module, so the edge is a path
    /// reference and never closes a cycle.
    ///
    /// The argument is a string literal or a template literal without
    /// expressions. A call with a second argument (the `paths` option)
    /// resolves from other directories, so it is not recorded. The reference
    /// is speculative: a target that is not on disk, such as build output or a
    /// native addon, is dropped and does not become an unresolved import.
    pub(super) fn try_record_relative_require_resolve(&mut self, call: &CallExpression<'_>) {
        if !self.is_module_require_resolve(&call.callee) || call.arguments.len() != 1 {
            return;
        }
        let Some(source) = call.arguments.first().and_then(static_string_argument) else {
            return;
        };
        if !(source.starts_with("./") || source.starts_with("../")) {
            return;
        }
        self.dynamic_imports.push(DynamicImportInfo {
            source: source.to_string(),
            span: call.span,
            destructured_names: Vec::new(),
            destructured_locals: Vec::new(),
            local_name: Some(String::new()),
            is_speculative: true,
            value_escapes: false,
        });
        self.mark_import_load_kind(call.span, ImportLoadKind::PathReference);
    }

    /// Record the package that a module augmentation names.
    ///
    /// TypeScript treats `declare module 'pkg' { ... }` as an augmentation
    /// only in a module file, and there `pkg` must resolve. So the declaration
    /// is a type-only use of the package. In a script file the same syntax
    /// declares an ambient module, which uses nothing. A wildcard pattern such
    /// as `'*.svg'` and a relative path name no package.
    pub(super) fn record_module_augmentation(&mut self, decl: &TSExternalModuleDeclaration<'_>) {
        if !self
            .flags
            .contains(crate::visitor::VisitorFlags::IS_MODULE_FILE)
            || self.ambient_module_depth > 0
            || decl.body.is_none()
        {
            return;
        }
        let specifier = &*decl.id.value.text();
        if specifier.contains('*') || !is_package_resolution_specifier(specifier) {
            return;
        }
        if let Some(package_name) = package_name_from_specifier(specifier)
            && !self.type_package_references.contains(&package_name)
        {
            self.type_package_references.push(package_name);
        }
    }

    /// Record the binary name of each `node_modules/.bin/<name>` path in the
    /// text of a string literal or a template quasi.
    ///
    /// Code hands such a path to a consumer that static analysis cannot
    /// follow, such as a child process. The analysis maps the name to the
    /// package that declares the binary and credits that package.
    pub(super) fn record_bin_path_references(&mut self, text: &str) {
        if text.len() < NODE_MODULES_BIN.len() {
            return;
        }
        for name in bin_names_in_text(text) {
            if !self.bin_path_references.iter().any(|known| known == name) {
                self.bin_path_references.push(name.to_string());
            }
        }
    }

    pub(in crate::visitor) fn push_package_path_references(&mut self, references: Vec<String>) {
        for package_name in references {
            if !self.package_path_references.contains(&package_name) {
                self.package_path_references.push(package_name);
            }
        }
    }

    fn package_references_from_argument(&self, arg: &Argument<'_>) -> Vec<String> {
        match arg {
            Argument::StringLiteral(lit) => package_from_resolution_specifier(&lit.value.text())
                .into_iter()
                .collect(),
            Argument::TemplateLiteral(tpl) => self.package_references_from_template(tpl),
            Argument::Identifier(ident) => self.package_values_for_identifier(&ident.name),
            Argument::StaticMemberExpression(member) => {
                self.package_values_for_static_member(member)
            }
            _ => arg.as_expression().map_or_else(Vec::new, |expr| {
                self.package_references_from_expression(expr)
            }),
        }
    }

    fn package_references_from_expression(&self, expr: &Expression<'_>) -> Vec<String> {
        match expr {
            Expression::StringLiteral(lit) => package_from_resolution_specifier(&lit.value.text())
                .into_iter()
                .collect(),
            Expression::TemplateLiteral(tpl) => self.package_references_from_template(tpl),
            Expression::Identifier(ident) => self.package_values_for_identifier(&ident.name),
            Expression::StaticMemberExpression(member) => {
                self.package_values_for_static_member(member)
            }
            _ => string_literal_alternatives(expr)
                .map_or_else(Vec::new, |values| package_values_from_raw_values(&values)),
        }
    }

    fn package_references_from_template(&self, tpl: &TemplateLiteral<'_>) -> Vec<String> {
        if tpl.expressions.is_empty() {
            return tpl
                .quasis
                .first()
                .and_then(|quasi| package_from_resolution_specifier(quasi.value.raw.as_str()))
                .into_iter()
                .collect();
        }

        if tpl.expressions.len() != 1 || tpl.quasis.len() != 2 {
            return Vec::new();
        }

        let Some(first) = tpl.quasis.first() else {
            return Vec::new();
        };
        let Some(last) = tpl.quasis.last() else {
            return Vec::new();
        };
        if !first.value.raw.is_empty() || last.value.raw.as_str() != "/package.json" {
            return Vec::new();
        }

        self.package_references_from_expression(&tpl.expressions[0])
    }

    fn package_values_for_identifier(&self, name: &str) -> Vec<String> {
        for scope in self.loop_string_bindings.iter().rev() {
            if let Some(values) = scope.get(name) {
                return package_values_from_raw_values(values);
            }
        }

        self.static_string_bindings
            .get(name)
            .map_or_else(Vec::new, |values| package_values_from_raw_values(values))
    }

    fn package_values_for_static_member(&self, member: &StaticMemberExpression<'_>) -> Vec<String> {
        let Expression::Identifier(object) = &member.object else {
            return Vec::new();
        };
        let property = member.property.name.as_str();

        for scope in self.loop_object_property_values.iter().rev() {
            if let Some(properties) = scope.get(object.name.as_str())
                && let Some(values) = properties.get(property)
            {
                return package_values_from_raw_values(values);
            }
        }

        self.static_object_property_values
            .get(object.name.as_str())
            .and_then(|properties| properties.get(property))
            .map_or_else(Vec::new, |values| package_values_from_raw_values(values))
    }

    pub(super) fn static_package_loop_bindings(
        &self,
        stmt: &ForOfStatement<'_>,
    ) -> Option<StaticPackageLoopBindings> {
        let loop_name = for_of_binding_name(&stmt.left)?;
        let mut strings = FxHashMap::default();
        let mut objects = FxHashMap::default();

        if let Expression::Identifier(iterable) = &stmt.right
            && let Some(values) = self.static_string_arrays.get(iterable.name.as_str())
        {
            strings.insert(loop_name.clone(), values.clone());
        }

        if let Some(object_name) = object_values_or_entries_argument_name(&stmt.right)
            && let Some(properties) = self.static_object_property_values.get(&object_name)
        {
            objects.insert(loop_name, properties.clone());
        }

        (!strings.is_empty() || !objects.is_empty()).then_some((strings, objects))
    }
}

fn package_resolution_arg_index(
    params: &FormalParameters<'_>,
    body: BodyRef<'_, '_>,
    known_helpers: &FxHashMap<String, PackageResolutionHelper>,
    create_require_aliases: &FxHashSet<String>,
    module_require_aliases: &FxHashSet<String>,
) -> Option<usize> {
    let param_set: FxHashSet<String> = params
        .items
        .iter()
        .filter_map(|param| match &param.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
            _ => None,
        })
        .collect();
    if params_bind_require(params) {
        return None;
    }
    let mut collector = PackageResolutionParamCollector {
        params: &param_set,
        known_helpers,
        matched: FxHashSet::default(),
        create_require_aliases,
        module_require_aliases,
        local_require_aliases: FxHashSet::default(),
        enclosing_params: param_binding_names(params),
    };
    body.visit(&mut collector);

    params.items.iter().position(|param| {
        matches!(&param.pattern, BindingPattern::BindingIdentifier(id)
            if collector.matched.contains(id.name.as_str()))
    })
}

/// The names that a parameter list binds, including destructuring and rest parameters.
fn param_binding_names(params: &FormalParameters<'_>) -> Vec<String> {
    params
        .items
        .iter()
        .flat_map(|param| param.pattern.get_binding_identifiers())
        .chain(
            params
                .rest
                .iter()
                .flat_map(|rest| rest.rest.argument.get_binding_identifiers()),
        )
        .map(|id| id.name.to_string())
        .collect()
}

fn params_bind_require(params: &FormalParameters<'_>) -> bool {
    param_binding_names(params)
        .iter()
        .any(|name| name == REQUIRE)
}

struct PackageResolutionParamCollector<'p> {
    params: &'p FxHashSet<String>,
    known_helpers: &'p FxHashMap<String, PackageResolutionHelper>,
    matched: FxHashSet<String>,
    create_require_aliases: &'p FxHashSet<String>,
    module_require_aliases: &'p FxHashSet<String>,
    local_require_aliases: FxHashSet<String>,
    /// The parameters of the helper and of the enclosing nested functions. A
    /// parameter is not a `require` function of the file, whatever its name.
    enclosing_params: Vec<String>,
}

impl PackageResolutionParamCollector<'_> {
    fn is_enclosing_param(&self, name: &str) -> bool {
        self.enclosing_params.iter().any(|param| param == name)
    }

    fn is_this_file_create_require_call(&self, expr: &Expression<'_>) -> bool {
        is_this_file_create_require_call(expr, |name| {
            self.create_require_aliases.contains(name) && !self.is_enclosing_param(name)
        })
    }

    fn is_module_require_resolve(&self, callee: &Expression<'_>) -> bool {
        let Some(object) = resolve_callee_object(callee) else {
            return false;
        };
        match object.get_inner_expression() {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                !self.is_enclosing_param(name)
                    && (name == REQUIRE
                        || self.local_require_aliases.contains(name)
                        || self.module_require_aliases.contains(name))
            }
            inner => self.is_this_file_create_require_call(inner),
        }
    }
}

impl<'a> Visit<'a> for PackageResolutionParamCollector<'_> {
    fn visit_function(&mut self, func: &Function<'a>, flags: oxc_semantic::ScopeFlags) {
        let outer_len = self.enclosing_params.len();
        self.enclosing_params
            .extend(param_binding_names(&func.params));
        walk::walk_function(self, func, flags);
        self.enclosing_params.truncate(outer_len);
    }

    fn visit_arrow_function_expression(&mut self, expr: &ArrowFunctionExpression<'a>) {
        let outer_len = self.enclosing_params.len();
        self.enclosing_params
            .extend(param_binding_names(&expr.params));
        walk::walk_arrow_function_expression(self, expr);
        self.enclosing_params.truncate(outer_len);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &declarator.id
            && let Some(init) = &declarator.init
            && self.is_this_file_create_require_call(init)
        {
            self.local_require_aliases.insert(id.name.to_string());
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if (self.is_module_require_resolve(&call.callee)
            || is_import_meta_resolve_callee(&call.callee))
            && let Some(arg) = call.arguments.first()
            && let Some(param) = package_resolution_param_from_argument(arg, self.params)
        {
            self.matched.insert(param);
        }

        if call_joins_node_modules_with_param(call, self.params)
            && let Some(param) = call
                .arguments
                .iter()
                .find_map(|arg| package_param_argument_identifier_name(arg, self.params))
        {
            self.matched.insert(param);
        }

        if let Expression::Identifier(callee) = &call.callee
            && !self.is_enclosing_param(callee.name.as_str())
            && let Some(helper) = self.known_helpers.get(callee.name.as_str()).copied()
            && let Some(arg) = call.arguments.get(helper.arg_index)
            && let Some(param) = package_param_argument_identifier_name(arg, self.params)
        {
            self.matched.insert(param);
        }

        walk::walk_call_expression(self, call);
    }
}

fn package_resolution_param_from_argument(
    arg: &Argument<'_>,
    params: &FxHashSet<String>,
) -> Option<String> {
    match arg {
        Argument::Identifier(ident) if params.contains(ident.name.as_str()) => {
            Some(ident.name.to_string())
        }
        Argument::TemplateLiteral(tpl)
            if tpl.expressions.len() == 1
                && tpl.quasis.len() == 2
                && tpl.quasis.first()?.value.raw.is_empty()
                && tpl.quasis.last()?.value.raw.as_str() == "/package.json" =>
        {
            package_param_expression_identifier_name(&tpl.expressions[0], params)
        }
        _ => arg
            .as_expression()
            .and_then(|expr| package_param_expression_identifier_name(expr, params)),
    }
}

fn call_joins_node_modules_with_param(
    call: &CallExpression<'_>,
    params: &FxHashSet<String>,
) -> bool {
    let has_node_modules = call
        .arguments
        .iter()
        .any(|arg| matches!(arg, Argument::StringLiteral(lit) if lit.value == "node_modules"));
    has_node_modules
        && call
            .arguments
            .iter()
            .any(|arg| package_param_argument_identifier_name(arg, params).is_some())
}

fn package_param_argument_identifier_name(
    arg: &Argument<'_>,
    params: &FxHashSet<String>,
) -> Option<String> {
    match arg {
        Argument::Identifier(ident) if params.contains(ident.name.as_str()) => {
            Some(ident.name.to_string())
        }
        _ => arg
            .as_expression()
            .and_then(|expr| package_param_expression_identifier_name(expr, params)),
    }
}

fn package_param_expression_identifier_name(
    expr: &Expression<'_>,
    params: &FxHashSet<String>,
) -> Option<String> {
    match expr {
        Expression::Identifier(ident) if params.contains(ident.name.as_str()) => {
            Some(ident.name.to_string())
        }
        _ => None,
    }
}
