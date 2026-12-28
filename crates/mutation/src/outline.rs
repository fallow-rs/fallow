//! The outline of a source text: the parts that the reach record compares
//! between two versions of a file.
//!
//! The top-level statements fall into four groups:
//!
//! - Type-only statements (interfaces, type aliases, `import type`,
//!   `export type`, `declare` statements). The runtime never sees them, so
//!   the outline leaves them out.
//! - Imports. The skeleton holds the source of each import in order, because
//!   the order of the sources is the order in which the modules load. Each
//!   imported binding is a binding of the outline.
//! - Pure declarations: a function declaration, and a `const`, `let` or
//!   `var` whose initializers run no code (literals, arrays and objects of
//!   them, function expressions and arrows), with or without `export`. Each
//!   declared name is a binding: a function declaration gives the hash of its
//!   name and parameters, a variable the hash of its declarator with each
//!   function body left out and the count of module code statements before
//!   it, because module code before the declaration cannot read the value.
//!   An exported variable must not hold a getter or a setter.
//! - Re-exports by name (`export { a as b } from './m'`). The skeleton holds
//!   the source, as for an import. Each exported name is a binding of the
//!   export side.
//! - Each other statement is module code: the skeleton holds its text with
//!   each outer function body replaced by a marker.
//!
//! The outline lists the exported names of its bindings, the imported name
//! of each import, and the names that its re-exports forward, so that a
//! change of an export keeps only the test files that run code that can read
//! it. Code that can read each export of another module (a dynamic import, a
//! `require` call, a namespace object that leaves the module) marks its
//! function body, or the module code.
//!
//! Comments do not count. An outer function gets a key that stays the same
//! when other code moves: the name of its declaration, or the hash of the
//! statement that holds it and its index there. Each outer function also
//! lists the names that its text references, so a change of a binding keeps
//! only the test files that entered a function that names it.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::{
    ArrayExpressionElement, Declaration, ExportDefaultDeclarationKind, Expression,
    ImportDeclarationSpecifier, ObjectMethodKind, ObjectPropertyKind, Program, Statement,
    UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::Xxh3;

use crate::outline_refs::References;
use crate::reach::Body;

/// One outer function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineBody {
    /// The byte span of the body: the block with its braces, or the
    /// expression of an arrow.
    pub span: (u32, u32),
    /// The hash of the function text: its name, parameters and body.
    pub hash: u64,
    /// The key of the function. Another version of the file gives the same
    /// function the same key.
    pub key: String,
    /// The names that the function text references, sorted.
    pub refs: Vec<String>,
    /// True when the function text loads a module by a value or reads a
    /// whole module (see [`Outline::skeleton_loads`]).
    #[serde(default)]
    pub loads: bool,
    /// The export names that the function text reads from a dynamic import
    /// that it takes apart (`const { a } = await import('./m')`), sorted.
    #[serde(default)]
    pub reads: Vec<String>,
    /// Each use of a namespace import in the function text: the local name
    /// and the static member that it reads, or `*` for another use, sorted.
    #[serde(default)]
    pub namespaces: Vec<(String, String)>,
    /// The static members that the function text reads from `this`, or `*`
    /// for another use of `this`, sorted. A call of a member of a module
    /// object (`ns.run()`) gives the module object to the function as
    /// `this`, so such a use can read an export.
    #[serde(default)]
    pub this_reads: Vec<String>,
    /// The name of the top-level function declaration, or of the top-level
    /// `const` with a function expression, whose function this is, when no
    /// code assigns the name. Only then is the function the value of an
    /// export of that name.
    #[serde(default)]
    pub binding: Option<String>,
}

/// The source and the imported name of one import binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineImport {
    /// The module specifier.
    pub source: String,
    /// The imported name: a name, `default`, or `*` for a namespace.
    pub name: String,
}

/// The prefix of the member name that marks a call of a member of a module
/// object in [`OutlineBody::reads`], [`OutlineBody::namespaces`] and their
/// skeleton forms: `()run` for `ns.run()`. No export has such a name.
pub const MEMBER_CALL: &str = "()";

/// The outline of a source text. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outline {
    /// The hash of the module code and of the import sources.
    pub skeleton: u64,
    /// The outer functions, in source order. The index is the ordinal of the
    /// probe id.
    pub bodies: Vec<OutlineBody>,
    /// The hash of each binding of an import or a pure declaration.
    pub bindings: BTreeMap<String, u64>,
    /// The names that the module code references outside each function
    /// body, sorted.
    pub skeleton_refs: Vec<String>,
    /// Each name that the text references, sorted.
    pub refs: Vec<String>,
    /// The span of each declarator of a pure variable declaration, with its
    /// name, in source order. A mutant in such a declarator runs when the
    /// module loads, and only code that reads the name can observe it.
    #[serde(default)]
    pub declarators: Vec<(String, (u32, u32))>,
    /// The exported names of the bindings and of the re-exports, sorted.
    #[serde(default)]
    pub exports: Vec<String>,
    /// The hash of the source and the imported name of each re-export by
    /// name, by exported name.
    #[serde(default)]
    pub reexports: BTreeMap<String, u64>,
    /// The imported name and the exported name of each re-export by name,
    /// sorted.
    #[serde(default)]
    pub forwards: Vec<(String, String)>,
    /// The source and the imported name of each import binding, by local
    /// name.
    #[serde(default)]
    pub imports: BTreeMap<String, OutlineImport>,
    /// The names that module code declares, sorted. A binding must not
    /// take such a name.
    #[serde(default)]
    pub declared: Vec<String>,
    /// True when module code loads a module by a value (a dynamic import, a
    /// `require` call, `import.meta.glob`, `importActual`) or gives a module
    /// namespace to other modules (`export * as ns`). Such code can read
    /// each export of a module.
    #[serde(default)]
    pub skeleton_loads: bool,
    /// The export names that module code reads from a dynamic import that
    /// it takes apart, sorted.
    #[serde(default)]
    pub skeleton_reads: Vec<String>,
    /// Each use of a namespace import outside each function body, as in
    /// [`OutlineBody::namespaces`].
    #[serde(default)]
    pub skeleton_namespaces: Vec<(String, String)>,
    /// The export names whose value module code gives (`export default`, an
    /// export list, a class, a `const` that runs code), the top-level
    /// bindings that code assigns, and the property names of a mock that the
    /// file gives with a value other than a copy of the original module,
    /// sorted. `*` stands for each name. Such a value can be any function,
    /// also a method.
    #[serde(default)]
    pub opaque_exports: Vec<String>,
    /// The count of `export * from` statements that give values (not
    /// `export * as ns`, not `export type *`). Babel CommonJS defines each
    /// name of such a statement as a property that is not configurable, so
    /// a name that two of them give makes the load throw.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub star_exports: u32,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde gives skip_serializing_if a reference"
)]
const fn is_zero(count: &u32) -> bool {
    *count == 0
}

