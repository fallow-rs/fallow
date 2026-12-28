//! Writes that use the outer database client in a transaction callback.
//!
//! An interactive transaction gives its callback a transaction client:
//!
//! ```ts
//! await prisma.$transaction(async (tx) => {
//!   await tx.order.update({ where: { id }, data });
//!   await prisma.payment.create({ data }); // not in the transaction
//! });
//! ```
//!
//! The pass covers two libraries by the shape of the calls:
//!
//! - Prisma: `X.$transaction(callback)` with `X.<model>.<write>(...)`,
//!   `X.$executeRaw` or `X.$executeRawUnsafe(...)`;
//! - Drizzle: `X.transaction(async callback)` with `X.insert(table).values(...)`,
//!   `X.update(table).set(...)` or `X.delete(table).where(...)`.
//!
//! `X` is a binding or `this`, plus a static member path. The scope resolution
//! of the semantic model compares the bindings, so a shadowed name is another
//! client.
//!
//! The pass gives no fact when the outer client can be correct:
//!
//! - The callback has no parameter. The project then carries the transaction in
//!   another way, such as `AsyncLocalStorage`.
//! - A Drizzle callback is not `async`. A synchronous driver has one
//!   connection, so the outer client is in the transaction.
//! - `X` is itself a transaction client. The database rolls the write back with
//!   the savepoint.
//! - The write is in a nested function, which can run after the transaction.
//! - The write is in a `catch` clause, or a `throw` follows it in the same
//!   block. Such a write records a failure and must survive the rollback.
//! - The write receives the callback parameter as an argument.
//! - A Drizzle write is only built here. A builder runs when the code awaits or
//!   returns it, or calls a method such as `.execute()`. Without that, another
//!   client can run it, or nothing does.

use fallow_types::extract::OuterClientWriteFact;
use oxc_allocator::Vec as ArenaVec;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{ScopeId, Scoping, SymbolId};
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;
use std::cell::Cell;

/// The Prisma model methods that change data.
const PRISMA_WRITES: [&str; 9] = [
    "create",
    "createMany",
    "createManyAndReturn",
    "update",
    "updateMany",
    "updateManyAndReturn",
    "upsert",
    "delete",
    "deleteMany",
];

/// The library whose transaction method opened the callback.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Library {
    Prisma,
    Drizzle,
}

impl Library {
    fn of_method(name: &str) -> Option<Self> {
        match name {
            "$transaction" => Some(Self::Prisma),
            "transaction" => Some(Self::Drizzle),
            _ => None,
        }
    }
}

/// An inline callback argument.
#[derive(Clone, Copy)]
enum Callback<'n, 'a> {
    Arrow(&'n ArrowFunctionExpression<'a>),
    Function(&'n Function<'a>),
}

impl<'n, 'a> Callback<'n, 'a> {
    fn of(argument: Option<&'n Argument<'a>>) -> Option<Self> {
        match argument?.as_expression()?.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => Some(Self::Arrow(arrow)),
            Expression::FunctionExpression(function) => Some(Self::Function(function)),
            _ => None,
        }
    }

    fn is_async(self) -> bool {
        match self {
            Self::Arrow(arrow) => arrow.r#async,
            Self::Function(function) => function.r#async,
        }
    }

    fn first_parameter(self) -> Option<&'n BindingPattern<'a>> {
        let params = match self {
            Self::Arrow(arrow) => &arrow.params,
            Self::Function(function) => &function.params,
        };
        params.items.first().map(|param| &param.pattern)
    }
}

/// Split a transaction call into its library, its client and its callback.
fn transaction_call<'n, 'a>(
    call: &'n CallExpression<'a>,
) -> Option<(Library, &'n Expression<'a>, Callback<'n, 'a>)> {
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return None;
    };
    let library = Library::of_method(member.property.name.as_str())?;
    let callback = Callback::of(call.arguments.first())?;
    Some((library, &member.object, callback))
}

/// Whether the call opens a transaction with an inline callback. The walk asks
/// this question for each call, and the pass runs only for a file with a `true`.
pub fn is_transaction_callback(call: &CallExpression<'_>) -> bool {
    transaction_call(call).is_some()
}

