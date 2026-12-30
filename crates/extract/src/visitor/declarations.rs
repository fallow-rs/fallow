//! Declaration extraction helpers for `ModuleInfoExtractor`.
//!
//! These are inherent methods that extract export information from
//! declaration AST nodes, binding patterns, and require/import patterns.

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrayPattern, ArrowFunctionExpression, AssignmentTarget,
    AssignmentTargetMaybeDefault, AssignmentTargetProperty, BindingPattern, CallExpression,
    Declaration, Expression, Function, IdentifierReference, ObjectAssignmentTarget, ObjectPattern,
    Statement, TSEnumMemberName, TSImportEqualsDeclaration, TSModuleReference,
    TSNamespaceDeclaration, TSNamespaceDeclarationBody, VariableDeclarator,
};

use oxc_ast_visit::{Visit, walk};
use rustc_hash::FxHashSet;

use crate::js_text::JsText;
use crate::{
    ExportInfo, ExportName, MemberInfo, MemberKind, RequireCallInfo, SemanticFact,
    StringEnumMemberValueFact,
};
use fallow_types::extract::ClassHeritageInfo;

use super::helpers::{
    extract_class_generic_instance_bindings, extract_class_instance_bindings,
    extract_class_type_parameter_names, extract_implemented_interface_names,
    extract_super_class_name, extract_super_class_type_args, has_angular_class_decorator,
};
use super::{
    MemberAccess, ModuleInfoExtractor, destructured_static_keys, extract_import_expression,
};

/// What a module-scope binding holds when it names a path of the current
/// module, such as `const __dirname = path.dirname(__filename)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ModulePathBinding {
    /// The file path of the current module.
    File,
    /// The directory of the current module.
    Directory,
    /// The working directory can differ from the directory of the module.
    WorkingDirectory,
    /// A `__filename` or `__dirname` binding that holds another value.
    Other,
}

/// A path relative to the directory of the current module, as normalized
/// segments: `parents` steps up, then `parts` down.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct ModuleRelativePath {
    pub(super) parents: usize,
    pub(super) parts: Vec<String>,
}

/// Collects the identifiers in enum initializers that name an enum member. A
/// binding of a function in the initializer hides the member of that name.
struct EnumSiblingReads {
    members: FxHashSet<String>,
    read: Vec<String>,
}

impl<'a> Visit<'a> for EnumSiblingReads {
    fn visit_identifier_reference(&mut self, identifier: &oxc_ast::ast::IdentifierReference<'a>) {
        if self.members.contains(identifier.name.as_str()) {
            self.read.push(identifier.name.to_string());
        }
    }

    fn visit_binding_identifier(&mut self, identifier: &oxc_ast::ast::BindingIdentifier<'a>) {
        self.members.remove(identifier.name.as_str());
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: oxc_semantic::ScopeFlags) {
        let outer = self.members.clone();
        walk::walk_function(self, function, flags);
        self.members = outer;
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        let outer = self.members.clone();
        walk::walk_arrow_function_expression(self, arrow);
        self.members = outer;
    }
}

impl ModuleInfoExtractor {
    pub(crate) fn record_string_enum_member_values(
        &mut self,
        enumd: &oxc_ast::ast::TSEnumDeclaration<'_>,
    ) {
        for member in &enumd.body.members {
            let Some(Expression::StringLiteral(value)) = member.initializer.as_ref() else {
                continue;
            };
            let member_name = match &member.id {
                TSEnumMemberName::Identifier(id) => id.name.to_string(),
                TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => {
                    name.value.text().into_owned()
                }
                TSEnumMemberName::ComputedTemplateString(_) => continue,
            };
            if !enumd.declare {
                self.record_static_enum_member_literal(
                    enumd.id.name.as_str(),
                    &member_name,
                    value.value.text().into_owned(),
                );
            }
            self.semantic_facts
                .push(SemanticFact::StringEnumMemberValue(
                    StringEnumMemberValueFact {
                        enum_name: enumd.id.name.to_string(),
                        member_name,
                        value: value.value.text().into_owned(),
                    },
                ));
        }
    }

