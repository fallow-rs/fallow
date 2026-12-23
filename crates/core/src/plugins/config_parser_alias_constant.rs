//! Read alias pairs whose replacement can be a top-level constant.

use oxc_ast::ast::{Expression, ObjectPropertyKind};

use super::alias_entry::{alias_replacements_kinded, object_alias_pairs};
use super::{MAX_ALIAS_RESOLVE_DEPTH, PathScope, find_stable_binding_init, property_key_to_string};

/// Convert an alias object or `{ find, replacement }` array to alias tuples.
///
/// Each tuple carries a `replacement_is_bare_string_literal` flag. See
/// [`super::ParsedConfigAst::aliases_kinded`].
pub(super) fn expression_to_alias_pairs_kinded(
    expr: &Expression,
    scope: PathScope<'_>,
) -> Vec<(String, String, bool)> {
    let mut pairs = Vec::new();
    collect_alias_pairs_kinded(expr, scope, 0, &mut pairs);
    pairs
}

fn collect_alias_pairs_kinded(
    expr: &Expression,
    scope: PathScope<'_>,
    depth: usize,
    out: &mut Vec<(String, String, bool)>,
) {
    if depth >= MAX_ALIAS_RESOLVE_DEPTH {
        return;
    }
    match expr.get_inner_expression() {
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(prop) = prop
                    && let Some(find) = property_key_to_string(&prop.key)
                {
                    let replacements = alias_replacements_kinded(&prop.value, scope);
                    out.extend(
                        replacements
                            .into_iter()
                            .map(|(replacement, is_bare)| (find.clone(), replacement, is_bare)),
                    );
                }
            }
        }
        Expression::ArrayExpression(arr) => {
            for element in &arr.elements {
                if let Some(Expression::ObjectExpression(obj)) = element.as_expression() {
                    out.extend(object_alias_pairs(obj, scope));
                }
            }
        }
        Expression::ConditionalExpression(cond) => {
            collect_alias_pairs_kinded(&cond.consequent, scope, depth + 1, out);
            collect_alias_pairs_kinded(&cond.alternate, scope, depth + 1, out);
        }
        _ => {}
    }
}

