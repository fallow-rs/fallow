//! Which parts of an expression give its value.
//!
//! `const next = req.query.next || "/"` holds request input, and
//! `const next = isSafe(req.query.next) ? "/a" : "/b"` does not. The binding
//! walkers ask this module, so they agree about each form.

use oxc_ast::ast::*;

use super::super::static_string_literal_value;
use super::{flatten_member_path, request_chain_operands};
use crate::js_text::JsText;

/// Methods that return the text of the receiver, or a part of it. A method
/// that returns a boolean, a number or a list is not here. `replace` is not
/// here, because it is often the sanitizer.
const TEXT_METHODS: &[&str] = &[
    "at",
    "normalize",
    "padEnd",
    "padStart",
    "slice",
    "substr",
    "substring",
    "toLocaleLowerCase",
    "toLocaleUpperCase",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "trim",
    "trimEnd",
    "trimStart",
];

/// Methods of a request, each with the property that holds the same data. The
/// property is in a source row of the catalogue, so `request.json()` counts as
/// `request.body` does.
const REQUEST_READERS: &[(&str, &str)] = &[
    ("formData", "body"),
    ("json", "body"),
    ("parseBody", "body"),
    ("text", "body"),
    ("header", "headers"),
    ("param", "params"),
    ("queries", "query"),
];

/// The parts of the address of a request that the client writes freely.
const ADDRESS_INPUT_PARTS: &[&str] = &["hash", "pathname", "search", "searchParams"];

/// The operands that give an expression its value.
pub(in crate::visitor) struct ValueOperands<'b, 'a> {
    pub(in crate::visitor) operands: Vec<&'b Expression<'a>>,
    /// `true` for a form that selects or converts a value (`a || b`,
    /// `a.trim()`), `false` for a form that embeds it (a template, `+`, an
    /// object). An environment value does not count through a `true` form:
    /// `process.env.PORT || 3000` is a setting.
    pub(in crate::visitor) selects: bool,
}

impl<'b, 'a> ValueOperands<'b, 'a> {
    fn embeds(operands: Vec<&'b Expression<'a>>) -> Self {
        Self {
            operands,
            selects: false,
        }
    }

    fn selects(operands: impl IntoIterator<Item = &'b Expression<'a>>) -> Self {
        Self {
            operands: operands.into_iter().collect(),
            selects: true,
        }
    }
}

/// Strip parentheses, `await` and the TypeScript casts.
pub(in crate::visitor) fn unwrap_value<'b, 'a>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        crate::cost::walk_step();
        expr = match expr {
            Expression::ParenthesizedExpression(paren) => &paren.expression,
            Expression::TSAsExpression(ts_as) => &ts_as.expression,
            Expression::TSSatisfiesExpression(ts_sat) => &ts_sat.expression,
            Expression::TSNonNullExpression(non_null) => &non_null.expression,
            Expression::AwaitExpression(await_expr) => &await_expr.argument,
            _ => return expr,
        };
    }
}

/// The operands of `expr`. A member chain with a dotted path has none: the
/// caller reads its path. The caller passes an unwrapped expression.
pub(in crate::visitor) fn value_operands<'b, 'a>(
    expr: &'b Expression<'a>,
) -> ValueOperands<'b, 'a> {
    match expr {
        Expression::TemplateLiteral(template) => {
            ValueOperands::embeds(template.expressions.iter().collect())
        }
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            ValueOperands::embeds(vec![&binary.left, &binary.right])
        }
        Expression::ObjectExpression(object) => ValueOperands::embeds(
            object
                .properties
                .iter()
                .filter_map(|property| match property {
                    ObjectPropertyKind::ObjectProperty(property) => Some(&property.value),
                    ObjectPropertyKind::SpreadProperty(_) => None,
                })
                .collect(),
        ),
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::Or | LogicalOperator::Coalesce => {
                ValueOperands::selects([&logical.left, &logical.right])
            }
            LogicalOperator::And => {
                ValueOperands::selects(reads_only(&logical.left).then_some(&logical.right))
            }
        },
        Expression::ConditionalExpression(cond) if reads_only(&cond.test) => {
            ValueOperands::selects([&cond.consequent, &cond.alternate])
        }
        Expression::SequenceExpression(sequence) => {
            ValueOperands::selects(sequence.expressions.last())
        }
        Expression::CallExpression(call) => ValueOperands::selects(call_value(call)),
        Expression::NewExpression(new) => ValueOperands::selects(url_text(new)),
        Expression::ComputedMemberExpression(member) => ValueOperands::selects([&member.object]),
        Expression::StaticMemberExpression(member) if flatten_member_path(expr).is_none() => {
            ValueOperands::selects(unnamed_object(member))
        }
        Expression::ChainExpression(chain) if !request_chain_operands(chain).is_empty() => {
            ValueOperands::selects(match &chain.expression {
                ChainElement::CallExpression(call) => call_value(call),
                ChainElement::ComputedMemberExpression(member) => Some(&member.object),
                _ => None,
            })
        }
        _ => ValueOperands::embeds(Vec::new()),
    }
}

