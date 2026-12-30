//! The commands that a JavaScript hook config exports.
//!
//! A lint-staged or simple-git-hooks config exports an object whose values
//! are commands, lists of commands, or functions that return them. Only these
//! positions hold a command. Any other string, such as a log message or a
//! glob, can name a file that no command runs.

use std::path::Path;

use oxc_ast::StaticPropertyName;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression, CallExpression,
    ExportDefaultDeclarationKind, Expression, Function, FunctionBody, IfStatement,
    LogicalExpression, ObjectExpression, ObjectPropertyKind, Program, ReturnStatement, Statement,
};
use oxc_ast_visit::Visit;
use oxc_syntax::{
    operator::{LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
};
use rustc_hash::FxHashSet;

use crate::plugins::config_parser;

/// The most expressions that the reader follows in one config. Two names that
/// each repeat the next one grow exponentially.
const MAX_STEPS: usize = 10_000;

/// The most command text that the reader takes from one config. Many uses of one
/// name repeat its text.
const MAX_COMMAND_BYTES: usize = 1024 * 1024;

/// How deep the reader follows nested values and names.
const MAX_DEPTH: usize = 32;

/// The array methods whose callback returns the elements of the result.
const MAP_METHODS: &[&str] = &["map", "flatMap"];

/// The commands that the config in `source` exports. Empty when the config
/// builds them in a form that is not static.
pub(super) fn exported_commands(source: &str, path: &Path) -> Vec<String> {
    // The other readers replace each name with its value first, and a long
    // value with many uses then takes much memory.
    config_parser::ParsedConfigAst::with(source, path, |ast| {
        config_parser::read_forms(
            || ast.literal().map(program_commands),
            config_parser::join_lists,
        )
    })
    .unwrap_or_default()
}

fn program_commands(program: &Program<'_>) -> Vec<String> {
    let mut reader = ExportedCommands {
        program,
        commands: Vec::new(),
        steps: MAX_STEPS,
        bytes: MAX_COMMAND_BYTES,
        depth: 0,
    };
    if let Some(export) = config_parser::find_module_export_expression(program) {
        reader.read(export);
    } else if let Some(function) = exported_function(program) {
        reader.read_function(function);
    }
    reader.commands
}

/// The function of `export default function () {}`.
fn exported_function<'a>(program: &'a Program<'a>) -> Option<&'a Function<'a>> {
    program.body.iter().find_map(|statement| {
        let Statement::ExportDefaultDeclaration(export) = statement else {
            return None;
        };
        match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => Some(&**function),
            _ => None,
        }
    })
}

fn declared_function<'a>(program: &'a Program<'a>, name: &str) -> Option<&'a Function<'a>> {
    program.body.iter().find_map(|statement| match statement {
        Statement::FunctionDeclaration(function)
            if function.id.as_ref().is_some_and(|id| id.name == name) =>
        {
            Some(&**function)
        }
        _ => None,
    })
}

/// Whether no later property has the key, which is then hidden before this one.
/// A key that is not static hides nothing.
fn is_visible(key: Option<&StaticPropertyName<'_>>, hidden: &mut FxHashSet<String>) -> bool {
    key.and_then(StaticPropertyName::as_str)
        .is_none_or(|key| hidden.insert(key.to_string()))
}

struct ExportedCommands<'p> {
    program: &'p Program<'p>,
    commands: Vec<String>,
    steps: usize,
    bytes: usize,
    depth: usize,
}

