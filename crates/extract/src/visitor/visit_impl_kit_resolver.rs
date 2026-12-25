//! Paths that a `createResolver` helper builds from the module directory.
//!
//! `createResolver(import.meta.url)` of `@nuxt/kit` returns an object with a
//! `resolve` function. `resolve("./runtime/plugin")` joins the path to the
//! directory of the current file, and Nuxt, Vite or Nitro then loads the file
//! (issue #7213). `astro-integration-kit` exports the same helper. A static
//! path becomes a speculative reference that credits the whole module, because
//! the consumer can read any export.

use oxc_ast::ast::*;

use super::super::super::ModuleInfoExtractor;
use super::super::super::declarations::ModuleRelativePath;
use super::super::extract_object_pattern_bindings;
use super::super::visit_module_require::is_import_meta_url;
use super::visit_path_references::{PathConsumer, is_join_callee, static_segment};
use super::visit_vite_config::{insert_scoped_api_binding, resolve_scoped_api_binding};
use crate::visitor::ImportPresenceFlags;
use crate::{ImportInfo, ImportedName};

const CREATE_RESOLVER: &str = "createResolver";

/// The packages that export `createResolver`.
const CREATE_RESOLVER_SOURCES: &[&str] = &["@nuxt/kit", "nuxt/kit", "astro-integration-kit"];

/// What a local name of a `createResolver(<module directory>)` result holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum KitResolverBindingKind {
    /// The object that `createResolver` returns.
    Resolver,
    /// A function of that object.
    Function(KitResolverFunction),
}

/// A function of a resolver object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum KitResolverFunction {
    /// `resolve(...segments)` joins every argument to the module directory.
    Resolve,
    /// `resolvePath(path, options)` also accepts an alias or a package name.
    ResolvePath,
}

impl KitResolverFunction {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "resolve" => Some(Self::Resolve),
            "resolvePath" => Some(Self::ResolvePath),
            _ => None,
        }
    }
}

/// How an enclosing call uses the path that a resolver call gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::visitor) enum KitResolverArgumentUse {
    /// The base of a longer path, as in `resolve(resolve("./dir"), "a.ts")`.
    Directory,
    /// A file system function, which reads no export of the module.
    FileSystem,
}

/// The `node:fs` functions that read or copy the file of a path argument.
const FILE_SYSTEM_FUNCTIONS: &[&str] = &[
    "access",
    "accessSync",
    "copyFile",
    "copyFileSync",
    "createReadStream",
    "existsSync",
    "readFile",
    "readFileSync",
    "stat",
    "statSync",
];

/// The path prefixes that `resolvePath` reads as a Nuxt directory alias.
const DIRECTORY_ALIASES: &[&str] = &["~/", "@/", "~~/", "@@/"];

