//! Identifier-only sink arguments (issues #5400 and #6310).
//!
//! A log call that writes only record identifiers and metadata, such as
//! `logger.info({ input: { id, type } })`, writes no secret and no personal
//! data.
//! The check is syntactic and fails closed: each expression shape that it does
//! not classify counts as a non-identifier value.

use oxc_ast::ast::{ArrayExpressionElement, Expression, ObjectPropertyKind};

use fallow_types::extract::LOG_SINK_METHODS;

use super::flatten_member_path_with;

/// Whether the last segment of a callee path is a log method name.
pub(super) fn is_log_method_call(callee_path: &str) -> bool {
    let method = callee_path
        .rsplit_once('.')
        .map_or(callee_path, |(_, method)| method);
    LOG_SINK_METHODS.contains(&method)
}

/// Whether every value that `expr` reads is a record identifier field. A
/// literal reads no value. An argument with no read at all is not
/// identifier-only.
pub(super) fn reads_only_identifier_values(
    expr: &Expression<'_>,
    allow_optional: &dyn Fn(&str, &[&str]) -> bool,
) -> bool {
    let mut reads = 0_usize;
    only_identifier_reads(expr, allow_optional, &mut reads) && reads > 0
}

fn only_identifier_reads(
    expr: &Expression<'_>,
    allow_optional: &dyn Fn(&str, &[&str]) -> bool,
    reads: &mut usize,
) -> bool {
    if let Some(inner) = transparent_inner(expr) {
        return only_identifier_reads(inner, allow_optional, reads);
    }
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
        Expression::StaticMemberExpression(_) | Expression::ChainExpression(_) => {
            *reads += 1;
            flatten_member_path_with(expr, allow_optional)
                .is_some_and(|path| is_identifier_path(&path))
        }
        _ => compound_reads_only_identifiers(expr, allow_optional, reads),
    }
}

/// The operand of a wrapper that passes its operand's value through, such as
/// a parenthesis, a type assertion, `await` or a unary operator.
fn transparent_inner<'b, 'a>(expr: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    match expr {
        Expression::ParenthesizedExpression(paren) => Some(&paren.expression),
        Expression::TSAsExpression(ts_as) => Some(&ts_as.expression),
        Expression::TSSatisfiesExpression(ts_sat) => Some(&ts_sat.expression),
        Expression::TSNonNullExpression(ts_non_null) => Some(&ts_non_null.expression),
        Expression::TSTypeAssertion(assertion) => Some(&assertion.expression),
        Expression::AwaitExpression(await_expr) => Some(&await_expr.argument),
        Expression::UnaryExpression(unary) => Some(&unary.argument),
        _ => None,
    }
}

fn compound_reads_only_identifiers(
    expr: &Expression<'_>,
    allow_optional: &dyn Fn(&str, &[&str]) -> bool,
    reads: &mut usize,
) -> bool {
    match expr {
        Expression::BinaryExpression(bin) => {
            only_identifier_reads(&bin.left, allow_optional, reads)
                && only_identifier_reads(&bin.right, allow_optional, reads)
        }
        Expression::LogicalExpression(logical) => {
            only_identifier_reads(&logical.left, allow_optional, reads)
                && only_identifier_reads(&logical.right, allow_optional, reads)
        }
        Expression::ConditionalExpression(cond) => [&cond.test, &cond.consequent, &cond.alternate]
            .into_iter()
            .all(|expr| only_identifier_reads(expr, allow_optional, reads)),
        Expression::TemplateLiteral(tpl) => tpl
            .expressions
            .iter()
            .all(|expr| only_identifier_reads(expr, allow_optional, reads)),
        Expression::ObjectExpression(obj) => obj
            .properties
            .iter()
            .all(|prop| property_reads_only_identifiers(prop, allow_optional, reads)),
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .all(|element| element_reads_only_identifiers(element, allow_optional, reads)),
        _ => false,
    }
}

fn property_reads_only_identifiers(
    prop: &ObjectPropertyKind<'_>,
    allow_optional: &dyn Fn(&str, &[&str]) -> bool,
    reads: &mut usize,
) -> bool {
    match prop {
        ObjectPropertyKind::ObjectProperty(prop) => {
            !prop.key.is_computed() && only_identifier_reads(&prop.value, allow_optional, reads)
        }
        ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => false,
    }
}

