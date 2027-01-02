//! Audit diff-risk output contracts.
//!
//! A diff-risk finding is a fact about the change itself: the diff weakened a
//! test, added a suppression, added a test-only branch, edited one copy of a
//! clone group, added a dependency, or added a migration that drops a mapped
//! column. `fallow audit` computes these from the
//! base and head text of the changed files, so every finding is introduced by
//! the change. The actions offer only suppression, never a fix.

use serde::{Deserialize, Serialize};

/// The rule that owns a diff-risk finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DiffRiskRule {
    /// The diff weakened tests. The `kind` field tells how.
    WeakenedTest,
    /// The diff added a lint, type-check, coverage or Fallow suppression.
    AddedSuppression,
    /// The diff added a test-environment branch to a non-test source file.
    TestOnlyBranch,
    /// The diff edited one copy of a base clone group, and no sibling changed.
    DivergedCloneSibling,
    /// The diff added a dependency to a `package.json`.
    AddedDependency,
    /// The diff added a SQL migration that drops or renames a column or a
    /// table that the ORM schema of the merge base maps.
    DroppedMappedColumn,
}

impl DiffRiskRule {
    /// Every rule, in output order.
    pub const ALL: [Self; 6] = [
        Self::WeakenedTest,
        Self::AddedSuppression,
        Self::TestOnlyBranch,
        Self::DivergedCloneSibling,
        Self::AddedDependency,
        Self::DroppedMappedColumn,
    ];

    /// The stable rule code. It is also the `rules` config key and the
    /// suppression token.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::WeakenedTest => "weakened-test",
            Self::AddedSuppression => "added-suppression",
            Self::TestOnlyBranch => "test-only-branch",
            Self::DivergedCloneSibling => "diverged-clone-sibling",
            Self::AddedDependency => "added-dependency",
            Self::DroppedMappedColumn => "dropped-mapped-column",
        }
    }

    /// The SARIF rule id, `fallow/<code>`.
    #[must_use]
    pub fn sarif_rule_id(self) -> String {
        format!("fallow/{}", self.code())
    }

    /// A short description for SARIF rule metadata and human output.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::WeakenedTest => "The change weakens tests or a coverage threshold",
            Self::AddedSuppression => "The change adds a suppression comment",
            Self::TestOnlyBranch => "The change adds a test-environment branch to source code",
            Self::DivergedCloneSibling => {
                "The change edits one copy of duplicated code but not its siblings"
            }
            Self::AddedDependency => "The change adds a dependency",
            Self::DroppedMappedColumn => {
                "The change drops or renames a column or a table that the base schema still maps"
            }
        }
    }
}

/// How a `weakened-test` finding weakened the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum WeakenedTestKind {
    /// A new skip or focus marker (`it.skip`, `xit`, `it.only`).
    SkipOnly,
    /// Fewer test cases across the changed test files.
    RemovedTests,
    /// Fewer assertions in a test file, with no test case removed.
    AssertionDrop,
    /// A coverage threshold that the change made less strict.
    CoverageThreshold,
    /// A rule severity in a Fallow config that the change made less strict.
    RuleSeverity,
    /// A new or broader entry in a Fallow config key that removes files or
    /// findings from the analysis, or makes code count as used, such as
    /// `ignorePatterns`, `entry` or `ignoreDependencies`. A removed `!`
    /// exception also has this kind. The evidence names the key.
    IgnorePattern,
}

impl WeakenedTestKind {
    /// The stable wire value, the same as the serialized form.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::SkipOnly => "skip-only",
            Self::RemovedTests => "removed-tests",
            Self::AssertionDrop => "assertion-drop",
            Self::CoverageThreshold => "coverage-threshold",
            Self::RuleSeverity => "rule-severity",
            Self::IgnorePattern => "ignore-pattern",
        }
    }
}

/// The severity of a diff-risk finding, from its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DiffRiskSeverity {
    /// The rule is `error`: the finding fails the audit verdict.
    Error,
    /// The rule is `warn`: the finding gives a `warn` verdict.
    Warn,
}

impl DiffRiskSeverity {
    /// The stable wire value, the same as the serialized form.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
        }
    }
}

/// A location that relates to a diff-risk finding, such as an unchanged clone
/// sibling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffRiskLocation {
    /// Root-relative path, with forward slashes.
    pub path: String,
    /// 1-based line.
    pub line: u32,
}