/// The start of a static member chain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Root<'a> {
    Binding(SymbolId),
    /// A name that no binding of the file declares.
    Global(&'a str),
    /// `this`, with the number of the function or class that binds it.
    This(u32),
}

/// A static member chain, such as `this.prisma.order`.
struct Chain<'a> {
    root: Root<'a>,
    root_name: &'a str,
    members: Vec<Member<'a>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Member<'a> {
    name: &'a str,
    is_private: bool,
}

impl<'a> Chain<'a> {
    /// The members of `self` below `client`, or `None` for another client.
    fn below(&self, client: &Self) -> Option<&[Member<'a>]> {
        if self.root != client.root {
            return None;
        }
        self.members.strip_prefix(client.members.as_slice())
    }

    fn display(&self) -> String {
        let mut text = self.root_name.to_string();
        for member in &self.members {
            text.push_str(if member.is_private { ".#" } else { "." });
            text.push_str(member.name);
        }
        text
    }

    /// Whether the name of the client says that it is a transaction client.
    fn names_a_transaction(&self) -> bool {
        let name = self
            .members
            .last()
            .map_or(self.root_name, |member| member.name);
        matches!(name, "tx" | "trx" | "transaction")
            || ["Tx", "Trx", "Transaction"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
    }
}

/// How deep the walk is in code that can keep the outer client on purpose.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Nesting {
    functions: u32,
    catches: u32,
    before_throw: u32,
}

/// A transaction whose callback the walk is in.
struct Transaction<'a> {
    library: Library,
    client: Chain<'a>,
    parameter: Option<(SymbolId, Ident<'a>)>,
    start: u32,
    /// The nesting of the callback body. A write is direct at this depth only.
    body: Nesting,
}

struct Collector<'s, 'a> {
    scoping: &'s Scoping,
    transactions: Vec<Transaction<'a>>,
    /// The parameter of each enclosing transaction callback, also of a
    /// savepoint, which has no entry in `transactions`.
    transaction_clients: Vec<SymbolId>,
    nesting: Nesting,
    /// The start offsets of the Drizzle builder chains that the code runs.
    executed_builders: FxHashSet<u32>,
    scopes: Vec<Option<ScopeId>>,
    this_scopes: Vec<u32>,
    next_this_scope: u32,
    facts: Vec<OuterClientWriteFact>,
}

/// Collect the outer client writes of a program.
pub fn collect(scoping: &Scoping, program: &Program<'_>) -> Vec<OuterClientWriteFact> {
    let mut collector = Collector {
        scoping,
        transactions: Vec::new(),
        transaction_clients: Vec::new(),
        nesting: Nesting::default(),
        executed_builders: FxHashSet::default(),
        scopes: Vec::new(),
        this_scopes: vec![0],
        next_this_scope: 1,
        facts: Vec::new(),
    };
    collector.visit_program(program);
    collector.facts
}

