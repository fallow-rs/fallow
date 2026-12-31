//! Extraction of static keys from exported `Object.freeze({ ... })` literal
//! maps for the opt-in `unused-frozen-object-member` rule.
//!
//! Only simple, closed, untyped `const` object literals wrapped in an
//! unshadowed `Object.freeze(...)` call qualify. Any ambiguity (shadowed
//! `Object`, type annotations or assertions other than `as const`, JSDoc
//! `@type`, spreads, computed/numeric/non-identifier/duplicate keys,
//! getters/setters, `this`/`super` references, protocol keys, or multiple
//! export names for the same binding) causes the whole object to be skipped.

use fallow_types::extract::{ExportInfo, ExportName, MemberInfo, MemberKind};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, BindingPattern, Comment, Expression, ObjectExpression, ObjectPropertyKind, Program,
    PropertyKey, Super, ThisExpression, VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, Semantic};
use oxc_span::{GetSpan, Span};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::js_text::JsText;

/// Keys that carry runtime or serialization protocol semantics and can be
/// read implicitly by JS engines or libraries without a static member access.
const PROTOCOL_KEYS: &[&str] = &["__proto__", "then", "toJSON", "toString", "valueOf"];

/// A static key extracted from an exported `Object.freeze({ ... })` literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenObjectKey {
    pub name: String,
    pub span: Span,
}

impl FrozenObjectKey {
    pub fn into_member_info(self) -> MemberInfo {
        MemberInfo {
            name: self.name,
            kind: MemberKind::FrozenObjectMember,
            span: self.span,
            has_decorator: false,
            decorator_names: Vec::new(),
            is_instance_returning_static: false,
            is_self_returning: false,
            override_base: None,
            is_protected: false,
            is_static: false,
            pairs_with_symbol_dispose: false,
            is_declaration_only: false,
        }
    }
}

/// Collect static keys for eligible exported `Object.freeze({ ... })` literal
/// maps, returning `(export_index, keys)`.
pub fn collect_frozen_object_members(
    semantic: &Semantic<'_>,
    program: &Program<'_>,
    exports: &[ExportInfo],
    skip_file: bool,
) -> Vec<(usize, Vec<FrozenObjectKey>)> {
    if skip_file || exports.is_empty() {
        return Vec::new();
    }

    // Count how many exports reference each local binding name so bindings
    // exported under multiple names (or also as `default`) are skipped.
    let mut export_counts: FxHashMap<&str, usize> = FxHashMap::default();
    for export in exports {
        if let Some(local) = export.local_name() {
            *export_counts.entry(local).or_default() += 1;
        }
    }

    let mut attached = Vec::new();
    for (idx, export) in exports.iter().enumerate() {
        if export.is_type_only()
            || matches!(export.name, ExportName::Default)
            || !export.members().is_empty()
        {
            continue;
        }
        let Some(local) = export.local_name() else {
            continue;
        };
        if export_counts.get(local).copied().unwrap_or(0) != 1 {
            continue;
        }
        if let Some(members) = extract_frozen_object_members(semantic, program, local) {
            attached.push((idx, members));
        }
    }
    attached
}

fn extract_frozen_object_members(
    semantic: &Semantic<'_>,
    program: &Program<'_>,
    local_name: &str,
) -> Option<Vec<FrozenObjectKey>> {
    let scoping = semantic.scoping();
    let nodes = semantic.nodes();
    let root_scope = scoping.root_scope_id();
    let symbol = scoping.get_binding(root_scope, oxc_str::Ident::from(local_name))?;
    let decl_id = scoping.symbol_declaration(symbol);
    let AstKind::VariableDeclarator(declarator) = nodes.kind(decl_id) else {
        return None;
    };
    if declarator.type_annotation.is_some()
        || !matches!(declarator.id, BindingPattern::BindingIdentifier(_))
    {
        return None;
    }

    let var_decl_id = nodes.parent_id(decl_id);
    let AstKind::VariableDeclaration(var_decl) = nodes.kind(var_decl_id) else {
        return None;
    };
    if var_decl.kind != VariableDeclarationKind::Const || var_decl.declare {
        return None;
    }

    let outer_span = match nodes.parent_kind(var_decl_id) {
        AstKind::Program(_) => var_decl.span,
        AstKind::ExportNamedDeclaration(export_decl) => export_decl.span,
        AstKind::ExportDeclaration(export_decl) => export_decl.span,
        _ => return None,
    };

    let init = declarator.init.as_ref()?;
    let (call_expr, arg_expr, object) = unwrap_frozen_object_literal(init, scoping)?;

    // Check JSDoc contract tags only after confirming `Object.freeze({...})`
    // so ordinary exported constants pay zero comment-scan cost.
    let source = semantic.source_text();
    if has_leading_jsdoc_contract(&program.comments, source, outer_span.start)
        || has_leading_jsdoc_contract(&program.comments, source, declarator.span.start)
        || has_leading_jsdoc_contract(&program.comments, source, init.span().start)
        || has_leading_jsdoc_contract(&program.comments, source, call_expr.span().start)
        || has_leading_jsdoc_contract(&program.comments, source, arg_expr.span().start)
        || has_leading_jsdoc_contract(&program.comments, source, object.span.start)
    {
        return None;
    }

    extract_closed_object_keys(object)
}