/// The local at the root of a member read: `body` in `body.user.id` and in
/// `body["id"]`. `None` for another expression, and for a read of `length` or
/// `size`, which is a number.
pub(in crate::visitor) fn member_read_root<'b>(expr: &'b Expression<'_>) -> Option<&'b str> {
    let mut object = match expr {
        Expression::StaticMemberExpression(member)
            if !matches!(member.property.name.as_str(), "length" | "size") =>
        {
            &member.object
        }
        Expression::ComputedMemberExpression(member) => &member.object,
        _ => return None,
    };
    loop {
        crate::cost::walk_step();
        object = match unwrap_value(object) {
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::ComputedMemberExpression(member) => &member.object,
            Expression::Identifier(ident) => return Some(ident.name.as_str()),
            _ => return None,
        };
    }
}

/// The path of the data that a request method returns: `request.body` for
/// `request.json()`. A `Response` has the same methods, so the receiver must
/// have the name of a request.
pub(in crate::visitor) fn request_reader_path(call: &CallExpression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(member) = unwrap_value(&call.callee) else {
        return None;
    };
    let method = member.property.name.as_str();
    let (_, property) = REQUEST_READERS.iter().find(|(name, _)| *name == method)?;
    let receiver = flatten_member_path(unwrap_value(&member.object))?;
    let name = receiver.rsplit('.').next().unwrap_or(&receiver);
    matches!(name, "req" | "request").then(|| format!("{receiver}.{property}"))
}

/// `JSON.parse(text)` and `Object.fromEntries(form)` give the data of their
/// argument.
fn is_data_conversion(member: &StaticMemberExpression<'_>) -> bool {
    matches!(
        unwrap_value(&member.object),
        Expression::Identifier(object) if matches!(
            (object.name.as_str(), member.property.name.as_str()),
            ("JSON", "parse") | ("Object", "fromEntries")
        )
    )
}

/// The part of a call that gives the text of its result.
fn call_value<'b, 'a>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    match unwrap_value(&call.callee) {
        Expression::Identifier(callee)
            if matches!(callee.name.as_str(), "String" | "decodeURIComponent") =>
        {
            call.arguments.first().and_then(Argument::as_expression)
        }
        Expression::StaticMemberExpression(member) if is_data_conversion(member) => {
            call.arguments.first().and_then(Argument::as_expression)
        }
        Expression::StaticMemberExpression(member) => match member.property.name.as_str() {
            "get" | "getAll" => (!is_other_getter(&member.object)).then_some(&member.object),
            // The value of a promise, or its fallback: `request.json().catch(() => ({}))`.
            "catch" => Some(&member.object),
            // Hono: `c.req.query("next")`. The callee has the path of the source row.
            "query" => matches!(
                unwrap_value(&member.object),
                Expression::StaticMemberExpression(object) if object.property.name == "req"
            )
            .then_some(&call.callee),
            name if TEXT_METHODS.contains(&name) => Some(&member.object),
            _ => None,
        },
        _ => None,
    }
}

/// `c.get("user")` reads a value that the server stored. `request.get(url)` can
/// be the call of an HTTP client.
fn is_other_getter(receiver: &Expression<'_>) -> bool {
    matches!(
        unwrap_value(receiver),
        Expression::Identifier(ident)
            if matches!(ident.name.as_str(), "c" | "ctx" | "context" | "req" | "request")
    )
}

/// The innermost link of a member chain: `a.b` in `a.b.c`.
fn first_link<'b, 'a>(member: &'b StaticMemberExpression<'a>) -> &'b StaticMemberExpression<'a> {
    let mut first = member;
    while let Expression::StaticMemberExpression(inner) = &first.object {
        crate::cost::walk_step();
        first = inner;
    }
    first
}

