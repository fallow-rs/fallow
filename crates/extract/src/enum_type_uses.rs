//! Types that need every member of an enum.
//!
//! `fallow fix` removes an enum member that no code reads. Some code does not
//! name a member and still compiles only while the member exists:
//!
//! - a template literal type `${E}` and a string type such as `Uppercase<E>`
//!   have one string for each member;
//! - a numeric literal in a place with the type `E`, such as
//!   `const x: E = 1`, needs a member with that value.
//!
//! The namespace member pass gives each chain that names a type to this pass.
//! A type alias of the enum in the same module counts as the enum. The pass
//! does not see a numeric literal below the direct place, such as
//! `const x: E[] = [1]` or a `return 1` inside an `if`.

use oxc_ast::AstKind;
use oxc_ast::ast::{Expression, Statement, TSTypeName, UnaryOperator};
use oxc_semantic::{AstNodes, NodeId, Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;

use crate::function_body::BodyRef;

/// The types of the TypeScript library that map each string of a union.
const STRING_TYPES: [&str; 4] = ["Uppercase", "Lowercase", "Capitalize", "Uncapitalize"];

/// Answers which type names need every member of the enum that they name.
pub struct EnumTypeUses<'s, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'a>,
    /// The answer for each type alias, so that a type with many references is
    /// read one time.
    aliases: FxHashMap<SymbolId, bool>,
}

impl<'s, 'a> EnumTypeUses<'s, 'a> {
    pub fn new(scoping: &'s Scoping, nodes: &'s AstNodes<'a>) -> Self {
        Self {
            scoping,
            nodes,
            aliases: FxHashMap::default(),
        }
    }

    /// Whether the type name at `node` with the bytes `span` stands in a type
    /// that needs every member of the enum.
    pub fn needs_every_member(&mut self, node: NodeId, span: Span) -> bool {
        let nodes = self.nodes;
        let mut current = nodes.parent_id(node);
        if !matches!(
            nodes.kind(current),
            AstKind::TSTypeReference(reference) if reference.type_name.span() == span
        ) {
            return false;
        }
        loop {
            let parent = nodes.parent_id(current);
            match nodes.kind(parent) {
                AstKind::TSParenthesizedType(_)
                | AstKind::TSUnionType(_)
                | AstKind::TSIntersectionType(_) => current = parent,
                AstKind::TSTemplateLiteralType(_) => return true,
                AstKind::TSTypeParameterInstantiation(_) => {
                    return is_string_type(nodes.parent_kind(parent));
                }
                AstKind::TSTypeAliasDeclaration(alias) => {
                    return alias
                        .id
                        .symbol_id
                        .get()
                        .is_some_and(|symbol| self.alias_needs_every_member(symbol));
                }
                AstKind::TSTypeAnnotation(_) => {
                    return holds_number(nodes.parent_kind(parent));
                }
                AstKind::TSSatisfiesExpression(satisfies) => {
                    return is_number(&satisfies.expression);
                }
                _ => return false,
            }
        }
    }

    fn alias_needs_every_member(&mut self, alias: SymbolId) -> bool {
        if let Some(&known) = self.aliases.get(&alias) {
            return known;
        }
        // An alias that refers to itself reads this answer.
        self.aliases.insert(alias, false);
        let scoping = self.scoping;
        let nodes = self.nodes;
        let needs = scoping.get_resolved_references(alias).any(|reference| {
            let node = reference.node_id();
            self.needs_every_member(node, nodes.kind(node).span())
        });
        self.aliases.insert(alias, needs);
        needs
    }
}

fn is_string_type(kind: AstKind<'_>) -> bool {
    matches!(
        kind,
        AstKind::TSTypeReference(reference)
            if matches!(
                &reference.type_name,
                TSTypeName::IdentifierReference(name) if STRING_TYPES.contains(&name.name.as_str())
            )
    )
}

