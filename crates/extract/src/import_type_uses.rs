//! Uses of the whole module type `typeof import("./a")`.
//!
//! An import type without a qualifier gives the type of the whole module. The
//! visitor records it as an import that credits the file only. This pass uses
//! the semantic model to find what the code reads from that type:
//!
//! - `(typeof import("./a"))["v3"]` reads `v3`;
//! - `let api: typeof import("./a")` reads the members that the code reads
//!   from `api`;
//! - each other form hands the type on, so the code can read each export.
//!
//! Two forms keep the credit of the file only:
//!
//! - Tools write an entry for each module in a `declare module` block, and one
//!   for each export in a `declare global` block. Such an entry does not show
//!   that code uses the export.
//! - A module mock factory spreads the original module
//!   (`{ ...(await importOriginal<typeof import("./a")>()) }`). The spread
//!   names no export.

use fallow_types::extract::{ImportInfo, ImportedName};
use oxc_ast::AstKind;
use oxc_ast::ast::{BindingPattern, CallExpression, Expression, TSLiteral, TSType};
use oxc_semantic::{AstNodes, NodeId, Semantic, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::js_text::JsText;
use crate::namespace_member_uses::{destructured_keys, member_chain, unwrap_upward};
use crate::parse::CandidateFlags;

/// What the code reads from one `typeof import("./a")`.
#[derive(Debug, PartialEq, Eq)]
pub enum ModuleTypeUse {
    /// The code can read each export.
    Whole,
    /// The code reads only these exports, sorted and without repeats.
    Members(Vec<String>),
}

/// The use of each `typeof import("./a")` without a qualifier, by the span of
/// its import type. A type that credits only the file has no entry.
pub type ImportTypeUses = Vec<(Span, ModuleTypeUse)>;

/// Collect the use of each `typeof import("./a")` without a qualifier.
pub fn collect(
    semantic: &Semantic<'_>,
    imports: &[ImportInfo],
    flags: CandidateFlags,
) -> ImportTypeUses {
    if !imports.iter().any(is_import_type_without_qualifier) {
        return Vec::new();
    }
    let pass = Pass {
        semantic,
        nodes: semantic.nodes(),
        template_reads_root: flags.contains(CandidateFlags::TEMPLATE_READS_ROOT),
    };
    pass.nodes
        .iter()
        .filter_map(|node| {
            let AstKind::TSImportType(import_type) = node.kind() else {
                return None;
            };
            if import_type.qualifier.is_some() {
                return None;
            }
            let module_type = pass.module_type_use(node.id())?;
            Some((import_type.span, module_type))
        })
        .collect()
}

/// Replace the import record of each import type in `uses` with records that
/// credit the exports that the code reads.
pub fn apply(imports: &mut Vec<ImportInfo>, uses: ImportTypeUses) {
    for (span, module_type) in uses {
        let Some(position) = imports
            .iter()
            .position(|import| import.span == span && is_import_type_without_qualifier(import))
        else {
            continue;
        };
        let names = match module_type {
            // The namespace record credits each named export, and the default
            // record credits the default export. `export * as ns` in a
            // `declare module` block gives the same two records.
            ModuleTypeUse::Whole => vec![ImportedName::Namespace, ImportedName::Default],
            ModuleTypeUse::Members(names) => names.into_iter().map(ImportedName::Named).collect(),
        };
        let file_import = imports[position].clone();
        let mut records = names.into_iter().map(|name| {
            let is_star = matches!(name, ImportedName::Namespace | ImportedName::Default);
            file_import
                .clone()
                .with_binding(name, String::new())
                .with_type_only_star(is_star)
        });
        if let Some(first) = records.next() {
            imports[position] = first;
        }
        imports.extend(records);
    }
}

fn is_import_type_without_qualifier(import: &ImportInfo) -> bool {
    import.is_type_only && matches!(import.imported_name(), ImportedName::SideEffect)
}

struct Pass<'s, 'a> {
    semantic: &'s Semantic<'a>,
    nodes: &'s AstNodes<'a>,
    template_reads_root: bool,
}

impl Pass<'_, '_> {
    /// The use of the import type at `import_type`, or `None` when it credits
    /// only the file.
    fn module_type_use(&self, import_type: NodeId) -> Option<ModuleTypeUse> {
        let nodes = self.nodes;
        let query = nodes.parent_id(import_type);
        if !matches!(nodes.kind(query), AstKind::TSTypeQuery(_)) {
            return None;
        }
        let mut is_global = false;
        for ancestor in nodes.ancestor_kinds(query) {
            match ancestor {
                AstKind::TSExternalModuleDeclaration(_) => return None,
                AstKind::TSGlobalDeclaration(_) => is_global = true,
                _ => {}
            }
        }
        let mut outer = query;
        while matches!(nodes.parent_kind(outer), AstKind::TSParenthesizedType(_)) {
            outer = nodes.parent_id(outer);
        }
        let outer_span = nodes.kind(outer).span();
        let parent = nodes.parent_id(outer);
        match nodes.kind(parent) {
            AstKind::TSIndexedAccessType(indexed) if indexed.object_type.span() == outer_span => {
                match literal_keys(&indexed.index_type) {
                    Some(_) if is_global => None,
                    Some(keys) => members(keys),
                    None => Some(ModuleTypeUse::Whole),
                }
            }
            AstKind::TSTypeAnnotation(_) if !is_global => {
                let declarator = nodes.parent_id(parent);
                match nodes.kind(declarator) {
                    AstKind::VariableDeclarator(_) => self.declared_binding_use(declarator, false),
                    _ => Some(ModuleTypeUse::Whole),
                }
            }
            AstKind::TSAsExpression(cast) => self.module_value_use(parent, cast.span),
            AstKind::TSTypeParameterInstantiation(_) => {
                let call_id = nodes.parent_id(parent);
                match nodes.kind(call_id) {
                    AstKind::CallExpression(call) if is_module_mock_call(call) => None,
                    AstKind::CallExpression(call) if self.loads_original_module(call_id, call) => {
                        self.module_value_use(call_id, call.span)
                    }
                    _ => Some(ModuleTypeUse::Whole),
                }
            }
            _ => Some(ModuleTypeUse::Whole),
        }
    }

    /// Whether `call` gives the original module of a module mock:
    /// `vi.importActual()`, `jest.requireActual()`, or the call of the loader
    /// argument in a mock factory.
    fn loads_original_module(&self, call_id: NodeId, call: &CallExpression<'_>) -> bool {
        match &call.callee {
            Expression::StaticMemberExpression(member) => {
                matches!(
                    member.property.name.as_str(),
                    "importActual" | "requireActual"
                )
            }
            Expression::Identifier(_) => {
                call.arguments.is_empty() && self.is_in_mock_factory(call_id)
            }
            _ => false,
        }
    }

    fn is_in_mock_factory(&self, node: NodeId) -> bool {
        self.nodes
            .ancestor_kinds(node)
            .any(|kind| matches!(kind, AstKind::CallExpression(call) if is_module_mock_call(call)))
    }

    /// The use of the expression at `value`, which holds the module object.
    fn module_value_use(&self, value: NodeId, span: Span) -> Option<ModuleTypeUse> {
        let nodes = self.nodes;
        let (mut outer, mut outer_span) = unwrap_upward(nodes, value, span);
        while let AstKind::AwaitExpression(awaited) = nodes.parent_kind(outer) {
            (outer, outer_span) = unwrap_upward(nodes, nodes.parent_id(outer), awaited.span);
        }
        let chain = member_chain(nodes, outer, outer_span);
        if let Some(member) = chain.segments.into_iter().next() {
            return members(vec![member]);
        }
        let parent = nodes.parent_id(outer);
        match nodes.kind(parent) {
            AstKind::SpreadElement(_) if self.is_in_mock_factory(outer) => None,
            AstKind::VariableDeclarator(_) => {
                self.declared_binding_use(parent, self.is_in_mock_factory(outer))
            }
            _ => Some(ModuleTypeUse::Whole),
        }
    }

    /// The use of the module object that the declarator at `declarator_id`
    /// holds.
    fn declared_binding_use(
        &self,
        declarator_id: NodeId,
        ignores_spread: bool,
    ) -> Option<ModuleTypeUse> {
        let nodes = self.nodes;
        let AstKind::VariableDeclarator(declarator) = nodes.kind(declarator_id) else {
            return Some(ModuleTypeUse::Whole);
        };
        if let Some(keys) = destructured_keys(&declarator.id) {
            return members(keys);
        }
        let BindingPattern::BindingIdentifier(binding) = &declarator.id else {
            return Some(ModuleTypeUse::Whole);
        };
        let declaration_id = nodes.parent_id(declarator_id);
        let is_visible_outside = matches!(
            nodes.kind(declaration_id),
            AstKind::VariableDeclaration(declaration) if declaration.declare
        ) || matches!(
            nodes.parent_kind(declaration_id),
            AstKind::ExportDeclaration(_)
        );
        match binding.symbol_id.get() {
            Some(symbol) if !is_visible_outside && !self.is_template_visible(symbol) => {
                self.binding_reads(symbol, ignores_spread)
            }
            _ => Some(ModuleTypeUse::Whole),
        }
    }

    fn is_template_visible(&self, symbol: SymbolId) -> bool {
        let scoping = self.semantic.scoping();
        self.template_reads_root && scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
    }

    /// The members that the code reads from `symbol`, which holds the module
    /// object.
    fn binding_reads(&self, symbol: SymbolId, ignores_spread: bool) -> Option<ModuleTypeUse> {
        let nodes = self.nodes;
        let mut names = Vec::new();
        for reference in self.semantic.scoping().get_resolved_references(symbol) {
            let node = reference.node_id();
            let (outer, outer_span) = unwrap_upward(nodes, node, nodes.kind(node).span());
            let chain = member_chain(nodes, outer, outer_span);
            if let Some(member) = chain.segments.into_iter().next() {
                names.push(member);
                continue;
            }
            match nodes.parent_kind(outer) {
                AstKind::AssignmentExpression(assignment)
                    if assignment.right.span() != outer_span => {}
                AstKind::SpreadElement(_) if ignores_spread => {}
                AstKind::VariableDeclarator(declarator) => {
                    match destructured_keys(&declarator.id) {
                        Some(keys) => names.extend(keys),
                        None => return Some(ModuleTypeUse::Whole),
                    }
                }
                _ => return Some(ModuleTypeUse::Whole),
            }
        }
        members(names)
    }
}

/// The use of `names`, or `None` when the code reads no export.
fn members(mut names: Vec<String>) -> Option<ModuleTypeUse> {
    names.sort_unstable();
    names.dedup();
    (!names.is_empty()).then_some(ModuleTypeUse::Members(names))
}

/// The keys of an index type that is a string literal or a union of them.
fn literal_keys(index: &TSType<'_>) -> Option<Vec<String>> {
    match index {
        TSType::TSParenthesizedType(inner) => literal_keys(&inner.type_annotation),
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::StringLiteral(key) => Some(vec![key.value.text().into_owned()]),
            _ => None,
        },
        TSType::TSUnionType(union) => {
            let keys: Option<Vec<_>> = union.types.iter().map(literal_keys).collect();
            keys.map(|keys| keys.concat())
        }
        _ => None,
    }
}

/// Whether `call` replaces a module with a mock: `vi.mock()`, `vi.doMock()`,
/// `jest.mock()`, `jest.doMock()` or `jest.unstable_mockModule()`.
fn is_module_mock_call(call: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return false;
    };
    matches!(
        member.property.name.as_str(),
        "mock" | "doMock" | "unstable_mockModule"
    ) && matches!(
        &member.object,
        Expression::Identifier(object) if matches!(object.name.as_str(), "vi" | "vitest" | "jest")
    )
}
