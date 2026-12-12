//! References to `exports` and `module` that a local binding shadows.

use oxc_ast::AstKind;
use oxc_semantic::{Semantic, SymbolFlags};
use oxc_span::Span;
use rustc_hash::FxHashSet;

/// The spans of the `exports` and `module` references that resolve to a
/// local binding, such as `const exports = {}` or `catch (exports)`.
///
/// These bindings still give the CommonJS objects, so their references are
/// not in the result:
/// - a parameter, as in a UMD factory `(function (exports) { ... })(exports)`;
/// - a module-scope `var`, the binding of the CommonJS wrapper in
///   `var exports = module.exports = {}`;
/// - an ambient declaration, such as `declare const module: NodeModule`.
///
/// Returns an empty set when `enabled` is false: the walk recorded no
/// CommonJS facts, so no reference needs the check.
pub(super) fn shadowed_spans(semantic: &Semantic<'_>, enabled: bool) -> FxHashSet<Span> {
    let mut spans = FxHashSet::default();
    if !enabled {
        return spans;
    }
    let scoping = semantic.scoping();
    for symbol in scoping.symbol_ids() {
        if !matches!(scoping.symbol_name(symbol), "exports" | "module") {
            continue;
        }
        let flags = scoping.symbol_flags(symbol);
        let module_var = scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
            && flags.contains(SymbolFlags::FunctionScopedVariable);
        let parameter = matches!(
            semantic.nodes().kind(scoping.symbol_declaration(symbol)),
            AstKind::FormalParameter(_)
        );
        if module_var || parameter || flags.contains(SymbolFlags::Ambient) {
            continue;
        }
        spans.extend(
            scoping
                .get_resolved_references(symbol)
                .filter_map(
                    |reference| match semantic.nodes().kind(reference.node_id()) {
                        AstKind::IdentifierReference(identifier) => Some(identifier.span),
                        _ => None,
                    },
                ),
        );
    }
    spans
}