/// Whether the declaration `owner` of a type annotation gives a numeric
/// literal to the place with that type.
fn holds_number(owner: AstKind<'_>) -> bool {
    match owner {
        AstKind::VariableDeclarator(declarator) => declarator.init.as_ref().is_some_and(is_number),
        AstKind::FormalParameter(parameter) => {
            parameter.initializer.as_deref().is_some_and(is_number)
        }
        AstKind::PropertyDefinition(property) => property.value.as_ref().is_some_and(is_number),
        AstKind::Function(function) => function
            .body
            .as_deref()
            .is_some_and(|body| returns_number(BodyRef::Block(body))),
        AstKind::ArrowFunctionExpression(arrow) => returns_number(BodyRef::arrow(&arrow.body)),
        _ => false,
    }
}

fn returns_number(body: BodyRef<'_, '_>) -> bool {
    if let BodyRef::Concise(value) = body {
        return is_number(value);
    }
    body.statements().iter().any(|statement| {
        matches!(
            statement,
            Statement::ReturnStatement(returned)
                if returned.argument.as_ref().is_some_and(is_number)
        )
    })
}

/// `1`, `-1`, `+1` or `~1`, also in parentheses.
fn is_number(value: &Expression<'_>) -> bool {
    match value.without_parentheses() {
        Expression::NumericLiteral(_) => true,
        Expression::UnaryExpression(unary) => {
            matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus | UnaryOperator::BitwiseNot
            ) && is_number(&unary.argument)
        }
        _ => false,
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use fallow_types::extract::{NamespaceMemberUseFact, SemanticFact};

    use crate::tests::parse_ts;

    /// The names that `source` uses with every enum member.
    fn whole_enums(source: &str) -> Vec<String> {
        let imports = "import { E, F } from './e';\nimport * as ns from './e';\n";
        parse_ts(&format!("{imports}{source}"))
            .semantic_facts
            .iter()
            .filter_map(|fact| match fact {
                SemanticFact::NamespaceMemberUse(member_use) => member_use
                    .path
                    .strip_suffix(NamespaceMemberUseFact::ENUM_VALUES)
                    .map(|path| format!("{}.{path}", member_use.object)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_type_with_one_string_for_each_member_needs_every_member() {
        for source in [
            "function f(x: `${E}`) {}",
            "type T = `prefix-${(E) | 'x'}`;",
            "type T = `${E & string}`;",
            "type T = Uppercase<E>;",
            "type A = E;\ntype B = A | null;\ntype T = `${B}`;",
        ] {
            assert_eq!(whole_enums(source), ["E."], "{source}");
        }
        assert_eq!(whole_enums("type T = `${ns.E}`;"), ["ns.E."]);
    }

    #[test]
    fn a_number_in_a_place_with_the_enum_type_needs_every_member() {
        for source in [
            "const x: E = 1;",
            "const x: E | null = -(1);",
            "function f(x: E = 1) {}",
            "class C { x: E = 1 }",
            "function f(): E { return 1; }",
            "const f = (): E => 1;",
            "const x = 1 satisfies E;",
        ] {
            assert_eq!(whole_enums(source), ["E."], "{source}");
        }
        assert_eq!(whole_enums("const x: ns.E = 1;"), ["ns.E."]);
    }

    #[test]
    fn other_types_and_other_names_need_no_member() {
        for source in [
            "const x: E = E.A;",
            "let x: E | undefined = void 0;",
            "let x: E | boolean = !0;",
            "function f<E extends string>(x: `${E}`) {}",
            "function f() { type E = 'x'; type T = `${E}`; }",
            "type M<T> = { [E in keyof T & string]: `_${E}` };",
            "type I<T> = T extends `${infer E}_end` ? `x${E}` : never;",
            "type A = B; type B = A;",
            "type T = Array<E>;",
        ] {
            assert!(whole_enums(source).is_empty(), "{source}");
        }
    }
}