impl Outline {
    /// The ordinal of the outer function body that holds `span`, or `None`
    /// when the span is outside each function body.
    pub fn body_of(&self, span: (u32, u32)) -> Option<usize> {
        let index = self
            .bodies
            .partition_point(|body| body.span.0 <= span.0)
            .checked_sub(1)?;
        let body = self.bodies.get(index)?;
        (span.1 <= body.span.1).then_some(index)
    }

    /// The name of the pure variable declarator that holds `span`.
    pub fn declarator_of(&self, span: (u32, u32)) -> Option<&str> {
        self.declarators
            .iter()
            .find(|(_, declarator)| declarator.0 <= span.0 && span.1 <= declarator.1)
            .map(|(name, _)| name.as_str())
    }

    /// The ordinal of the function with `key`.
    pub fn function(&self, key: &str) -> Option<usize> {
        self.bodies.iter().position(|body| body.key == key)
    }

    /// True when `name` is an exported name of the outline.
    pub fn exports_name(&self, name: &str) -> bool {
        self.exports
            .binary_search_by(|item| item.as_str().cmp(name))
            .is_ok()
    }
}

/// The marker of a left-out function body. No source text has the byte.
const BODY_MARKER: &[u8] = &[0xff];

/// A part of the text that a hash leaves out: a comment (replaced by a
/// space, or by a line break when it holds one, as the line break counts for
/// automatic semicolon insertion) or a function body (replaced by
/// [`BODY_MARKER`]).
#[derive(Debug, Clone, Copy)]
struct Mask {
    span: (u32, u32),
    with: &'static [u8],
}

struct Masker<'s> {
    source: &'s str,
    comments: Vec<Mask>,
}

impl Masker<'_> {
    /// The hash of `range` with each comment and each of `bodies` left out.
    fn hash(&self, range: (u32, u32), bodies: &[(u32, u32)], hasher: &mut Xxh3) {
        let mut masks: Vec<Mask> = bodies
            .iter()
            .map(|&span| Mask {
                span,
                with: BODY_MARKER,
            })
            .collect();
        masks.extend(self.comments.iter().copied().filter(|comment| {
            !bodies
                .iter()
                .any(|body| body.0 <= comment.span.0 && comment.span.1 <= body.1)
        }));
        masks.retain(|mask| range.0 <= mask.span.0 && mask.span.1 <= range.1);
        masks.sort_by_key(|mask| mask.span.0);
        let mut cursor = range.0;
        for mask in masks {
            if mask.span.0 < cursor {
                continue;
            }
            hasher.update(self.text(cursor, mask.span.0).as_bytes());
            hasher.update(mask.with);
            cursor = mask.span.1;
        }
        hasher.update(self.text(cursor, range.1).as_bytes());
    }

    fn digest(&self, range: (u32, u32), bodies: &[(u32, u32)]) -> u64 {
        let mut hasher = Xxh3::new();
        self.hash(range, bodies, &mut hasher);
        hasher.digest()
    }

    fn text(&self, from: u32, to: u32) -> &str {
        self.source
            .get(from as usize..to as usize)
            .unwrap_or_default()
    }
}

/// True when evaluating `expression` runs no code, and the value has no
/// getter or setter. Another module can read each property of an exported
/// value without a call, so a getter of it is code that runs outside each
/// function body.
fn is_pure_export(expression: &Expression<'_>) -> bool {
    is_pure(expression) && !has_accessor(expression)
}

fn has_accessor(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::ObjectExpression(object) => {
            object.properties.iter().any(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => has_accessor(&property.value),
                ObjectPropertyKind::MethodProperty(method) => {
                    method.kind != ObjectMethodKind::Method
                }
                ObjectPropertyKind::SpreadProperty(_) => false,
            })
        }
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .any(|element| element.as_expression().is_some_and(has_accessor)),
        Expression::TSAsExpression(inner) => has_accessor(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => has_accessor(&inner.expression),
        Expression::TSNonNullExpression(inner) => has_accessor(&inner.expression),
        Expression::TSTypeAssertion(inner) => has_accessor(&inner.expression),
        _ => false,
    }
}

