//! Static import specifier collection.

use std::borrow::Cow;
use std::path::Path;

use oxc_ast::ast::{BinaryOperator, LogicalOperator};

use super::*;
use crate::js_text::JsText;
use crate::visitor::visit_impl::new_url_import_source;

/// Collect every statically-resolvable module specifier from a dynamic
/// `import()` source expression, following conditional and logical branches so
/// `import(cond ? './a' : './b')` yields both `./a` and `./b`. String literals
/// and no-substitution template literals resolve; genuinely runtime branches (a
/// bare identifier, a call) are skipped, so a mixed
/// `import(cond ? './a' : runtimeVar)` still credits the literal branch while
/// `import(runtimeVar)` yields nothing (correctly left unresolvable). Repeated
/// literals across branches are deduplicated so one call site never yields two
/// identical edges (and thus duplicate unresolved-import findings). A source
/// that builds only its query at run time gives its path, see
/// [`cache_busted_path`], and a module URL gives its path, see
/// [`inline_module_url`].
pub(super) fn collect_static_import_specifiers(source: &Expression<'_>, out: &mut Vec<String>) {
    match source {
        Expression::StringLiteral(lit) => {
            let value = lit.value.text().into_owned();
            if !out.contains(&value) {
                out.push(value);
            }
        }
        Expression::TemplateLiteral(tpl)
            if tpl.expressions.is_empty() && !tpl.quasis.is_empty() =>
        {
            let value = tpl.quasis[0].value.raw.to_string();
            if !value.is_empty() && !out.contains(&value) {
                out.push(value);
            }
        }
        Expression::ParenthesizedExpression(paren) => {
            collect_static_import_specifiers(&paren.expression, out);
        }
        Expression::ConditionalExpression(cond) => {
            collect_static_import_specifiers(&cond.consequent, out);
            collect_static_import_specifiers(&cond.alternate, out);
        }
        Expression::LogicalExpression(logical) => {
            if logical.operator != LogicalOperator::And {
                collect_static_import_specifiers(&logical.left, out);
            }
            collect_static_import_specifiers(&logical.right, out);
        }
        _ => {
            if let Some(path) = cache_busted_path(source)
                .or_else(|| inline_module_url(source).map(|(path, _)| path))
                && !out.contains(&path)
            {
                out.push(path);
            }
        }
    }
}

/// Whether every value-producing branch of a dynamic `import()` source is
/// statically resolvable without consulting lexical `const` bindings.
pub(super) fn all_static_import_branches(source: &Expression<'_>) -> bool {
    match source.get_inner_expression() {
        Expression::StringLiteral(_) => true,
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            !tpl.quasis.is_empty() && !tpl.quasis[0].value.raw.is_empty()
        }
        Expression::ConditionalExpression(cond) => {
            all_static_import_branches(&cond.consequent)
                && all_static_import_branches(&cond.alternate)
        }
        Expression::LogicalExpression(logical) => {
            (logical.operator == LogicalOperator::And || all_static_import_branches(&logical.left))
                && all_static_import_branches(&logical.right)
        }
        inner => cache_busted_path(inner).is_some() || inline_module_url(inner).is_some(),
    }
}

/// The value that `expr` turns into the text of a URL: `url` for `url.href`,
/// `url.pathname`, `url.toString()` and `String(url)`, else `expr` itself.
pub(super) fn module_url_operand<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    let operand = match expr.get_inner_expression() {
        Expression::StaticMemberExpression(member)
            if matches!(member.property.name.as_str(), "href" | "pathname") =>
        {
            Some(&member.object)
        }
        Expression::CallExpression(call) => match &call.callee {
            Expression::StaticMemberExpression(member)
                if member.property.name == "toString" && call.arguments.is_empty() =>
            {
                Some(&member.object)
            }
            Expression::Identifier(callee)
                if callee.name == "String" && call.arguments.len() == 1 =>
            {
                call.arguments[0].as_expression()
            }
            _ => None,
        },
        _ => None,
    };
    operand.map_or_else(|| expr.get_inner_expression(), module_url_operand)
}

/// The path and the span of the `new URL('./x.js', import.meta.url)` that
/// `source` is, directly or as text.
pub(super) fn inline_module_url(source: &Expression<'_>) -> Option<(String, Span)> {
    let Expression::NewExpression(url) = module_url_operand(source) else {
        return None;
    };
    new_url_import_source(url).map(|path| (path, url.span))
}

