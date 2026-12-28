//! Create calls of an ORM that run only when a read of the same table found
//! no row, for the `missing-unique-constraint` rule.
//!
//! The reader knows the Prisma client and the Drizzle query builders. It is
//! syntactic: a condition, a filter or a value that it does not know gives no
//! fact.

use fallow_types::extract::{CheckedCreate, OrmClient, WrittenField, byte_offset_to_line_col};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, ArrowFunctionExpression, AssignmentExpression,
    AssignmentTarget, BinaryExpression, BindingPattern, CallExpression, ChainElement,
    ConditionalExpression, Expression, ForInStatement, ForOfStatement, ForStatement,
    FormalParameters, Function, IfStatement, LogicalExpression, ObjectExpression,
    ObjectPropertyKind, Program, Statement, VariableDeclarator, WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::scope::ScopeFlags;

use crate::orm_schema::{CallChain, first_argument, property_name, returned_expression};

/// The deepest condition that the reader follows.
const MAX_DEPTH: usize = 32;

/// The calls that a file needs for a fact. A file without them gets no walk.
const CREATE_CALLS: [&str; 2] = [".create(", ".insert("];
const READ_CALLS: [&str; 5] = ["findFirst", "findUnique", "findMany", ".count(", ".select"];

/// Collect the checked creates of one file. `None` when it has none.
pub fn collect(
    program: &Program<'_>,
    source: &str,
    line_offsets: &[u32],
) -> Option<Box<[CheckedCreate]>> {
    let has_one_of = |calls: &[&str]| {
        calls
            .iter()
            .any(|call| memchr::memmem::find(source.as_bytes(), call.as_bytes()).is_some())
    };
    if !has_one_of(&CREATE_CALLS) || !has_one_of(&READ_CALLS) {
        return None;
    }
    let mut reader = Reader {
        source,
        line_offsets,
        reads: Vec::new(),
        bindings: Vec::new(),
        absent: Vec::new(),
        generated: Vec::new(),
        loops: 0,
        function: None,
        insert: None,
        found: Vec::new(),
    };
    reader.visit_program(program);
    (!reader.found.is_empty()).then(|| reader.found.into_boxed_slice())
}

/// One read of rows with equal values.
struct Read<'s> {
    client: OrmClient,
    model: String,
    filter: Vec<(String, &'s str)>,
    /// The count of the loops around the read.
    loops: usize,
    start: u32,
}

/// What an expression holds of the result of a read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One row, or no value when no row exists.
    Row,
    /// A list of rows. The list exists also without rows.
    Rows,
    /// The count of the rows.
    Count,
    /// The row of `select({ count: count() })`, which always exists.
    CountRow,
    /// The list with a [`Shape::CountRow`].
    CountRows,
}

impl Shape {
    /// The first element of a list.
    const fn first(self) -> Option<Self> {
        match self {
            Self::Rows => Some(Self::Row),
            Self::CountRows => Some(Self::CountRow),
            Self::Row | Self::Count | Self::CountRow => None,
        }
    }

    /// A property that tells whether a row exists.
    fn property(self, name: &str) -> Option<Self> {
        match (self, name) {
            (Self::Rows, "length") | (Self::CountRow, _) => Some(Self::Count),
            (Self::Row, "id") => Some(Self::Row),
            _ => None,
        }
    }
}

/// The index of a read in [`Reader::reads`], and the part of its result.
type Target = (usize, Shape);

struct Reader<'s> {
    source: &'s str,
    line_offsets: &'s [u32],
    reads: Vec<Read<'s>>,
    /// The variables in scope, with the read that each one holds.
    bindings: Vec<(String, Option<Target>)>,
    /// The reads that found no row at this point of the code.
    absent: Vec<usize>,
    /// The variables that hold the result of a call without a value of the
    /// request, such as `createId()`.
    generated: Vec<String>,
    /// The count of the loops around this point of the code.
    loops: usize,
    /// The outermost function around this point of the code.
    function: Option<Span>,
    /// The offset of the last Drizzle insert that the reader compared.
    insert: Option<u32>,
    found: Vec<CheckedCreate>,
}

