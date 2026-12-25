//! Wire-shape envelope and action builders for [`PolicyViolation`] findings.

use serde::{Deserialize, Serialize};

use crate::envelope::AuditIntroduced;
use crate::output::{
    FindingAction, FixAction, FixActionType, SuppressFileAction, SuppressFileKind,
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
    pub actions: Vec<FindingAction>,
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
        let proof_shape = ProofFindingShape::of(&violation);
        let description = proof_shape
            .fix_description(&violation)
            .unwrap_or_else(|| policy_fix_description(&violation, is_manifest, what));
        let note = proof_shape.fix_note().map_or_else(
            || policy_fix_note(&violation, is_banned_dependency, is_manifest, what),
            str::to_owned,
        );
        let mut actions = vec![FindingAction::Fix(FixAction {
            kind: FixActionType::ResolvePolicyViolation,
            auto_fixable: false,
            description,
            note: Some(note),
            available_in_catalogs: None,
            suggested_target,
        })];
        if !is_manifest && proof_shape != ProofFindingShape::Tsconfig {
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

/// The proof producer findings whose fix differs from moving a factory call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProofFindingShape {
    /// An export or re-export of a prover (`noExportedProvers`).
    ProverExport,
    /// A type assertion, an ambient declaration or a module augmentation
    /// that forges a proof type (`noProofForging`).
    Forging,
    /// A `tsconfig.json` option that breaks proof type soundness. A JSON
    /// config cannot hold a suppression comment.
    Tsconfig,
    /// Any other finding.
    Other,
}

impl ProofFindingShape {
    fn of(violation: &PolicyViolation) -> Self {
        if !matches!(
            violation.kind,
            PolicyRuleKind::GdpProofProducer | PolicyRuleKind::ProofProducer
        ) {
            return Self::Other;
        }
        let matched = violation.matched.as_str();
        if matched.starts_with("exported prover ") || matched.starts_with("re-exported prover ") {
            Self::ProverExport
        } else if matched.starts_with("forged proof ") {
            Self::Forging
        } else if matched.starts_with("compilerOptions.")
            && violation
                .path
                .extension()
                .is_some_and(|extension| extension == "json")
        {
            Self::Tsconfig
        } else {
            Self::Other
        }
    }

    fn fix_description(self, violation: &PolicyViolation) -> Option<String> {
        let action = match self {
            Self::ProverExport => "Remove this export of a prover",
            Self::Forging => {
                "Remove the forged proof type and get the proof from its check function"
            }
            Self::Tsconfig => "Turn on the compiler option",
            Self::Other => return None,
        };
        Some(match &violation.message {
            Some(message) => format!("{action}: {message}"),
            None => action.to_owned(),
        })
    }

    const fn fix_note(self) -> Option<&'static str> {
        match self {
            Self::ProverExport => Some(
                "The check follows static exports and unambiguous re-exports to a top-level `const` that keeps a factory call result. Keep the prover private to its module.",
            ),
            Self::Forging => Some(
                "The check resolves the type through static imports, re-exports, module-scope type aliases and import types. It reports a type assertion, a definite assignment, an ambient declaration and a module augmentation that make a proof type outside the allowed files. It does not follow `typeof` queries, `satisfies`, `any` or object spread.",
            ),
            Self::Tsconfig => Some(
                "A `tsconfig.json` file does not support fallow suppression comments. To exempt this config, add the files that it governs to the rule `exclude` globs, or set `policy-violation` to `off` for the config path in `overrides`.",
            ),
            Self::Other => None,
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
        PolicyRuleKind::Custom => "custom rule",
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
    if violation.kind == PolicyRuleKind::Custom {
        return match &violation.message {
            Some(message) => format!(
                "Resolve custom rule `{}/{}`: {message}",
                violation.pack, violation.rule_id
            ),
            None => format!(
                "Resolve custom rule `{}/{}`",
                violation.pack, violation.rule_id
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
    } else if violation.kind == PolicyRuleKind::Custom {
        format!(
            "Custom rule `{}/{}` from the code config reported this finding.",
            violation.pack, violation.rule_id,
        )
    } else {
        format!(
            "Rule `{}/{}` from the configured rule packs bans this {what}. The check is syntactic: it does not follow aliased or re-bound callees, and import matching uses the raw specifier",
            violation.pack, violation.rule_id,
        )
    }
}

fn push_suppression_actions(
    actions: &mut Vec<FindingAction>,
    violation: &PolicyViolation,
    is_banned_dependency: bool,
) {
    let suppress_token = format!("policy-violation:{}/{}", violation.pack, violation.rule_id);
    let (line_desc, file_desc) = if is_banned_dependency {
        (
            "Suppress this banned-dependency rule with an inline comment above the line",
            "Suppress this banned-dependency rule with a file-level comment at the top of the file",
        )
    } else if violation.kind == PolicyRuleKind::Custom {
        (
            "Suppress this custom rule with an inline comment above the line",
            "Suppress this custom rule with a file-level comment at the top of the file",
        )
    } else {
        (
            "Suppress this rule-pack rule with an inline comment above the line",
            "Suppress this rule-pack rule with a file-level comment at the top of the file",
        )
    };
    actions.push(FindingAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: line_desc.to_string(),
        comment: format!("// fallow-ignore-next-line {suppress_token}"),
        scope: None,
    }));
    actions.push(FindingAction::SuppressFile(SuppressFileAction {
        kind: SuppressFileKind::SuppressFile,
        auto_fixable: false,
        description: file_desc.to_string(),
        comment: format!("// fallow-ignore-file {suppress_token}"),
    }));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::results::PolicyViolationSeverity;

    fn proof_violation(path: &str, matched: &str) -> PolicyViolation {
        PolicyViolation {
            path: PathBuf::from(path),
            line: 1,
            col: 0,
            pack: "proofs".to_owned(),
            rule_id: "trusted".to_owned(),
            kind: PolicyRuleKind::GdpProofProducer,
            matched: matched.to_owned(),
            severity: PolicyViolationSeverity::Warn,
            message: Some("message".to_owned()),
        }
    }

    fn fix_description(finding: &PolicyViolationFinding) -> &str {
        match &finding.actions[0] {
            FindingAction::Fix(fix) => &fix.description,
            other => panic!("first action is not a fix: {other:?}"),
        }
    }

    #[test]
    fn tsconfig_finding_offers_no_suppression_comment() {
        let finding = PolicyViolationFinding::with_actions(proof_violation(
            "tsconfig.json",
            "compilerOptions.strictNullChecks off",
        ));
        assert_eq!(finding.actions.len(), 1);
        assert_eq!(
            fix_description(&finding),
            "Turn on the compiler option: message"
        );
    }

    #[test]
    fn prover_export_finding_names_the_export_and_keeps_suppressions() {
        let finding = PolicyViolationFinding::with_actions(proof_violation(
            "src/proofs/admin.ts",
            "exported prover Admin",
        ));
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(
            fix_description(&finding),
            "Remove this export of a prover: message"
        );
    }

    fn fix_note(finding: &PolicyViolationFinding) -> &str {
        match &finding.actions[0] {
            FindingAction::Fix(fix) => fix.note.as_deref().unwrap_or_default(),
            other => panic!("first action is not a fix: {other:?}"),
        }
    }

    #[test]
    fn forged_proof_finding_names_the_assertion_and_not_a_factory() {
        let finding = PolicyViolationFinding::with_actions(proof_violation(
            "src/index.ts",
            "forged proof Brand (as)",
        ));
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(
            fix_description(&finding),
            "Remove the forged proof type and get the proof from its check function: message"
        );
        assert!(
            !fix_note(&finding).contains("factory"),
            "{}",
            fix_note(&finding)
        );
    }

    #[test]
    fn producer_call_finding_keeps_the_generic_fix() {
        let finding = PolicyViolationFinding::with_actions(proof_violation(
            "src/index.ts",
            "@gdp-ts/core.defineProof(\"X\")",
        ));
        assert_eq!(finding.actions.len(), 3);
        assert!(fix_description(&finding).starts_with("Replace the `@gdp-ts/core"));
    }

    #[test]
    fn custom_rule_finding_uses_custom_fix_text_and_scoped_suppression() {
        let finding = PolicyViolationFinding::with_actions(PolicyViolation {
            path: PathBuf::from("src/app.ts"),
            line: 4,
            col: 0,
            pack: "team".to_owned(),
            rule_id: "no-deep-import".to_owned(),
            kind: PolicyRuleKind::Custom,
            matched: "@acme/internal/secret".to_owned(),
            severity: PolicyViolationSeverity::Error,
            message: Some("Import from @acme/public instead.".to_owned()),
        });
        assert_eq!(finding.actions.len(), 3);
        assert_eq!(
            fix_description(&finding),
            "Resolve custom rule `team/no-deep-import`: Import from @acme/public instead."
        );
        assert!(fix_note(&finding).contains("Custom rule `team/no-deep-import`"));
    }
}
