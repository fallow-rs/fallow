//! Typed envelope wrappers for unused `package.json#imports` keys and missing
//! `package.json` `imports`/`exports` targets.

use super::*;
use crate::results::{MissingPackageTarget, UnusedPackageImport};

/// Wire-shape envelope for an [`UnusedPackageImport`] finding under the
/// `unused_package_imports` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedPackageImportFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub import: UnusedPackageImport,
    /// Stable id of this finding: `dc1:unused-package-import:<16 hex digits>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps.
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl UnusedPackageImportFinding {
    /// Wrap an [`UnusedPackageImport`] in its wire-shape envelope.
    #[must_use]
    pub fn with_actions(import: UnusedPackageImport) -> Self {
        Self {
            import,
            finding_id: None,
            actions: Vec::new(),
            introduced: None,
            effective_severity: None,
        }
    }
}

impl_gated_finding!(UnusedPackageImportFinding);

/// Wire-shape envelope for a [`MissingPackageTarget`] finding under the
/// `missing_package_targets` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissingPackageTargetFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub target: MissingPackageTarget,
    /// Stable id of this finding: `dc1:missing-package-target:<16 hex digits>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps.
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl MissingPackageTargetFinding {
    /// Suggest fixing or removing the broken target in `package.json`.
    #[must_use]
    pub fn with_actions(target: MissingPackageTarget) -> Self {
        let field = target.field.clone();
        let specifier = target.specifier.clone();
        let target_path = target.target.clone();
        let actions = vec![manual_framework_fix(
            FixActionType::ResolveImport,
            &format!("Fix or remove '{target_path}' under {field}['{specifier}']"),
            "The target file does not exist on disk and does not map to a source file. Update the path, create the target, or remove the stale entry.",
        )];
        Self {
            target,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl_gated_finding!(MissingPackageTargetFinding);