    /// Record each bare read of a sibling member in an enum initializer
    /// (`RW = R | W`) as the member access that `Enum.R` gives.
    pub(crate) fn record_enum_sibling_reads(
        &mut self,
        enumd: &oxc_ast::ast::TSEnumDeclaration<'_>,
    ) {
        let mut reads = EnumSiblingReads {
            members: enumd
                .body
                .members
                .iter()
                .map(|member| member.id.static_name().text().into_owned())
                .collect(),
            read: Vec::new(),
        };
        for initializer in enumd
            .body
            .members
            .iter()
            .filter_map(|member| member.initializer.as_ref())
        {
            reads.visit_expression(initializer);
        }
        self.member_accesses
            .extend(reads.read.into_iter().map(|member| MemberAccess {
                object: enumd.id.name.to_string(),
                member,
            }));
    }

    pub(crate) fn extract_declaration_exports(&mut self, decl: &Declaration<'_>) {
        match decl {
            Declaration::VariableDeclaration(var) => {
                for declarator in &var.declarations {
                    self.extract_binding_pattern_names(&declarator.id, var.declare);
                    if !var.declare {
                        self.record_inline_server_action_const(declarator);
                    }
                }
            }
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = func.id.as_ref() {
                    self.upsert_function_declaration_export(id.name.as_str(), id.span);
                    if func.declare {
                        self.semantic_facts
                            .push(SemanticFact::AmbientValueExport(id.span.start));
                    }
                    // An exported `async function f() { "use server" }` in a
                    // non-`"use server"` file is an inline Server Action; record
                    // its export name so the `unused-server-action` reclassifier
                    // can move a dead one out of `unused-export`. Only exported
                    // declarations reach this path, so capture is exported-only.
                    if super::visit_impl::function_body_has_use_server(func.body.as_deref()) {
                        self.inline_server_action_exports.push(id.name.to_string());
                    }
                }
            }
            Declaration::ClassDeclaration(class) => {
                self.extract_class_declaration_export(class);
            }
            Declaration::TSTypeAliasDeclaration(alias) => {
                self.push_type_export(&alias.id.name, alias.id.span);
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                self.push_type_export(&iface.id.name, iface.id.span);
            }
            Declaration::TSEnumDeclaration(enumd) => {
                self.extract_enum_declaration_export(enumd);
            }
            Declaration::TSNamespaceDeclaration(namespace) => {
                let is_type_only = namespace_is_type_only(namespace);
                let structurally_type_only = is_type_only && !namespace.declare;
                if structurally_type_only {
                    self.structural_type_only_namespace_spans
                        .push(namespace.id.span);
                }
                if is_type_only {
                    self.semantic_facts
                        .push(SemanticFact::TypeOnlyNamespaceExport(
                            namespace.id.span.start,
                        ));
                }
                self.extract_module_declaration_export(
                    namespace.id.name.to_string(),
                    namespace.id.span,
                    is_type_only,
                );
            }
            Declaration::TSExternalModuleDeclaration(module) => {
                self.extract_module_declaration_export(
                    module.id.value.text().into_owned(),
                    module.id.span,
                    module.declare,
                );
            }
            Declaration::TSImportEqualsDeclaration(import_equals) => {
                self.record_exported_import_equals(import_equals);
            }
            // `export declare global { ... }` augments the global scope; it
            // declares no export of this file.
            Declaration::TSGlobalDeclaration(_) => {}
        }
    }

    fn upsert_function_declaration_export(&mut self, name: &str, span: oxc_span::Span) {
        if let Some(existing) = self
            .exports
            .iter_mut()
            .find(|e| matches!(&e.name, ExportName::Named(n) if n == name))
        {
            existing.span = span;
            existing.set_type_only(false);
        } else {
            self.exports
                .push(ExportInfo::named(name.to_owned(), false, span));
        }
    }

    fn extract_class_declaration_export(&mut self, class: &oxc_ast::ast::Class<'_>) {
        let Some(id) = class.id.as_ref() else {
            return;
        };
        let is_angular = has_angular_class_decorator(class);
        self.record_angular_inputs_outputs(class, is_angular);
        let members = self.class_members(class, is_angular);
        let super_class = extract_super_class_name(class);
        let implemented_interfaces = extract_implemented_interface_names(class);
        let instance_bindings =
            extract_class_instance_bindings(class, |local_name, source, imported_name| {
                self.is_named_import_from(local_name, source, imported_name)
            });
        let generic_instance_bindings = extract_class_generic_instance_bindings(class);
        if super_class.is_some()
            || !implemented_interfaces.is_empty()
            || !instance_bindings.is_empty()
            || !generic_instance_bindings.is_empty()
        {
            self.class_heritage.push(ClassHeritageInfo {
                export_name: id.name.to_string(),
                super_class: super_class.clone(),
                implements: implemented_interfaces,
                type_parameters: extract_class_type_parameter_names(class),
                instance_bindings,
                super_class_type_args: extract_super_class_type_args(class),
                generic_instance_bindings,
                binding_super_class: None,
                extends_root: None,
                local_base_extends: Vec::new(),
                local_base_implements: Vec::new(),
            });
        }
        if class.declare {
            self.semantic_facts
                .push(SemanticFact::AmbientValueExport(id.span.start));
        }
        self.exports.push({
            let mut export_info = ExportInfo::named(id.name.to_string(), false, id.span);
            export_info.set_members(members);
            if let Some(value) = super_class {
                export_info.set_super_class(value);
            }
            export_info
        });
    }

    fn extract_enum_declaration_export(&mut self, enumd: &oxc_ast::ast::TSEnumDeclaration<'_>) {
        let members: Vec<MemberInfo> = enumd
            .body
            .members
            .iter()
            .filter_map(|member| {
                let name = match &member.id {
                    TSEnumMemberName::Identifier(id) => id.name.to_string(),
                    TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => {
                        s.value.text().into_owned()
                    }
                    TSEnumMemberName::ComputedTemplateString(_) => return None,
                };
                Some(MemberInfo {
                    name,
                    kind: MemberKind::EnumMember,
                    span: member.span,
                    has_decorator: false,
                    decorator_names: Vec::new(),
                    is_instance_returning_static: false,
                    is_self_returning: false,
                    override_base: None,
                    is_protected: false,
                    is_static: false,
                    pairs_with_symbol_dispose: false,
                    is_declaration_only: false,
                })
            })
            .collect();
        if enumd.declare {
            self.semantic_facts
                .push(SemanticFact::AmbientValueExport(enumd.id.span.start));
        }
        self.exports.push({
            let mut export_info =
                ExportInfo::named(enumd.id.name.to_string(), false, enumd.id.span);
            export_info.set_members(members);
            export_info
        });
    }

    /// A namespace that holds only types still merges with a function, class,
    /// enum, or variable of the same name into one runtime binding. Keep the
    /// namespace entry a value in that case, so a value import of the merged
    /// name credits it and it does not surface as a separate unused type.
    pub(super) fn keep_value_merged_namespaces_as_values(&mut self) {
        if self.structural_type_only_namespace_spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.structural_type_only_namespace_spans);
        let merged_value_names: Vec<ExportName> = self
            .exports
            .iter()
            .filter(|export| spans.contains(&export.span))
            .filter(|namespace| {
                self.exports.iter().any(|other| {
                    !other.is_type_only()
                        && other.name == namespace.name
                        && !spans.contains(&other.span)
                })
            })
            .map(|namespace| namespace.name.clone())
            .collect();
        for export in &mut self.exports {
            if spans.contains(&export.span) && merged_value_names.contains(&export.name) {
                export.set_type_only(false);
            }
        }
    }

    fn extract_module_declaration_export(
        &mut self,
        name: String,
        span: oxc_span::Span,
        ns_type_only: bool,
    ) {
        self.exports
            .push(ExportInfo::named(name, ns_type_only, span));
    }

    fn extract_binding_pattern_names(&mut self, pattern: &BindingPattern<'_>, is_ambient: bool) {
        for id in pattern.get_binding_identifiers() {
            if is_ambient {
                self.semantic_facts
                    .push(SemanticFact::AmbientValueExport(id.span.start));
            }
            self.exports
                .push(ExportInfo::named(id.name.to_string(), false, id.span));
        }
    }

    /// Record an exported `const f = () => { "use server" }` /
    /// `const f = async () => {...}` / `const f = function() {...}` inline Server
    /// Action by its binding name, so the `unused-server-action` reclassifier can
    /// move a dead one out of `unused-export`. Only fires for a plain identifier
    /// binding whose initializer is an arrow / function expression with a body
    /// carrying an inline `"use server"` directive.
    fn record_inline_server_action_const(&mut self, declarator: &VariableDeclarator<'_>) {
        let Some(init) = declarator.init.as_ref() else {
            return;
        };
        let body_has_use_server = match init {
            Expression::ArrowFunctionExpression(arrow) => {
                super::visit_impl::function_body_has_use_server(arrow.body.as_function_body())
            }
            Expression::FunctionExpression(func) => {
                super::visit_impl::function_body_has_use_server(func.body.as_deref())
            }
            _ => false,
        };
        if !body_has_use_server {
            return;
        }
        if let BindingPattern::BindingIdentifier(id) = &declarator.id {
            self.inline_server_action_exports.push(id.name.to_string());
        }
    }

    /// Extract namespace member names from a declaration inside a namespace body.
    ///
    /// Called when `namespace_depth > 0` to collect inner exported declarations
    /// as `MemberInfo` entries instead of top-level module exports.
    pub(crate) fn extract_namespace_members(&mut self, decl: &Declaration<'_>) {
        match decl {
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = func.id.as_ref() {
                    self.push_namespace_member(id.name.to_string(), id.span);
                }
            }
            Declaration::VariableDeclaration(var) => {
                for declarator in &var.declarations {
                    for id in declarator.id.get_binding_identifiers() {
                        self.push_namespace_member(id.name.to_string(), id.span);
                    }
                }
            }
            Declaration::ClassDeclaration(class) => {
                if let Some(id) = class.id.as_ref() {
                    self.push_namespace_member(id.name.to_string(), id.span);
                }
            }
            Declaration::TSEnumDeclaration(enumd) => {
                self.push_namespace_member(enumd.id.name.to_string(), enumd.id.span);
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                self.push_namespace_member(iface.id.name.to_string(), iface.id.span);
            }
            Declaration::TSTypeAliasDeclaration(alias) => {
                self.push_namespace_member(alias.id.name.to_string(), alias.id.span);
            }
            Declaration::TSNamespaceDeclaration(namespace) => {
                self.push_namespace_member(namespace.id.name.to_string(), namespace.id.span);
            }
            Declaration::TSExternalModuleDeclaration(module) => {
                self.push_namespace_member(module.id.value.text().into_owned(), module.id.span);
            }
            Declaration::TSImportEqualsDeclaration(import_equals) => {
                self.record_exported_import_equals(import_equals);
            }
            // `declare global { ... }` inside a namespace body augments the
            // global scope; it contributes no namespace member.
            Declaration::TSGlobalDeclaration(_) => {}
        }
    }

    /// Push a single namespace-member entry with the shared `NamespaceMember`
    /// defaults (no decorator / static / self-return signals).
    /// A member of a nested namespace gets the dotted path from the exported
    /// root namespace (`Inner.x`).
    pub(super) fn push_namespace_member(&mut self, name: String, span: oxc_span::Span) {
        let name = if self.namespace_member_path.is_empty() {
            name
        } else {
            format!("{}.{name}", self.namespace_member_path.join("."))
        };
        self.pending_namespace_members.push(MemberInfo {
            name,
            kind: MemberKind::NamespaceMember,
            span,
            has_decorator: false,
            decorator_names: Vec::new(),
            is_instance_returning_static: false,
            is_self_returning: false,
            override_base: None,
            is_protected: false,
            is_static: false,
            pairs_with_symbol_dispose: false,
            is_declaration_only: false,
        });
    }

    /// Handle `const x = require('./y')` patterns, recording the require call
    /// and tracking namespace bindings for later member access narrowing.
    pub(super) fn handle_require_declaration(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        call: &CallExpression<'_>,
        source: &str,
    ) {
        // Span of the specifier string literal (with quotes) for the diagnostic
        // squiggly; falls back to the whole call when the argument is not a
        // plain string literal.
        let source_span = match call.arguments.first() {
            Some(Argument::StringLiteral(lit)) => lit.span,
            _ => call.span,
        };
        match &declarator.id {
            BindingPattern::ObjectPattern(obj_pat) => {
                // An empty name list means the whole module object. A computed
                // key reads an export that has no static name, so the pattern
                // keeps no name list then.
                let names = destructured_static_keys(obj_pat).unwrap_or_default();
                self.require_calls.push(RequireCallInfo {
                    source: source.to_string(),
                    span: call.span,
                    source_span,
                    destructured_names: names,
                    destructured_locals: extract_destructured_locals(obj_pat),
                    local_name: None,
                    is_type_only: false,
                });
                self.handled_require_spans.insert(call.span);
            }
            BindingPattern::BindingIdentifier(id) => {
                let local = id.name.to_string();
                self.record_namespace_binding_name(local.clone());
                self.require_calls.push(RequireCallInfo {
                    source: source.to_string(),
                    span: call.span,
                    source_span,
                    destructured_names: Vec::new(),
                    destructured_locals: Vec::new(),
                    local_name: Some(local),
                    is_type_only: false,
                });
                self.handled_require_spans.insert(call.span);
            }
            _ => {}
        }
    }

    /// Handle `import X = require('./y')`, the TypeScript spelling of a
    /// CommonJS require binding. It records the same shape the
    /// `BindingIdentifier` arm of [`Self::handle_require_declaration`] records
    /// for `const X = require('./y')`: one non-destructured require call plus
    /// the namespace binding name, so the target keeps its edge and `X.member`
    /// narrows the target's exports the way a namespace import does (issue
    /// #2365). The two paths run in parallel rather than one calling the other,
    /// because a `TSExternalModuleReference` carries a `StringLiteral` where the
    /// variable form carries a `CallExpression`; the `handled_require_spans`
    /// insert is therefore deliberately absent, since `record_bare_require_call`
    /// only ever sees call expressions.
    ///
    /// The binding is also recorded in `import_equals_bindings` so the semantic
    /// pass classifies its type and value usage: without that, `X.SomeType` in
    /// type position would leave the target's type exports uncredited.
    ///
    /// `import type X = require('./y')` is the one spelling TypeScript erases
    /// completely: the emitted JavaScript holds no `require` call at all. It
    /// keeps the edge, because the target is still a type-space reference, but
    /// carries `is_type_only`, so dependency classification treats it the way
    /// it treats `import type * as X from './y'` instead of claiming the
    /// package is imported at runtime.
    ///
    /// `import X = Some.Namespace` names an entity declared in this file rather
    /// than a module, so it records nothing.
    pub(super) fn handle_import_equals_declaration(
        &mut self,
        decl: &TSImportEqualsDeclaration<'_>,
    ) {
        let TSModuleReference::ExternalModuleReference(reference) = &decl.module_reference else {
            return;
        };
        let local = decl.id.name.to_string();
        self.record_namespace_binding_name(local.clone());
        self.import_equals_bindings.push(local.clone());
        self.require_calls.push(RequireCallInfo {
            source: reference.expression.value.text().into_owned(),
            // The `require('./y')` reference, matching the call span a
            // `const X = require('./y')` declaration records.
            span: reference.span,
            source_span: reference.expression.span,
            destructured_names: Vec::new(),
            destructured_locals: Vec::new(),
            local_name: Some(local),
            is_type_only: decl.import_kind.is_type(),
        });
    }

    /// Credit the exported form, `export import X = require('./y')`, with a
    /// whole-object use of its binding.
    ///
    /// The declaration hands the required module object to consumers the graph
    /// cannot enumerate, exactly as `import * as X from './y'; export { X }`
    /// does, so every export of the target is credited. Without it an entry
    /// point that only re-exports the binding has no member access to narrow
    /// with, `is_entry_with_no_access` fires, and every export of the target
    /// turns into a false `unused-export` row (issues #2365, #2373).
    ///
    /// The credit is unconditional, matching the twin, which has no condition
    /// either: `narrow_namespace_references` matches `whole_object_uses`
    /// against the local name of an import edge of this same file, and a
    /// file-level `import X = require(...)` owns that name outright, because a
    /// second root binding of it is a TypeScript duplicate-identifier error.
    /// The one shape that can still collide is a same-named require inside a
    /// nested scope (`const X = require('./other')` in a function body), which
    /// over-credits `./other`; that direction loses a finding and never invents
    /// one, whereas withholding the credit reported every export of the real
    /// target as unused.
    ///
    /// [`Self::push_whole_object_use`] deduplicates, so a whole-object use the
    /// walk records for the same name (a genuine `Object.values(X)`) stays one
    /// entry.
    ///
    /// The entity-name form stays out of scope: `export import X = Some.Ns`
    /// aliases a local declaration, not a module.
    ///
    /// The namespace-body call site (`namespace N { export import X =
    /// require('./x') }`) is defensive leniency only: TypeScript rejects that
    /// spelling with TS1147, so no compiling project reaches it. The file-level
    /// form is the one real code writes.
    fn record_exported_import_equals(&mut self, decl: &TSImportEqualsDeclaration<'_>) {
        if matches!(
            &decl.module_reference,
            TSModuleReference::ExternalModuleReference(_)
        ) {
            self.exported_import_equals_names
                .push(decl.id.name.to_string());
            self.push_whole_object_use(decl.id.name.to_string());
        }
    }

    /// Handle namespace destructuring: `const { a, b } = ns` where `ns` is a namespace
    /// import, dynamic import namespace, or require namespace.
    /// Records member accesses so the graph can narrow which exports are used.
    pub(super) fn handle_namespace_destructuring(
        &mut self,
        declarator: &VariableDeclarator<'_>,
        ident_name: &str,
    ) {
        if self.namespace_like_binding_is_shadowed(ident_name) {
            return;
        }
        if let BindingPattern::ObjectPattern(obj_pat) = &declarator.id {
            let Some(names) = destructured_static_keys(obj_pat) else {
                self.whole_object_uses.push(ident_name.to_string());
                return;
            };
            for member in names {
                self.member_accesses.push(MemberAccess {
                    object: ident_name.to_string(),
                    member,
                });
            }
        }
    }

    /// Record dynamic-import edges for a `const {..}/x = await import(...)`
    /// declaration. `sources` carries one specifier per statically-resolvable
    /// branch (a conditional/logical `import()` yields several), so each branch
    /// gets an edge crediting the same destructured names / namespace binding.
    ///
    /// Every branch is credited with every binding, so branch-correlated use
    /// (`cond ? m.xOnly() : m.yOnly()`) marks both members on both targets. That
    /// over-credits in the false-negative direction only (it can hide a dead
    /// export, never invent an `unused-export`), matching fallow's conservative
    /// posture; a grouped conditional edge would be needed for branch precision.
    pub(super) fn handle_dynamic_import_declaration(
        &mut self,
        pattern: &BindingPattern<'_>,
        import_span: oxc_span::Span,
        sources: &[String],
    ) {
        match pattern {
            BindingPattern::AssignmentPattern(assign) => {
                self.handle_dynamic_import_declaration(&assign.left, import_span, sources);
            }
            BindingPattern::ObjectPattern(obj_pat) => {
                match destructured_static_keys(obj_pat) {
                    Some(names) => self.push_dynamic_import_branches_with_locals(
                        sources,
                        import_span,
                        &names,
                        &extract_dynamic_import_destructured_locals(obj_pat),
                        None,
                    ),
                    None => {
                        self.push_bindingless_dynamic_import_branches(sources, import_span, true);
                    }
                }
                self.handled_import_spans.insert(import_span);
            }
            BindingPattern::BindingIdentifier(id) => {
                let local = id.name.to_string();
                self.record_namespace_binding_name(local.clone());
                self.push_dynamic_import_branches(sources, import_span, &[], Some(&local));
                self.handled_import_spans.insert(import_span);
            }
            BindingPattern::ArrayPattern(_) => {}
        }
    }

    /// Record dynamic-import edges for
    /// `const [a, b] = await Promise.all([import('./a'), import('./b')])`.
    ///
    /// Each pattern element binds the module of the array element at the same
    /// index, so each pair gets the same credit as a single
    /// `const a = await import('./a')`. A rest identifier receives every later
    /// module inside an array, so those modules get a whole-object credit. A
    /// hole binds nothing, so that `import()` stays a plain load.
    pub(super) fn handle_promise_all_dynamic_imports(
        &mut self,
        pattern: &ArrayPattern<'_>,
        elements: &[ArrayExpressionElement<'_>],
    ) {
        for (index, element) in elements.iter().enumerate() {
            let Some(import_expr) = element.as_expression().and_then(extract_import_expression)
            else {
                continue;
            };
            let mut sources = Vec::new();
            self.collect_dynamic_import_specifiers(&import_expr.source, &mut sources);
            if sources.is_empty() {
                continue;
            }
            if let Some(binding) = pattern.elements.get(index) {
                if let Some(binding) = binding.as_binding_pattern() {
                    self.handle_dynamic_import_declaration(binding, import_expr.span, &sources);
                } else {
                    self.discarded_import_spans.insert(import_expr.span);
                }
                continue;
            }
            match &pattern.rest {
                Some(rest) => {
                    if let BindingPattern::BindingIdentifier(id) = &rest.argument {
                        let local = id.name.to_string();
                        self.push_whole_object_use(local.clone());
                        self.push_dynamic_import_branches(
                            &sources,
                            import_expr.span,
                            &[],
                            Some(&local),
                        );
                        self.handled_import_spans.insert(import_expr.span);
                    }
                }
                None => {
                    self.discarded_import_spans.insert(import_expr.span);
                }
            }
        }
    }

    /// Record dynamic-import edges for `name = await import(...)`, where `name`
    /// is a binding declared elsewhere (for example a module-level `let` that a
    /// setup function fills). The binding then acts as a namespace, the same as
    /// `const name = await import(...)`: member reads through `name` credit
    /// only those exports, and a whole-value use credits the whole module. The
    /// assignment target itself is a write, not a whole-value use.
    pub(super) fn handle_dynamic_import_assignment(
        &mut self,
        target: &IdentifierReference<'_>,
        right: &Expression<'_>,
    ) {
        let Some(import_expr) = super::extract_import_expression(right) else {
            return;
        };
        let mut sources = Vec::new();
        self.collect_dynamic_import_specifiers(&import_expr.source, &mut sources);
        if sources.is_empty() {
            return;
        }
        let name = target.name.as_str();
        if super::is_unawaited_import(right) {
            self.promise_import_bindings.insert(name.to_string());
        }
        self.record_assigned_namespace_binding_name(name.to_string());
        self.push_dynamic_import_branches(&sources, import_expr.span, &[], Some(name));
        self.handled_import_spans.insert(import_expr.span);
        self.structured_namespace_reference_spans
            .insert(target.span);
    }

    /// Record dynamic-import edges for `({ a, b: localB } = await import(...))`,
    /// mirroring `const { a, b: localB } = await import(...)`. A rest target,
    /// computed property key, or unawaited promise falls through to the unbound
    /// dynamic-import path so whole-module credit stays intact.
    pub(super) fn handle_dynamic_import_object_assignment(
        &mut self,
        target: &ObjectAssignmentTarget<'_>,
        right: &Expression<'_>,
    ) {
        if target.rest.is_some() || super::is_unawaited_import(right) {
            return;
        }
        let Some(import_expr) = super::extract_import_expression(right) else {
            return;
        };
        let mut sources = Vec::new();
        self.collect_dynamic_import_specifiers(&import_expr.source, &mut sources);
        if sources.is_empty() {
            return;
        }
        let Some(bindings) = extract_object_assignment_names_and_locals(target) else {
            return;
        };
        if bindings.names.is_empty() {
            return;
        }
        self.push_dynamic_import_branches_with_locals(
            &sources,
            import_expr.span,
            &bindings.names,
            &bindings.locals,
            None,
        );
        self.handled_import_spans.insert(import_expr.span);
    }
}