impl<'s> Reader<'s> {
    fn text(&self, expression: &Expression<'_>) -> &'s str {
        let span = expression.get_inner_expression().span();
        &self.source[span.start as usize..span.end as usize]
    }

    fn add_read(&mut self, chain: &CallChain<'_, '_>) -> Option<Target> {
        let (read, shape) = self.read_of(chain)?;
        self.reads.push(read);
        Some((self.reads.len() - 1, shape))
    }

    /// The read of a call chain, with the shape of its result. A read that
    /// orders its rows expects more than one row, so it does not look for a
    /// unique row.
    fn read_of(&self, chain: &CallChain<'_, '_>) -> Option<(Read<'s>, Shape)> {
        let start = chain.root.span.start;
        let name = chain.root_name()?;
        match name {
            "findFirst" | "findUnique" | "findMany" | "count" => {
                let Expression::StaticMemberExpression(method) = &chain.root.callee else {
                    return None;
                };
                let (client, model) = client_model(&method.object)?;
                let options = object(first_argument(chain.root)?)?;
                if property(options, "orderBy").is_some() {
                    return None;
                }
                let filter = self.filter(property(options, "where")?)?;
                let shape = match name {
                    "findMany" => Shape::Rows,
                    "count" => Shape::Count,
                    _ => Shape::Row,
                };
                let read = Read {
                    client,
                    model,
                    filter,
                    loops: self.loops,
                    start,
                };
                compares_value(&read.filter).then(|| Some((read, shape_after(shape, chain)?)))?
            }
            "select" | "selectDistinct" => {
                let is_other_read = |name: &str| name.ends_with("Join") || name == "orderBy";
                if chain.methods.iter().any(|(name, _)| is_other_read(name)) {
                    return None;
                }
                let model = table_name(first_argument(chain.method("from")?)?)?;
                let filter = self.filter(first_argument(chain.method("where")?)?)?;
                let counts = chain.root.arguments.first().is_some_and(|columns| {
                    let span = columns.span();
                    self.source[span.start as usize..span.end as usize].contains("count(")
                });
                let shape = if counts {
                    Shape::CountRows
                } else {
                    Shape::Rows
                };
                let read = Read {
                    client: OrmClient::Drizzle,
                    model,
                    filter,
                    loops: self.loops,
                    start,
                };
                compares_value(&read.filter).then(|| Some((read, shape_after(shape, chain)?)))?
            }
            _ => None,
        }
    }

    /// The fields and values of a filter that only compares for equality.
    fn filter(&self, expression: &Expression<'_>) -> Option<Vec<(String, &'s str)>> {
        let mut filter = Vec::new();
        self.add_filter(returned_expression(expression)?, &mut filter)?;
        Some(filter)
    }

    fn add_filter(
        &self,
        expression: &Expression<'_>,
        filter: &mut Vec<(String, &'s str)>,
    ) -> Option<()> {
        match expression.get_inner_expression() {
            Expression::ObjectExpression(object) => {
                for property in &object.properties {
                    let ObjectPropertyKind::ObjectProperty(property) = property else {
                        return None;
                    };
                    let name = property_name(&property.key)?;
                    let value = property.value.get_inner_expression();
                    match value {
                        _ if matches!(name.as_str(), "OR" | "NOT" | "AND" | "RAW") => return None,
                        Expression::ObjectExpression(operators) => {
                            filter.push((name, self.equals(operators)?));
                        }
                        Expression::ArrayExpression(_) => return None,
                        _ => filter.push((name, self.text(value))),
                    }
                }
                Some(())
            }
            Expression::CallExpression(call) => {
                let chain = CallChain::of(expression)?;
                let mut arguments = call
                    .arguments
                    .iter()
                    .map(|argument| argument.as_expression());
                match chain.root_name()? {
                    "and" => {
                        for argument in arguments {
                            self.add_filter(argument?, filter)?;
                        }
                    }
                    "eq" => {
                        let column = arguments.next()??;
                        let value = arguments.next()??;
                        filter.push((column_name(column)?, self.text(value)));
                    }
                    "isNull" => filter.push((column_name(arguments.next()??)?, "null")),
                    _ => return None,
                }
                Some(())
            }
            _ => None,
        }
    }

    /// The value of `{ equals: value }`.
    fn equals(&self, operators: &ObjectExpression<'_>) -> Option<&'s str> {
        let mut value = None;
        for operator in &operators.properties {
            let ObjectPropertyKind::ObjectProperty(operator) = operator else {
                return None;
            };
            match property_name(&operator.key)?.as_str() {
                "equals" | "eq" => value = Some(self.text(&operator.value)),
                "mode" => {}
                _ => return None,
            }
        }
        value
    }

    /// The read whose result an expression holds. A call without `await` holds
    /// a promise.
    fn target(&mut self, expression: &Expression<'_>, depth: usize) -> Option<Target> {
        if depth > MAX_DEPTH {
            return None;
        }
        match expression.get_inner_expression() {
            Expression::Identifier(identifier) => {
                self.bindings
                    .iter()
                    .rfind(|(name, _)| *name == identifier.name.as_str())?
                    .1
            }
            Expression::StaticMemberExpression(member) => {
                self.property_target(&member.object, member.property.name.as_str(), depth)
            }
            Expression::ComputedMemberExpression(member) => {
                self.element_target(&member.object, &member.expression, depth)
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    self.property_target(&member.object, member.property.name.as_str(), depth)
                }
                ChainElement::ComputedMemberExpression(member) => {
                    self.element_target(&member.object, &member.expression, depth)
                }
                _ => None,
            },
            Expression::AwaitExpression(awaited) => {
                self.add_read(&CallChain::of(&awaited.argument)?)
            }
            Expression::CallExpression(_) => {
                let chain = CallChain::of(expression)?;
                is_synchronous(&chain).then(|| self.add_read(&chain))?
            }
            _ => None,
        }
    }

    fn property_target(
        &mut self,
        object: &Expression<'_>,
        name: &str,
        depth: usize,
    ) -> Option<Target> {
        let (read, shape) = self.target(object, depth + 1)?;
        Some((read, shape.property(name)?))
    }

    fn element_target(
        &mut self,
        object: &Expression<'_>,
        index: &Expression<'_>,
        depth: usize,
    ) -> Option<Target> {
        if !is_zero(index) {
            return None;
        }
        let (read, shape) = self.target(object, depth + 1)?;
        Some((read, shape.first()?))
    }

    /// The read that found no row when a test on `expression` has the
    /// outcome `nothing`.
    fn absent_target(&mut self, expression: &Expression<'_>, nothing: Nothing) -> Vec<usize> {
        self.target(expression, 0)
            .filter(|(_, shape)| match nothing {
                Nothing::Falsy => matches!(shape, Shape::Row | Shape::Count),
                Nothing::Nullish => *shape == Shape::Row,
                Nothing::Zero => *shape == Shape::Count,
            })
            .map(|(read, _)| read)
            .into_iter()
            .collect()
    }

    /// The reads that found no row when `test` has the truth value `value`.
    fn absent_when(&mut self, test: &Expression<'_>, value: bool, depth: usize) -> Vec<usize> {
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        match test.get_inner_expression() {
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                self.absent_when(&unary.argument, !value, depth + 1)
            }
            Expression::LogicalExpression(logical) => {
                let both = match logical.operator {
                    LogicalOperator::And => value,
                    LogicalOperator::Or => !value,
                    LogicalOperator::Coalesce => false,
                };
                if !both {
                    return Vec::new();
                }
                let mut absent = self.absent_when(&logical.left, value, depth + 1);
                absent.extend(self.absent_when(&logical.right, value, depth + 1));
                absent
            }
            Expression::BinaryExpression(binary) => match absent_outcome(binary) {
                Some((outcome, nothing)) if outcome == value => {
                    self.absent_target(&binary.left, nothing)
                }
                _ => Vec::new(),
            },
            other if !value => self.absent_target(other, Nothing::Falsy),
            _ => Vec::new(),
        }
    }

    fn bind(&mut self, pattern: &BindingPattern<'_>, value: &Expression<'_>) {
        if promise_all(value).is_none() && !self.is_repeated(value, 0) {
            let names = pattern.get_binding_identifiers();
            self.generated
                .extend(names.iter().map(|binding| binding.name.to_string()));
        }
        match pattern {
            BindingPattern::ArrayPattern(array) if promise_all(value).is_some() => {
                let values = promise_all(value).unwrap_or_default();
                for (element, value) in array.elements.iter().zip(values) {
                    if let (Some(element), Some(value)) =
                        (element.as_binding_pattern(), value.as_expression())
                    {
                        // `Promise.all` awaits each element.
                        let target = CallChain::of(value).and_then(|chain| self.add_read(&chain));
                        self.bind_target(element, target);
                    }
                }
            }
            _ => {
                let target = self.target(value, 0);
                self.bind_target(pattern, target);
            }
        }
    }

    /// Bind the names of a pattern. A name that does not hold a read hides an
    /// outer name.
    fn bind_target(&mut self, pattern: &BindingPattern<'_>, target: Option<Target>) {
        match pattern {
            BindingPattern::BindingIdentifier(binding) => {
                self.bindings.push((binding.name.to_string(), target));
            }
            BindingPattern::ArrayPattern(array) => {
                let first = target.and_then(|(read, shape)| Some((read, shape.first()?)));
                for (index, element) in array.elements.iter().enumerate() {
                    if let Some(element) = element.as_binding_pattern() {
                        self.bind_target(element, first.filter(|_| index == 0));
                    }
                }
            }
            _ => {
                for binding in pattern.get_binding_identifiers() {
                    self.bindings.push((binding.name.to_string(), None));
                }
            }
        }
    }

    /// Run `visit` with the reads of `absent` in force.
    fn with_absent(&mut self, absent: Vec<usize>, visit: impl FnOnce(&mut Self)) {
        let length = self.absent.len();
        self.absent.extend(absent);
        visit(self);
        self.absent.truncate(length);
    }

    fn compare(&mut self, client: OrmClient, model: &str, data: &ObjectExpression<'_>, start: u32) {
        let known = self.found.len();
        for index in self.absent.clone() {
            let read = &self.reads[index];
            if read.client != client
                || read.model != model
                || read.loops != self.loops
                || !self.writes(data, &read.filter)
            {
                continue;
            }
            let (null_fields, fields) = split_filter(&read.filter);
            if self.found[known..]
                .iter()
                .any(|found| found.fields == fields && found.null_fields == null_fields)
                || self.function.is_some_and(|span| {
                    takes_lock(&self.source[span.start as usize..span.end as usize])
                })
            {
                continue;
            }
            let (line, col) = byte_offset_to_line_col(self.line_offsets, start);
            let (check_line, _) = byte_offset_to_line_col(self.line_offsets, read.start);
            self.found.push(CheckedCreate {
                client,
                model: model.to_owned(),
                other_fields: self.other_fields(data, &fields),
                fields,
                null_fields,
                line,
                col,
                check_line,
            });
        }
    }

    /// The fields that a create writes outside `fields`.
    fn other_fields(&self, data: &ObjectExpression<'_>, fields: &[String]) -> Vec<WrittenField> {
        data.properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    let name = property_name(&property.key)?;
                    (!fields.contains(&name)).then(|| WrittenField {
                        name,
                        is_repeated: self.is_repeated(&property.value, 0),
                    })
                }
                ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => {
                    None
                }
            })
            .collect()
    }

    /// Whether a repeat of the same request gives the same value. A call
    /// without a value of the request, such as `createId()`, gives a new value.
    fn is_repeated(&self, expression: &Expression<'_>, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        match awaited(expression) {
            Expression::Identifier(identifier) => !self
                .generated
                .iter()
                .any(|name| *name == identifier.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                self.is_repeated(&member.object, depth + 1)
            }
            Expression::CallExpression(call) => call
                .arguments
                .iter()
                .filter_map(|argument| argument.as_expression())
                .any(|argument| {
                    !argument.get_inner_expression().is_literal()
                        && self.is_repeated(argument, depth + 1)
                }),
            Expression::NewExpression(_) | Expression::NullLiteral(_) => false,
            Expression::TemplateLiteral(template) => template
                .expressions
                .iter()
                .all(|part| self.is_repeated(part, depth + 1)),
            _ => true,
        }
    }

    /// Run `visit` as the body of a loop.
    fn in_loop(&mut self, visit: impl FnOnce(&mut Self)) {
        self.loops += 1;
        visit(self);
        self.loops -= 1;
    }

    /// Run `visit` inside a function. The parameters hide the outer names.
    fn in_function(
        &mut self,
        span: Span,
        parameters: &FormalParameters<'_>,
        visit: impl FnOnce(&mut Self),
    ) {
        let outer = self.function;
        let bindings = self.bindings.len();
        self.function = outer.or(Some(span));
        for parameter in &parameters.items {
            self.bind_target(&parameter.pattern, None);
        }
        visit(self);
        self.bindings.truncate(bindings);
        self.function = outer;
    }

    /// Whether the data of a create has every value of the filter.
    fn writes(&self, data: &ObjectExpression<'_>, filter: &[(String, &str)]) -> bool {
        filter
            .iter()
            .all(|(field, value)| match property(data, field) {
                Some(written) => same_value(self.text(written), value),
                None if *value == "null" => true,
                None => data.properties.iter().any(|property| {
                    matches!(property, ObjectPropertyKind::ObjectProperty(property)
                        if self.connects(&property.value, value))
                }),
            })
    }

    /// Whether `value` is `{ connect: { id: <expected> } }`.
    fn connects(&self, value: &Expression<'_>, expected: &str) -> bool {
        let Some(connect) = object(value)
            .and_then(|relation| property(relation, "connect"))
            .and_then(object)
        else {
            return false;
        };
        connect.properties.iter().any(|property| {
            matches!(property, ObjectPropertyKind::ObjectProperty(property)
                if same_value(self.text(&property.value), expected))
        })
    }

    fn read_create(&mut self, call: &CallExpression<'_>) -> Option<()> {
        let Expression::StaticMemberExpression(method) = &call.callee else {
            return None;
        };
        if method.property.name == "create" {
            let (client, model) = client_model(&method.object)?;
            let data = object(property(object(first_argument(call)?)?, "data")?)?;
            if client == OrmClient::Prisma {
                self.compare(client, &model, data, call.span.start);
            }
        }
        None
    }

    fn read_insert(&mut self, expression: &Expression<'_>) -> Option<()> {
        let chain = CallChain::of(expression)?;
        if chain.root_name()? != "insert" || self.insert == Some(chain.root.span.end) {
            return None;
        }
        self.insert = Some(chain.root.span.end);
        if chain
            .methods
            .iter()
            .any(|(name, _)| name.starts_with("onConflict") || name.starts_with("onDuplicate"))
        {
            return None;
        }
        let model = table_name(first_argument(chain.root)?)?;
        let values = first_argument(chain.method("values")?)?;
        let data = match values.get_inner_expression() {
            Expression::ArrayExpression(array) if array.elements.len() == 1 => {
                object(array.elements[0].as_expression()?)?
            }
            values => object(values)?,
        };
        self.compare(OrmClient::Drizzle, &model, data, chain.root.span.start);
        None
    }
}

