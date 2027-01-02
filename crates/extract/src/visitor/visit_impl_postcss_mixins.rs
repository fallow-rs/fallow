//! Mixin files that `postcss-mixins` loads.
//!
//! `postcssMixins({ mixinsDir: "./mixins" })` loads each file of the folder,
//! and `mixinsFiles` names files with globs. No import names these files. The
//! options can sit in a PostCSS config or in a preset module that a config
//! imports, so the extractor records the files as a glob of the module.
//!
//! The package resolves a relative path from the working directory. A config
//! normally sits in that directory, so the glob starts at the module.

use std::cell::Cell;
use std::sync::LazyLock;

use memchr::memmem;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::Span;
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::ImportedName;
use crate::js_text::JsText;
use crate::visitor::ModuleInfoExtractor;
use crate::visitor::declarations::ModuleRelativePath;
use fallow_types::extract::{DynamicImportPattern, ModuleLoadMechanism};

const PACKAGE: &str = "postcss-mixins";

static PACKAGE_FINDER: LazyLock<memmem::Finder<'static>> =
    LazyLock::new(|| memmem::Finder::new(PACKAGE.as_bytes()));

/// The files that the package loads from a `mixinsDir` folder.
const MIXIN_FILES: &str = "*.{js,cjs,mjs,json,css,sss,pcss}";

impl ModuleInfoExtractor {
    /// Record the files that the `mixinsDir` and `mixinsFiles` options of the
    /// package name.
    pub(in crate::visitor) fn record_program_postcss_mixins(&mut self, program: &Program<'_>) {
        if PACKAGE_FINDER
            .find(program.source_text.as_bytes())
            .is_none()
        {
            return;
        }
        let mut scan = MixinScan {
            extractor: self,
            bindings: FxHashSet::default(),
            scopes: Vec::new(),
            patterns: Vec::new(),
        };
        scan.visit_program(program);
        let patterns = scan.patterns;
        self.dynamic_import_patterns.extend(patterns);
    }
}

/// Finds the options that the program passes to the package: the argument of
/// a call of its export, the value of a `postcss-mixins` key, or the second
/// entry of a `["postcss-mixins", options]` pair.
struct MixinScan<'e> {
    extractor: &'e ModuleInfoExtractor,
    /// The local names of the package export.
    bindings: FxHashSet<String>,
    /// The scopes that the walk is in.
    scopes: Vec<OptionsScope>,
    patterns: Vec<DynamicImportPattern>,
}

/// The variables of one scope.
#[derive(Default)]
struct OptionsScope {
    /// The mixin files of each variable that holds an object.
    objects: FxHashMap<String, Vec<DynamicImportPattern>>,
    /// The variables that the scope passes as options. A name that the scope
    /// does not declare belongs to an outer scope.
    passed_names: Vec<String>,
}

impl MixinScan<'_> {
    fn pass_options(&mut self, options: &Expression<'_>) {
        match options.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                let patterns = self.mixin_files(object);
                self.patterns.extend(patterns);
            }
            Expression::Identifier(id) => {
                if let Some(scope) = self.scopes.last_mut() {
                    scope.passed_names.push(id.name.to_string());
                }
            }
            _ => {}
        }
    }

    fn is_package_export(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => self.bindings.contains(id.name.as_str()),
            callee => is_package_require(callee),
        }
    }

    fn mixin_files(&self, options: &ObjectExpression<'_>) -> Vec<DynamicImportPattern> {
        let mut globs = Vec::new();
        // The package matches the globs of both options in one call, so a `!`
        // glob of `mixinsFiles` also applies to the files of `mixinsDir`.
        let mut negated = Vec::new();
        for property in &options.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                continue;
            };
            let Some(key) = property.key.static_name() else {
                continue;
            };
            let is_folder = key == "mixinsDir";
            if !is_folder && key != "mixinsFiles" {
                continue;
            }
            for value in option_values(&property.value) {
                if let Some(path) = self.path(value) {
                    let glob = if is_folder {
                        Some(format!("{}{MIXIN_FILES}", path.folder_glob_prefix()))
                    } else {
                        path.relative_file_specifier()
                    };
                    globs.extend(glob.map(|glob| (glob, property.span)));
                } else if !is_folder {
                    negated.extend(negated_glob(value));
                }
            }
        }
        globs
            .into_iter()
            .map(|(glob, span)| {
                let mut excludes = negated.clone();
                excludes.extend(deeper_files(&glob));
                excludes.extend(hidden_files(&glob));
                pattern(exact_glob(glob), excludes, span)
            })
            .collect()
    }

    /// The path of an option value: a string, or a join on the directory of
    /// the module.
    fn path(&self, value: &Expression<'_>) -> Option<ModuleRelativePath> {
        let Some(text) = literal_text(value) else {
            return self.extractor.module_relative_path(value);
        };
        if text.is_empty() || text.starts_with('!') {
            return None;
        }
        let mut path = ModuleRelativePath::default();
        path.push(&text).then_some(path)
    }
}