/// Whether the chain reads a new object, as `new URL(text).searchParams` does.
/// Its operand is then the text, not the object of the read.
pub(in crate::visitor) fn reads_new_value(member: &StaticMemberExpression<'_>) -> bool {
    matches!(
        unwrap_value(&first_link(member).object),
        Expression::NewExpression(_)
    )
}

/// The object of a member read whose root has no name, for example the cast
/// in `(req.body as Body).next`.
fn unnamed_object<'b, 'a>(member: &'b StaticMemberExpression<'a>) -> Option<&'b Expression<'a>> {
    if matches!(member.property.name.as_str(), "length" | "size") {
        return None;
    }
    let first = first_link(member);
    match unwrap_value(&first.object) {
        Expression::Identifier(_) => None,
        Expression::NewExpression(new) => address_part(first).or_else(|| url_text(new)),
        _ => Some(&first.object),
    }
}

/// The text that `new URL(text, base)` or `new URLSearchParams(text)` reads.
/// `None` for the address of the request itself, and for a fixed path on a
/// base: `` new URL(`/login?next=${x}`, base) `` stays on the origin of `base`.
pub(in crate::visitor) fn url_text<'b, 'a>(
    new: &'b NewExpression<'a>,
) -> Option<&'b Expression<'a>> {
    let Expression::Identifier(callee) = unwrap_value(&new.callee) else {
        return None;
    };
    let text = new.arguments.first()?.as_expression()?;
    match callee.name.as_str() {
        "URL" if is_request_address(text) => None,
        "URL" if new.arguments.len() > 1 && starts_with_fixed_path(text) => None,
        "URL" | "URLSearchParams" => Some(text),
        _ => None,
    }
}

/// The address text of `new URL(req.url).searchParams`. `None` for a part
/// that names the server, such as `origin`.
pub(in crate::visitor) fn address_part<'b, 'a>(
    member: &'b StaticMemberExpression<'a>,
) -> Option<&'b Expression<'a>> {
    is_address_input_part(member.property.name.as_str())
        .then(|| request_address(unwrap_value(&member.object)))
        .flatten()
}

pub(in crate::visitor) fn is_address_input_part(name: &str) -> bool {
    ADDRESS_INPUT_PARTS.contains(&name)
}

/// The text of `new URL(<address of the request>)`.
pub(in crate::visitor) fn request_address<'b, 'a>(
    expr: &'b Expression<'a>,
) -> Option<&'b Expression<'a>> {
    let Expression::NewExpression(new) = expr else {
        return None;
    };
    let Expression::Identifier(callee) = unwrap_value(&new.callee) else {
        return None;
    };
    let text = new.arguments.first()?.as_expression()?;
    (callee.name == "URL" && is_request_address(text)).then_some(text)
}

fn is_request_address(text: &Expression<'_>) -> bool {
    flatten_member_path(unwrap_value(text)).is_some_and(|path| {
        let mut segments = path.rsplit('.');
        matches!(
            (segments.next(), segments.next()),
            (Some("url" | "originalUrl"), Some("req" | "request"))
                | (Some("href"), Some("location"))
        )
    })
}

/// The fixed text at the start of a string, a template or a `+` chain.
fn leading_text(expr: &Expression<'_>) -> Option<String> {
    let mut start = unwrap_value(expr);
    while let Expression::BinaryExpression(binary) = start
        && binary.operator == BinaryOperator::Addition
    {
        crate::cost::walk_step();
        start = unwrap_value(&binary.left);
    }
    match start {
        Expression::TemplateLiteral(template) => {
            let cooked = template.quasis.first()?.value.cooked?;
            Some(cooked.text().into_owned())
        }
        other => static_string_literal_value(other),
    }
}

/// `/a` starts a path on the base. `/` alone and `//a` can name a host.
fn starts_with_fixed_path(text: &Expression<'_>) -> bool {
    leading_text(text).is_some_and(|text| {
        let mut chars = text.chars();
        chars.next() == Some('/')
            && chars
                .next()
                .is_some_and(|next| !matches!(next, '/' | '\\') && !next.is_control())
    })
}

