//! The eslintrc names that a flat config passes to `FlatCompat`.
//!
//! `FlatCompat` from `@eslint/eslintrc` translates eslintrc config into flat
//! config: `...compat.extends("next/core-web-vitals")`. ESLint loads the names
//! with the eslintrc rules, so they credit the same packages as an
//! `.eslintrc` file.

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingIdentifier, BindingPattern, CallExpression,
    Expression, IdentifierReference, ImportSpecifier, LogicalOperator, ObjectExpression,
    VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SemanticBuilder, SymbolId};
use rustc_hash::FxHashSet;

use super::super::config_parser;
use super::super::config_parser::{property_expr, property_string};

const FLAT_COMPAT: &str = "FlatCompat";

/// The eslintrc names in the `FlatCompat` calls of one config.
#[derive(Default)]
pub(super) struct FlatCompatNames {
    pub(super) extends: Vec<String>,
    pub(super) plugins: Vec<String>,
    pub(super) parsers: Vec<String>,
}

/// Read the `extends`, `plugins` and `config` calls on each `FlatCompat`
/// instance of the config.
pub(super) fn flat_compat_names(ast: &config_parser::ParsedConfigAst<'_, '_>) -> FlatCompatNames {
    if !ast.source.contains(FLAT_COMPAT) {
        return FlatCompatNames::default();
    }
    ast.read(|program| {
        let mut bindings = Bindings {
            scoping: SemanticBuilder::new()
                .build(program)
                .semantic
                .into_scoping(),
            class_aliases: FxHashSet::default(),
            instances: FxHashSet::default(),
        };
        bindings.visit_program(program);
        let mut calls = CompatCalls {
            bindings,
            names: FlatCompatNames::default(),
        };
        calls.visit_program(program);
        Some(calls.names)
    })
    .unwrap_or_default()
}

/// The bindings of the `FlatCompat` class and of its instances. A binding of
/// the same name in an inner scope is a different symbol.
struct Bindings {
    scoping: Scoping,
    class_aliases: FxHashSet<SymbolId>,
    instances: FxHashSet<SymbolId>,
}

impl Bindings {
    fn refers_to(&self, id: &IdentifierReference<'_>, symbols: &FxHashSet<SymbolId>) -> bool {
        id.reference_id
            .get()
            .and_then(|reference| self.scoping.get_reference(reference).symbol_id())
            .is_some_and(|symbol| symbols.contains(&symbol))
    }

    fn is_instance(&self, expr: &Expression<'_>) -> bool {
        match expr.get_inner_expression() {
            Expression::Identifier(id) => self.refers_to(id, &self.instances),
            inner => self.is_construction(inner),
        }
    }

    /// Whether `expr` is `new FlatCompat(...)` or `new eslintrc.FlatCompat(...)`.
    fn is_construction(&self, expr: &Expression<'_>) -> bool {
        let Expression::NewExpression(new) = expr.get_inner_expression() else {
            return false;
        };
        match &new.callee {
            Expression::Identifier(id) => {
                id.name == FLAT_COMPAT || self.refers_to(id, &self.class_aliases)
            }
            Expression::StaticMemberExpression(member) => member.property.name == FLAT_COMPAT,
            _ => false,
        }
    }
}

impl<'a> Visit<'a> for Bindings {
    fn visit_import_specifier(&mut self, specifier: &ImportSpecifier<'a>) {
        if specifier.imported.name() == FLAT_COMPAT {
            add_symbol(&mut self.class_aliases, &specifier.local);
        }
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &declarator.id
            && let Some(init) = &declarator.init
            && self.is_construction(init)
        {
            add_symbol(&mut self.instances, id);
        }
        walk::walk_variable_declarator(self, declarator);
    }
}

fn add_symbol(symbols: &mut FxHashSet<SymbolId>, id: &BindingIdentifier<'_>) {
    symbols.extend(id.symbol_id.get());
}

struct CompatCalls {
    bindings: Bindings,
    names: FlatCompatNames,
}

impl<'a> Visit<'a> for CompatCalls {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &call.callee
            && self.bindings.is_instance(&member.object)
        {
            match member.property.name.as_str() {
                "extends" => collect_argument_strings(call, &mut self.names.extends),
                "plugins" => collect_argument_strings(call, &mut self.names.plugins),
                "config" => {
                    if let Some(config) = call
                        .arguments
                        .first()
                        .and_then(Argument::as_expression)
                        .and_then(config_parser::object_expression)
                    {
                        self.names.add_config(config);
                    }
                }
                _ => {}
            }
        }
        walk::walk_call_expression(self, call);
    }
}

