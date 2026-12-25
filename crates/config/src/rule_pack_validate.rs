//! Validation checks for loaded rule packs and individual policy rules.

use std::path::Path;

use fallow_types::suppress::is_valid_policy_identifier;
use rustc_hash::FxHashSet;

use crate::config::glob_validation::compile_user_glob;

use super::{
    RulePackDef, RulePackError, RulePackRule, RulePackRuleKind, RulePackSymbol,
    SUPPORTED_PACK_VERSION,
};

pub(super) fn validate_pack(pack: &RulePackDef, path: &Path, errors: &mut Vec<RulePackError>) {
    let err = |message: String| RulePackError {
        path: path.to_path_buf(),
        message,
    };

    if pack.version != SUPPORTED_PACK_VERSION {
        errors.push(err(format!(
            "unsupported rule pack version {}; this fallow build supports version \
             {SUPPORTED_PACK_VERSION}",
            pack.version
        )));
    }
    if pack.name.trim().is_empty() {
        errors.push(err("pack `name` must not be empty".to_owned()));
    } else if !is_valid_policy_identifier(&pack.name) {
        errors.push(err(format!(
            "pack `name` '{}' must use only ASCII letters, digits, '.', '_', and '-'",
            pack.name
        )));
    }
    if pack.rules.is_empty() {
        errors.push(err(
            "pack declares no rules; an empty pack would silently enforce nothing".to_owned(),
        ));
    }

    let mut seen_ids: FxHashSet<&str> = FxHashSet::default();
    for rule in &pack.rules {
        if rule.id.trim().is_empty() {
            errors.push(err("rule `id` must not be empty".to_owned()));
            continue;
        }
        if !is_valid_policy_identifier(&rule.id) {
            errors.push(err(format!(
                "rule `id` '{}' must use only ASCII letters, digits, '.', '_', and '-'",
                rule.id
            )));
            continue;
        }
        if !seen_ids.insert(rule.id.as_str()) {
            errors.push(err(format!(
                "duplicate rule id '{}'; rule ids must be unique within a pack",
                rule.id
            )));
        }
        validate_rule(rule, path, errors);
    }
}

/// Validate one rule's kind-specific fields and patterns.
fn validate_rule(rule: &RulePackRule, path: &Path, errors: &mut Vec<RulePackError>) {
    let err = |message: String| RulePackError {
        path: path.to_path_buf(),
        message: format!("rule '{}': {message}", rule.id),
    };

    match rule.kind {
        RulePackRuleKind::BannedCall => validate_banned_call_rule(rule, &err, errors),
        RulePackRuleKind::BannedImport => validate_banned_import_rule(rule, &err, errors),
        RulePackRuleKind::BannedEffect => validate_banned_effect_rule(rule, &err, errors),
        RulePackRuleKind::BannedExport => validate_banned_export_rule(rule, &err, errors),
        RulePackRuleKind::GdpProofProducer | RulePackRuleKind::ProofProducer => {
            validate_producer_rule(rule, &err, errors);
        }
    }

    if !rule.kind.is_proof_producer() {
        for (field, is_set) in [
            ("allowedFiles", !rule.allowed_files.is_empty()),
            ("proofKinds", !rule.proof_kinds.is_empty()),
            ("uniqueKinds", rule.unique_kinds.is_some()),
            ("strictProvenance", rule.strict_provenance),
            ("noExportedProvers", rule.no_exported_provers.is_some()),
            ("noProofForging", rule.no_proof_forging.is_some()),
            ("proofTypes", !rule.proof_types.is_empty()),
        ] {
            if is_set {
                errors.push(err(format!(
                    "`{field}` applies only to proof-producer and gdp-proof-producer rules"
                )));
            }
        }
    }
    if rule.kind != RulePackRuleKind::ProofProducer && !rule.factories.is_empty() {
        errors.push(err(
            "`factories` applies only to proof-producer rules".to_owned()
        ));
    }

    if rule.kind != RulePackRuleKind::BannedImport {
        if !rule.allow_names.is_empty() {
            errors.push(err(
                "`allowNames` applies only to banned-import rules".to_owned()
            ));
        }
        if !rule.deny_names.is_empty() {
            errors.push(err(
                "`denyNames` applies only to banned-import rules".to_owned()
            ));
        }
        if !rule.match_subpaths {
            errors.push(err(
                "`matchSubpaths` applies only to banned-import rules".to_owned()
            ));
        }
    }

    validate_rule_file_globs(rule, &err, errors);
}