/// Unwrap `Object.freeze({ ... })`, allowing parentheses and `as const`
/// assertions around either the call or the object literal, and rejecting any
/// other type assertion, `satisfies`, type argument, extra argument, or
/// shadowed `Object` binding.
fn unwrap_frozen_object_literal<'a>(
    init: &'a Expression<'a>,
    scoping: &Scoping,
) -> Option<(
    &'a Expression<'a>,
    &'a Expression<'a>,
    &'a ObjectExpression<'a>,
)> {
    let call_expr = unwrap_parens_and_as_const(init)?;
    let Expression::CallExpression(call) = call_expr else {
        return None;
    };
    if call.optional || call.type_arguments.is_some() || call.arguments.len() != 1 {
        return None;
    }
    let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else {
        return None;
    };
    if member.optional || member.property.name != "freeze" {
        return None;
    }
    let Expression::Identifier(obj_ident) = member.object.without_parentheses() else {
        return None;
    };
    if obj_ident.name != "Object" {
        return None;
    }
    // Bail out if `Object` resolves to a local binding or import.
    let ref_id = obj_ident.reference_id.get()?;
    if scoping.get_reference(ref_id).symbol_id().is_some() {
        return None;
    }

    let arg = match &call.arguments[0] {
        Argument::SpreadElement(_) => return None,
        arg => arg.as_expression()?,
    };
    let unwrapped = unwrap_parens_and_as_const(arg)?;
    match unwrapped {
        Expression::ObjectExpression(obj) => Some((call_expr, arg, obj)),
        _ => None,
    }
}

/// Unwrap parentheses and `as const` / `<const>` assertions. Returns `None` on
/// any other type assertion, `satisfies`, or non-null assertion.
fn unwrap_parens_and_as_const<'a>(mut expr: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    loop {
        expr = match expr.without_parentheses() {
            Expression::TSAsExpression(cast) if cast.type_annotation.is_const_type_reference() => {
                &cast.expression
            }
            Expression::TSTypeAssertion(cast) if cast.type_annotation.is_const_type_reference() => {
                &cast.expression
            }
            Expression::TSAsExpression(_)
            | Expression::TSTypeAssertion(_)
            | Expression::TSSatisfiesExpression(_)
            | Expression::TSNonNullExpression(_) => return None,
            other => return Some(other),
        };
    }
}

fn extract_closed_object_keys(object: &ObjectExpression<'_>) -> Option<Vec<FrozenObjectKey>> {
    if object.properties.is_empty() {
        return None;
    }
    let mut members = Vec::with_capacity(object.properties.len());
    let mut seen: FxHashSet<String> = FxHashSet::default();

    for prop_kind in &object.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop_kind else {
            return None;
        };
        if prop.key.is_computed() {
            return None;
        }
        let name = match &prop.key {
            PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
            PropertyKey::StringLiteral(lit) => {
                let text = lit.value.text();
                if !is_plain_identifier(&text) {
                    return None;
                }
                text.into_owned()
            }
            _ => return None,
        };
        if PROTOCOL_KEYS.contains(&name.as_str()) || !seen.insert(name.clone()) {
            return None;
        }
        if expr_uses_this_or_super(&prop.value) {
            return None;
        }
        members.push(FrozenObjectKey {
            name,
            span: prop.key.span(),
        });
    }

    Some(members)
}

fn is_plain_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

struct ThisOrSuperFinder {
    found: bool,
}

impl Visit<'_> for ThisOrSuperFinder {
    fn visit_this_expression(&mut self, _it: &ThisExpression) {
        self.found = true;
    }

    fn visit_super(&mut self, _it: &Super) {
        self.found = true;
    }
}

fn expr_uses_this_or_super(expr: &Expression<'_>) -> bool {
    let mut finder = ThisOrSuperFinder { found: false };
    walk::walk_expression(&mut finder, expr);
    finder.found
}

