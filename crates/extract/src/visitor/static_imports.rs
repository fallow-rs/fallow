//! Static import specifier collection.

use std::borrow::Cow;
use std::path::Path;

use oxc_ast::ast::BinaryOperator;

use super::*;
use crate::js_text::JsText;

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
/// [`cache_busted_path`].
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
            collect_static_import_specifiers(&logical.left, out);
            collect_static_import_specifiers(&logical.right, out);
        }
        _ => {
            if let Some(path) = cache_busted_path(source)
                && !out.contains(&path)
            {
                out.push(path);
            }
        }
    }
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
    let texts = match source.get_inner_expression() {
        Expression::TemplateLiteral(tpl) if !tpl.expressions.is_empty() => tpl
            .quasis
            .iter()
            .map(|quasi| Cow::Borrowed(quasi.value.raw.as_str()))
            .collect(),
        Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
            let mut texts = Vec::new();
            collect_concat_texts(source, &mut texts);
            texts
        }
        _ => return None,
    };
    let (head, rest) = texts.split_first()?;
    let (path, query) = head.split_at(head.find(['?', '#'])?);
    let is_relative_file = (path.starts_with("./") || path.starts_with("../"))
        && !path.ends_with('/')
        && Path::new(path).extension().is_some();
    // NUL stands for the values between the texts, so that `&raw${n}` does not
    // read as `raw`.
    let later = std::iter::once(query)
        .chain(rest.iter().map(AsRef::as_ref))
        .collect::<Vec<_>>()
        .join("\0");
    let names_a_directory = later.contains('/');
    let search = later.split('#').next().unwrap_or_default();
    let is_asset = search
        .split(['?', '&'])
        .filter_map(|parameter| parameter.split('=').next())
        .any(|name| ASSET_QUERY_PARAMS.contains(&name));
    (is_relative_file && !names_a_directory && !is_asset).then(|| path.to_string())
}

/// The static texts of a `+` chain, left to right. A first operand that is not
/// a string literal gives an empty head. A later template literal gives its
/// texts, because it can hold an asset query.
fn collect_concat_texts<'a>(expr: &Expression<'a>, texts: &mut Vec<Cow<'a, str>>) {
    match expr.get_inner_expression() {
        Expression::BinaryExpression(sum) if sum.operator == BinaryOperator::Addition => {
            collect_concat_texts(&sum.left, texts);
            collect_concat_texts(&sum.right, texts);
        }
        Expression::StringLiteral(literal) => {
            texts.push(Cow::Owned(literal.value.text().into_owned()));
        }
        _ if texts.is_empty() => texts.push(Cow::Borrowed("")),
        Expression::TemplateLiteral(tpl) => texts.extend(
            tpl.quasis
                .iter()
                .map(|quasi| Cow::Borrowed(quasi.value.raw.as_str())),
        ),
        _ => {}
    }
}