impl ExportedCommands<'_> {
    /// Read a value of the config: a command, a list, an object or a function.
    fn read(&mut self, value: &Expression<'_>) {
        if self.steps == 0 || self.depth >= MAX_DEPTH {
            return;
        }
        self.steps -= 1;
        self.depth += 1;
        self.read_value(value.get_inner_expression());
        self.depth -= 1;
    }

    fn read_value(&mut self, value: &Expression<'_>) {
        match value {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => {
                self.read_text(value);
            }
            Expression::ArrayExpression(array) => {
                for element in &array.elements {
                    if let ArrayExpressionElement::SpreadElement(spread) = element {
                        self.read(&spread.argument);
                    } else if let Some(element) = element.as_expression() {
                        self.read(element);
                    }
                }
            }
            Expression::ObjectExpression(object) => {
                self.read_object(object, &mut FxHashSet::default());
            }
            Expression::ConditionalExpression(choice) => {
                let holds = self.truth(&choice.test);
                if holds != Some(false) {
                    self.read(&choice.consequent);
                }
                if holds != Some(true) {
                    self.read(&choice.alternate);
                }
            }
            Expression::LogicalExpression(choice) => self.read_logical(choice),
            Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => self.read_body(body),
                body => {
                    if let Some(result) = body.as_expression() {
                        self.read(result);
                    }
                }
            },
            Expression::FunctionExpression(function) => self.read_function(function),
            Expression::CallExpression(call) => self.read_mapped_list(call),
            Expression::Identifier(name) => self.read_name(name.name.as_str()),
            _ => {}
        }
    }

    /// Read the values of an object. A later key hides an equal one before it,
    /// also one from a spread, so the reader starts at the end. `hidden` holds the
    /// keys after the object.
    fn read_object(&mut self, object: &ObjectExpression<'_>, hidden: &mut FxHashSet<String>) {
        let start = self.commands.len();
        for property in object.properties.iter().rev() {
            let first_new = self.commands.len();
            match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    if is_visible(property.key.static_name().as_ref(), hidden) {
                        self.read(&property.value);
                    }
                }
                ObjectPropertyKind::MethodProperty(method) => {
                    if is_visible(method.key.static_name().as_ref(), hidden) {
                        self.read_function(&method.value);
                    }
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    self.read_spread(&spread.argument, hidden);
                }
            }
            // The commands keep the order of the config.
            self.commands[first_new..].reverse();
        }
        self.commands[start..].reverse();
    }

    /// Read `...value` in an object.
    fn read_spread(&mut self, value: &Expression<'_>, hidden: &mut FxHashSet<String>) {
        if self.steps == 0 || self.depth >= MAX_DEPTH {
            return;
        }
        self.steps -= 1;
        self.depth += 1;
        let program = self.program;
        match value.get_inner_expression() {
            Expression::ObjectExpression(object) => self.read_object(object, hidden),
            Expression::Identifier(name) => {
                if let Some(value) =
                    config_parser::find_stable_binding_init(program, name.name.as_str(), false)
                {
                    self.read_spread(value, hidden);
                }
            }
            value => self.read_value(value),
        }
        self.depth -= 1;
    }

    /// Whether a static value counts as true. `None` for a value that is not
    /// static.
    fn truth(&mut self, value: &Expression<'_>) -> Option<bool> {
        if self.steps == 0 || self.depth >= MAX_DEPTH {
            return None;
        }
        self.steps -= 1;
        self.depth += 1;
        let result = self.truth_of(value.get_inner_expression());
        self.depth -= 1;
        result
    }

    fn truth_of(&mut self, value: &Expression<'_>) -> Option<bool> {
        match value {
            Expression::StringLiteral(text) => Some(!text.value.is_empty()),
            Expression::BooleanLiteral(flag) => Some(flag.value),
            Expression::NullLiteral(_) => Some(false),
            Expression::NumericLiteral(number) => Some(number.value != 0.0),
            Expression::TemplateLiteral(text) => {
                let has_text = text.quasis.iter().any(|part| !part.value.raw.is_empty());
                (has_text || text.expressions.is_empty()).then_some(has_text)
            }
            Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_) => Some(true),
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                self.truth(&unary.argument).map(|holds| !holds)
            }
            Expression::Identifier(name) => {
                let program = self.program;
                let value =
                    config_parser::find_stable_binding_init(program, name.name.as_str(), false)?;
                self.truth(value)
            }
            Expression::LogicalExpression(choice) => {
                let left = self.truth(&choice.left)?;
                match choice.operator {
                    LogicalOperator::And if !left => Some(false),
                    LogicalOperator::Or if left => Some(true),
                    LogicalOperator::And | LogicalOperator::Or => self.truth(&choice.right),
                    LogicalOperator::Coalesce => None,
                }
            }
            _ => None,
        }
    }

    fn read_text(&mut self, value: &Expression<'_>) {
        let Some(command) = config_parser::expression_to_command(value) else {
            return;
        };
        if let Some(left) = self.bytes.checked_sub(command.len()) {
            self.bytes = left;
            self.commands.push(command);
        } else {
            self.steps = 0;
        }
    }

    /// Read the side that is the value. `a && b` gives `a` only when it is empty
    /// or false, and that is no command.
    fn read_logical(&mut self, choice: &LogicalExpression<'_>) {
        let left = self.truth(&choice.left);
        if choice.operator == LogicalOperator::And {
            if left != Some(false) {
                self.read(&choice.right);
            }
            return;
        }
        if left != Some(false) {
            self.read(&choice.left);
        }
        if left != Some(true) {
            self.read(&choice.right);
        }
    }

    /// Read the callback of `files.map((file) => ...)`.
    fn read_mapped_list(&mut self, call: &CallExpression<'_>) {
        let method = match call.callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => member.property.name.as_str(),
            _ => return,
        };
        if MAP_METHODS.contains(&method)
            && let Some(callback) = call.arguments.first().and_then(Argument::as_expression)
        {
            self.read(callback);
        }
    }

    fn read_name(&mut self, name: &str) {
        let program = self.program;
        if let Some(value) = config_parser::find_stable_binding_init(program, name, false) {
            self.read(value);
        } else if let Some(function) = declared_function(program, name) {
            self.read_function(function);
        }
    }

    fn read_function(&mut self, function: &Function<'_>) {
        if let Some(body) = &function.body {
            self.read_body(body);
        }
    }

    fn read_body(&mut self, body: &FunctionBody<'_>) {
        self.visit_function_body(body);
    }
}