/// The alias replacements that a stable top-level constant holds, as in
/// `const STUB = path.resolve(__dirname, "stub.ts")` with `replacement: STUB`.
///
/// A chain of constants (`const A = B`) resolves up to
/// [`MAX_ALIAS_RESOLVE_DEPTH`] hops. An array value gives no replacement, so
/// that a constant that holds itself (`const A = [A]`) can not recurse.
pub(super) fn constant_replacements(name: &str, scope: PathScope<'_>) -> Vec<(String, bool)> {
    let PathScope::Program(program) = scope else {
        return Vec::new();
    };
    let mut name = name;
    for _ in 0..MAX_ALIAS_RESOLVE_DEPTH {
        let Some(init) = find_stable_binding_init(program, name, false) else {
            break;
        };
        match init.get_inner_expression() {
            Expression::Identifier(next) => name = next.name.as_str(),
            Expression::ArrayExpression(_) => break,
            value => return alias_replacements_kinded(value, scope),
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    fn ts_path() -> PathBuf {
        PathBuf::from("config.ts")
    }

    #[test]
    fn array_nested_alias_replacement_reads_a_path_constant() {
        let source = r#"
            import path from "node:path";
            const I18N_STUB = path.resolve(__dirname, "test/stubs/i18n.ts");
            export default {
                test: {
                    projects: [
                        { resolve: { alias: [{ find: "@/i18n/i18n", replacement: I18N_STUB }] } },
                        { resolve: { alias: { "@/i18n": I18N_STUB } } }
                    ]
                }
            };
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.array_nested_aliases_kinded(&["test", "projects"], &["resolve", "alias"])
            });
        assert_eq!(
            aliases,
            vec![
                (
                    "@/i18n/i18n".to_string(),
                    "test/stubs/i18n.ts".to_string(),
                    false
                ),
                (
                    "@/i18n".to_string(),
                    "test/stubs/i18n.ts".to_string(),
                    false
                ),
            ]
        );
    }

    #[test]
    fn alias_replacement_reads_a_top_level_constant() {
        let source = r#"
            import path from "node:path";
            import { join } from "node:path";
            const LITERAL_STUB = "./test/stubs/literal.ts";
            const RESOLVE_STUB = path.resolve(__dirname, "test/stubs/resolve.ts");
            const JOIN_STUB = join(__dirname, "test/stubs/join.ts");
            const URL_STUB = new URL("./test/stubs/url.ts", import.meta.url).pathname;
            const CHAINED_STUB = RESOLVE_STUB;
            export default {
                resolve: {
                    alias: [
                        { find: "literal", replacement: LITERAL_STUB },
                        { find: "resolve", replacement: RESOLVE_STUB },
                        { find: "join", replacement: JOIN_STUB },
                        { find: "url", replacement: URL_STUB },
                        { find: "chained", replacement: CHAINED_STUB },
                    ]
                }
            };
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.aliases_kinded(&["resolve", "alias"])
            });
        assert_eq!(
            aliases,
            vec![
                (
                    "literal".to_string(),
                    "./test/stubs/literal.ts".to_string(),
                    false
                ),
                (
                    "resolve".to_string(),
                    "test/stubs/resolve.ts".to_string(),
                    false
                ),
                ("join".to_string(), "test/stubs/join.ts".to_string(), false),
                ("url".to_string(), "./test/stubs/url.ts".to_string(), false),
                (
                    "chained".to_string(),
                    "test/stubs/resolve.ts".to_string(),
                    false
                ),
            ]
        );
    }

    #[test]
    fn alias_replacement_reads_a_constant_with_a_type_assertion() {
        let source = r#"
            import path from "node:path";
            export const STUB = path.resolve(__dirname, "test/stubs/a.ts") as string;
            export default { resolve: { alias: { a: STUB } } };
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.aliases_kinded(&["resolve", "alias"])
            });
        assert_eq!(
            aliases,
            vec![("a".to_string(), "test/stubs/a.ts".to_string(), false)]
        );
    }

    #[test]
    fn alias_replacement_skips_a_constant_of_a_config_callback() {
        let source = r#"
            import path from "node:path";
            export default defineConfig(() => {
                const STUB = path.resolve(__dirname, "test/stubs/a.ts");
                return { resolve: { alias: { a: STUB } } };
            });
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.aliases_kinded(&["resolve", "alias"])
            });
        assert!(aliases.is_empty(), "{aliases:?}");
    }

    #[test]
    fn workspace_array_alias_replacement_reads_a_path_constant() {
        let source = r#"
            import path from "node:path";
            const STUB = path.resolve(__dirname, "test/stubs/a.ts");
            export default [{ resolve: { alias: [{ find: "a", replacement: STUB }] } }];
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.default_export_array_aliases_kinded(&["resolve", "alias"])
            });
        assert_eq!(
            aliases,
            vec![("a".to_string(), "test/stubs/a.ts".to_string(), false)]
        );
    }

    #[test]
    fn array_nested_alias_replacement_reads_a_local_path_helper() {
        let source = r#"
            import { fileURLToPath } from "node:url";
            const p = (rel) => fileURLToPath(new URL(rel, import.meta.url));
            export default {
                test: { projects: [{ resolve: { alias: { a: p("./test/stubs/a.ts") } } }] }
            };
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.array_nested_aliases_kinded(&["test", "projects"], &["resolve", "alias"])
            });
        assert_eq!(
            aliases,
            vec![("a".to_string(), "./test/stubs/a.ts".to_string(), false)]
        );
    }

    #[test]
    fn alias_replacement_skips_a_constant_that_can_name_another_value() {
        let source = r#"
            import path from "node:path";
            let REASSIGNED = path.resolve(__dirname, "test/stubs/a.ts");
            REASSIGNED = path.resolve(__dirname, "test/stubs/b.ts");
            const SHADOWED = path.resolve(__dirname, "test/stubs/c.ts");
            function local(SHADOWED) { return SHADOWED; }
            const LOOP_A = LOOP_B;
            const LOOP_B = LOOP_A;
            const SELF = [SELF];
            const MUTATED = { path: path.resolve(__dirname, "test/stubs/d.ts") };
            MUTATED.path = "elsewhere";
            var LEGACY = path.resolve(__dirname, "test/stubs/e.ts");
            export default {
                resolve: {
                    alias: [
                        { find: "reassigned", replacement: REASSIGNED },
                        { find: "shadowed", replacement: SHADOWED },
                        { find: "loop", replacement: LOOP_A },
                        { find: "self", replacement: SELF },
                        { find: "mutated", replacement: MUTATED.path },
                        { find: "legacy", replacement: LEGACY },
                        { find: "unknown", replacement: NOT_DECLARED },
                    ]
                }
            };
        "#;
        let aliases =
            crate::plugins::config_parser::ParsedConfigAst::with(source, &ts_path(), |ast| {
                ast.aliases_kinded(&["resolve", "alias"])
            });
        assert!(aliases.is_empty(), "{aliases:?}");
    }
}