fn element_reads_only_identifiers(
    element: &ArrayExpressionElement<'_>,
    allow_optional: &dyn Fn(&str, &[&str]) -> bool,
    reads: &mut usize,
) -> bool {
    match element {
        ArrayExpressionElement::Elision(_) => true,
        ArrayExpressionElement::SpreadElement(_) => false,
        _ => element
            .as_expression()
            .is_some_and(|expr| only_identifier_reads(expr, allow_optional, reads)),
    }
}

/// Name parts that mark a credential or personal data, not a record
/// identifier. A session id or a cookie value can grant access, and a
/// `nationalId` or a `taxId` is personal data, so the log of one stays a
/// candidate. A request header can hold an address (`From`) or a
/// credential, and a health or personal-category field is personal data
/// (`bloodType`, `maritalStatus`).
const SENSITIVE_NAME_PARTS: &[&str] = &[
    "session", "token", "secret", "password", "key", "cookie", "ssn", "passport", "national",
    "tax", "birth", "phone", "header", "blood", "health", "medical", "diagnos", "disease",
    "marital", "gender", "religio", "ethnic", "pregnan",
];

/// Personal-category words that are too short for a substring match, such
/// as `hiv` in `hivStatus`. Each matches only as a whole camel-case or
/// snake-case word, so `archiveStatus` and `traceType` do not match.
const SENSITIVE_NAME_WORDS: &[&str] = &["hiv", "sex", "race"];

/// Whether a read path (`id`, `input.payload.folderId`) names a safe field:
/// its last segment is an identifier or a metadata name, and no segment
/// names a credential or personal data (`req.session.id`, `input.nationalId`).
fn is_identifier_path(path: &str) -> bool {
    let has_sensitive_segment = path.split('.').any(|segment| {
        let lower = segment.to_ascii_lowercase();
        SENSITIVE_NAME_PARTS.iter().any(|part| lower.contains(part))
            || name_words(segment).any(|word| {
                SENSITIVE_NAME_WORDS
                    .iter()
                    .any(|sensitive| word.eq_ignore_ascii_case(sensitive))
            })
    });
    let field = path.rsplit_once('.').map_or(path, |(_, field)| field);
    !has_sensitive_segment && (is_identifier_name(field) || is_metadata_name(field))
}

/// The camel-case and snake-case words of a name: `hivStatus` gives `hiv`
/// and `Status`, `user_id` gives `user` and `id`.
fn name_words(name: &str) -> impl Iterator<Item = &str> {
    name.split('_').flat_map(|part| {
        let mut starts: Vec<usize> = part
            .char_indices()
            .filter(|&(index, c)| index > 0 && c.is_ascii_uppercase())
            .map(|(index, _)| index)
            .collect();
        starts.insert(0, 0);
        starts.push(part.len());
        (0..starts.len() - 1)
            .map(move |index| &part[starts[index]..starts[index + 1]])
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
    })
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
    [camel, snake].into_iter().flatten().any(has_lower_case_end)
}

/// Metadata nouns that name an enum, a version or a count, such as `type`,
/// `status` or `version`. Each also matches as a camel-case suffix
/// (`envelopeType`) or a snake-case suffix (`envelope_type`), in the singular
/// or the plural.
const METADATA_NOUNS: &[&str] = &[
    "type", "kind", "mode", "status", "role", "version", "count", "counter",
];

/// Names of a date range or of a page window. Only the exact name matches:
/// `sendTo` and `replyTo` name an address, not a range end.
const RANGE_NAMES: &[&str] = &[
    "range", "from", "to", "period", "limit", "offset", "page", "perPage", "per_page",
];

/// Prefixes of a boolean flag, such as `isPublic` or `sendEmail`.
const FLAG_PREFIXES: &[&str] = &["is", "has", "send", "notify"];

/// Whether a field name names an enum, a date range, a page window, a
/// version, a count or a boolean flag (issue #6310). A log of such a value
/// writes no secret and no personal data. `event` is not one: a serverless
/// handler names the whole request `event`.
fn is_metadata_name(name: &str) -> bool {
    RANGE_NAMES.contains(&name)
        || METADATA_NOUNS
            .iter()
            .any(|noun| has_noun_suffix(name, noun))
        || is_flag_name(name)
}

