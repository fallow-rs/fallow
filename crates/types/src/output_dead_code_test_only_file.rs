//! Typed envelope wrapper for test-only file findings.

use super::*;
use crate::results::TestOnlyFile;

/// Wire-shape envelope for a [`TestOnlyFile`] finding under the
/// `test_only_files` key.
///
/// Fix actions are manual. Removing the file breaks the test-side files that
/// import it, so `fallow fix` never deletes it automatically.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TestOnlyFileFinding {
    /// The underlying dead-code entry.
    #[serde(flatten)]
    pub file: TestOnlyFile,
    /// Stable id of this finding: `dc1:test-only-file:<16 hex digits>`.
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

impl TestOnlyFileFinding {
    /// Suggest manual fixes and a file-level suppression.
    #[must_use]
    pub fn with_actions(file: TestOnlyFile) -> Self {
        let actions = vec![
            manual_framework_fix(
                FixActionType::DeleteFile,
                "Remove the file and the tests that import it, or move it into a test directory",
                "Production code does not reach this file. If it is dead code kept alive by tests, remove it together with those tests. If it is a test helper, move it into a test directory or add it to production.ignore.",
            ),
            FindingAction::SuppressFile(SuppressFileAction {
                kind: SuppressFileKind::SuppressFile,
                auto_fixable: false,
                description: "Add // fallow-ignore-file test-only-file at the top of the file"
                    .to_string(),
                comment: "// fallow-ignore-file test-only-file".to_string(),
            }),
        ];
        Self {
            file,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl_gated_finding!(TestOnlyFileFinding);