/// Visits the `return` statements of one function, and not the ones of the
/// functions in it.
impl<'a> Visit<'a> for ExportedCommands<'_> {
    fn visit_return_statement(&mut self, statement: &ReturnStatement<'a>) {
        if let Some(result) = &statement.argument {
            self.read(result);
        }
    }

    fn visit_if_statement(&mut self, statement: &IfStatement<'a>) {
        let holds = self.truth(&statement.test);
        if holds != Some(false) {
            self.visit_statement(&statement.consequent);
        }
        if let Some(alternate) = statement.alternate.as_ref().filter(|_| holds != Some(true)) {
            self.visit_statement(alternate);
        }
    }

    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _arrow: &ArrowFunctionExpression<'a>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(source: &str) -> Vec<String> {
        exported_commands(source, Path::new("lint-staged.config.ts"))
    }

    #[test]
    fn only_a_command_position_of_the_export_gives_a_command() {
        let config = "import tool from 'tool a.js';\n\
            console.log('Checking b.js');\n\
            const lint = (files: string[]) => {\n\
              const log = () => { return 'log c.js'; };\n\
              if (files.length > 9) { return 'node d.js'; }\n\
              return [`node e.js ${files.join(' ')}`, tool('x f.js')];\n\
            };\n\
            function format() { return files.map((file) => `node g.js ${file}`); }\n\
            export default {\n\
              '*.md h.js': 'node i.js',\n\
              '*.ts': lint,\n\
              '*.js': format,\n\
              '*.vue'() { return 'node k.js'; },\n\
              '*.css': process.env.CI ? ['node j.js'] : [],\n\
              '*.json': ('node l.js' && 'node m.js') || 'node n.js',\n\
              '*.yml': 'node o.js' || 'node p.js',\n\
            } satisfies object;\n";
        assert_eq!(
            commands(config),
            [
                "node i.js",
                "node d.js",
                "node e.js  ",
                "node g.js  ",
                "node k.js",
                "node j.js",
                "node m.js",
                "node o.js",
            ]
        );
    }

    /// The names have a value of 256 KiB, and the list repeats it 600 times.
    #[test]
    fn many_uses_of_a_long_command_have_a_limit() {
        let command = "x ".repeat(128 * 1024);
        let config = format!(
            "const a = '{command}';\nexport default {{ '*': [{}] }};\n",
            "a, ".repeat(600)
        );
        assert!(commands(&config).len() <= 4);
    }

    /// Each name repeats the next one twice.
    #[test]
    fn a_chain_of_names_has_a_limit() {
        use std::fmt::Write as _;
        let mut config = String::new();
        for index in 0..30 {
            let next = index + 1;
            writeln!(config, "const v{index} = [v{next}, v{next}];").expect("write");
        }
        config.push_str("const v30 = 'node a.js';\nexport default v0;\n");
        assert!(commands(&config).len() <= MAX_STEPS);
    }
}
