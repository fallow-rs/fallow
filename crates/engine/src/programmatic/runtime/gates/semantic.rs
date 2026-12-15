//! Preserve the semantic evidence when a best-effort analysis degrades.
use fallow_config::TypeAwareRequire;
use fallow_output::ProgrammaticError;
use fallow_types::envelope::TypeAwareMeta;
use std::path::Path;

/// Warning text for a run that fell back to syntactic findings.
pub fn degraded_message(root: &Path, error: &str, refinable_lowered: bool) -> String {
    let lowered = if refinable_lowered {
        "; unused exports, types, class members and private type leaks are reported as warn"
    } else {
        ""
    };
    format!(
        "type-aware refinement unavailable for {}: {error}; showing conservative syntactic findings{lowered}",
        root.display()
    )
}

/// Metadata for a degraded pass, so `_meta.type_aware.warnings` and
/// `warning_count` carry the reason for machine consumers.
pub fn degraded_meta(message: String, require: TypeAwareRequire) -> TypeAwareMeta {
    TypeAwareMeta {
        required_completeness: Some(require.into()),
        executed: false,
        warning_count: 1,
        warnings: vec![message],
        ..TypeAwareMeta::default()
    }
}

/// A missing companion can disprove findings that a syntactic run kept.
pub const SIDECAR_NOT_FOUND: &str = "FALLOW_TYPE_AWARE_SIDECAR_NOT_FOUND";

pub(crate) fn degrade(
    error: ProgrammaticError,
    root: &Path,
    require: TypeAwareRequire,
    lower: bool,
) -> Result<TypeAwareMeta, ProgrammaticError> {
    if require == TypeAwareRequire::Complete
        || !matches!(
            error.code.as_deref(),
            Some("FALLOW_TYPE_AWARE_FAILED" | SIDECAR_NOT_FOUND)
        )
    {
        return Err(error);
    }
    Ok(degraded_meta(
        degraded_message(root, &error.message, lower),
        require,
    ))
}