/// The type of a diff-risk action. Every type is a suppression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DiffRiskActionType {
    /// Put the `comment` on the line above the finding.
    SuppressLine,
    /// Put the `comment` at the top of the file.
    SuppressFile,
    /// The file cannot hold a comment, or a comment has a side effect. For `added-dependency`, approve the
    /// package in `audit.approvedDependencies`; for other rules, set the rule
    /// to `off` for this path in an `overrides` entry of the Fallow config.
    SuppressInConfig,
}

/// One action on a diff-risk finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffRiskAction {
    /// Action discriminator.
    #[serde(rename = "type")]
    pub kind: DiffRiskActionType,
    /// Always `false`: Fallow does not apply a suppression for you.
    pub auto_fixable: bool,
    /// Human-readable description of the action.
    pub description: String,
    /// The suppression comment to insert. Absent on `suppress-in-config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// One diff-risk finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffRiskFinding {
    /// The rule that owns the finding.
    pub rule: DiffRiskRule,
    /// How the tests were weakened. Present only on `weakened-test`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<WeakenedTestKind>,
    /// Root-relative path of the changed file, with forward slashes. A
    /// finding on a Fallow config file in a parent directory of the root has
    /// a path that starts with `../`.
    pub path: String,
    /// 1-based head line. Absent when the finding is about the whole file,
    /// for example removed tests or a deleted file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// One-sentence statement of the fact.
    pub message: String,
    /// The token, the count change, or the value change that supports the
    /// finding.
    pub evidence: String,
    /// The severity from the rule config.
    pub severity: DiffRiskSeverity,
    /// Always `true`: the change introduced the finding.
    pub introduced: bool,
    /// Related locations, such as the unchanged siblings of a clone group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<DiffRiskLocation>,
    /// Suppression actions.
    pub actions: Vec<DiffRiskAction>,
    /// The parsed `fallow-ignore` comment. Present only on an
    /// `added-suppression` finding whose evidence is `fallow-ignore` and
    /// whose comment Fallow can parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppression: Option<DiffRiskSuppression>,
}

/// The parsed content of an added `fallow-ignore` comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffRiskSuppression {
    /// The suppressed kinds in kebab-case, in source order. Empty for a
    /// blanket comment that suppresses every kind.
    pub kinds: Vec<String>,
    /// The human-authored reason after `--`, or `null` when absent.
    pub reason: Option<String>,
    /// `true` when the comment names a security rule or group and has no reason. An advisory signal
    /// only: it does not change the severity of the finding.
    pub security_without_reason: bool,
}

/// Trusted source that supplied a scoped config-change approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalSource {
    /// Passed directly via `--approve-config-change` on the command line.
    Cli,
    /// Asserted by the GitHub Action from an `APPROVED` pull request review by a collaborator with write or admin permission.
    PrReview,
    /// Supplied by the GitHub Action `approve-config-changes` input.
    ActionInput,
}

impl ApprovalSource {
    /// The stable wire value, the same as the serialized form.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::PrReview => "pr-review",
            Self::ActionInput => "action-input",
        }
    }
}

/// A config-locked guardrail weakening that a trusted scoped approval matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovedRuleChange {
    /// Root-relative config path, with forward slashes.
    pub path: String,
    /// 1-based head line, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The kind of config weakening that was approved.
    pub kind: WeakenedTestKind,
    /// Exact evidence string of the matched weakening (for example `css-token-drift: warn -> off`).
    pub evidence: String,
    /// Human-authored reason for approving the change.
    pub reason: String,
    /// Trusted source that supplied the approval.
    pub source: ApprovalSource,
    /// Approver login asserted by the trusted CI caller when `source` is `pr-review`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approver: Option<String>,
}

/// The diff-risk section of `fallow audit` JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DiffRiskReport {
    /// Findings, ordered by path, line, rule and kind.
    pub findings: Vec<DiffRiskFinding>,
    /// Config-locked guardrail weakenings that matched a trusted scoped approval.
    /// Omitted from JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_changes: Vec<ApprovedRuleChange>,
    /// Changes of the gate settings and seals in the config chain. They are
    /// not findings: the audit JSON carries them in the top-level
    /// `policy_changes` array, not in this section.
    #[serde(skip)]
    pub policy_changes: Vec<PolicyChange>,
    /// The files that decide the Fallow config of the two sides.
    #[serde(skip)]
    pub policy_sources: PolicySources,
    /// The signal of a config change that ends a proof producer rule. It is
    /// not a finding: the weakening gate and the review brief report it.
    #[serde(skip)]
    pub lost_proof_rule: Option<crate::WeakeningSignal>,
    /// The unique constraints that the change removes from the Prisma or
    /// Drizzle schema. They are not findings: the weakening gate and the
    /// review brief report them.
    #[serde(skip)]
    pub removed_uniques: Vec<crate::WeakeningSignal>,
}