/// True when evaluating `expression` runs no code.
fn is_pure(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        Expression::ArrayExpression(array) => array.elements.iter().all(|element| match element {
            ArrayExpressionElement::Elision(_) => true,
            ArrayExpressionElement::SpreadElement(_) => false,
            other => other.as_expression().is_some_and(is_pure),
        }),
        Expression::ObjectExpression(object) => {
            object.properties.iter().all(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    !property.key.is_computed() && is_pure(&property.value)
                }
                ObjectPropertyKind::MethodProperty(method) => !method.key.is_computed(),
                ObjectPropertyKind::SpreadProperty(_) => false,
            })
        }
        Expression::UnaryExpression(unary) => {
            matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus | UnaryOperator::LogicalNot
            ) && is_pure(&unary.argument)
        }
        Expression::ParenthesizedExpression(inner) => is_pure(&inner.expression),
        Expression::TSAsExpression(inner) => is_pure(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => is_pure(&inner.expression),
        Expression::TSNonNullExpression(inner) => is_pure(&inner.expression),
        Expression::TSTypeAssertion(inner) => is_pure(&inner.expression),
        _ => false,
    }
}

/// The group of one top-level statement. See the module docs.
enum Group {
    Type,
    Import {
        source: String,
        bindings: Vec<(String, String)>,
    },
    Function {
        name: String,
        exported: bool,
    },
    Variables {
        /// `const`, `let` or `var`.
        kind: &'static str,
        /// The name and the declarator span of each declarator.
        declarators: Vec<(String, (u32, u32))>,
        exported: bool,
    },
    /// `export { a as b } from './m'`: the source, and the exported and the
    /// imported name of each specifier.
    ReExport {
        source: String,
        specifiers: Vec<(String, String)>,
    },
    /// Module code. The prefix of the key of its functions, when the
    /// statement names them: a declaration name or `default`.
    Code {
        name: Option<String>,
    },
}

fn group(statement: &Statement<'_>) -> Group {
    match statement {
        Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSGlobalDeclaration(_) => Group::Type,
        Statement::TSExternalModuleDeclaration(module) if module.declare => Group::Type,
        Statement::TSNamespaceDeclaration(module) if module.declare => Group::Type,
        Statement::ImportDeclaration(import) => import_group(import),
        Statement::FunctionDeclaration(function) => match (&function.id, &function.body) {
            _ if function.declare => Group::Type,
            (Some(id), Some(_)) => Group::Function {
                name: id.name.to_string(),
                exported: false,
            },
            _ => Group::Code { name: None },
        },
        Statement::VariableDeclaration(declaration) => variables_group(declaration, false),
        Statement::ExportNamedDeclaration(export) if export.export_kind.is_type() => Group::Type,
        Statement::ExportFromDeclaration(export) if export.export_kind.is_type() => Group::Type,
        Statement::ExportFromDeclaration(export) => re_export_group(export),
        Statement::ExportDeclaration(export) => export_group(&export.declaration),
        Statement::ExportDefaultDeclaration(_) => Group::Code {
            name: Some("default".to_owned()),
        },
        Statement::ClassDeclaration(class) => Group::Code {
            name: class.id.as_ref().map(|id| format!("class:{}", id.name)),
        },
        _ => Group::Code { name: None },
    }
}

fn import_group(import: &oxc_ast::ast::ImportDeclaration<'_>) -> Group {
    if import.import_kind.is_type() {
        return Group::Type;
    }
    let Some(specifiers) = &import.specifiers else {
        // A side-effect import runs the module.
        return Group::Code { name: None };
    };
    let source = import.source.value.as_str().unwrap_or_default().to_owned();
    let bindings = specifiers
        .iter()
        .filter_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(named) => (!named.import_kind.is_type())
                .then(|| {
                    (
                        named.local.name.to_string(),
                        named.imported.name().to_string(),
                    )
                }),
            ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                Some((default.local.name.to_string(), "default".to_owned()))
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(namespace) => {
                Some((namespace.local.name.to_string(), "*".to_owned()))
            }
        })
        .collect();
    Group::Import { source, bindings }
}

/// A re-export by name is a [`Group::ReExport`] when each specifier is a
/// value and the declaration has no import attributes. An inline `type`
/// specifier can keep an empty re-export under `verbatimModuleSyntax`, so
/// such a declaration stays module code.
fn re_export_group(export: &oxc_ast::ast::ExportFromDeclaration<'_>) -> Group {
    let plain = export.with_clause.is_none()
        && export
            .specifiers
            .iter()
            .all(|specifier| !specifier.export_kind.is_type());
    if !plain {
        return Group::Code { name: None };
    }
    Group::ReExport {
        source: export.source.value.as_str().unwrap_or_default().to_owned(),
        specifiers: export
            .specifiers
            .iter()
            .map(|specifier| {
                (
                    specifier.exported.name().to_string(),
                    specifier.local.name().to_string(),
                )
            })
            .collect(),
    }
}

fn variables_group(declaration: &oxc_ast::ast::VariableDeclaration<'_>, exported: bool) -> Group {
    if declaration.declare {
        return Group::Type;
    }
    let declarators: Option<Vec<(String, (u32, u32))>> = declaration
        .declarations
        .iter()
        .map(|declarator| {
            let id = declarator.id.get_binding_identifier()?;
            let pure = declarator.init.as_ref().is_none_or(|init| {
                if exported {
                    is_pure_export(init)
                } else {
                    is_pure(init)
                }
            });
            pure.then(|| {
                (
                    id.name.to_string(),
                    (declarator.span.start, declarator.span.end),
                )
            })
        })
        .collect();
    match declarators {
        Some(declarators) => Group::Variables {
            kind: declaration.kind.as_str(),
            declarators,
            exported,
        },
        None => Group::Code {
            name: single_variable(declaration),
        },
    }
}