/// Whether the export of `namespace` counts as a type: the namespace is
/// ambient, or it has no statement that creates a runtime object.
#[must_use]
pub fn namespace_is_type_only(namespace: &TSNamespaceDeclaration<'_>) -> bool {
    namespace.declare || !namespace_is_instantiated(namespace)
}

/// Whether a TypeScript namespace emits JavaScript, following the TypeScript
/// rule for instantiated namespaces. A namespace that holds only interfaces,
/// type aliases, ambient (`declare`) declarations, type-only imports and
/// exports, and nested namespaces of the same kind emits nothing, so its name
/// exists only in type space. Any other statement, exported or not, makes the
/// namespace a runtime object. A `const enum` and a non-type import alias count
/// as values here, which keeps the classification conservative.
fn namespace_is_instantiated(namespace: &TSNamespaceDeclaration<'_>) -> bool {
    if namespace.declare {
        return false;
    }
    match &namespace.body {
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            namespace_is_instantiated(inner)
        }
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            !block.directives.is_empty() || block.body.iter().any(statement_is_instantiated)
        }
    }
}

pub(super) fn statement_is_instantiated(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::EmptyStatement(_) => false,
        Statement::ExportDeclaration(export) => {
            !export.export_kind().is_type() && declaration_is_instantiated(&export.declaration)
        }
        Statement::ExportNamedDeclaration(export) => !export.export_kind.is_type(),
        Statement::ImportDeclaration(import) => !import.import_kind.is_type(),
        _ => statement
            .as_declaration()
            .is_none_or(declaration_is_instantiated),
    }
}

