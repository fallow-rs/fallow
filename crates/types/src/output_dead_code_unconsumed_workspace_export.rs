//! Typed envelope wrapper for unconsumed workspace export findings.

use super::*;
use crate::results::UnconsumedWorkspaceExport;

/// Wire-shape envelope for an [`UnconsumedWorkspaceExport`] finding under the
/// `unconsumed_workspace_exports` key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnconsumedWorkspaceExportFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub export: UnconsumedWorkspaceExport,
    /// Stable id of this finding: `dc1:unconsumed-workspace-export:<16 hex digits>`.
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

impl UnconsumedWorkspaceExportFinding {
    /// Suggest removing the unused subpath export or marking the workspace as public.
    #[must_use]
    pub fn with_actions(export: UnconsumedWorkspaceExport) -> Self {
        let package_name = export.package_name.clone();
        let subpath = export.subpath.clone();
        let actions = vec![
            manual_framework_fix(
                FixActionType::RemoveExport,
                &format!("Remove '{subpath}' from exports in {package_name}"),
                "No other workspace imports this subpath. Remove the unused entry from package.json#exports, or add the package to publicPackages if external consumers use it.",
            ),
            FindingAction::AddToConfig(AddToConfigAction {
                kind: AddToConfigKind::AddToConfig,
                auto_fixable: false,
                description: format!("Add \"{package_name}\" to publicPackages in fallow config"),
                config_key: "publicPackages".to_string(),
                value: AddToConfigValue::Scalar(package_name),
                value_schema: Some(
                    "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/publicPackages/items"
                        .to_string(),
                ),
            }),
        ];
        Self {
            export,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl_gated_finding!(UnconsumedWorkspaceExportFinding);