fn export_group(declaration: &Declaration<'_>) -> Group {
    let name = match declaration {
        Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => {
            return Group::Type;
        }
        Declaration::FunctionDeclaration(function) if function.declare => return Group::Type,
        Declaration::VariableDeclaration(declaration) if declaration.declare => {
            return Group::Type;
        }
        Declaration::FunctionDeclaration(function) => match (&function.id, &function.body) {
            (Some(id), Some(_)) => {
                return Group::Function {
                    name: id.name.to_string(),
                    exported: true,
                };
            }
            (id, _) => id.as_ref().map(|id| format!("fn:{}", id.name)),
        },
        Declaration::ClassDeclaration(class) => {
            class.id.as_ref().map(|id| format!("class:{}", id.name))
        }
        Declaration::VariableDeclaration(declaration) => {
            return variables_group(declaration, true);
        }
        _ => None,
    };
    Group::Code { name }
}

fn single_variable(declaration: &oxc_ast::ast::VariableDeclaration<'_>) -> Option<String> {
    match declaration.declarations.as_slice() {
        [declarator] => declarator
            .id
            .get_binding_identifier()
            .map(|id| format!("var:{}", id.name)),
        _ => None,
    }
}

/// The names that a module code statement declares at the top level.
fn declared_names(statement: &Statement<'_>, names: &mut BTreeSet<String>) {
    let declaration = match statement {
        Statement::ExportDeclaration(export) => Some(&export.declaration),
        Statement::ExportDefaultDeclaration(export) => {
            let id = match &export.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => function.id.as_ref(),
                ExportDefaultDeclarationKind::ClassDeclaration(class) => class.id.as_ref(),
                _ => None,
            };
            names.extend(id.map(|id| id.name.to_string()));
            None
        }
        other => other.as_declaration(),
    };
    let Some(declaration) = declaration else {
        return;
    };
    match declaration {
        Declaration::VariableDeclaration(variables) => {
            for declarator in &variables.declarations {
                names.extend(
                    declarator
                        .id
                        .get_binding_identifiers()
                        .into_iter()
                        .map(|id| id.name.to_string()),
                );
            }
        }
        Declaration::FunctionDeclaration(function) => {
            names.extend(function.id.as_ref().map(|id| id.name.to_string()));
        }
        Declaration::ClassDeclaration(class) => {
            names.extend(class.id.as_ref().map(|id| id.name.to_string()));
        }
        Declaration::TSEnumDeclaration(item) => {
            names.insert(item.id.name.to_string());
        }
        Declaration::TSNamespaceDeclaration(item) => {
            names.insert(item.id.name.to_string());
        }
        Declaration::TSImportEqualsDeclaration(item) => {
            names.insert(item.id.name.to_string());
        }
        _ => {}
    }
}

/// The export names that a module code statement gives.
fn code_export_names(statement: &Statement<'_>, names: &mut BTreeSet<String>) {
    match statement {
        Statement::ExportNamedDeclaration(export) => names.extend(
            export
                .specifiers
                .iter()
                .map(|specifier| specifier.exported.name().to_string()),
        ),
        Statement::ExportFromDeclaration(export) => names.extend(
            export
                .specifiers
                .iter()
                .map(|specifier| specifier.exported.name().to_string()),
        ),
        Statement::ExportDefaultDeclaration(_) => {
            names.insert("default".to_owned());
        }
        Statement::ExportAllDeclaration(export) => {
            names.extend(export.exported.as_ref().map(|name| name.name().to_string()));
        }
        Statement::ExportDeclaration(_) => declared_names(statement, names),
        _ => {}
    }
}

/// True for a comment that a transform reads, such as `@jsx` or
/// `@jsxImportSource`. Such a comment changes the code of the module.
fn is_pragma(text: &str) -> bool {
    text.contains("@jsx")
}

fn masker<'s>(program: &Program<'_>, source: &'s str) -> Masker<'s> {
    Masker {
        source,
        comments: program
            .comments
            .iter()
            .filter_map(|comment| {
                let text = source
                    .get(comment.span.start as usize..comment.span.end as usize)
                    .unwrap_or_default();
                (!is_pragma(text)).then_some(Mask {
                    span: (comment.span.start, comment.span.end),
                    with: if text.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                        b"\n"
                    } else {
                        b" "
                    },
                })
            })
            .collect(),
    }
}

/// The state of [`outline`] while it walks the top-level statements.
struct Builder<'s, 'b> {
    masker: Masker<'s>,
    bodies: &'b [Body],
    body_spans: Vec<(u32, u32)>,
    /// The references, sorted by offset.
    refs: Vec<(u32, String, bool)>,
    /// The imported names that the file reads as values. The binding
    /// resolution of the semantic pass decides it, so a local of the same
    /// name in an inner scope does not count.
    value_imports: BTreeSet<String>,
    keys: Vec<Option<String>>,
    skeleton: Xxh3,
    skeleton_refs: BTreeSet<String>,
    bindings: BTreeMap<String, u64>,
    declarators: Vec<(String, (u32, u32))>,
    /// The offsets of the calls that load a module by a value, sorted.
    loads: Vec<u32>,
    /// The dynamic imports that code takes apart, sorted by offset.
    reads: Vec<(u32, String)>,
    /// The uses of `this`, sorted by offset.
    this_reads: Vec<(u32, String)>,
    /// The member that code calls, by the offset of its object name.
    member_calls: rustc_hash::FxHashMap<u32, String>,
    /// The top-level bindings that code assigns.
    assigned: BTreeSet<String>,
    /// The function binding of each outer function, by its start.
    function_bindings: BTreeMap<u32, String>,
    /// The mock properties with a value other than a copy.
    opaque_props: BTreeSet<String>,
    /// The static member of each name that is the object of one, by the
    /// offset of the name.
    members: BTreeMap<u32, Vec<String>>,
    /// True when the text has a decorator.
    decorated: bool,
    skeleton_reads: BTreeSet<String>,
    /// The count of module code statements so far.
    code: u32,
    exports: BTreeSet<String>,
    reexports: BTreeMap<String, u64>,
    forwards: BTreeSet<(String, String)>,
    imports: BTreeMap<String, OutlineImport>,
    declared: BTreeSet<String>,
    /// The export names that module code gives (an export list, a class,
    /// `export default`), and the exported names of the bindings.
    code_exports: BTreeSet<String>,
    binding_exports: BTreeSet<String>,
    skeleton_loads: bool,
    star_exports: u32,
}