impl FlatCompatNames {
    /// Add the names of one eslintrc object and of its `overrides`.
    fn add_config(&mut self, config: &ObjectExpression<'_>) {
        if let Some(extends) = property_expr(config, "extends") {
            collect_strings(extends, &mut self.extends);
        }
        if let Some(plugins) = property_expr(config, "plugins") {
            collect_strings(plugins, &mut self.plugins);
        }
        self.parsers.extend(property_string(config, "parser"));
        let overrides =
            property_expr(config, "overrides").and_then(config_parser::array_expression);
        for element in overrides.iter().flat_map(|array| &array.elements) {
            if let Some(config) = element
                .as_expression()
                .and_then(config_parser::object_expression)
            {
                self.add_config(config);
            }
        }
    }
}

fn collect_argument_strings(call: &CallExpression<'_>, names: &mut Vec<String>) {
    for argument in &call.arguments {
        match argument {
            Argument::SpreadElement(spread) => collect_strings(&spread.argument, names),
            argument => {
                if let Some(expr) = argument.as_expression() {
                    collect_strings(expr, names);
                }
            }
        }
    }
}

/// Collect a string, or each string of an array literal. A spread or a
/// condition adds the strings of each branch.
pub(super) fn collect_strings(expr: &Expression<'_>, names: &mut Vec<String>) {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => {
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        collect_strings(&spread.argument, names);
                    }
                    element => {
                        if let Some(expr) = element.as_expression() {
                            collect_strings(expr, names);
                        }
                    }
                }
            }
        }
        Expression::ConditionalExpression(conditional) => {
            collect_strings(&conditional.consequent, names);
            collect_strings(&conditional.alternate, names);
        }
        Expression::LogicalExpression(logical) => {
            if logical.operator != LogicalOperator::And {
                collect_strings(&logical.left, names);
            }
            collect_strings(&logical.right, names);
        }
        inner => names.extend(config_parser::expression_to_string(inner)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::plugins::Plugin;

    fn dependencies(source: &str) -> Vec<String> {
        super::super::EslintPlugin
            .resolve_fixture(
                Path::new("eslint.config.mjs"),
                source,
                Path::new("/project"),
            )
            .referenced_dependencies
    }

    #[test]
    fn flat_compat_calls_credit_eslintrc_names() {
        let deps = dependencies(
            r#"
            import { FlatCompat } from "@eslint/eslintrc";
            import { fixupConfigRules } from "@eslint/compat";
            const compat = new FlatCompat({ baseDirectory: import.meta.dirname });
            export default [
                ...compat.extends("next/core-web-vitals", "plugin:import/recommended"),
                ...fixupConfigRules(compat.extends("airbnb")),
                ...compat.plugins("react-hooks"),
                ...compat.config({
                    extends: ["prettier", "eslint:recommended"],
                    plugins: ["@typescript-eslint"],
                    parser: "@babel/eslint-parser",
                    overrides: [{ files: ["*.vue"], parser: "vue-eslint-parser" }],
                }),
                ...compat.env({ jest: true }),
            ];
            "#,
        );
        assert_eq!(
            deps,
            [
                "@eslint/eslintrc",
                "@eslint/compat",
                "eslint-plugin-react-hooks",
                "@typescript-eslint/eslint-plugin",
                "@babel/eslint-parser",
                "vue-eslint-parser",
                "eslint-config-next",
                "eslint-plugin-import",
                "eslint-config-airbnb",
                "eslint-config-prettier",
            ]
        );
    }

    #[test]
    fn flat_compat_is_found_through_an_alias_a_member_and_a_direct_call() {
        for source in [
            r#"import { FlatCompat as Compat } from "@eslint/eslintrc";
               const c = new Compat(); export default [...c.extends("next")];"#,
            r#"const eslintrc = require("@eslint/eslintrc");
               const c = new eslintrc.FlatCompat(); module.exports = [...c.extends("next")];"#,
            r#"import { FlatCompat } from "@eslint/eslintrc";
               export default new FlatCompat().extends("next");"#,
        ] {
            let deps = dependencies(source);
            assert!(deps.contains(&"eslint-config-next".to_string()), "{source}");
        }
    }

    #[test]
    fn shadowed_instance_name_is_not_a_flat_compat_instance() {
        let deps = dependencies(
            r#"import { FlatCompat } from "@eslint/eslintrc";
               const compat = new FlatCompat();
               const other = (compat) => compat.extends("other");
               export default [...compat.extends("next"), ...other(tseslint)];"#,
        );
        assert_eq!(deps, ["@eslint/eslintrc", "eslint-config-next"]);
    }

    #[test]
    fn extends_call_on_another_object_is_not_an_eslintrc_name() {
        let deps = dependencies(
            r#"import { FlatCompat } from "@eslint/eslintrc";
               const compat = new FlatCompat();
               export default [...compat.extends("next"), ...tseslint.extends("other")];"#,
        );
        assert_eq!(deps, ["@eslint/eslintrc", "eslint-config-next"]);
    }
}