/// Whether a block comment immediately preceding `target_start` (ignoring
/// whitespace, opening parentheses, and other comments) contains a JSDoc
/// `@type`, `@satisfies`, or `@enum` contract tag.
pub fn has_leading_jsdoc_contract(comments: &[Comment], source: &str, target_start: u32) -> bool {
    let idx = comments.partition_point(|comment| comment.span.end <= target_start);
    let mut cursor = target_start as usize;
    for comment in comments[..idx].iter().rev() {
        let end = comment.span.end as usize;
        if end > cursor {
            break;
        }
        let between = &source[end..cursor];
        if !between
            .bytes()
            .all(|b| b.is_ascii_whitespace() || b == b'(')
        {
            break;
        }
        if comment.is_block() {
            let text = comment.content_span().source_text(source);
            if text.contains("@type") || text.contains("@satisfies") || text.contains("@enum") {
                return true;
            }
        }
        cursor = comment.span.start as usize;
    }
    false
}

#[cfg(all(test, not(miri)))]
mod tests {
    use fallow_types::extract::MemberKind;

    use crate::tests::parse_ts;

    fn frozen_keys(source: &str) -> Vec<(String, Vec<String>)> {
        parse_ts(source)
            .exports
            .iter()
            .filter_map(|export| {
                let keys: Vec<String> = export
                    .members()
                    .iter()
                    .filter(|m| m.kind == MemberKind::FrozenObjectMember)
                    .map(|m| m.name.clone())
                    .collect();
                (!keys.is_empty()).then(|| (export.name.to_string(), keys))
            })
            .collect()
    }

    #[test]
    fn extracts_simple_exported_frozen_object_keys() {
        assert_eq!(
            frozen_keys(
                "export const palette = Object.freeze({\n\
                   accent: 'blue',\n\
                   divider: 'gray',\n\
                 });\n"
            ),
            vec![(
                "palette".to_string(),
                vec!["accent".to_string(), "divider".to_string()]
            )]
        );
        assert_eq!(
            frozen_keys(
                "const palette = Object.freeze({ accent: 'blue', divider: 'gray' } as const);\n\
                 export { palette as Colors };\n"
            ),
            vec![(
                "Colors".to_string(),
                vec!["accent".to_string(), "divider".to_string()]
            )]
        );
        assert_eq!(
            frozen_keys(
                "export const palette = Object.freeze({ accent: 'blue', divider: 'gray' }) as const;\n"
            ),
            vec![(
                "palette".to_string(),
                vec!["accent".to_string(), "divider".to_string()]
            )]
        );
    }

    #[test]
    fn skips_ineligible_frozen_object_declarations() {
        for source in [
            // Shadowed Object
            "const Object = { freeze: (x: unknown) => x };\nexport const p = Object.freeze({ a: 1, b: 2 });\n",
            // Multiple export names for one binding
            "const p = Object.freeze({ a: 1, b: 2 });\nexport { p, p as q };\n",
            // Default export
            "export default Object.freeze({ a: 1, b: 2 });\n",
            // Type annotation / type argument / satisfies / non-const assertion
            "type T = { a: number; b: number };\nexport const p: T = Object.freeze({ a: 1, b: 2 });\n",
            "type T = { a: number; b: number };\nexport const p = Object.freeze<T>({ a: 1, b: 2 });\n",
            "type T = { a: number; b: number };\nexport const p = Object.freeze({ a: 1, b: 2 } satisfies T);\n",
            "type T = { a: number; b: number };\nexport const p = Object.freeze({ a: 1, b: 2 }) as T;\n",
            // JSDoc @type
            "/** @type {{ a: number; b: number }} */\nexport const p = Object.freeze({ a: 1, b: 2 });\n",
            // Spread, computed, numeric, dotted, duplicate, protocol, accessor, method, this
            "const base = { c: 3 };\nexport const p = Object.freeze({ ...base, a: 1, b: 2 });\n",
            "const k = 'a';\nexport const p = Object.freeze({ [k]: 1, b: 2 });\n",
            "export const p = Object.freeze({ 0: 'a', b: 'b' });\n",
            "export const p = Object.freeze({ 'a.b': 1, c: 2 });\n",
            "export const p = Object.freeze({ a: 1, a: 2 });\n",
            "export const p = Object.freeze({ a: 1, toJSON: () => 2 });\n",
            "export const p = Object.freeze({ a: 1, get b() { return 2; } });\n",
            "export const p = Object.freeze({ a: 1, b() { return 2; } });\n",
            "export const p = Object.freeze({ a: 1, b: function() { return this.a; } });\n",
            // Non-Object.freeze standalone as const
            "export const p = { a: 1, b: 2 } as const;\n",
        ] {
            assert!(
                frozen_keys(source).is_empty(),
                "expected skip for:\n{source}"
            );
        }
    }
}