impl<'a> Collector<'_, 'a> {
    fn symbol(&self, identifier: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = identifier.reference_id.get()?;
        self.scoping.get_reference(reference).symbol_id()
    }

    fn chain(&self, expression: &Expression<'a>) -> Option<Chain<'a>> {
        let mut members = Vec::new();
        let mut current = expression.get_inner_expression();
        let (root, root_name) = loop {
            current = match current {
                Expression::StaticMemberExpression(member) => {
                    members.push(Member {
                        name: member.property.name.as_str(),
                        is_private: false,
                    });
                    member.object.get_inner_expression()
                }
                Expression::PrivateFieldExpression(member) => {
                    members.push(Member {
                        name: member.field.name.as_str(),
                        is_private: true,
                    });
                    member.object.get_inner_expression()
                }
                Expression::Identifier(identifier) => {
                    let name = identifier.name.as_str();
                    let root = self
                        .symbol(identifier)
                        .map_or(Root::Global(name), Root::Binding);
                    break (root, name);
                }
                Expression::ThisExpression(_) => {
                    break (Root::This(*self.this_scopes.last()?), "this");
                }
                _ => return None,
            };
        };
        members.reverse();
        Some(Chain {
            root,
            root_name,
            members,
        })
    }

    /// Describe the transaction that a call opens, when a write through its
    /// client is outside that transaction.
    fn open_transaction(
        &self,
        library: Library,
        client: &Expression<'a>,
        callback: Callback<'_, 'a>,
        start: u32,
    ) -> Option<Transaction<'a>> {
        let parameter = callback.first_parameter()?;
        if library == Library::Drizzle && !callback.is_async() {
            return None;
        }
        let client = self.chain(client)?;
        let is_transaction_client = client.names_a_transaction()
            || matches!(client.root, Root::Binding(symbol)
                if self.transaction_clients.contains(&symbol));
        if is_transaction_client {
            return None;
        }
        Some(Transaction {
            library,
            client,
            parameter: named_parameter(parameter),
            start,
            body: self.nesting,
        })
    }

    /// Walk a transaction call. The callback runs in the transaction, so its
    /// body is not a nested function for an enclosing transaction.
    fn visit_transaction(
        &mut self,
        call: &CallExpression<'a>,
        library: Library,
        client: &Expression<'a>,
        callback: Callback<'_, 'a>,
    ) {
        self.visit_expression(&call.callee);
        let opened = self.open_transaction(library, client, callback, call.span.start);
        let is_open = opened.is_some();
        self.transactions.extend(opened);
        let clients = self.transaction_clients.len();
        let parameter = callback.first_parameter().and_then(named_parameter);
        self.transaction_clients
            .extend(parameter.map(|(symbol, _)| symbol));
        match callback {
            Callback::Arrow(arrow) => {
                if let Some(result) = arrow.get_expression() {
                    self.mark_executed(result);
                }
                walk::walk_arrow_function_expression(self, arrow);
            }
            Callback::Function(function) => self.with_this_scope(|collector| {
                walk::walk_function(collector, function, ScopeFlags::Function);
            }),
        }
        self.transaction_clients.truncate(clients);
        if is_open {
            self.transactions.pop();
        }
        for argument in call.arguments.iter().skip(1) {
            self.visit_argument(argument);
        }
    }

    fn with_this_scope(&mut self, visit: impl FnOnce(&mut Self)) {
        self.this_scopes.push(self.next_this_scope);
        self.next_this_scope += 1;
        visit(self);
        self.this_scopes.pop();
    }

    /// The innermost transaction that the walk is directly in and that `accept`
    /// selects from the members of `chain` below its client.
    fn direct_transaction(
        &self,
        chain: &Chain<'a>,
        accept: impl Fn(Library, &[Member<'a>]) -> bool,
    ) -> Option<&Transaction<'a>> {
        self.transactions.iter().rev().find(|transaction| {
            transaction.body == self.nesting
                && chain
                    .below(&transaction.client)
                    .is_some_and(|members| accept(transaction.library, members))
        })
    }

    fn record(&mut self, chain: &Chain<'a>, transaction_start: u32, start: u32) {
        let Some(transaction) = self
            .transactions
            .iter()
            .rev()
            .find(|transaction| transaction.start == transaction_start)
        else {
            return;
        };
        let transaction_client = transaction
            .parameter
            .filter(|parameter| self.is_visible(*parameter))
            .map(|(_, name)| name.to_string());
        self.facts.push(OuterClientWriteFact {
            span_start: start,
            transaction_start,
            callee: chain.display(),
            outer_client: transaction.client.display(),
            transaction_client,
        });
    }

    /// Whether the name of a callback parameter still means that parameter in
    /// the current scope.
    fn is_visible(&self, (symbol, name): (SymbolId, Ident<'a>)) -> bool {
        self.scopes
            .last()
            .copied()
            .flatten()
            .and_then(|scope| self.scoping.find_binding(scope, name))
            == Some(symbol)
    }

    /// Note the builder chains that run when the code awaits or returns
    /// `expression`.
    fn mark_executed(&mut self, expression: &Expression<'a>) {
        match expression.get_inner_expression() {
            Expression::CallExpression(call) => {
                let method = method_name(call);
                if method.is_some_and(only_describes_a_query) {
                    return;
                }
                self.executed_builders.insert(call.span.start);
                if method.is_some_and(is_promise_combinator)
                    && let Some(Argument::ArrayExpression(array)) = call.arguments.first()
                {
                    for element in &array.elements {
                        if let Some(element) = element.as_expression() {
                            self.mark_executed(element);
                        }
                    }
                }
            }
            Expression::ConditionalExpression(conditional) => {
                self.mark_executed(&conditional.consequent);
                self.mark_executed(&conditional.alternate);
            }
            Expression::LogicalExpression(logical) => {
                self.mark_executed(&logical.left);
                self.mark_executed(&logical.right);
            }
            _ => {}
        }
    }

    /// Record `X.order.create(...)` and `X.$executeRawUnsafe(...)`.
    fn record_prisma_call(&mut self, call: &CallExpression<'a>) {
        let Some(chain) = self.chain(&call.callee) else {
            return;
        };
        let start = self
            .direct_transaction(&chain, |library, members| {
                library == Library::Prisma
                    && match members {
                        [_, method] => PRISMA_WRITES.contains(&method.name),
                        [method] => is_raw_prisma_write(method.name),
                        _ => false,
                    }
            })
            .filter(|transaction| !self.receives_parameter(call, transaction))
            .map(|transaction| transaction.start);
        if let Some(start) = start {
            self.record(&chain, start, call.span.start);
        }
    }

    /// Record `X.insert(table)` when `call` is the next step of the builder,
    /// such as `.values(...)`. The step tells a Drizzle write from a method
    /// with the same name on another object.
    fn record_drizzle_call(&mut self, call: &CallExpression<'a>) {
        let Expression::StaticMemberExpression(step) = call.callee.get_inner_expression() else {
            return;
        };
        let Expression::CallExpression(write) = step.object.get_inner_expression() else {
            return;
        };
        if !self.executed_builders.contains(&write.span.start) {
            return;
        }
        let [table] = write.arguments.as_slice() else {
            return;
        };
        if matches!(table, Argument::ObjectExpression(_)) {
            return;
        }
        let Some(chain) = self.chain(&write.callee) else {
            return;
        };
        let start = self
            .direct_transaction(&chain, |library, members| {
                library == Library::Drizzle
                    && matches!(members, [method]
                        if is_drizzle_write_step(method.name, step.property.name.as_str()))
            })
            .filter(|transaction| !self.receives_parameter(write, transaction))
            .map(|transaction| transaction.start);
        if let Some(start) = start {
            self.record(&chain, start, write.span.start);
        }
    }

    /// Whether the call receives the transaction client, directly or as a
    /// property of an object argument.
    fn receives_parameter(&self, call: &CallExpression<'a>, transaction: &Transaction<'a>) -> bool {
        let is_client = |expression: &Expression<'a>| {
            matches!(expression.get_inner_expression(), Expression::Identifier(identifier)
                if transaction.parameter.is_some_and(|(symbol, _)| self.symbol(identifier) == Some(symbol)))
        };
        call.arguments
            .iter()
            .filter_map(Argument::as_expression)
            .any(|argument| match argument.get_inner_expression() {
                Expression::ObjectExpression(object) => object.properties.iter().any(|property| {
                    matches!(property, ObjectPropertyKind::ObjectProperty(property)
                            if is_client(&property.value))
                }),
                _ => is_client(argument),
            })
    }
}

