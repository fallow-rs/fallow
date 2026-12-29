//! The local modules whose exports become part of a webpack configuration.
//!
//! A config file often builds its export from other files: it merges
//! `webpack.common.js`, spreads a base object, or exports an array of required
//! configs. A config also imports helper modules, such as a list of paths, whose
//! exports webpack never reads. This module follows the exported expression, so
//! it finds only the first kind.

use fallow_extract::JsText;
use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, AssignmentTarget,
    BindingPattern, CallExpression, Declaration, ExportDefaultDeclarationKind, Expression,
    Function, FunctionBody, ImportDeclarationSpecifier, ObjectPropertyKind, Statement,
    VariableDeclaration,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::config_parser::{self, ParsedConfigAst};
use super::webpack::{is_merge_callee, webpack_merge_bindings};

/// How the export of an imported module reaches the exported configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Link {
    /// The module is part of the one configuration that the file exports.
    Merged,
    /// The module is one element of an exported array of configurations.
    Element,
    /// The module is one part of an element of an exported array.
    PartOfElement,
}

impl Link {
    /// The link of a value that a merge call or a spread combines with others.
    const fn combined(self) -> Self {
        match self {
            Self::Merged => Self::Merged,
            Self::Element | Self::PartOfElement => Self::PartOfElement,
        }
    }
}

/// The module requests whose exports are part of the configuration that the
/// file exports.
pub(super) fn config_imports(ast: &ParsedConfigAst<'_, '_>) -> Vec<(String, Link)> {
    ast.read(|program| {
        let mut reader = Reader {
            merge_bindings: webpack_merge_bindings(program),
            ..Reader::default()
        };
        reader.statements(&program.body, &mut Vec::new());
        for exported in std::mem::take(&mut reader.exports) {
            reader.exported(exported);
        }
        Some(reader.imports)
    })
    .unwrap_or_default()
}

/// An expression of the export, and where it is.
#[derive(Clone, Copy)]
struct Position {
    link: Link,
    /// Whether the value itself becomes configuration. The argument of an
    /// unknown call, such as `createConfig(paths)`, can be anything.
    is_config: bool,
    /// Whether an array holds alternatives of the export. An array argument of
    /// a merge call holds parts of one configuration.
    lists_configs: bool,
}

#[derive(Default)]
struct Reader<'a> {
    merge_bindings: Vec<String>,
    /// The values that each local variable of the file holds.
    values: FxHashMap<&'a str, Vec<&'a Expression<'a>>>,
    functions: FxHashMap<&'a str, &'a Function<'a>>,
    /// The module that each imported name comes from.
    modules: FxHashMap<&'a str, String>,
    exports: Vec<Exported<'a>>,
    /// The expressions already followed, so that a cycle ends.
    followed: FxHashSet<(usize, Link, bool, bool)>,
    imports: Vec<(String, Link)>,
}

#[derive(Clone, Copy)]
enum Exported<'a> {
    Value(&'a Expression<'a>),
    Function(&'a Function<'a>),
}