/// The text of `new URL(text)` when a check of the text covers the address. A
/// base with input can name another host for a checked path, so only a fixed
/// base and the address of the request count.
fn checked_url_text<'b, 'a>(new: &'b NewExpression<'a>) -> Option<&'b Expression<'a>> {
    if !matches!(unwrap_value(&new.callee), Expression::Identifier(callee) if callee.name == "URL")
    {
        return None;
    }
    let is_safe_base = new.arguments.get(1).is_none_or(|base| {
        base.as_expression().is_some_and(|base| {
            is_request_address(base) || static_string_literal_value(unwrap_value(base)).is_some()
        })
    });
    is_safe_base.then(|| url_text(new)).flatten()
}

/// The address that `expr` holds in another form: `new URL(x)`, `String(x)`,
/// `x.toString()` and `x.href`. A check of `x` covers each of them.
pub(in crate::visitor) fn same_address<'b, 'a>(
    expr: &'b Expression<'a>,
) -> Option<&'b Expression<'a>> {
    match unwrap_value(expr) {
        Expression::NewExpression(new) => checked_url_text(new),
        Expression::StaticMemberExpression(member) if member.property.name == "href" => {
            Some(&member.object)
        }
        Expression::CallExpression(call) => match unwrap_value(&call.callee) {
            Expression::Identifier(callee) if callee.name == "String" => call_value(call),
            Expression::StaticMemberExpression(member) if member.property.name == "toString" => {
                call_value(call)
            }
            _ => None,
        },
        _ => None,
    }
}

/// `x[0]` and `x["key"]` read a value. `ALLOWED[x]` can be a check of `x`.
fn is_fixed_key(key: &Expression<'_>) -> bool {
    matches!(
        unwrap_value(key),
        Expression::NumericLiteral(_) | Expression::StringLiteral(_)
    )
}

/// Whether a test only reads values. An unknown call, `in`, `instanceof` and
/// a comparison with a non-empty value can be a check of the value, so the
/// branches behind them are not input.
fn reads_only(expr: &Expression<'_>) -> bool {
    match unwrap_value(expr) {
        Expression::Identifier(_)
        | Expression::ThisExpression(_)
        | Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::StaticMemberExpression(member) => reads_only(&member.object),
        Expression::ComputedMemberExpression(member) => {
            reads_only(&member.object) && is_fixed_key(&member.expression)
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => reads_only(&member.object),
            ChainElement::ComputedMemberExpression(member) => {
                reads_only(&member.object) && is_fixed_key(&member.expression)
            }
            _ => false,
        },
        Expression::UnaryExpression(unary) => reads_only(&unary.argument),
        Expression::LogicalExpression(logical) => {
            reads_only(&logical.left) && reads_only(&logical.right)
        }
        Expression::BinaryExpression(binary) => {
            !can_check_a_value(binary) && reads_only(&binary.left) && reads_only(&binary.right)
        }
        Expression::CallExpression(call) => {
            is_array_test(call)
                || (!is_lookup_of_a_value(call) && call_value(call).is_some_and(reads_only))
        }
        _ => false,
    }
}

/// `ALLOWED.get(x)` can be a check of `x`, as `ALLOWED[x]` can.
fn is_lookup_of_a_value(call: &CallExpression<'_>) -> bool {
    matches!(
        unwrap_value(&call.callee),
        Expression::StaticMemberExpression(member)
            if matches!(member.property.name.as_str(), "get" | "getAll")
    ) && !call
        .arguments
        .first()
        .and_then(Argument::as_expression)
        .is_some_and(is_fixed_key)
}

fn can_check_a_value(binary: &BinaryExpression<'_>) -> bool {
    match binary.operator {
        BinaryOperator::In | BinaryOperator::Instanceof => true,
        operator if operator.is_equality() => ![&binary.left, &binary.right]
            .into_iter()
            .any(is_type_or_empty),
        _ => false,
    }
}

/// `typeof x`, `null`, `undefined`, `""`, a number or a boolean. A
/// comparison with one of them does not limit the text of a value.
fn is_type_or_empty(expr: &Expression<'_>) -> bool {
    match unwrap_value(expr) {
        Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_) => true,
        Expression::Identifier(ident) => ident.name == "undefined",
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Typeof,
        other => static_string_literal_value(other).is_some_and(|text| text.is_empty()),
    }
}

fn is_array_test(call: &CallExpression<'_>) -> bool {
    matches!(
        unwrap_value(&call.callee),
        Expression::StaticMemberExpression(member)
            if member.property.name == "isArray"
                && matches!(&member.object, Expression::Identifier(object) if object.name == "Array")
    )
}