impl<'a> Visit<'a> for Reader<'_> {
    fn visit_statements(&mut self, statements: &oxc_allocator::Vec<'a, Statement<'a>>) {
        let absent = self.absent.len();
        let bindings = self.bindings.len();
        for statement in statements {
            self.visit_statement(statement);
            if let Statement::IfStatement(statement) = statement {
                let then_exits = exits(&statement.consequent);
                let else_exits = statement.alternate.as_ref().is_some_and(exits);
                if then_exits != else_exits {
                    let after = self.absent_when(&statement.test, else_exits, 0);
                    self.absent.extend(after);
                }
            }
        }
        self.absent.truncate(absent);
        self.bindings.truncate(bindings);
    }

    fn visit_if_statement(&mut self, statement: &IfStatement<'a>) {
        self.visit_expression(&statement.test);
        let absent = self.absent_when(&statement.test, true, 0);
        self.with_absent(absent, |reader| {
            reader.visit_statement(&statement.consequent);
        });
        if let Some(alternate) = &statement.alternate {
            let absent = self.absent_when(&statement.test, false, 0);
            self.with_absent(absent, |reader| reader.visit_statement(alternate));
        }
    }

    fn visit_conditional_expression(&mut self, expression: &ConditionalExpression<'a>) {
        self.visit_expression(&expression.test);
        let absent = self.absent_when(&expression.test, true, 0);
        self.with_absent(absent, |reader| {
            reader.visit_expression(&expression.consequent);
        });
        let absent = self.absent_when(&expression.test, false, 0);
        self.with_absent(absent, |reader| {
            reader.visit_expression(&expression.alternate);
        });
    }

    fn visit_logical_expression(&mut self, expression: &LogicalExpression<'a>) {
        self.visit_expression(&expression.left);
        let value = expression.operator == LogicalOperator::And;
        let absent = self.absent_when(&expression.left, value, 0);
        self.with_absent(absent, |reader| reader.visit_expression(&expression.right));
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, declarator);
        if let Some(value) = &declarator.init {
            self.bind(&declarator.id, value);
        }
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        walk::walk_assignment_expression(self, assignment);
        if let AssignmentTarget::AssignmentTargetIdentifier(target) = &assignment.left {
            let read = self.target(&assignment.right, 0);
            self.bindings.push((target.name.to_string(), read));
        }
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.in_function(function.span, &function.params, |reader| {
            walk::walk_function(reader, function, flags);
        });
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.in_function(function.span, &function.params, |reader| {
            walk::walk_arrow_function_expression(reader, function);
        });
    }

    fn visit_for_statement(&mut self, statement: &ForStatement<'a>) {
        self.in_loop(|reader| walk::walk_for_statement(reader, statement));
    }

    fn visit_for_of_statement(&mut self, statement: &ForOfStatement<'a>) {
        self.in_loop(|reader| walk::walk_for_of_statement(reader, statement));
    }

    fn visit_for_in_statement(&mut self, statement: &ForInStatement<'a>) {
        self.in_loop(|reader| walk::walk_for_in_statement(reader, statement));
    }

    fn visit_while_statement(&mut self, statement: &WhileStatement<'a>) {
        self.in_loop(|reader| walk::walk_while_statement(reader, statement));
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let is_iteration = matches!(&call.callee, Expression::StaticMemberExpression(method)
            if matches!(method.property.name.as_str(), "map" | "forEach" | "flatMap"));
        self.visit_expression(&call.callee);
        // The options of a call can hold the isolation level of a transaction
        // that the function in the first argument runs.
        let outer = self.function;
        if outer.is_none() && call.arguments.iter().any(is_function) {
            self.function = Some(call.span);
        }
        if is_iteration {
            self.in_loop(|reader| reader.visit_arguments(&call.arguments));
        } else {
            self.visit_arguments(&call.arguments);
        }
        self.function = outer;
    }

    fn visit_expression(&mut self, expression: &Expression<'a>) {
        if let Expression::CallExpression(call) = expression
            && !self.absent.is_empty()
        {
            self.read_create(call);
            self.read_insert(expression);
        }
        walk::walk_expression(self, expression);
    }
}