impl<'a> Visit<'a> for MixinScan<'_> {
    fn enter_scope(&mut self, _flags: ScopeFlags, _scope_id: &Cell<Option<ScopeId>>) {
        self.scopes.push(OptionsScope::default());
    }

    fn leave_scope(&mut self) {
        let Some(mut scope) = self.scopes.pop() else {
            return;
        };
        for name in scope.passed_names {
            if let Some(files) = scope.objects.get_mut(&name) {
                self.patterns.append(files);
            } else if let Some(outer) = self.scopes.last_mut() {
                outer.passed_names.push(name);
            }
        }
    }

    fn visit_import_declaration(&mut self, declaration: &ImportDeclaration<'a>) {
        if declaration.source.value == PACKAGE {
            let specifiers = declaration.specifiers.iter().flatten();
            self.bindings
                .extend(specifiers.map(|specifier| specifier.local().name.to_string()));
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) =
            (&declarator.id, &declarator.init)
        {
            match init.get_inner_expression() {
                Expression::ObjectExpression(object) => {
                    let patterns = self.mixin_files(object);
                    if let Some(scope) = self.scopes.last_mut() {
                        scope.objects.insert(id.name.to_string(), patterns);
                    }
                }
                init if is_package_require(init) => {
                    self.bindings.insert(id.name.to_string());
                }
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.is_package_export(&call.callee)
            && let Some(options) = call.arguments.first().and_then(Argument::as_expression)
        {
            self.pass_options(options);
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if property.key.static_name().is_some_and(|key| key == PACKAGE) {
            self.pass_options(&property.value);
        }
        walk::walk_object_property(self, property);
    }

    fn visit_array_expression(&mut self, array: &ArrayExpression<'a>) {
        if let [name, options] = array.elements.as_slice()
            && let (Some(name), Some(options)) = (name.as_expression(), options.as_expression())
            && literal_text(name).is_some_and(|name| name == PACKAGE)
        {
            self.pass_options(options);
        }
        walk::walk_array_expression(self, array);
    }
}

fn is_package_require(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr else {
        return false;
    };
    matches!(&call.callee, Expression::Identifier(id) if id.name == "require")
        && matches!(
            call.arguments.as_slice(),
            [Argument::StringLiteral(source)] if source.value == PACKAGE
        )
}

fn literal_text(value: &Expression<'_>) -> Option<String> {
    match value.get_inner_expression() {
        Expression::StringLiteral(literal) => Some(literal.value.text().into_owned()),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            Some(template.quasis.first()?.value.cooked?.text().into_owned())
        }
        _ => None,
    }
}

/// Each entry of a list, or the value itself.
fn option_values<'e, 'a>(value: &'e Expression<'a>) -> Vec<&'e Expression<'a>> {
    match value.get_inner_expression() {
        Expression::ArrayExpression(list) => list
            .elements
            .iter()
            .filter_map(ArrayExpressionElement::as_expression)
            .collect(),
        _ => vec![value],
    }
}

/// The path of a `!` glob, without the `!`.
fn negated_glob(value: &Expression<'_>) -> Option<String> {
    let text = literal_text(value)?;
    let mut path = ModuleRelativePath::default();
    path.push(text.strip_prefix('!')?)
        .then(|| path.relative_file_specifier())?
}

fn pattern(prefix: String, excludes: Vec<String>, span: Span) -> DynamicImportPattern {
    DynamicImportPattern {
        prefix,
        suffix: None,
        excludes,
        span,
        mechanism: ModuleLoadMechanism::CommonJsRequire,
        imported_name: ImportedName::Namespace,
        any_name: false,
    }
}

/// The files below the directories that `glob` can match. The `*` of an
/// include glob also matches `/`, and the package does not read these files.
/// A `**` matches each depth and an exact path has no depth, so they have none.
fn deeper_files(glob: &str) -> Option<String> {
    if glob.contains("**") || !glob.contains(['*', '{', '?', '(']) {
        return None;
    }
    let mut segments = glob.split('/').peekable();
    let mut deeper = String::new();
    while let Some(segment) = segments.next_if(|segment| !segment.contains(['*', '{', '?', '('])) {
        deeper.push_str(segment);
        deeper.push('/');
    }
    for _ in segments {
        deeper.push_str("*/");
    }
    deeper.push_str("**");
    Some(deeper)
}

/// The files with a leading dot in the folder of a `*` glob. The package does
/// not match these files with a `*`.
fn hidden_files(glob: &str) -> Option<String> {
    let folder = glob.rfind('/').map_or("", |end| &glob[..=end]);
    glob[folder.len()..]
        .starts_with('*')
        .then(|| format!("{folder}.*"))
}

/// A glob without `*` or `{` is a prefix for the resolver, which adds a `*`.
/// The braces keep the exact file name.
fn exact_glob(glob: String) -> String {
    if glob.contains(['*', '{', '(']) {
        return glob;
    }
    match glob.rsplit_once('/') {
        Some((folder, file)) => format!("{folder}/{{{file}}}"),
        None => glob,
    }
}