fn validate_producer_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    let kind = rule.kind.as_str();
    if rule.allowed_files.is_empty() {
        errors.push(err(format!(
            "{kind} rules must list at least one `allowedFiles` pattern"
        )));
    }
    if rule.kind == RulePackRuleKind::ProofProducer {
        if rule.factories.is_empty() {
            errors.push(err(
                "proof-producer rules must list at least one `factories` entry".to_owned(),
            ));
        }
        for factory in &rule.factories {
            validate_symbol("factory", factory, err, errors);
        }
    }
    for proof_type in &rule.proof_types {
        validate_symbol("proof type", proof_type, err, errors);
    }
    for (field, values) in [
        ("callees", &rule.callees),
        ("specifiers", &rule.specifiers),
        ("exports", &rule.exports),
    ] {
        if !values.is_empty() {
            errors.push(err(format!("`{field}` does not apply to {kind} rules")));
        }
    }
    if !rule.effects.is_empty() || rule.ignore_type_only {
        errors.push(err(format!(
            "`effects` and `ignoreTypeOnly` do not apply to {kind} rules"
        )));
    }
    for pattern in &rule.allowed_files {
        if pattern.trim().is_empty() {
            errors.push(err("`allowedFiles` patterns must not be empty".to_owned()));
            continue;
        }
        if let Err(error) = compile_user_glob(pattern, "rulePacks rules[].allowedFiles") {
            errors.push(err(format!(
                "invalid `allowedFiles` glob `{pattern}`: {error}"
            )));
        }
    }
}

/// Validate a `factories` or `proofTypes` entry. `label` names the field
/// entry in the messages.
fn validate_symbol(
    label: &str,
    factory: &RulePackSymbol,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    match (&factory.package, &factory.module) {
        (Some(_), Some(_)) | (None, None) => errors.push(err(format!(
            "{label} `{}` must set exactly one of `package` and `module`",
            factory.export
        ))),
        (Some(package), None) if package.trim().is_empty() => {
            errors.push(err(format!("{label} `package` must not be empty")));
        }
        (None, Some(module))
            if module.trim().is_empty()
                || module.starts_with(['/', '\\'])
                || module.as_bytes().get(1) == Some(&b':')
                || module.split(['/', '\\']).any(|segment| segment == "..")
                || module.contains('*') =>
        {
            errors.push(err(format!(
                "{label} `module` `{module}` must be a project-root-relative file path"
            )));
        }
        _ => {}
    }
    if factory
        .export
        .split('.')
        .any(|segment| segment.trim().is_empty())
    {
        errors.push(err(format!(
            "{label} `export` `{}` must be a name or a dot-separated member path",
            factory.export
        )));
    }
}

/// Validate a `banned-call` rule's required and cross-kind fields.
fn validate_banned_call_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.callees.is_empty() {
        errors.push(err(
            "banned-call rules must list at least one `callees` pattern".to_owned(),
        ));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    if rule.ignore_type_only {
        errors.push(err(
            "`ignoreTypeOnly` applies only to banned-import rules".to_owned()
        ));
    }
    for pattern in &rule.callees {
        if let Some(reason) = callee_pattern_error(pattern) {
            errors.push(err(format!("callee pattern `{pattern}` {reason}")));
        }
    }
}