fn declaration_is_instantiated(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSGlobalDeclaration(_) => false,
        Declaration::VariableDeclaration(var) => !var.declare,
        Declaration::FunctionDeclaration(func) => !func.declare && func.body.is_some(),
        Declaration::ClassDeclaration(class) => !class.declare,
        Declaration::TSEnumDeclaration(enumd) => !enumd.declare,
        Declaration::TSNamespaceDeclaration(namespace) => namespace_is_instantiated(namespace),
        Declaration::TSExternalModuleDeclaration(module) => !module.declare,
        Declaration::TSImportEqualsDeclaration(import_equals) => {
            !import_equals.import_kind.is_type()
        }
    }
}

/// The `(property key, local name)` pair of each statically named property
/// of a destructuring pattern whose value is a plain identifier, with or
/// without a default (`{ exec: run }` and `{ exec: run = noop }` give
/// `("exec", "run")`). A rest element does not hide the named properties, so
/// this function keeps them.
fn extract_destructured_locals(obj_pat: &ObjectPattern<'_>) -> Vec<(String, String)> {
    obj_pat
        .properties
        .iter()
        .filter_map(|prop| {
            let target = match &prop.value {
                BindingPattern::AssignmentPattern(assign) => &assign.left,
                value => value,
            };
            let BindingPattern::BindingIdentifier(local) = target else {
                return None;
            };
            let key = prop.key.static_name()?;
            Some((key.text().into_owned(), local.name.to_string()))
        })
        .collect()
}