impl<'a> Reader<'a> {
    /// Collect the names and exports of `statements`, and the values that they
    /// return. The body of a nested function is not read here.
    fn statements(
        &mut self,
        statements: &'a [Statement<'a>],
        returned: &mut Vec<&'a Expression<'a>>,
    ) {
        for statement in statements {
            self.statement(statement, returned);
        }
    }

    fn statement(&mut self, statement: &'a Statement<'a>, returned: &mut Vec<&'a Expression<'a>>) {
        match statement {
            Statement::ImportDeclaration(import) => {
                for specifier in import.specifiers.iter().flatten() {
                    let local = match specifier {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => &s.local,
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => &s.local,
                        ImportDeclarationSpecifier::ImportSpecifier(s) => &s.local,
                    };
                    self.modules
                        .insert(local.name.as_str(), import.source.value.text().into_owned());
                }
            }
            Statement::VariableDeclaration(declaration) => self.variables(declaration),
            Statement::ExportDeclaration(export) => {
                if let Declaration::VariableDeclaration(declaration) = &export.declaration {
                    self.variables(declaration);
                }
            }
            Statement::FunctionDeclaration(function) => {
                if let Some(id) = &function.id {
                    self.functions.insert(id.name.as_str(), function);
                }
            }
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    self.exports.push(Exported::Function(function));
                }
                kind => self
                    .exports
                    .extend(kind.as_expression().map(Exported::Value)),
            },
            Statement::ExpressionStatement(statement) => self.assignment(&statement.expression),
            Statement::ReturnStatement(statement) => returned.extend(&statement.argument),
            Statement::BlockStatement(block) => self.statements(&block.body, returned),
            Statement::IfStatement(branch) => {
                self.statement(&branch.consequent, returned);
                if let Some(alternate) = &branch.alternate {
                    self.statement(alternate, returned);
                }
            }
            Statement::SwitchStatement(switch) => {
                for case in &switch.cases {
                    self.statements(&case.consequent, returned);
                }
            }
            Statement::TryStatement(attempt) => {
                self.statements(&attempt.block.body, returned);
            }
            _ => {}
        }
    }

    fn variables(&mut self, declaration: &'a VariableDeclaration<'a>) {
        for declarator in &declaration.declarations {
            let (BindingPattern::BindingIdentifier(id), Some(init)) =
                (&declarator.id, &declarator.init)
            else {
                continue;
            };
            self.values.entry(id.name.as_str()).or_default().push(init);
        }
    }

    /// Read `module.exports = value` and `config = value`.
    fn assignment(&mut self, expression: &'a Expression<'a>) {
        let Expression::AssignmentExpression(assignment) = expression else {
            return;
        };
        if config_parser::is_module_exports_target(&assignment.left) {
            self.exports.push(Exported::Value(&assignment.right));
        } else if let AssignmentTarget::AssignmentTargetIdentifier(id) = &assignment.left {
            self.values
                .entry(id.name.as_str())
                .or_default()
                .push(&assignment.right);
        }
    }

    fn exported(&mut self, exported: Exported<'a>) {
        let at = Position {
            link: Link::Merged,
            is_config: true,
            lists_configs: true,
        };
        match exported {
            Exported::Value(value) => self.follow(value, at),
            Exported::Function(function) => self.returned(function.body.as_deref(), at),
        }
    }

    fn returned(&mut self, body: Option<&'a FunctionBody<'a>>, at: Position) {
        let Some(body) = body else { return };
        let mut values = Vec::new();
        self.statements(&body.statements, &mut values);
        for value in values {
            self.follow(value, at);
        }
    }

    fn follow(&mut self, expression: &'a Expression<'a>, at: Position) {
        let expression = expression.get_inner_expression();
        // Two copies of one returned object have the same span.
        if !self.followed.insert((
            std::ptr::from_ref(expression) as usize,
            at.link,
            at.is_config,
            at.lists_configs,
        )) {
            return;
        }
        match expression {
            Expression::Identifier(id) => self.name(id.name.as_str(), at),
            Expression::CallExpression(call) => self.call(call, at),
            // `require("./webpack.common").default`
            Expression::StaticMemberExpression(member) if member.property.name == "default" => {
                self.follow(&member.object, at);
            }
            Expression::ObjectExpression(object) => {
                for property in &object.properties {
                    if let ObjectPropertyKind::SpreadProperty(spread) = property {
                        self.follow(&spread.argument, part(at));
                    }
                }
            }
            Expression::ArrayExpression(array) => self.array(array, at),
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => self.returned(Some(body), at),
                body => {
                    if let Some(value) = body.as_expression() {
                        self.follow(value, at);
                    }
                }
            },
            Expression::FunctionExpression(function) => {
                self.returned(function.body.as_deref(), at);
            }
            Expression::ConditionalExpression(conditional) => {
                self.follow(&conditional.consequent, at);
                self.follow(&conditional.alternate, at);
            }
            Expression::LogicalExpression(logical) => {
                self.follow(&logical.left, at);
                self.follow(&logical.right, at);
            }
            Expression::AwaitExpression(value) => self.follow(&value.argument, at),
            _ => {}
        }
    }

    fn array(&mut self, array: &'a ArrayExpression<'a>, at: Position) {
        let element = if at.lists_configs {
            Position {
                link: Link::Element,
                ..at
            }
        } else {
            at
        };
        for value in &array.elements {
            match value {
                ArrayExpressionElement::SpreadElement(spread) => {
                    self.follow(&spread.argument, element);
                }
                value => {
                    if let Some(value) = value.as_expression() {
                        self.follow(value, element);
                    }
                }
            }
        }
    }

    fn name(&mut self, name: &'a str, at: Position) {
        if let Some(module) = self.modules.get(name) {
            let module = module.clone();
            self.import(module, at);
            return;
        }
        if let Some(function) = self.functions.get(name).copied() {
            self.returned(function.body.as_deref(), at);
        }
        for value in self.values.get(name).cloned().unwrap_or_default() {
            self.follow(value, at);
        }
    }

    fn call(&mut self, call: &'a CallExpression<'a>, at: Position) {
        if config_parser::is_require_call(call) {
            if let Some(module) = config_parser::get_require_source(call) {
                self.import(module, at);
            }
            return;
        }
        let merges = is_merge_callee(&call.callee, &self.merge_bindings) || is_object_assign(call);
        let argument = if merges {
            part(at)
        } else {
            // `common(env)` returns what the module exports.
            if matches!(
                call.callee.get_inner_expression(),
                Expression::Identifier(_) | Expression::CallExpression(_)
            ) {
                self.follow(&call.callee, at);
            }
            Position {
                is_config: false,
                ..at
            }
        };
        for value in &call.arguments {
            match value {
                Argument::SpreadElement(spread) => self.follow(&spread.argument, argument),
                value => {
                    if let Some(value) = value.as_expression() {
                        self.follow(value, argument);
                    }
                }
            }
        }
    }

    fn import(&mut self, module: String, at: Position) {
        let import = (module, at.link);
        if at.is_config && !self.imports.contains(&import) {
            self.imports.push(import);
        }
    }
}