/// Whether a filter compares at least one field with a value.
fn compares_value(filter: &[(String, &str)]) -> bool {
    filter.iter().any(|(_, value)| *value != "null")
}

/// The fields that a filter compares with `null`, and the other fields.
fn split_filter(filter: &[(String, &str)]) -> (Vec<String>, Vec<String>) {
    let (null, compared): (Vec<_>, Vec<_>) = filter.iter().partition(|(_, value)| *value == "null");
    let names = |entries: Vec<&(String, &str)>| {
        entries
            .into_iter()
            .map(|(field, _)| field.clone())
            .collect()
    };
    (names(null), names(compared))
}

/// Whether the text of a function takes a lock, so that two runs of the
/// function wait for each other: a call such as `withLock()`, a serializable
/// transaction, or `SELECT ... FOR UPDATE`.
fn takes_lock(text: &str) -> bool {
    if [
        "erializable",
        "SERIALIZABLE",
        "FOR UPDATE",
        "for update",
        ".for(",
        ".runExclusive(",
        ".acquire(",
    ]
    .iter()
    .any(|part| text.contains(part))
    {
        return true;
    }
    ["Lock", "lock", "utex", "emaphore"].iter().any(|part| {
        text.match_indices(part).any(|(start, _)| {
            let before = text[..start].bytes().next_back();
            let after = &text[start + part.len()..];
            let name_end = after
                .bytes()
                .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'_'))
                .unwrap_or(after.len());
            // `lock` starts a word: `lock(`, `_lock(`, `withLock(`, and not
            // `block(`.
            let starts_word =
                !part.starts_with('l') || before.is_none_or(|byte| !byte.is_ascii_alphanumeric());
            let ends_word = after
                .bytes()
                .next()
                .is_none_or(|byte| !byte.is_ascii_lowercase());
            starts_word && ends_word && after[name_end..].starts_with('(')
        })
    })
}