/// Validate a `banned-import` rule's required and cross-kind fields.
fn validate_banned_import_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.specifiers.is_empty() {
        errors.push(err(
            "banned-import rules must list at least one `specifiers` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    if !rule.allow_names.is_empty() && !rule.deny_names.is_empty() {
        errors.push(err(
            "`allowNames` and `denyNames` are mutually exclusive; set at most one".to_owned(),
        ));
    }
    for specifier in &rule.specifiers {
        if specifier.trim().is_empty() {
            errors.push(err("specifier must not be empty".to_owned()));
        } else if let Some(prefix) = specifier.strip_suffix("/*") {
            if !rule.match_subpaths {
                errors.push(err(format!(
                    "specifier `{specifier}` uses trailing `/*` with `matchSubpaths: false`; \
                     remove `/*` for exact-root matching or keep `matchSubpaths: true`"
                )));
            } else if prefix.is_empty() || prefix.contains('*') {
                errors.push(err(format!(
                    "specifier `{specifier}` contains `*`; specifier matching is segment-aware, \
                     not glob. Only a single trailing `/*` deep-import form is allowed"
                )));
            }
        } else if specifier.contains('*') {
            errors.push(err(format!(
                "specifier `{specifier}` contains `*`; specifier matching is \
                 segment-aware, not glob. List the package or path prefix; subpaths are \
                 covered automatically, or use a single trailing `/*` to match subpaths only"
            )));
        }
    }
    for name in &rule.allow_names {
        if name.trim().is_empty() {
            errors.push(err("`allowNames` entries must not be empty".to_owned()));
        } else if name.contains('*') {
            errors.push(err(format!(
                "`allowNames` entry `{name}` contains `*`; entries are exact imported names, \
                 not globs"
            )));
        }
    }
    for name in &rule.deny_names {
        if name.trim().is_empty() {
            errors.push(err("`denyNames` entries must not be empty".to_owned()));
        } else if name.contains('*') {
            errors.push(err(format!(
                "`denyNames` entry `{name}` contains `*`; entries are exact imported names, \
                 not globs"
            )));
        }
    }
}

/// Validate a `banned-effect` rule's required and cross-kind fields.
fn validate_banned_effect_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.effects.is_empty() {
        errors.push(err(
            "banned-effect rules must list at least one `effects` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    if rule.ignore_type_only {
        errors.push(err(
            "`ignoreTypeOnly` applies only to banned-import and banned-export rules".to_owned(),
        ));
    }
}

/// Validate a `banned-export` rule's required and cross-kind fields.
fn validate_banned_export_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.exports.is_empty() {
        errors.push(err(
            "banned-export rules must list at least one `exports` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    for export in &rule.exports {
        if export.trim().is_empty() {
            errors.push(err("export pattern must not be empty".to_owned()));
        } else if let Some(stripped) = export.strip_suffix('*') {
            if stripped.is_empty() || stripped.contains('*') {
                errors.push(err(format!(
                    "export pattern `{export}` may only use a single trailing `*` after a prefix"
                )));
            }
        } else if export.contains('*') {
            errors.push(err(format!(
                "export pattern `{export}` may only use `*` as a single trailing prefix wildcard"
            )));
        }
    }
}

/// Validate a rule's `files` and `exclude` include/exclude globs.
fn validate_rule_file_globs(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    for (field, patterns) in [("files", &rule.files), ("exclude", &rule.exclude)] {
        for pattern in patterns {
            if let Err(e) = compile_user_glob(pattern, "rulePacks rules[].files/exclude") {
                errors.push(err(format!("invalid `{field}` glob `{pattern}`: {e}")));
            }
        }
    }
}

/// Reject callee patterns the segment-aware matcher cannot honor, using the
/// same rules as `boundaries.calls.forbidden` (`validate_call_rules`).
fn callee_pattern_error(pattern: &str) -> Option<String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Some("must not be empty".to_owned());
    }
    if trimmed == "*" {
        return Some(
            "matches nothing: a bare `*` has no callee segments. Name a specific callee such as \
             `console.*` or `child_process.exec`"
                .to_owned(),
        );
    }
    if trimmed.split('.').any(|segment| segment.trim().is_empty()) {
        return Some("contains an empty path segment".to_owned());
    }
    crate::config::wildcard_placement_error(trimmed)
}