/// Whether the options of `resolvePath(path, options)` keep the module
/// directory as the base and a file as the target.
fn keeps_file_target(options: &[Argument<'_>]) -> bool {
    match options {
        [] => true,
        [Argument::ObjectExpression(options)] => options.properties.iter().all(|property| {
            matches!(property, ObjectPropertyKind::ObjectProperty(property)
                if property
                    .key
                    .static_name()
                    .is_some_and(|name| name != "cwd" && name != "type"))
        }),
        _ => false,
    }
}

fn is_file_system_callee(callee: &Expression<'_>) -> bool {
    let name = match callee.get_inner_expression() {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return false,
    };
    FILE_SYSTEM_FUNCTIONS.contains(&name)
}

/// The call that gives the value of `argument`, also behind an `await`.
fn argument_call<'a, 'b>(argument: &'b Argument<'a>) -> Option<&'b CallExpression<'a>> {
    match argument.as_expression()?.get_inner_expression() {
        Expression::CallExpression(call) => Some(call),
        Expression::AwaitExpression(awaited) => match awaited.argument.get_inner_expression() {
            Expression::CallExpression(call) => Some(call),
            _ => None,
        },
        _ => None,
    }
}

fn is_create_resolver_import(import: &ImportInfo) -> bool {
    CREATE_RESOLVER_SOURCES.contains(&import.source.as_str())
        && !import.is_type_only
        && matches!(
            import.imported_name(),
            ImportedName::Named(name) if name == CREATE_RESOLVER
        )
}

impl ModuleInfoExtractor {
    /// Record `const resolver = createResolver(import.meta.url)` and
    /// `const { resolve } = createResolver(import.meta.url)`.
    pub(in crate::visitor) fn record_kit_resolver_declarator_binding(
        &mut self,
        kind: VariableDeclarationKind,
        declarator: &VariableDeclarator<'_>,
        init: &Expression<'_>,
    ) {
        if kind != VariableDeclarationKind::Const || !self.is_kit_resolver(init) {
            return;
        }
        match &declarator.id {
            BindingPattern::BindingIdentifier(id) => {
                self.insert_kit_resolver_binding(
                    id.name.to_string(),
                    KitResolverBindingKind::Resolver,
                );
            }
            BindingPattern::ObjectPattern(pattern) => {
                for (local_name, source_name) in extract_object_pattern_bindings(pattern) {
                    if let Some(function) = KitResolverFunction::from_name(&source_name) {
                        self.insert_kit_resolver_binding(
                            local_name,
                            KitResolverBindingKind::Function(function),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn insert_kit_resolver_binding(&mut self, name: String, kind: KitResolverBindingKind) {
        let depth = self.nested_declaration_stack.len();
        let catch_depth = self.catch_scope_depth();
        insert_scoped_api_binding(
            &mut self.const_specifiers.kit_resolver_bindings,
            name,
            depth,
            catch_depth,
            kind,
        );
    }

    fn kit_resolver_binding(&self, name: &str) -> Option<KitResolverBindingKind> {
        resolve_scoped_api_binding(self, &self.const_specifiers.kit_resolver_bindings, name)
    }

    /// Whether `expr` is a resolver for the directory of the current module:
    /// the `createResolver` call, or a binding of that call.
    fn is_kit_resolver(&self, expr: &Expression<'_>) -> bool {
        if !self.has_import_flag(ImportPresenceFlags::HAS_KIT_RESOLVER) {
            return false;
        }
        match expr.get_inner_expression() {
            Expression::Identifier(id) => {
                self.kit_resolver_binding(id.name.as_str())
                    == Some(KitResolverBindingKind::Resolver)
            }
            Expression::CallExpression(call) => {
                let Expression::Identifier(callee) = call.callee.get_inner_expression() else {
                    return false;
                };
                let [base] = call.arguments.as_slice() else {
                    return false;
                };
                self.imports_for_local(callee.name.as_str())
                    .any(is_create_resolver_import)
                    && !self.nested_scope_shadows(callee.name.as_str())
                    && base.as_expression().is_some_and(|base| {
                        is_import_meta_url(base) || self.is_current_module_dir_expression(base)
                    })
            }
            _ => false,
        }
    }

    fn kit_resolver_function(&self, callee: &Expression<'_>) -> Option<KitResolverFunction> {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => match self.kit_resolver_binding(id.name.as_str())? {
                KitResolverBindingKind::Function(function) => Some(function),
                KitResolverBindingKind::Resolver => None,
            },
            Expression::StaticMemberExpression(member) => {
                let function = KitResolverFunction::from_name(member.property.name.as_str())?;
                self.is_kit_resolver(&member.object).then_some(function)
            }
            _ => None,
        }
    }

    /// The path of a resolver call with static arguments. The first argument
    /// can also be a path below the module directory, as in
    /// `resolve(runtimeDir, "plugin")`.
    pub(super) fn kit_resolver_path(
        &self,
        call: &CallExpression<'_>,
    ) -> Option<ModuleRelativePath> {
        if !self.has_import_flag(ImportPresenceFlags::HAS_KIT_RESOLVER) {
            return None;
        }
        let function = self.kit_resolver_function(&call.callee)?;
        let (first, rest) = call.arguments.split_first()?;
        if function == KitResolverFunction::ResolvePath && !keeps_file_target(rest) {
            return None;
        }
        let mut path = match static_segment(first) {
            Some(text) => {
                if function == KitResolverFunction::ResolvePath && !text.starts_with('.') {
                    return None;
                }
                let mut path = ModuleRelativePath::default();
                path.push(&text).then_some(path)?
            }
            None => self.module_relative_path(first.as_expression()?)?,
        };
        if function == KitResolverFunction::Resolve {
            for segment in rest {
                if !path.push(&static_segment(segment)?) {
                    return None;
                }
            }
        }
        Some(path)
    }

    /// The path of `resolvePath("~/file")`. The import resolver knows the
    /// target of the alias.
    fn kit_resolver_alias_path(&self, call: &CallExpression<'_>) -> Option<String> {
        let (first, options) = call.arguments.split_first()?;
        let path = static_segment(first).filter(|path| {
            DIRECTORY_ALIASES
                .iter()
                .any(|alias| path.starts_with(alias))
        })?;
        let is_resolve_path =
            self.kit_resolver_function(&call.callee) == Some(KitResolverFunction::ResolvePath);
        (is_resolve_path && keeps_file_target(options)).then_some(path)
    }

    /// Record how `call` uses the path of each resolver call in its arguments.
    /// The visitor reaches `call` before its arguments.
    fn record_kit_resolver_argument_uses(&mut self, call: &CallExpression<'_>) {
        let (arguments, used_as) = if is_file_system_callee(&call.callee) {
            (
                call.arguments.as_slice(),
                KitResolverArgumentUse::FileSystem,
            )
        } else if call.arguments.len() > 1
            && (is_join_callee(&call.callee) || self.kit_resolver_function(&call.callee).is_some())
        {
            (&call.arguments[..1], KitResolverArgumentUse::Directory)
        } else {
            return;
        };
        for inner in arguments.iter().filter_map(argument_call) {
            self.const_specifiers
                .kit_resolver_argument_uses
                .insert(inner.span, used_as);
        }
    }

    /// Record the file that a resolver call names. The path can omit its
    /// extension, because Nuxt and Vite try each script extension.
    pub(super) fn try_record_kit_resolver_reference(&mut self, call: &CallExpression<'_>) {
        if !self.has_import_flag(ImportPresenceFlags::HAS_KIT_RESOLVER) {
            return;
        }
        self.record_kit_resolver_argument_uses(call);
        let used_as = self
            .const_specifiers
            .kit_resolver_argument_uses
            .remove(&call.span);
        let consumer = match used_as {
            Some(KitResolverArgumentUse::Directory) => return,
            Some(KitResolverArgumentUse::FileSystem) => PathConsumer::Unknown,
            None => PathConsumer::Framework,
        };
        let specifier = self.kit_resolver_alias_path(call).or_else(|| {
            self.kit_resolver_path(call)
                .and_then(|path| path.relative_file_specifier())
        });
        if let Some(specifier) = specifier {
            self.push_path_reference(specifier, call.span, consumer);
        }
    }
}
