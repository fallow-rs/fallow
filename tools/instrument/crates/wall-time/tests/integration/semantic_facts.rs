//! Collects what a semantic pass knows about each node of a program, so that a
//! test can compare two scopings.

use std::cell::Cell;

use oxc_ast::ast::{BindingIdentifier, IdentifierReference, Program};
use oxc_ast_visit::Visit;
use oxc_semantic::Scoping;
use oxc_syntax::scope::{ScopeFlags, ScopeId};

/// What a semantic pass knows about a program, in the order a visitor reads
/// it. Ids are left out, because two passes can number the same program
/// differently.
#[derive(Debug, PartialEq, Eq)]
pub struct SemanticFacts {
    scopes: usize,
    symbols: usize,
    references: usize,
    unresolved: Vec<String>,
    /// Each scope: depth, flags, number of bindings.
    scope_nodes: Vec<(usize, ScopeFlags, usize)>,
    /// Each binding identifier: name, symbol name, depth of its scope, number
    /// of references to the symbol, and whether the scope has the binding.
    bindings: Vec<(String, String, usize, usize, bool)>,
    identifiers: Vec<IdentifierFact>,
}

/// The semantic data of one identifier reference.
#[derive(Debug, PartialEq, Eq)]
struct IdentifierFact {
    name: String,
    read: bool,
    write: bool,
    /// The symbol of a resolved reference: its name and the depth of its
    /// scope.
    resolved: Option<(String, usize)>,
    /// The depth of the scope of a generated reference.
    generated_scope: Option<usize>,
}

struct FactCollector<'s> {
    scoping: &'s Scoping,
    facts: SemanticFacts,
}

impl FactCollector<'_> {
    fn depth(&self, scope: ScopeId) -> usize {
        self.scoping.scope_ancestors(scope).count()
    }
}

impl<'a> Visit<'a> for FactCollector<'_> {
    fn enter_scope(&mut self, _flags: ScopeFlags, scope_id: &Cell<Option<ScopeId>>) {
        let scope = scope_id.get().expect("every scope node has a scope id");
        self.facts.scope_nodes.push((
            self.depth(scope),
            self.scoping.scope_flags(scope),
            self.scoping.get_bindings(scope).len(),
        ));
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        let symbol = it
            .symbol_id
            .get()
            .expect("every binding identifier has a symbol id");
        let scope = self.scoping.symbol_scope_id(symbol);
        self.facts.bindings.push((
            it.name.to_string(),
            self.scoping.symbol_name(symbol).to_string(),
            self.depth(scope),
            self.scoping.get_resolved_reference_ids(symbol).len(),
            self.scoping.get_binding(scope, it.name) == Some(symbol),
        ));
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let id = it
            .reference_id
            .get()
            .expect("every identifier reference has a reference id");
        let reference = self.scoping.get_reference(id);
        let resolved = reference.symbol_id().map(|symbol| {
            (
                self.scoping.symbol_name(symbol).to_string(),
                self.depth(self.scoping.symbol_scope_id(symbol)),
            )
        });
        // Oxc keeps the scope of a reference that a transform moves into a
        // new block, so only a generated reference has an exact scope. A
        // generated node has an empty span.
        let generated_scope = it.span.is_empty().then(|| self.depth(reference.scope_id()));
        self.facts.identifiers.push(IdentifierFact {
            name: it.name.to_string(),
            read: reference.is_read(),
            write: reference.is_write(),
            resolved,
            generated_scope,
        });
    }
}

pub fn semantic_facts(program: &Program<'_>, scoping: &Scoping) -> SemanticFacts {
    let mut unresolved: Vec<String> = scoping
        .root_unresolved_references()
        .iter()
        .map(|(name, references)| format!("{name} x{}", references.len()))
        .collect();
    unresolved.sort();
    let mut collector = FactCollector {
        scoping,
        facts: SemanticFacts {
            scopes: scoping.scopes_len(),
            symbols: scoping.symbols_len(),
            references: scoping.references_len(),
            unresolved,
            scope_nodes: Vec::new(),
            bindings: Vec::new(),
            identifiers: Vec::new(),
        },
    };
    collector.visit_program(program);
    collector.facts
}