/// The position of a value that is one part of the configuration at `at`.
const fn part(at: Position) -> Position {
    Position {
        link: at.link.combined(),
        is_config: true,
        lists_configs: false,
    }
}

fn is_object_assign(call: &CallExpression<'_>) -> bool {
    matches!(&call.callee, Expression::StaticMemberExpression(member)
        if member.property.name == "assign"
            && matches!(&member.object, Expression::Identifier(object) if object.name == "Object"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imports(source: &str) -> Vec<(String, Link)> {
        ParsedConfigAst::with(
            source,
            std::path::Path::new("webpack.config.js"),
            config_imports,
        )
    }

    #[test]
    fn follows_only_the_modules_that_become_configuration() {
        for source in [
            r#"const common = require("./a"); module.exports = merge(common, {});"#,
            r#"import common from "./a"; export default { ...common };"#,
            r#"module.exports = Object.assign({}, require("./a").default);"#,
            r#"module.exports = (env) => { const base = require("./a"); if (env.x) { return merge([base(env), {}]); } return {}; };"#,
            r#"module.exports = smp.wrap(merge(require("./a"), {}));"#,
            r#"if (dev) { module.exports = require("./a"); }"#,
            r#"let config = require("./a"); config = merge(config, {}); module.exports = config;"#,
            r#"import base from "./a"; function build() { return base; } export default build;"#,
        ] {
            assert_eq!(
                imports(source),
                [("./a".to_owned(), Link::Merged)],
                "{source}"
            );
        }
        for source in [
            r#"const paths = require("./a"); module.exports = { entry: paths.entry };"#,
            r#"const paths = require("./a"); module.exports = createConfig(paths);"#,
            r#"module.exports = { ...require("./a").shared, plugins: [require("./a")] };"#,
            r#"import base from "./a"; export const other = merge(base, {});"#,
        ] {
            assert!(imports(source).is_empty(), "{source}");
        }
    }

    #[test]
    fn an_array_exports_separate_configurations() {
        assert_eq!(
            imports(
                r#"module.exports = [require("./client"), merge(require("./common"), { mode: "none" })];"#
            ),
            [
                ("./client".to_owned(), Link::Element),
                ("./common".to_owned(), Link::PartOfElement),
            ]
        );
    }
}