fn awaited<'e, 'a>(expression: &'e Expression<'a>) -> &'e Expression<'a> {
    match expression.get_inner_expression() {
        Expression::AwaitExpression(expression) => expression.argument.get_inner_expression(),
        value => value,
    }
}

/// The elements of `await Promise.all([...])`.
fn promise_all<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e [ArrayExpressionElement<'a>]> {
    let Expression::CallExpression(call) = awaited(expression) else {
        return None;
    };
    let Expression::StaticMemberExpression(method) = &call.callee else {
        return None;
    };
    if method.property.name != "all" {
        return None;
    }
    match first_argument(call)?.get_inner_expression() {
        Expression::ArrayExpression(array) => Some(&array.elements),
        _ => None,
    }
}

/// The client and the model of `prisma.user` and `db.query.users`.
fn client_model(object: &Expression<'_>) -> Option<(OrmClient, String)> {
    let Expression::StaticMemberExpression(model) = object.get_inner_expression() else {
        return None;
    };
    let name = model.property.name.to_string();
    let is_query = matches!(
        model.object.get_inner_expression(),
        Expression::StaticMemberExpression(query) if query.property.name == "query"
    );
    let client = if is_query {
        OrmClient::Drizzle
    } else {
        OrmClient::Prisma
    };
    Some((client, name))
}