/// The sources of the base and the head config chain. The default value names
/// no source and is not complete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicySources {
    /// Each readable config file and each changed rule pack, relative to the
    /// analysis root.
    pub files: Vec<String>,
    /// Whether `files` holds every local file that decides a value. A code
    /// config can import other files, so it makes the list incomplete.
    pub is_complete: bool,
}

/// A JSON value of any type.
#[cfg(feature = "schema")]
fn any_json_value(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["null", "boolean", "number", "string", "array", "object"]
    })
}

/// How a change of a gate setting, a seal or a policy affects the gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PolicyChangeClassification {
    /// The head value checks less than the base value, for example a kind
    /// removed from `audit.failOnWeakening`. A policy record of this class
    /// has a `witness`. Gives a `policy-relaxed` weakening signal.
    Relaxed,
    /// The value changed and checks at least as much as before. For a
    /// policy key, no file of the head shows a loss.
    Edited,
    /// Fallow cannot compare the values: a config source that Fallow cannot
    /// read, such as an `npm:` extends target, can set one of them, or the
    /// base config does not resolve.
    Unknown,
}

impl PolicyChangeClassification {
    /// The stable wire value, the same as the serialized form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Relaxed => "relaxed",
            Self::Edited => "edited",
            Self::Unknown => "unknown",
        }
    }
}

/// One change of a gate setting, of the seal of a config source, or of a
/// policy between the base and the head config chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PolicyChange {
    /// `audit.failOnWeakening`, `audit.gate`, `audit.failOnFindings`,
    /// `sealed`, `boundaries`, `bannedDependencies`, `rulePacks`, `rules` or
    /// `overrides`.
    pub key: String,
    /// The base config file that sets the value, relative to the analysis
    /// root with forward slashes. A file in a parent directory of the root
    /// starts with `../`. `null` when no readable source sets the value.
    pub base_path: Option<String>,
    /// The head config file that sets the value, in the same form as
    /// `base_path`.
    pub head_path: Option<String>,
    /// The base value as the config file spells it. `null` when no source
    /// sets the value, or when `base_known` is `false`.
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
    pub before: serde_json::Value,
    /// The head value as the config file spells it. `null` when no source
    /// sets the value, or when `head_known` is `false`.
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
    pub after: serde_json::Value,
    /// `false` when Fallow cannot read the base value.
    pub base_known: bool,
    /// `false` when Fallow cannot read the head value.
    pub head_known: bool,
    /// How the change affects the gates.
    pub classification: PolicyChangeClassification,
    /// The change in short form, for example
    /// `audit.failOnWeakening: - test-weakened, + suppression-added`.
    pub evidence: String,
    /// For a `relaxed` policy record: the first site of the head files that
    /// the base policy reports and that the head policy allows or reports at
    /// a lower severity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub witness: Option<PolicyWitness>,
}

/// A site of the head files that shows a loss of a policy finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PolicyWitness {
    /// `boundary-violation` or `policy-violation`.
    pub rule: String,
    /// The file of the site, relative to the analysis root with forward
    /// slashes.
    pub path: String,
    /// The 1-based line of the site.
    pub line: u32,
    /// The 0-based column of the site.
    pub col: u32,
    /// The import, the call or the dependency at the site.
    pub detail: String,
    /// The severity of the finding under the base policy: `error` or `warn`.
    pub base_severity: String,
    /// The severity of the finding under the head policy. `null` when the
    /// head policy allows the site.
    pub head_severity: Option<String>,
    /// The number of sites that show a loss for this record.
    pub sites: u32,
}

impl From<Vec<DiffRiskFinding>> for DiffRiskReport {
    /// A report of these findings, with no policy change.
    fn from(findings: Vec<DiffRiskFinding>) -> Self {
        Self {
            findings,
            approved_changes: Vec::new(),
            policy_changes: Vec::new(),
            policy_sources: PolicySources::default(),
            lost_proof_rule: None,
            removed_uniques: Vec::new(),
        }
    }
}

impl DiffRiskReport {
    /// Whether the report has no findings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }

    /// Whether the report has any findings or approved config changes to surface.
    #[must_use]
    pub fn has_content(&self) -> bool {
        !self.findings.is_empty() || !self.approved_changes.is_empty()
    }

    /// Whether a finding has `error` severity.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.severity == DiffRiskSeverity::Error)
    }
}