impl Builder<'_, '_> {
    /// Adds a binding. A second binding of one name is a syntax error when
    /// the module loads, so it changes the skeleton.
    fn bind(&mut self, name: String, digest: u64) {
        if self.bindings.contains_key(&name) {
            self.skeleton.update(b"duplicate\0");
            self.skeleton.update(name.as_bytes());
        }
        self.bindings.insert(name, digest);
    }

    /// The names of the entries of `list`, sorted by offset, in `from..to`.
    fn in_range(list: &[(u32, String)], from: u32, to: u32) -> BTreeSet<String> {
        let start = list.partition_point(|(offset, _)| *offset < from);
        list[start..]
            .iter()
            .take_while(|(offset, _)| *offset < to)
            .map(|(_, name)| name.clone())
            .collect()
    }

    /// The export names that dynamic imports in `from..to`, outside the
    /// `outside` spans, read.
    fn reads_in(&self, from: u32, to: u32, outside: &[(u32, u32)]) -> BTreeSet<String> {
        let start = self.reads.partition_point(|(offset, _)| *offset < from);
        self.reads[start..]
            .iter()
            .take_while(|(offset, _)| *offset < to)
            .filter(|(offset, _)| {
                !outside
                    .iter()
                    .any(|body| body.0 <= *offset && *offset < body.1)
            })
            .map(|(_, name)| name.clone())
            .collect()
    }

    /// The uses of the namespace imports in `from..to`, outside the
    /// `outside` spans: the local name and the static member, or `*`.
    fn namespaces_in(&self, from: u32, to: u32, outside: &[(u32, u32)]) -> Vec<(String, String)> {
        let start = self.refs.partition_point(|(offset, ..)| *offset < from);
        let uses: BTreeSet<(String, String)> = self.refs[start..]
            .iter()
            .take_while(|(offset, ..)| *offset < to)
            .filter(|(offset, ..)| {
                !outside
                    .iter()
                    .any(|body| body.0 <= *offset && *offset < body.1)
            })
            .filter(|(_, name, _)| {
                self.imports
                    .get(name)
                    .is_some_and(|import| import.name == "*")
            })
            // A type position is no use at run time, except for decorator
            // metadata.
            .filter(|(_, _, value)| *value || self.decorated)
            .flat_map(|(offset, name, _)| {
                let mut members = self
                    .members
                    .get(offset)
                    .map_or_else(|| vec!["*".to_owned()], Clone::clone);
                if let Some(called) = self.member_calls.get(offset) {
                    members.push(format!("{MEMBER_CALL}{called}"));
                }
                members.into_iter().map(|member| (name.clone(), member))
            })
            .collect();
        uses.into_iter().collect()
    }

    /// True when a call in `from..to`, outside the `outside` spans, loads a
    /// module by a value.
    fn loads_in(&self, from: u32, to: u32, outside: &[(u32, u32)]) -> bool {
        let start = self.loads.partition_point(|offset| *offset < from);
        self.loads[start..]
            .iter()
            .take_while(|offset| **offset < to)
            .any(|offset| {
                !outside
                    .iter()
                    .any(|body| body.0 <= *offset && *offset < body.1)
            })
    }

    /// The names that `from..to` references, outside the `outside` spans.
    fn refs_in(&self, from: u32, to: u32, outside: &[(u32, u32)]) -> BTreeSet<String> {
        let start = self.refs.partition_point(|(offset, ..)| *offset < from);
        self.refs[start..]
            .iter()
            .take_while(|(offset, ..)| *offset < to)
            .filter(|(offset, ..)| {
                !outside
                    .iter()
                    .any(|body| body.0 <= *offset && *offset < body.1)
            })
            .map(|(_, name, _)| name.clone())
            .collect()
    }

    /// The value names that `from..to` references, outside the `outside` spans.
    fn value_refs_in(&self, from: u32, to: u32, outside: &[(u32, u32)]) -> BTreeSet<String> {
        let start = self.refs.partition_point(|(offset, ..)| *offset < from);
        self.refs[start..]
            .iter()
            .take_while(|(offset, ..)| *offset < to)
            .filter(|(offset, ..)| {
                !outside
                    .iter()
                    .any(|body| body.0 <= *offset && *offset < body.1)
            })
            .filter(|(_, _, value)| *value || self.decorated)
            .map(|(_, name, _)| name.clone())
            .collect()
    }