impl<'a> Visit<'a> for Collector<'_, 'a> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if !self.transactions.is_empty() {
            if method_name(call).is_some_and(runs_a_builder) {
                self.executed_builders.insert(call.span.start);
            }
            self.record_prisma_call(call);
            self.record_drizzle_call(call);
        }
        if let Some((library, client, callback)) = transaction_call(call) {
            self.visit_transaction(call, library, client, callback);
            return;
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_tagged_template_expression(&mut self, template: &TaggedTemplateExpression<'a>) {
        if let Some(chain) = self.chain(&template.tag) {
            let start = self
                .direct_transaction(&chain, |library, members| {
                    library == Library::Prisma
                        && matches!(members, [method] if method.name == "$executeRaw")
                })
                .map(|transaction| transaction.start);
            if let Some(start) = start {
                self.record(&chain, start, template.span.start);
            }
        }
        walk::walk_tagged_template_expression(self, template);
    }

    fn visit_await_expression(&mut self, expression: &AwaitExpression<'a>) {
        if !self.transactions.is_empty() {
            self.mark_executed(&expression.argument);
        }
        walk::walk_await_expression(self, expression);
    }

    fn visit_return_statement(&mut self, statement: &ReturnStatement<'a>) {
        if !self.transactions.is_empty()
            && let Some(argument) = &statement.argument
        {
            self.mark_executed(argument);
        }
        walk::walk_return_statement(self, statement);
    }

    fn enter_scope(&mut self, _flags: ScopeFlags, scope_id: &Cell<Option<ScopeId>>) {
        self.scopes.push(scope_id.get());
    }

    fn leave_scope(&mut self) {
        self.scopes.pop();
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.nesting.functions += 1;
        self.with_this_scope(|collector| walk::walk_function(collector, function, flags));
        self.nesting.functions -= 1;
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        self.nesting.functions += 1;
        walk::walk_arrow_function_expression(self, arrow);
        self.nesting.functions -= 1;
    }

    fn visit_class_body(&mut self, body: &ClassBody<'a>) {
        self.nesting.functions += 1;
        self.with_this_scope(|collector| walk::walk_class_body(collector, body));
        self.nesting.functions -= 1;
    }

    fn visit_catch_clause(&mut self, clause: &CatchClause<'a>) {
        self.nesting.catches += 1;
        walk::walk_catch_clause(self, clause);
        self.nesting.catches -= 1;
    }

    fn visit_statements(&mut self, statements: &ArenaVec<'a, Statement<'a>>) {
        let last_throw = statements
            .iter()
            .rposition(|statement| matches!(statement, Statement::ThrowStatement(_)))
            .unwrap_or(0);
        for (index, statement) in statements.iter().enumerate() {
            let before_throw = u32::from(index < last_throw);
            self.nesting.before_throw += before_throw;
            self.visit_statement(statement);
            self.nesting.before_throw -= before_throw;
        }
    }
}

