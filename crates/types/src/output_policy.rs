//! Wire-shape envelope and action builders for [`PolicyViolation`] findings.

use serde::{Deserialize, Serialize};

use crate::envelope::AuditIntroduced;
use crate::output::{
    FixAction, FixActionType, IssueAction, SuppressFileAction, SuppressFileKind,
    SuppressLineAction, SuppressLineKind,
};
use crate::results::{PolicyRuleKind, PolicyViolation};

/// Wire-shape envelope for a [`PolicyViolation`] finding. Carries actions for
/// replacing the banned dependency, call, import, export, or effect, or
/// suppressing it with a scoped `policy-violation:<pack>/<rule-id>` token.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PolicyViolationFinding {
    /// The underlying policy violation entry.
    #[serde(flatten)]
    pub violation: PolicyViolation,
    /// Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a
    /// `~<k>` suffix when several findings of one type share an identity.
    /// Line and column are not inputs, so the id survives line shifts,
    /// reformats and reorders. A rename of the file or the symbol gives a
    /// new id. Absent in output from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps.
    pub actions: Vec<IssueAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
}

impl PolicyViolationFinding {
    /// Build the wrapper from a raw [`PolicyViolation`].
    #[must_use]
    pub fn with_actions(violation: PolicyViolation) -> Self {
        Self::with_actions_and_target(violation, None)
    }

    /// Build the wrapper from a raw [`PolicyViolation`] with an optional
    /// structured replacement target for `FixAction.suggested_target`.
    #[must_use]
    pub fn with_actions_and_target(
        violation: PolicyViolation,
        suggested_target: Option<String>,
    ) -> Self {
        let is_banned_dependency = violation.kind == PolicyRuleKind::BannedDependency;
        let is_manifest = is_banned_dependency
            && violation.path.file_name().and_then(|name| name.to_str()) == Some("package.json");
        let what = policy_kind_noun(violation.kind);
        let description = policy_fix_description(&violation, is_manifest, what);
        let note = policy_fix_note(&violation, is_banned_dependency, is_manifest, what);
        let mut actions = vec![IssueAction::Fix(FixAction {
            kind: FixActionType::ResolvePolicyViolation,
            auto_fixable: false,
            description,
            note: Some(note),
            available_in_catalogs: None,
            suggested_target,
        })];
        if !is_manifest {
            push_suppression_actions(&mut actions, &violation, is_banned_dependency);
        }
        Self {
            finding_id: None,
            violation,
            actions,
            introduced: None,
        }
    }
}

const fn policy_kind_noun(kind: PolicyRuleKind) -> &'static str {
    match kind {
        PolicyRuleKind::BannedCall => "call",
        PolicyRuleKind::BannedImport => "import",
        PolicyRuleKind::BannedEffect => "effect",
        PolicyRuleKind::BannedExport => "export",
        PolicyRuleKind::GdpProofProducer | PolicyRuleKind::ProofProducer => "proof producer",
        PolicyRuleKind::BannedDependency => "dependency",
    }
}

fn policy_fix_description(violation: &PolicyViolation, is_manifest: bool, what: &str) -> String {
    if is_manifest {
        return match &violation.message {
            Some(message) => format!(
                "Remove banned dependency `{}` from `package.json`: {message}",
                violation.matched
            ),
            None => format!(
                "Remove banned dependency `{}` from `package.json`",
                violation.matched
            ),
        };
    }
    match &violation.message {
        Some(message) => format!("Replace the `{}` {what}: {message}", violation.matched),
        None => format!("Replace the `{}` {what}", violation.matched),
    }
}

fn policy_fix_note(
    violation: &PolicyViolation,
    is_banned_dependency: bool,
    is_manifest: bool,
    what: &str,
) -> String {
    if is_manifest {
        format!(
            "Configured under `bannedDependencies` (`{}/{}`). `package.json` does not support inline suppression comments. Use `allowWorkspaces`, `exclude`, or `sections` under `bannedDependencies`, or a per-file `overrides` rule setting `policy-violation` to `off`, to exempt this manifest.",
            violation.pack, violation.rule_id,
        )
    } else if is_banned_dependency {
        format!(
            "Configured under `bannedDependencies` (`{}/{}`). The check is syntactic and matches static imports, re-exports, `require()`, literal `import()`, `require.resolve()`, and `import.meta.resolve()`.",
            violation.pack, violation.rule_id,
        )
    } else if violation.kind == PolicyRuleKind::GdpProofProducer {
        "This check resolves the gdp-ts factory through static imports and unambiguous re-exports. Move proof creation to an allowed module. It does not verify authorization logic or follow arbitrary wrappers.".to_owned()
    } else if violation.kind == PolicyRuleKind::ProofProducer {
        "This check resolves the configured proof factories through static imports and unambiguous re-exports. Create each proof kind once, in an allowed module. It does not verify authorization logic or follow arbitrary wrappers.".to_owned()
    } else {
        format!(
            "Rule `{}/{}` from the configured rule packs bans this {what}. The check is syntactic: it does not follow aliased or re-bound callees, and import matching uses the raw specifier",
            violation.pack, violation.rule_id,
        )
    }
}

fn push_suppression_actions(
    actions: &mut Vec<IssueAction>,
    violation: &PolicyViolation,
    is_banned_dependency: bool,
) {
    let suppress_token = format!("policy-violation:{}/{}", violation.pack, violation.rule_id);
    let (line_desc, file_desc) = if is_banned_dependency {
        (
            "Suppress this banned-dependency rule with an inline comment above the line",
            "Suppress this banned-dependency rule with a file-level comment at the top of the file",
        )
    } else {
        (
            "Suppress this rule-pack rule with an inline comment above the line",
            "Suppress this rule-pack rule with a file-level comment at the top of the file",
        )
    };
    actions.push(IssueAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: line_desc.to_string(),
        comment: format!("// fallow-ignore-next-line {suppress_token}"),
        scope: None,
    }));
    actions.push(IssueAction::SuppressFile(SuppressFileAction {
        kind: SuppressFileKind::SuppressFile,
        auto_fixable: false,
        description: file_desc.to_string(),
        comment: format!("// fallow-ignore-file {suppress_token}"),
    }));
}
