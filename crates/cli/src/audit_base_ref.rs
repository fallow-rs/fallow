use std::process::ExitCode;

use fallow_api::audit_run::{AuditBaseError, AuditBaseOrigin, audit_base_override};

use crate::base_worktree::git_rev_parse;
use crate::error::emit_input_error;

use super::AuditOptions;

/// Resolve the base ref and an optional human-readable provenance for the scope
/// line through `fallow_api::audit_run::resolve_audit_base`, the one resolver
/// that the typed audit also uses. Precedence: explicit `--changed-since` /
/// `--base` flag, then the `FALLOW_AUDIT_BASE` env override, then
/// auto-detection.
pub fn resolve_base_ref(
    opts: &AuditOptions<'_>,
) -> Result<fallow_engine::repo_refs::ResolvedAuditBase, ExitCode> {
    match fallow_api::audit_run::resolve_audit_base(opts.root, opts.changed_since) {
        Ok(resolved) => Ok(resolved),
        Err(error) => Err(emit_input_error(
            &base_ref_error_message(&error),
            opts.output,
        )),
    }
}

pub(super) fn diff_error(
    opts: &AuditOptions<'_>,
    base_ref: &str,
    err: &fallow_engine::changed_files::ChangedFilesError,
) -> ExitCode {
    let cause = err
        .describe()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    emit_input_error(
        &format!(
            "could not determine changed files for base ref '{base_ref}': {cause}. Verify the ref exists in this git repository"
        ),
        opts.output,
    )
}

/// Whether an audit with no changed file compared HEAD with itself because a
/// shallow clone gave it no base. True when the base was auto-detected (no
/// `--base` and no `FALLOW_AUDIT_BASE`), the repository is a shallow clone,
/// and `base_ref` names the HEAD commit. A CI checkout with `fetch-depth: 1`
/// has this shape: the only commit that the clone has is HEAD, so every
/// detected base is HEAD.
pub(super) fn shallow_clone_base_is_head(opts: &AuditOptions<'_>, base_ref: &str) -> bool {
    if opts.changed_since.is_some() || audit_base_override().is_some() {
        return false;
    }
    if git_rev_parse(opts.root, "--is-shallow-repository").as_deref() != Some("true") {
        return false;
    }
    let base_commit = git_rev_parse(opts.root, &format!("{base_ref}^{{commit}}"));
    base_commit.is_some() && base_commit == git_rev_parse(opts.root, "HEAD")
}

pub fn format_explicit_null_oid_error(value: &str, reason: &str) -> String {
    format!(
        "--base '{value}' is not a valid git ref: {reason}; omit --base to auto-detect \
         the base branch or pass it via FALLOW_AUDIT_BASE"
    )
}

fn base_ref_error_message(error: &AuditBaseError) -> String {
    match error {
        AuditBaseError::InvalidRef {
            origin: AuditBaseOrigin::Environment,
            value,
            reason,
        } => format!("FALLOW_AUDIT_BASE='{value}' is not a valid git ref: {reason}"),
        AuditBaseError::InvalidRef {
            origin: AuditBaseOrigin::ChangedSince,
            value,
            reason,
        } => format!("FALLOW_CHANGED_SINCE='{value}' is not a valid git ref: {reason}"),
        AuditBaseError::InvalidRef {
            origin: AuditBaseOrigin::Detected,
            value,
            reason,
        } => format!("auto-detected base ref '{value}' is not a valid git ref: {reason}"),
        AuditBaseError::InvalidRef {
            origin: AuditBaseOrigin::Explicit,
            value,
            reason,
        } if fallow_engine::validate::is_git_null_oid(value) => {
            format_explicit_null_oid_error(value, reason)
        }
        AuditBaseError::InvalidRef {
            origin: AuditBaseOrigin::Explicit,
            value,
            reason,
        } => format!("--base '{value}' is not a valid git ref: {reason}"),
        AuditBaseError::NotDetected => "could not detect base branch. Use --base <ref> to specify the comparison target (e.g., --base main)".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn explicit_null_oid_error_names_ci_context_and_remedies() {
        let sha1_null = "0".repeat(40);
        let sha256_null = "0".repeat(64);
        for null_oid in [&sha1_null, &sha256_null] {
            let err = fallow_api::audit_run::resolve_audit_base(Path::new("."), Some(null_oid))
                .expect_err("explicit null OID must fail before git diff");
            let message = base_ref_error_message(&err);
            assert!(message.contains("--base"), "{message}");
            assert!(message.contains(null_oid), "{message}");
            assert!(message.contains("github.event.before"), "{message}");
            assert!(message.contains("FALLOW_AUDIT_BASE"), "{message}");
        }
    }
}