/// The name of the table value: `users` for `users` and `schema.users`.
fn table_name(expression: &Expression<'_>) -> Option<String> {
    match expression.get_inner_expression() {
        Expression::Identifier(identifier) => Some(identifier.name.to_string()),
        Expression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        _ => None,
    }
}

fn column_name(expression: &Expression<'_>) -> Option<String> {
    match expression.get_inner_expression() {
        Expression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        _ => None,
    }
}

fn object<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e ObjectExpression<'a>> {
    match expression.get_inner_expression() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

fn property<'e, 'a>(object: &'e ObjectExpression<'a>, name: &str) -> Option<&'e Expression<'a>> {
    object
        .properties
        .iter()
        .find_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property)
                if property_name(&property.key).as_deref() == Some(name) =>
            {
                Some(&property.value)
            }
            _ => None,
        })
}

fn is_function(argument: &Argument<'_>) -> bool {
    matches!(
        argument,
        Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_)
    )
}

/// Whether a read gives its rows without `await`, as the SQLite drivers of
/// Drizzle do.
fn is_synchronous(chain: &CallChain<'_, '_>) -> bool {
    ["get", "all", "sync"]
        .iter()
        .any(|method| chain.method(method).is_some())
}

/// The shape after the methods that change the result of a read. `None` when
/// a `then` does more than to take the first row.
fn shape_after(shape: Shape, chain: &CallChain<'_, '_>) -> Option<Shape> {
    if chain.method("get").is_some() {
        return shape.first();
    }
    let Some(then) = chain.method("then") else {
        return Some(shape);
    };
    match first_argument(then)?.get_inner_expression() {
        // A helper such as `takeFirstOrNull`.
        Expression::Identifier(helper) => helper
            .name
            .to_ascii_lowercase()
            .contains("first")
            .then(|| shape.first())?,
        callback => {
            let mut value = returned_expression(callback)?;
            if let Expression::LogicalExpression(logical) = value
                && logical.operator == LogicalOperator::Coalesce
            {
                value = logical.left.get_inner_expression();
            }
            match value {
                Expression::ComputedMemberExpression(member)
                    if is_zero(&member.expression)
                        && matches!(&member.object, Expression::Identifier(_)) =>
                {
                    shape.first()
                }
                _ => None,
            }
        }
    }
}

