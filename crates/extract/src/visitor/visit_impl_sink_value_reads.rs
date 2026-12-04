//! Identifier-only sink arguments (issue #5400).
//!
//! A log call that writes only record identifiers, such as
//! `logger.info({ input: { id } })`, writes no secret and no personal data.
//! The check is syntactic and fails closed: each expression shape that it does
//! not classify counts as a non-identifier value.

use oxc_ast::ast::{ArrayExpressionElement, Expression, ObjectPropertyKind};

use super::flatten_member_path;

/// Whether every value that `expr` reads is a record identifier field. A
/// literal reads no value. An argument with no read at all is not
/// identifier-only.
pub(super) fn reads_only_identifier_values(expr: &Expression<'_>) -> bool {
    let mut reads = 0_usize;
    only_identifier_reads(expr, &mut reads) && reads > 0
}

fn only_identifier_reads(expr: &Expression<'_>, reads: &mut usize) -> bool {
    match expr {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_) => true,
        Expression::Identifier(ident) => {
            *reads += 1;
            is_identifier_path(&ident.name)
        }
        Expression::StaticMemberExpression(_) => {
            *reads += 1;
            flatten_member_path(expr).is_some_and(|path| is_identifier_path(&path))
        }
        Expression::ParenthesizedExpression(paren) => {
            only_identifier_reads(&paren.expression, reads)
        }
        Expression::TSAsExpression(ts_as) => only_identifier_reads(&ts_as.expression, reads),
        Expression::TSSatisfiesExpression(ts_sat) => {
            only_identifier_reads(&ts_sat.expression, reads)
        }
        Expression::TSNonNullExpression(ts_non_null) => {
            only_identifier_reads(&ts_non_null.expression, reads)
        }
        Expression::TSTypeAssertion(assertion) => {
            only_identifier_reads(&assertion.expression, reads)
        }
        Expression::AwaitExpression(await_expr) => {
            only_identifier_reads(&await_expr.argument, reads)
        }
        Expression::UnaryExpression(unary) => only_identifier_reads(&unary.argument, reads),
        Expression::BinaryExpression(bin) => {
            only_identifier_reads(&bin.left, reads) && only_identifier_reads(&bin.right, reads)
        }
        Expression::LogicalExpression(logical) => {
            only_identifier_reads(&logical.left, reads)
                && only_identifier_reads(&logical.right, reads)
        }
        Expression::ConditionalExpression(cond) => {
            only_identifier_reads(&cond.test, reads)
                && only_identifier_reads(&cond.consequent, reads)
                && only_identifier_reads(&cond.alternate, reads)
        }
        Expression::TemplateLiteral(tpl) => tpl
            .expressions
            .iter()
            .all(|expr| only_identifier_reads(expr, reads)),
        Expression::ObjectExpression(obj) => obj.properties.iter().all(|prop| match prop {
            ObjectPropertyKind::ObjectProperty(prop) => {
                !prop.computed && only_identifier_reads(&prop.value, reads)
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        }),
        Expression::ArrayExpression(array) => array.elements.iter().all(|element| match element {
            ArrayExpressionElement::Elision(_) => true,
            ArrayExpressionElement::SpreadElement(_) => false,
            _ => element
                .as_expression()
                .is_some_and(|expr| only_identifier_reads(expr, reads)),
        }),
        _ => false,
    }
}

/// Name parts that mark a credential or personal data, not a record
/// identifier. A session id or a cookie value can grant access, and a
/// `nationalId` or a `taxId` is personal data, so the log of one stays a
/// candidate.
const SENSITIVE_NAME_PARTS: &[&str] = &[
    "session", "token", "secret", "password", "key", "cookie", "ssn", "passport", "national",
    "tax", "birth", "phone",
];

/// Whether a read path (`id`, `input.payload.folderId`) names an identifier
/// field: its last segment has an identifier shape, and no segment names a
/// credential or personal data (`req.session.id`, `input.nationalId`).
fn is_identifier_path(path: &str) -> bool {
    let has_sensitive_segment = path.split('.').any(|segment| {
        let lower = segment.to_ascii_lowercase();
        SENSITIVE_NAME_PARTS.iter().any(|part| lower.contains(part))
    });
    let field = path.rsplit_once('.').map_or(path, |(_, field)| field);
    !has_sensitive_segment && is_identifier_name(field)
}

/// Whether a field name has the shape of a record identifier: `id`, `_id`,
/// `uuid`, a camel-case `Id` or `Uuid` suffix (`userId`, `templateIds`), or a
/// snake-case `_id` or `_uuid` suffix (`user_id`). An upper-case `_ID` suffix
/// is not one: that is the shape of an environment variable name.
fn is_identifier_name(name: &str) -> bool {
    if matches!(name, "id" | "ids" | "_id" | "uuid" | "uuids") {
        return true;
    }
    let camel = ["Ids", "IDs", "Id", "ID", "Uuids", "Uuid", "UUID"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix));
    let snake = ["_ids", "_id", "_uuids", "_uuid"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix));
    [camel, snake].into_iter().flatten().any(|stem| {
        stem.chars()
            .last()
            .is_some_and(|last| last.is_ascii_lowercase() || last.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_paths() {
        for path in [
            "id",
            "ids",
            "_id",
            "uuid",
            "userId",
            "templateIds",
            "ownerUserID",
            "user_id",
            "document_ids",
            "recipientUuid",
            "v2Id",
            "input.id",
            "input.payload.folderId",
        ] {
            assert!(is_identifier_path(path), "{path} is an identifier");
        }
        for path in [
            "email",
            "name",
            "paid",
            "valid",
            "android",
            "Id",
            "CLIENT_ID",
            "sessionId",
            "session_id",
            "tokenId",
            "apiKeyId",
            "input",
            "req.session.id",
            "input.token.id",
            "req.cookies.id",
            "nationalId",
            "taxId",
            "passportId",
            "phoneId",
            "user.birthId",
            "input.id.email",
        ] {
            assert!(!is_identifier_path(path), "{path} is not an identifier");
        }
    }
}