    /// Records value references, loads, dynamic import reads and `this` uses
    /// from parameter headers (`body.start..body.span.0`) into the skeleton.
    /// Generators and throwing parameter lists execute parameter defaults
    /// before the function body probe runs.
    fn record_parameter_headers(&mut self, functions: std::ops::Range<usize>) {
        let headers: Vec<(u32, u32)> = self.bodies[functions]
            .iter()
            .filter(|body| body.start < body.span.0)
            .map(|body| (body.start, body.span.0))
            .collect();
        for (from, to) in headers {
            self.skeleton_refs.extend(self.value_refs_in(from, to, &[]));
            self.skeleton_loads |= self.loads_in(from, to, &[])
                || !Self::in_range(&self.this_reads, from, to).is_empty();
            self.skeleton_reads.extend(self.reads_in(from, to, &[]));
        }
    }

    /// The range of the outer functions that start in `span`.
    fn functions_in(&self, span: (u32, u32)) -> std::ops::Range<usize> {
        let first = self.bodies.partition_point(|body| body.start < span.0);
        let last = self.bodies.partition_point(|body| body.start < span.1);
        first..last
    }

    fn name_functions(&mut self, range: std::ops::Range<usize>, key: impl Fn(usize) -> String) {
        let first = range.start;
        for index in range {
            self.keys[index] = Some(key(index - first));
        }
    }

    fn statement(&mut self, statement: &Statement<'_>) {
        let span = statement.span();
        let span = (span.start, span.end);
        let functions = self.functions_in(span);
        match group(statement) {
            Group::Type => {}
            Group::Import { source, bindings } => self.import(&source, bindings),
            Group::Function { name, exported } => {
                self.name_functions(functions.clone(), |index| {
                    if index == 0 {
                        format!("fn:{name}")
                    } else {
                        format!("fn:{name}#{index}")
                    }
                });
                self.record_parameter_headers(functions.clone());
                // The binding is the name and the parameters. The body counts
                // only for a test file that entered it.
                let header = self
                    .bodies
                    .get(functions.start)
                    .map_or(span, |body| (span.0, body.span.0));
                let digest = self.masker.digest(header, &[]);
                if exported {
                    self.exports.insert(name.clone());
                    self.binding_exports.insert(name.clone());
                }
                self.bind(name, digest);
            }
            Group::Variables {
                kind,
                declarators,
                exported,
            } => {
                for (name, declarator) in declarators {
                    let inner = self.functions_in(declarator);
                    self.name_functions(inner.clone(), |index| format!("var:{name}#{index}"));
                    self.record_parameter_headers(inner.clone());
                    let mut hasher = Xxh3::new();
                    hasher.update(kind.as_bytes());
                    hasher.update(if exported {
                        b"\0export\0"
                    } else {
                        b"\0local\0"
                    });
                    // Module code before the declaration meets the binding
                    // before its value, so the position counts.
                    hasher.update(&self.code.to_le_bytes());
                    self.masker
                        .hash(declarator, &self.body_spans[inner], &mut hasher);
                    if exported {
                        self.exports.insert(name.clone());
                        self.binding_exports.insert(name.clone());
                    }
                    self.bind(name.clone(), hasher.digest());
                    self.declarators.push((name, declarator));
                }
            }
            Group::ReExport { source, specifiers } => {
                self.skeleton.update(b"export\0");
                self.skeleton.update(source.as_bytes());
                self.skeleton.update(b"\0");
                for (exported, imported) in specifiers {
                    let mut hasher = Xxh3::new();
                    hasher.update(source.as_bytes());
                    hasher.update(b"\0");
                    hasher.update(imported.as_bytes());
                    if self
                        .reexports
                        .insert(exported.clone(), hasher.digest())
                        .is_some()
                    {
                        self.skeleton.update(b"duplicate export\0");
                        self.skeleton.update(exported.as_bytes());
                    }
                    self.exports.insert(exported.clone());
                    self.forwards.insert((imported, exported));
                }
            }
            Group::Code { name } => self.code_statement(statement, span, functions, name),
        }
    }

    /// Adds a module code statement at `span` that holds the outer
    /// `functions`, named after `name` when the statement names them.
    fn code_statement(
        &mut self,
        statement: &Statement<'_>,
        span: (u32, u32),
        functions: std::ops::Range<usize>,
        name: Option<String>,
    ) {
        self.code += 1;
        declared_names(statement, &mut self.declared);
        code_export_names(statement, &mut self.code_exports);
        // A re-export that stays module code (it has an inline
        // `type` name) still forwards its value names.
        if let Statement::ExportFromDeclaration(export) = statement {
            self.forwards.extend(
                export
                    .specifiers
                    .iter()
                    .filter(|specifier| !specifier.export_kind.is_type())
                    .map(|specifier| {
                        (
                            specifier.local.name().to_string(),
                            specifier.exported.name().to_string(),
                        )
                    }),
            );
        }
        let inside = &self.body_spans[functions.clone()];
        let digest = self.masker.digest(span, inside);
        self.skeleton.update(b"code\0");
        self.skeleton.update(&digest.to_le_bytes());
        let refs = self.refs_in(span.0, span.1, inside);
        self.skeleton_refs.extend(refs);
        let namespace = matches!(statement, Statement::ExportAllDeclaration(export) if export.exported.is_some());
        if let Statement::ExportAllDeclaration(export) = statement
            && export.exported.is_none()
            && !export.export_kind.is_type()
        {
            self.star_exports += 1;
        }
        self.skeleton_loads |= namespace || self.loads_in(span.0, span.1, inside);
        let reads = self.reads_in(span.0, span.1, inside);
        self.skeleton_reads.extend(reads);
        self.record_parameter_headers(functions.clone());
        let prefix = name.unwrap_or_else(|| format!("s{digest:016x}"));
        self.name_functions(functions, |index| format!("{prefix}#{index}"));
    }