fn is_zero(expression: &Expression<'_>) -> bool {
    matches!(expression.get_inner_expression(), Expression::NumericLiteral(number) if number.value == 0.0)
}

fn is_one(expression: &Expression<'_>) -> bool {
    matches!(expression.get_inner_expression(), Expression::NumericLiteral(number) if (number.value - 1.0).abs() < f64::EPSILON)
}

/// The value that a test compares with, to know that no row exists.
#[derive(Clone, Copy)]
enum Nothing {
    /// `!found`
    Falsy,
    /// `found === null`
    Nullish,
    /// `count === 0`
    Zero,
}

/// The truth value of a comparison that means that no row exists.
fn absent_outcome(binary: &BinaryExpression<'_>) -> Option<(bool, Nothing)> {
    let nothing = match binary.right.get_inner_expression() {
        Expression::NullLiteral(_) => Some(Nothing::Nullish),
        Expression::Identifier(identifier) if identifier.name == "undefined" => {
            Some(Nothing::Nullish)
        }
        right if is_zero(right) => Some(Nothing::Zero),
        _ => None,
    };
    match binary.operator {
        BinaryOperator::Equality | BinaryOperator::StrictEquality => Some((true, nothing?)),
        BinaryOperator::Inequality | BinaryOperator::StrictInequality => Some((false, nothing?)),
        BinaryOperator::GreaterThan if is_zero(&binary.right) => Some((false, Nothing::Zero)),
        BinaryOperator::GreaterEqualThan if is_one(&binary.right) => Some((false, Nothing::Zero)),
        BinaryOperator::LessThan if is_one(&binary.right) => Some((true, Nothing::Zero)),
        _ => None,
    }
}

/// Whether the statement always leaves the block that holds it.
fn exits(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::ContinueStatement(_)
        | Statement::BreakStatement(_) => true,
        Statement::BlockStatement(block) => block.body.last().is_some_and(exits),
        Statement::IfStatement(statement) => {
            exits(&statement.consequent) && statement.alternate.as_ref().is_some_and(exits)
        }
        _ => false,
    }
}

/// Whether two texts name the same value: `email` and `input.email`.
fn same_value(written: &str, compared: &str) -> bool {
    let last = |text: &str| -> Option<String> {
        let name = text.rsplit(['.', '?']).next()?;
        (!name.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'.' | b'?')
            }))
        .then(|| name.to_owned())
    };
    written == compared
        || ((!written.contains('.') || !compared.contains('.'))
            && last(written).is_some_and(|name| Some(name) == last(compared)))
}

#[cfg(test)]
#[path = "checked_creates_tests.rs"]
mod tests;