/// Like [`extract_destructured_locals`], but keeps `(exported, "")` for
/// non-identifier targets (such as `{ Foo: { nested } }`) so dynamic-import
/// resolution knows no local variable `Foo` was bound.
pub(super) fn extract_dynamic_import_destructured_locals(
    obj_pat: &ObjectPattern<'_>,
) -> Vec<(String, String)> {
    if obj_pat.rest.is_some() {
        return Vec::new();
    }
    obj_pat
        .properties
        .iter()
        .filter_map(|prop| {
            let key = prop.key.static_name()?;
            let target = match &prop.value {
                BindingPattern::AssignmentPattern(assign) => &assign.left,
                value => value,
            };
            let local = match target {
                BindingPattern::BindingIdentifier(local) => local.name.to_string(),
                _ => String::new(),
            };
            Some((key.text().into_owned(), local))
        })
        .collect()
}

struct DestructuredAssignmentBindings {
    names: Vec<String>,
    locals: Vec<(String, String)>,
}

/// Extract exported names and `(exported_name, local_name)` pairs from an object
/// assignment target (`({ a, b: localB } = await import(...))`). Returns `None`
/// when any property uses a computed key so the caller keeps whole-module credit.
fn extract_object_assignment_names_and_locals(
    target: &ObjectAssignmentTarget<'_>,
) -> Option<DestructuredAssignmentBindings> {
    let mut names = Vec::new();
    let mut locals = Vec::new();
    for property in &target.properties {
        match property {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(shorthand) => {
                let name = shorthand.binding.name.to_string();
                locals.push((name.clone(), name.clone()));
                names.push(name);
            }
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(prop) => {
                let key = prop.name.static_name()?;
                let exported = key.text().into_owned();
                let binding = match &prop.binding {
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(with_default) => {
                        Some(&with_default.binding)
                    }
                    other => other.as_assignment_target(),
                };
                let local = match binding {
                    Some(AssignmentTarget::AssignmentTargetIdentifier(local)) => {
                        local.name.to_string()
                    }
                    _ => String::new(),
                };
                locals.push((exported.clone(), local));
                names.push(exported);
            }
        }
    }
    Some(DestructuredAssignmentBindings { names, locals })
}