fn is_raw_prisma_write(method: &str) -> bool {
    matches!(method, "$executeRaw" | "$executeRawUnsafe")
}

/// Whether `X.<write>(table).<step>(...)` is a Drizzle write.
fn is_drizzle_write_step(write: &str, step: &str) -> bool {
    match write {
        "insert" => matches!(step, "values" | "select" | "overridingSystemValue"),
        "update" => step == "set",
        "delete" => matches!(step, "where" | "returning"),
        _ => false,
    }
}

/// The binding of a callback parameter that is one name.
fn named_parameter<'a>(parameter: &BindingPattern<'a>) -> Option<(SymbolId, Ident<'a>)> {
    let BindingPattern::BindingIdentifier(identifier) = parameter else {
        return None;
    };
    Some((identifier.symbol_id.get()?, identifier.name))
}

/// The last method of a call chain, such as `returning` in
/// `db.insert(table).values(row).returning()`.
fn method_name<'a>(call: &CallExpression<'a>) -> Option<&'a str> {
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return None;
    };
    Some(member.property.name.as_str())
}

/// Whether a Drizzle builder method runs the query without an `await`.
fn runs_a_builder(method: &str) -> bool {
    matches!(
        method,
        "execute" | "run" | "all" | "get" | "then" | "catch" | "finally"
    )
}

/// Whether the result of a Drizzle builder method does not run the query.
fn only_describes_a_query(method: &str) -> bool {
    matches!(method, "toSQL" | "getSQL" | "prepare" | "as")
}

fn is_promise_combinator(method: &str) -> bool {
    matches!(method, "all" | "allSettled" | "race" | "any")
}