    /// An import is module code by its source and by whether the file reads
    /// one of its names as a value: a TypeScript transform removes an import
    /// with no such read, and then the module does not load.
    fn import(&mut self, source: &str, bindings: Vec<(String, String)>) {
        self.skeleton.update(b"import\0");
        self.skeleton.update(source.as_bytes());
        let loads = bindings
            .iter()
            .any(|(local, _)| self.value_imports.contains(local));
        self.skeleton
            .update(if loads { b"\0load" } else { b"\0type" });
        for (local, name) in bindings {
            let mut hasher = Xxh3::new();
            hasher.update(source.as_bytes());
            hasher.update(b"\0");
            hasher.update(name.as_bytes());
            self.imports.insert(
                local.clone(),
                OutlineImport {
                    source: source.to_owned(),
                    name,
                },
            );
            self.bind(local, hasher.digest());
        }
        self.skeleton.update(b"\0");
    }

    fn finish(self) -> Outline {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let bodies = self
            .bodies
            .iter()
            .zip(&self.keys)
            .enumerate()
            .map(|(index, (body, key))| {
                let base = key.clone().unwrap_or_else(|| format!("at{index}"));
                let count = seen.entry(base.clone()).or_default();
                let key = if *count == 0 {
                    base
                } else {
                    format!("{base}~{count}")
                };
                *count += 1;
                OutlineBody {
                    span: body.span,
                    hash: self.masker.digest((body.start, body.span.1), &[]),
                    key,
                    refs: self
                        .refs_in(body.start, body.span.1, &[])
                        .into_iter()
                        .collect(),
                    loads: self.loads_in(body.start, body.span.1, &[]),
                    reads: self
                        .reads_in(body.start, body.span.1, &[])
                        .into_iter()
                        .collect(),
                    namespaces: self.namespaces_in(body.start, body.span.1, &[]),
                    this_reads: Self::in_range(&self.this_reads, body.start, body.span.1)
                        .into_iter()
                        .collect(),
                    binding: self.function_bindings.get(&body.start).cloned(),
                }
            })
            .collect();
        let skeleton_namespaces = self.namespaces_in(0, u32::MAX, &self.body_spans);
        let mut skeleton = self.skeleton;
        // A binding with the name of a module code declaration is a syntax
        // error or merges with the declaration (a namespace or an enum).
        for name in self
            .bindings
            .keys()
            .filter(|name| self.declared.contains(*name))
        {
            skeleton.update(b"declared\0");
            skeleton.update(name.as_bytes());
        }
        // Two exports of one name are a syntax error.
        let reexported_twice = self.reexports.keys().filter(|name| {
            self.binding_exports.contains(*name) || self.code_exports.contains(*name)
        });
        let bound_twice = self
            .binding_exports
            .iter()
            .filter(|name| self.code_exports.contains(*name));
        for name in reexported_twice.chain(bound_twice) {
            skeleton.update(b"exported twice\0");
            skeleton.update(name.as_bytes());
        }
        let refs: BTreeSet<String> = self.refs.into_iter().map(|(_, name, _)| name).collect();
        Outline {
            skeleton: skeleton.digest(),
            bodies,
            bindings: self.bindings,
            skeleton_refs: self.skeleton_refs.into_iter().collect(),
            refs: refs.into_iter().collect(),
            declarators: self.declarators,
            exports: self.exports.into_iter().collect(),
            reexports: self.reexports,
            forwards: self.forwards.into_iter().collect(),
            imports: self.imports,
            declared: self.declared.into_iter().collect(),
            skeleton_loads: self.skeleton_loads,
            skeleton_reads: self.skeleton_reads.into_iter().collect(),
            skeleton_namespaces,
            opaque_exports: self
                .code_exports
                .into_iter()
                .chain(self.assigned)
                .chain(self.opaque_props)
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect(),
            star_exports: self.star_exports,
        }
    }
}

/// The references of each import whose imported name is a name of
/// [`crate::outline_refs::LOAD_NAMES`].
fn load_imports(
    program: &Program<'_>,
    semantic: &oxc_semantic::Semantic<'_>,
) -> rustc_hash::FxHashSet<oxc_syntax::reference::ReferenceId> {
    let scoping = semantic.scoping();
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ImportDeclaration(import) => import.specifiers.as_ref(),
            _ => None,
        })
        .flatten()
        .filter_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(specifier)
                if crate::outline_refs::LOAD_NAMES
                    .contains(&specifier.imported.name().as_str()) =>
            {
                specifier.local.symbol_id.get()
            }
            _ => None,
        })
        .flat_map(|symbol| scoping.get_resolved_reference_ids(symbol).iter().copied())
        .collect()
}

/// The names of the top-level bindings that code assigns. Such a binding
/// can hold any function, also a method, when it is an export.
fn assigned_names(semantic: &oxc_semantic::Semantic<'_>) -> BTreeSet<String> {
    let scoping = semantic.scoping();
    scoping
        .iter_bindings_in(scoping.root_scope_id())
        .filter(|symbol| {
            scoping
                .get_resolved_references(*symbol)
                .any(oxc_syntax::reference::Reference::is_write)
        })
        .map(|symbol| scoping.symbol_name(symbol).to_owned())
        .collect()
}