/// Query parameters that make a bundler give something other than the module:
/// text, a URL, a worker or a WebAssembly loader.
const ASSET_QUERY_PARAMS: [&str; 6] = ["raw", "url", "inline", "worker", "sharedworker", "init"];

/// The file of a template or concatenation that builds only its query or
/// fragment at run time, such as `` `./x.js?t=${Date.now()}` `` or
/// `'./x.js?v=' + version`, the usual way to load a module again.
///
/// The text before `?` or `#` must be a relative path with a file extension.
/// Without an extension, the `?` can be part of a directory or file name. It
/// can also be part of one when a later static text has a `/`, as in
/// `./v1.0#x/`. A source with an asset query stays as it is.
pub(super) fn cache_busted_path(source: &Expression<'_>) -> Option<String> {
    let (path, later) = match source.get_inner_expression() {
        Expression::TemplateLiteral(tpl) if !tpl.expressions.is_empty() => {
            let (head, rest) = tpl.quasis.split_first()?;
            let (path, query) = split_relative_file_query(head.value.raw.as_str())?;
            // NUL stands for the values between the texts, so that `&raw${n}`
            // does not read as `raw`.
            let later = std::iter::once(query)
                .chain(rest.iter().map(|quasi| quasi.value.raw.as_str()))
                .collect::<Vec<_>>()
                .join("\0");
            (path.to_string(), later)
        }
        Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
            let Expression::StringLiteral(literal) = leftmost_concat_operand(&sum.left) else {
                return None;
            };
            let head = literal.value.text();
            let (path, query) = split_relative_file_query(&head)?;
            let mut rest = Vec::new();
            collect_concat_rest(source, &mut rest);
            let later = std::iter::once(query)
                .chain(rest.iter().map(AsRef::as_ref))
                .collect::<Vec<_>>()
                .join("\0");
            (path.to_string(), later)
        }
        _ => return None,
    };
    let names_a_directory = later.contains('/');
    let search = later.split('#').next().unwrap_or_default();
    let is_asset = search
        .split(['?', '&'])
        .filter_map(|parameter| parameter.split('=').next())
        .any(|name| ASSET_QUERY_PARAMS.contains(&name));
    (!names_a_directory && !is_asset).then_some(path)
}

/// Split a head literal into `(path, query_or_fragment)` when the prefix before
/// `?` or `#` is a relative file path with an extension.
fn split_relative_file_query(head: &str) -> Option<(&str, &str)> {
    let (path, query) = head.split_at(head.find(['?', '#'])?);
    let is_relative_file = (path.starts_with("./") || path.starts_with("../"))
        && !path.ends_with('/')
        && Path::new(path).extension().is_some();
    is_relative_file.then_some((path, query))
}

/// Return the leftmost operand of a left-nested `+` chain.
fn leftmost_concat_operand<'a, 'b>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    while let Expression::BinaryExpression(sum) = expr.get_inner_expression()
        && sum.operator == BinaryOperator::Addition
    {
        expr = &sum.left;
    }
    expr.get_inner_expression()
}

/// Collect every static text after the leftmost operand of a `+` chain, left to
/// right.
fn collect_concat_rest<'a>(expr: &Expression<'a>, rest: &mut Vec<Cow<'a, str>>) {
    if let Expression::BinaryExpression(sum) = expr.get_inner_expression()
        && sum.operator == BinaryOperator::Addition
    {
        collect_concat_rest(&sum.left, rest);
        collect_concat_texts(&sum.right, rest);
    }
}

/// Collect the static texts of a `+` operand, left to right. A template literal
/// gives its texts because it can hold an asset query.
fn collect_concat_texts<'a>(expr: &Expression<'a>, texts: &mut Vec<Cow<'a, str>>) {
    match expr.get_inner_expression() {
        Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
            collect_concat_texts(&sum.left, texts);
            collect_concat_texts(&sum.right, texts);
        }
        Expression::StringLiteral(literal) => {
            texts.push(Cow::Owned(literal.value.text().into_owned()));
        }
        Expression::TemplateLiteral(tpl) => texts.extend(
            tpl.quasis
                .iter()
                .map(|quasi| Cow::Borrowed(quasi.value.raw.as_str())),
        ),
        _ => {}
    }
}