/// Combine a diff-risk finding's `message` and `evidence` for display in
/// SARIF, CodeClimate, review comments, and GitHub annotations.
///
/// Rules that already embed `({evidence})` at the end of `message` or
/// `` `{evidence}` `` inside `message` keep `message` unchanged so the
/// evidence does not appear twice.
#[must_use]
pub fn format_diff_risk_description(message: &str, evidence: &str) -> String {
    if evidence.is_empty() {
        return message.to_owned();
    }
    if message.is_empty() {
        return evidence.to_owned();
    }
    if ends_with_parenthesized_evidence(message, evidence)
        || contains_backticked_evidence(message, evidence)
    {
        return message.to_owned();
    }
    format!("{message} ({evidence})")
}

fn ends_with_parenthesized_evidence(message: &str, evidence: &str) -> bool {
    message
        .strip_suffix(')')
        .and_then(|rest| rest.strip_suffix(evidence))
        .is_some_and(|rest| rest.ends_with('('))
}

fn contains_backticked_evidence(message: &str, evidence: &str) -> bool {
    let mut rest = message;
    while let Some(pos) = rest.find(evidence) {
        let before_ok = rest[..pos].ends_with('`');
        let after = &rest[pos + evidence.len()..];
        if before_ok && after.starts_with('`') {
            return true;
        }
        let next = rest[pos..]
            .chars()
            .next()
            .map_or(rest.len(), |ch| pos + ch.len_utf8());
        rest = &rest[next..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_the_serialized_values() {
        for kind in [
            WeakenedTestKind::SkipOnly,
            WeakenedTestKind::RemovedTests,
            WeakenedTestKind::AssertionDrop,
            WeakenedTestKind::CoverageThreshold,
            WeakenedTestKind::RuleSeverity,
            WeakenedTestKind::IgnorePattern,
        ] {
            assert_eq!(serde_json::json!(kind), kind.code());
        }
        for severity in [DiffRiskSeverity::Error, DiffRiskSeverity::Warn] {
            assert_eq!(serde_json::json!(severity), severity.code());
        }
    }

    #[test]
    fn finding_serializes_with_kebab_case_and_skips_empty_fields() {
        let finding = DiffRiskFinding {
            rule: DiffRiskRule::WeakenedTest,
            kind: Some(WeakenedTestKind::SkipOnly),
            path: "src/a.test.ts".to_owned(),
            line: Some(3),
            message: "m".to_owned(),
            evidence: "it.skip".to_owned(),
            severity: DiffRiskSeverity::Warn,
            introduced: true,
            related: Vec::new(),
            actions: vec![DiffRiskAction {
                kind: DiffRiskActionType::SuppressLine,
                auto_fixable: false,
                description: "d".to_owned(),
                comment: Some("// fallow-ignore-next-line weakened-test".to_owned()),
            }],
            suppression: None,
        };
        let value = serde_json::to_value(&finding).expect("serialize");
        assert_eq!(value["rule"], "weakened-test");
        assert_eq!(value["kind"], "skip-only");
        assert_eq!(value["severity"], "warn");
        assert_eq!(value["actions"][0]["type"], "suppress-line");
        assert!(value.get("related").is_none());
    }

    #[test]
    fn rule_codes_match_sarif_ids() {
        for rule in DiffRiskRule::ALL {
            assert_eq!(rule.sarif_rule_id(), format!("fallow/{}", rule.code()));
            let value = serde_json::to_value(rule).expect("serialize");
            assert_eq!(value, rule.code());
        }
    }

    #[test]
    fn format_diff_risk_description_omits_duplicate_evidence() {
        assert_eq!(
            format_diff_risk_description(
                "The change makes a rule less strict (css-token-drift: warn -> off)",
                "css-token-drift: warn -> off",
            ),
            "The change makes a rule less strict (css-token-drift: warn -> off)"
        );
        assert_eq!(
            format_diff_risk_description(
                "The change adds `it.skip`, so other tests or this test do not run",
                "it.skip",
            ),
            "The change adds `it.skip`, so other tests or this test do not run"
        );
        assert_eq!(
            format_diff_risk_description("The change mentions foo and `foo`", "foo"),
            "The change mentions foo and `foo`"
        );
        assert_eq!(
            format_diff_risk_description(
                "The change adds the dependency `left-pad`",
                "left-pad@^1.3.0 (dependencies)",
            ),
            "The change adds the dependency `left-pad` (left-pad@^1.3.0 (dependencies))"
        );
        assert_eq!(
            format_diff_risk_description("The change weakens a test", ""),
            "The change weakens a test"
        );
        assert_eq!(format_diff_risk_description("", "it.skip"), "it.skip");
    }
}
