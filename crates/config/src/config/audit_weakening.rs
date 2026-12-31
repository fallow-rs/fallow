//! The weakening kinds of `fallow audit` and the `audit.failOnWeakening` key.

use serde::{Deserialize, Serialize};

/// The kind of guardrail that a change weakened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum WeakeningKind {
    /// A test was removed or skipped.
    TestWeakened,
    /// A coverage or quality threshold was lowered.
    ThresholdLowered,
    /// A suppression was added.
    SuppressionAdded,
    /// A security check or step was removed from CI, or a security sink in a
    /// source file was replaced by another sink of the same class or moved out
    /// of the static sink view.
    SecurityCheckRemoved,
    /// A file that a proof producer rule names in `allowedFiles` changed.
    /// Such a file holds a trusted proof or brand factory, so each edit
    /// needs a review.
    TrustedFileEdited,
    /// A change of the config relaxed a gate setting: it removed a kind from
    /// `audit.failOnWeakening`, moved `audit.gate` from `all` to `new-only`,
    /// turned off `audit.failOnFindings` or `audit.failOnBaselineGrowth`,
    /// pointed a `baselines` key at another file, or removed the `sealed` flag
    /// of a config source.
    PolicyRelaxed,
    /// A Prisma or Drizzle model lost a unique constraint, while the model
    /// still has the fields of that constraint.
    UniqueConstraintRemoved,
}

impl WeakeningKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 7] = [
        Self::TestWeakened,
        Self::ThresholdLowered,
        Self::SuppressionAdded,
        Self::SecurityCheckRemoved,
        Self::TrustedFileEdited,
        Self::PolicyRelaxed,
        Self::UniqueConstraintRemoved,
    ];

    /// The kinds that `fallow setup agent install` arms in a new setup.
    ///
    /// `test-weakened` is not in the list: a refactor often moves or merges
    /// tests, and the signal cannot tell that from a lost test.
    /// `trusted-file-edited` asks for a review of each edit, which a commit
    /// gate cannot give. An agent gate reports both kinds without a failure.
    pub const AGENT_SETUP: [Self; 5] = [
        Self::ThresholdLowered,
        Self::SuppressionAdded,
        Self::SecurityCheckRemoved,
        Self::PolicyRelaxed,
        Self::UniqueConstraintRemoved,
    ];

    /// The kebab-case name of the kind, as the config and the output spell it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TestWeakened => "test-weakened",
            Self::ThresholdLowered => "threshold-lowered",
            Self::SuppressionAdded => "suppression-added",
            Self::SecurityCheckRemoved => "security-check-removed",
            Self::TrustedFileEdited => "trusted-file-edited",
            Self::PolicyRelaxed => "policy-relaxed",
            Self::UniqueConstraintRemoved => "unique-constraint-removed",
        }
    }
}

/// Value of `audit.failOnWeakening`: `true` gates every weakening kind,
/// `false` gates none, and a list gates the listed kinds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum FailOnWeakening {
    /// `true` for every kind, `false` for none.
    All(bool),
    /// The kinds that fail the run.
    Kinds(Vec<WeakeningKind>),
}

impl FailOnWeakening {
    /// The kinds that this value arms, sorted and without duplicates. Empty
    /// when the value arms no kind.
    #[must_use]
    pub fn kinds(&self) -> Vec<WeakeningKind> {
        match self {
            Self::All(true) => WeakeningKind::ALL.to_vec(),
            Self::All(false) => Vec::new(),
            Self::Kinds(kinds) => {
                let mut kinds = kinds.clone();
                kinds.sort_unstable();
                kinds.dedup();
                kinds
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> FailOnWeakening {
        serde_json::from_str(json).expect("valid value")
    }

    #[test]
    fn values_arm_the_expected_kinds() {
        assert_eq!(parse("true").kinds(), WeakeningKind::ALL.to_vec());
        assert!(parse("false").kinds().is_empty());
        assert!(parse("[]").kinds().is_empty());
        assert_eq!(
            parse(r#"["suppression-added", "test-weakened", "test-weakened"]"#).kinds(),
            vec![WeakeningKind::TestWeakened, WeakeningKind::SuppressionAdded]
        );
    }

    #[test]
    fn an_unknown_kind_is_rejected() {
        assert!(serde_json::from_str::<FailOnWeakening>(r#"["tests-removed"]"#).is_err());
    }
}