/// The function expression that `expression` gives, past parentheses and
/// TypeScript expressions.
fn function_value<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<&'e oxc_ast::ast::Function<'a>> {
    match expression {
        Expression::FunctionExpression(function) => Some(function),
        Expression::ParenthesizedExpression(inner) => function_value(&inner.expression),
        Expression::TSAsExpression(inner) => function_value(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => function_value(&inner.expression),
        Expression::TSNonNullExpression(inner) => function_value(&inner.expression),
        Expression::TSTypeAssertion(inner) => function_value(&inner.expression),
        _ => None,
    }
}

/// The references of each local binding that is not an import and that has
/// a name of [`crate::outline_refs::WRAPPER_NAMES`].
fn wrapper_locals(
    semantic: &oxc_semantic::Semantic<'_>,
) -> rustc_hash::FxHashSet<oxc_syntax::reference::ReferenceId> {
    let scoping = semantic.scoping();
    scoping
        .symbol_ids()
        .filter(|symbol| {
            crate::outline_refs::WRAPPER_NAMES.contains(&scoping.symbol_name(*symbol))
                && !scoping.symbol_flags(*symbol).is_import()
                && !scoping.symbol_flags(*symbol).is_ambient()
        })
        .flat_map(|symbol| scoping.get_resolved_reference_ids(symbol).iter().copied())
        .collect()
}

/// The name of each top-level function declaration and each top-level
/// variable with a function expression, by the start of the function, when
/// no code assigns the name.
fn function_bindings(
    program: &Program<'_>,
    semantic: &oxc_semantic::Semantic<'_>,
) -> BTreeMap<u32, String> {
    let scoping = semantic.scoping();
    let assigned = |id: &oxc_ast::ast::BindingIdentifier<'_>| {
        id.symbol_id.get().is_none_or(|symbol| {
            scoping
                .get_resolved_references(symbol)
                .any(oxc_syntax::reference::Reference::is_write)
        })
    };
    let mut bindings = BTreeMap::new();
    for statement in &program.body {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            other => other.as_declaration(),
        };
        match declaration {
            Some(Declaration::FunctionDeclaration(function)) => {
                if let Some(id) = function.id.as_ref().filter(|id| !assigned(id)) {
                    bindings.insert(function.span.start, id.name.to_string());
                }
            }
            Some(Declaration::VariableDeclaration(variables)) => {
                for declarator in &variables.declarations {
                    let (Some(function), Some(id)) = (
                        declarator.init.as_ref().and_then(function_value),
                        declarator.id.get_binding_identifier(),
                    ) else {
                        continue;
                    };
                    if !assigned(id) {
                        bindings.insert(function.span.start, id.name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    bindings
}

/// The local names of the imports that the program reads as values. A
/// TypeScript transform removes an import binding with no such read.
fn value_imports(program: &Program<'_>, semantic: &oxc_semantic::Semantic<'_>) -> BTreeSet<String> {
    let scoping = semantic.scoping();
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ImportDeclaration(import) => import.specifiers.as_ref(),
            _ => None,
        })
        .flatten()
        .filter(|specifier| {
            scoping
                .get_resolved_references(specifier.symbol_id())
                .any(|reference| reference.is_value() && !reference.flags().is_value_as_type())
        })
        .map(|specifier| specifier.local().name.to_string())
        .collect()
}

/// Gives the outline of `program`, the parsed `source`, with its outer
/// function `bodies` in source order.
pub fn outline(program: &Program<'_>, source: &str, bodies: &[Body]) -> Outline {
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(crate::outline_held::may_hold_modules(source))
        .build(program)
        .semantic;
    let held = crate::outline_held::held_modules(&semantic);
    let mut references = References::default();
    references.load_imports = load_imports(program, &semantic);
    references.bounded = held.bounded;
    references.wrapper_locals = wrapper_locals(&semantic);
    references.visit_program(program);
    let mut refs = references.names;
    refs.sort_unstable();
    let mut loads = references.loads;
    loads.extend(held.loads);
    loads.sort_unstable();
    let mut reads = references.reads;
    reads.extend(held.reads);
    reads.sort_unstable();
    let mut this_reads = references.this_reads;
    this_reads.sort_unstable();
    let mut members: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for (offset, member) in references.members {
        members.entry(offset).or_default().push(member);
    }
    let value_imports = value_imports(program, &semantic);
    let masker = masker(program, source);
    let mut skeleton = Xxh3::new();
    // A directive such as "use strict" changes how each function runs, and
    // a pragma comment changes the code that the transform gives.
    for directive in &program.directives {
        skeleton.update(b"directive\0");
        skeleton.update(
            masker
                .text(directive.span.start, directive.span.end)
                .as_bytes(),
        );
    }
    for comment in &program.comments {
        let text = masker.text(comment.span.start, comment.span.end);
        if is_pragma(text) {
            skeleton.update(b"pragma\0");
            skeleton.update(text.as_bytes());
        }
    }
    let mut builder = Builder {
        masker,
        bodies,
        body_spans: bodies.iter().map(|body| body.span).collect(),
        refs,
        value_imports,
        keys: vec![None; bodies.len()],
        skeleton,
        skeleton_refs: BTreeSet::new(),
        bindings: BTreeMap::new(),
        declarators: Vec::new(),
        loads,
        reads,
        this_reads,
        member_calls: references.member_calls,
        function_bindings: function_bindings(program, &semantic),
        assigned: assigned_names(&semantic),
        opaque_props: held.opaque,
        members,
        decorated: references.decorated,
        skeleton_reads: BTreeSet::new(),
        code: 0,
        exports: BTreeSet::new(),
        reexports: BTreeMap::new(),
        forwards: BTreeSet::new(),
        imports: BTreeMap::new(),
        declared: BTreeSet::new(),
        code_exports: BTreeSet::new(),
        binding_exports: BTreeSet::new(),
        skeleton_loads: false,
        star_exports: 0,
    };
    for statement in &program.body {
        builder.statement(statement);
    }
    builder.finish()
}