/// Whether `name` is `noun` or its plural, or ends in one of them as a
/// camel-case or snake-case word: `type`, `types`, `envelopeType`,
/// `envelope_types`. The plural of a noun that ends in `s` takes `es`
/// (`statuses`), each other plural takes `s`.
fn has_noun_suffix(name: &str, noun: &str) -> bool {
    let plural_ending = if noun.ends_with('s') { "es" } else { "s" };
    let singular = name.strip_suffix(plural_ending).unwrap_or(name);
    if singular == noun {
        return true;
    }
    let camel = singular
        .len()
        .checked_sub(noun.len())
        .filter(|&split| singular.is_char_boundary(split))
        .map(|split| singular.split_at(split))
        .filter(|(stem, word)| {
            let (word, noun) = (word.as_bytes(), noun.as_bytes());
            word[0] == noun[0].to_ascii_uppercase()
                && word[1..] == noun[1..]
                && has_lower_case_end(stem)
        });
    let snake = singular
        .strip_suffix(noun)
        .and_then(|stem| stem.strip_suffix('_'))
        .filter(|stem| has_lower_case_end(stem));
    camel.is_some() || snake.is_some()
}

/// Words that name an address or a recipient anywhere in a flag-shaped
/// name, such as `Bcc` in `notifyBcc`.
const ADDRESS_WORDS: &[&str] = &[
    "Cc",
    "Bcc",
    "Address",
    "Addresses",
    "Recipient",
    "Recipients",
];

/// Direction words that name an address as the first or the last word after
/// a flag prefix (`sendTo`, `sendToEmail`, `sendCopyFrom`). In the middle
/// they belong to a flag: `sendEmailToOwner`.
const DIRECTION_WORDS: &[&str] = &["To", "From"];

/// Whether `name` is a boolean flag name: a flag prefix and then an upper-case
/// letter (`isPublic`, `hasAccess`, `sendEmail`). A name with an address
/// word, such as `sendTo`, `sendToEmail` or `notifyBcc`, is not a flag.
fn is_flag_name(name: &str) -> bool {
    let Some(rest) = FLAG_PREFIXES
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
    else {
        return false;
    };
    if !rest.starts_with(|c: char| c.is_ascii_uppercase()) {
        return false;
    }
    let mut words = name_words(rest).peekable();
    let first = words.peek().copied();
    let mut last = first;
    for word in words {
        if ADDRESS_WORDS.contains(&word) {
            return false;
        }
        last = Some(word);
    }
    ![first, last]
        .into_iter()
        .flatten()
        .any(|word| DIRECTION_WORDS.contains(&word))
}

/// Whether the last character of a name stem is a lower-case letter or a
/// digit, so that the suffix after it starts a new camel-case word.
fn has_lower_case_end(stem: &str) -> bool {
    stem.chars()
        .last()
        .is_some_and(|last| last.is_ascii_lowercase() || last.is_ascii_digit())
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

    #[test]
    fn metadata_paths() {
        for path in [
            "type",
            "types",
            "envelopeType",
            "envelope_type",
            "status",
            "statuses",
            "documentStatus",
            "role",
            "roles",
            "mode",
            "kind",
            "version",
            "input.version",
            "recipientCount",
            "counter",
            "range",
            "from",
            "to",
            "period",
            "limit",
            "offset",
            "page",
            "perPage",
            "isPublic",
            "hasAccess",
            "sendEmail",
            "notifyOwner",
            "sendEmailToOwner",
            "counts",
            "versions",
            "archiveStatus",
            "traceType",
            "racecarMode",
        ] {
            assert!(is_identifier_path(path), "{path} is metadata");
        }
        for path in [
            "event",
            "webhookEvent",
            "sendTo",
            "replyTo",
            "notifyAddress",
            "sendRecipients",
            "island",
            "finding",
            "hash",
            "sender",
            "Type",
            "prototype",
            "subtype",
            "toEmail",
            "fromAddress",
            "pages",
            "req.session.status",
            "input.token.type",
            "user.phoneType",
            "sendToEmail",
            "notifyBcc",
            "notifyCc",
            "sendCopyTo",
            "notifyFrom",
            "sendFromAddress",
            "input.patient.bloodType",
            "input.hivStatus",
            "input.health.status",
            "maritalStatus",
            "genderType",
            "req.headers.from",
            "req.headers.to",
            concat!("count", "es"),
            concat!("status", "s"),
            "typees",
            "documentTyPe",
            "documentTYPE",
            "éType",
            "docuéype",
        ] {
            assert!(!is_identifier_path(path), "{path} is not metadata");
        }
    }
}
