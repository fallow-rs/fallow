//! Weakening signals of the advisory review brief.
//!
//! The brief reports the guardrails that a change weakens: tests removed,
//! skipped or focused, coverage thresholds lowered, suppressions added and
//! security steps removed from CI. The signals are attention pointers for a
//! reviewer, and the brief always exits 0. The opt-in guardrail-weakening
//! gate of `fallow audit` reads the same signals.
//!
//! The diff-risk rules of `fallow audit` (`fallow_api::diff_risk`) own the
//! test, threshold and suppression facts. This module projects those findings
//! onto the brief signals, so the brief and the `diff_risk` section agree.
//! The removed-security-step scan of CI files and the sink substitution
//! scan of source files (`fallow_engine::sink_substitution`) run only for the
//! brief and for the gate. So does the trusted-file scan: an edit of a file
//! in the `allowedFiles` of a proof producer rule.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, Severity};
use fallow_output::{DiffRiskFinding, DiffRiskReport, DiffRiskRule, WeakenedTestsKind};
pub use fallow_output::{WeakeningKind, WeakeningSignal};
use rustc_hash::FxHashSet;

/// Project the findings of a diff-risk report onto weakening signals.
///
/// - `weakened-tests` maps to `test-weakened`, except a less strict coverage
///   threshold or a less strict rule severity, which map to
///   `threshold-lowered`, and a new ignore entry in the Fallow config, which
///   maps to `suppression-added`.
/// - `added-suppression` maps to `suppression-added`.
///
/// The other diff-risk rules are not weakening signals.
#[must_use]
pub fn signals_from_diff_risk(report: &DiffRiskReport) -> Vec<WeakeningSignal> {
    report
        .findings
        .iter()
        .filter_map(|finding| {
            let (kind, evidence) = match (finding.rule, finding.kind) {
                (
                    DiffRiskRule::WeakenedTests,
                    Some(WeakenedTestsKind::CoverageThreshold | WeakenedTestsKind::RuleSeverity),
                ) => (WeakeningKind::ThresholdLowered, finding.evidence.clone()),
                (DiffRiskRule::WeakenedTests, Some(WeakenedTestsKind::IgnorePattern)) => {
                    (WeakeningKind::SuppressionAdded, finding.evidence.clone())
                }
                (DiffRiskRule::WeakenedTests, Some(WeakenedTestsKind::SkipOnly)) => (
                    WeakeningKind::TestWeakened,
                    format!("{} added", finding.evidence),
                ),
                (DiffRiskRule::WeakenedTests, _) => {
                    (WeakeningKind::TestWeakened, finding.evidence.clone())
                }
                (DiffRiskRule::AddedSuppression, _) => (
                    WeakeningKind::SuppressionAdded,
                    added_suppression_evidence(finding),
                ),
                (
                    DiffRiskRule::TestOnlyBranch
                    | DiffRiskRule::DivergedCloneSibling
                    | DiffRiskRule::AddedDependency,
                    _,
                ) => return None,
            };
            Some(WeakeningSignal {
                kind,
                file: finding.path.clone(),
                evidence,
            })
        })
        .collect()
}

/// The weakening signals of the brief, ordered by file: the diff-risk
/// findings for tests, thresholds and suppressions, the signals of the
/// security scan, and the edited trusted files.
pub fn brief_signals(
    diff_risk: &DiffRiskReport,
    security_step_signals: Vec<WeakeningSignal>,
    trusted_file_signals: Vec<WeakeningSignal>,
) -> Vec<WeakeningSignal> {
    let mut signals = signals_from_diff_risk(diff_risk);
    signals.extend(security_step_signals);
    signals.extend(trusted_file_signals);
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    signals
}

/// The resolved config of a head sub-analysis, which holds the rule packs.
/// `None` when neither the dead-code nor the duplication analysis ran.
pub fn rule_pack_config<'a>(
    check: Option<&'a crate::check::CheckResult>,
    dupes: Option<&'a crate::dupes::DupesResult>,
) -> Option<&'a ResolvedConfig> {
    check
        .map(|check| &check.config)
        .or_else(|| dupes.map(|dupes| &dupes.config))
}

/// The `trusted-file-edited` signals of the review brief.
pub(super) fn trusted_file_signals_of(
    input: &super::AuditBriefDataInput<'_>,
) -> Vec<WeakeningSignal> {
    trusted_file_signals(
        rule_pack_config(input.check, input.dupes),
        input.opts.root,
        input.changed_files,
    )
}

/// One `trusted-file-edited` signal for each changed file that the
/// `allowedFiles` of an enabled proof producer rule match. The evidence names
/// each such rule as `<pack>/<rule-id>`.
#[must_use]
pub fn trusted_file_signals(
    config: Option<&ResolvedConfig>,
    root: &Path,
    changed_files: &FxHashSet<PathBuf>,
) -> Vec<WeakeningSignal> {
    let Some(config) = config else {
        return Vec::new();
    };
    let rules: Vec<(String, Vec<fallow_config::PathMatcher>)> = config
        .rule_packs
        .iter()
        .flat_map(|pack| pack.rules.iter().map(move |rule| (pack, rule)))
        .filter(|(_, rule)| rule.kind.is_proof_producer() && rule.severity != Some(Severity::Off))
        .map(|(pack, rule)| {
            let matchers = rule
                .allowed_files
                .iter()
                .filter_map(|pattern| fallow_config::compile_path_glob(pattern).ok())
                .filter_map(|glob| fallow_config::try_compile_matcher(&glob).ok())
                .collect();
            (format!("{}/{}", pack.name, rule.id), matchers)
        })
        .collect();
    if rules.is_empty() {
        return Vec::new();
    }
    let mut signals: Vec<WeakeningSignal> = changed_files
        .iter()
        .filter_map(|path| path.strip_prefix(root).ok())
        .filter_map(|relative| {
            let relative = relative.to_string_lossy().replace('\\', "/");
            let names: Vec<&str> = rules
                .iter()
                .filter(|(_, matchers)| matchers.iter().any(|matcher| matcher.is_match(&relative)))
                .map(|(name, _)| name.as_str())
                .collect();
            (!names.is_empty()).then(|| WeakeningSignal {
                kind: WeakeningKind::TrustedFileEdited,
                evidence: format!("trusted proof producer file of {}", names.join(", ")),
                file: relative,
            })
        })
        .collect();
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    signals
}

/// The human label of a weakening kind in the brief output.
#[must_use]
pub const fn human_label(kind: WeakeningKind) -> &'static str {
    match kind {
        WeakeningKind::TestWeakened => "test weakened",
        WeakeningKind::ThresholdLowered => "threshold lowered",
        WeakeningKind::SuppressionAdded => "suppression added",
        WeakeningKind::SecurityCheckRemoved => "security check removed",
        WeakeningKind::TrustedFileEdited => "trusted file edited",
    }
}

/// The evidence of a `suppression-added` signal. A `fallow-ignore` comment
/// that hides a security kind without a `-- <reason>` names that kind, so a
/// reviewer sees the unexplained security suppression first.
fn added_suppression_evidence(finding: &DiffRiskFinding) -> String {
    let Some(detail) = finding
        .suppression
        .as_ref()
        .filter(|detail| detail.security_without_reason)
    else {
        return format!("{} added", finding.evidence);
    };
    let security_kinds: Vec<&str> = detail
        .kinds
        .iter()
        .map(String::as_str)
        .filter(|kind| kind.starts_with("security-"))
        .collect();
    format!(
        "{} added ({}, no reason)",
        finding.evidence,
        security_kinds.join(", ")
    )
}

/// Detect removed security CI steps: a line that invokes a security scanner
/// or an audit step, present in base and gone in head. The caller scopes the
/// scan to CI files.
#[must_use]
pub fn detect_removed_security_steps(base: &str, head: &str) -> Vec<String> {
    const SECURITY_TOKENS: &[&str] = &[
        "npm audit",
        "yarn audit",
        "pnpm audit",
        "fallow security",
        "codeql",
        "snyk",
        "trivy",
        "semgrep",
        "gitleaks",
        "dependency-review",
        "osv-scanner",
    ];
    SECURITY_TOKENS
        .iter()
        .filter(|token| base.matches(**token).count() > head.matches(**token).count())
        .map(|token| format!("{token} step removed"))
        .collect()
}

/// Whether a path looks like a CI workflow file, where a removed security
/// step is meaningful.
#[must_use]
pub fn is_ci_file(rel_path: &str) -> bool {
    rel_path.contains(".github/workflows/")
        || rel_path.ends_with(".gitlab-ci.yml")
        || rel_path.ends_with(".gitlab-ci.yaml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_output::DiffRiskSeverity;

    fn finding(
        rule: DiffRiskRule,
        kind: Option<WeakenedTestsKind>,
        path: &str,
        evidence: &str,
    ) -> DiffRiskFinding {
        DiffRiskFinding {
            rule,
            kind,
            path: path.to_owned(),
            line: Some(1),
            message: String::new(),
            evidence: evidence.to_owned(),
            severity: DiffRiskSeverity::Warn,
            introduced: true,
            related: Vec::new(),
            actions: Vec::new(),
            suppression: None,
        }
    }

    fn project(findings: Vec<DiffRiskFinding>) -> Vec<(WeakeningKind, String, String)> {
        signals_from_diff_risk(&DiffRiskReport { findings })
            .into_iter()
            .map(|signal| (signal.kind, signal.file, signal.evidence))
            .collect()
    }

    fn signal(kind: WeakeningKind, file: &str, evidence: &str) -> (WeakeningKind, String, String) {
        (kind, file.to_owned(), evidence.to_owned())
    }

    #[test]
    fn weakened_tests_map_to_test_and_threshold_signals() {
        let signals = project(vec![
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::SkipOnly),
                "a.test.ts",
                "it.skip",
            ),
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::RemovedTests),
                "b.test.ts",
                "test cases: 2 -> 1",
            ),
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::AssertionDrop),
                "c.test.ts",
                "assertions: 3 -> 1",
            ),
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::CoverageThreshold),
                "vitest.config.ts",
                "lines: 90 -> 70",
            ),
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::RuleSeverity),
                ".fallowrc.json",
                "weakened-tests: error -> off",
            ),
            finding(
                DiffRiskRule::WeakenedTests,
                Some(WeakenedTestsKind::IgnorePattern),
                ".fallowrc.json",
                "ignorePatterns: + src/a.test.ts",
            ),
        ]);
        assert_eq!(
            signals,
            vec![
                signal(WeakeningKind::TestWeakened, "a.test.ts", "it.skip added"),
                signal(
                    WeakeningKind::TestWeakened,
                    "b.test.ts",
                    "test cases: 2 -> 1"
                ),
                signal(
                    WeakeningKind::TestWeakened,
                    "c.test.ts",
                    "assertions: 3 -> 1"
                ),
                signal(
                    WeakeningKind::ThresholdLowered,
                    "vitest.config.ts",
                    "lines: 90 -> 70"
                ),
                signal(
                    WeakeningKind::ThresholdLowered,
                    ".fallowrc.json",
                    "weakened-tests: error -> off"
                ),
                signal(
                    WeakeningKind::SuppressionAdded,
                    ".fallowrc.json",
                    "ignorePatterns: + src/a.test.ts"
                ),
            ]
        );
    }

    #[test]
    fn added_suppression_maps_and_other_rules_drop() {
        let signals = project(vec![
            finding(
                DiffRiskRule::AddedSuppression,
                None,
                "src/a.ts",
                "eslint-disable",
            ),
            finding(
                DiffRiskRule::TestOnlyBranch,
                None,
                "src/a.ts",
                "process.env.NODE_ENV",
            ),
            finding(DiffRiskRule::DivergedCloneSibling, None, "src/b.ts", ""),
            finding(DiffRiskRule::AddedDependency, None, "package.json", "x@1"),
        ]);
        assert_eq!(
            signals,
            vec![signal(
                WeakeningKind::SuppressionAdded,
                "src/a.ts",
                "eslint-disable added"
            )]
        );
    }

    #[test]
    fn removed_security_step_is_flagged() {
        let base = "      - run: npm audit --audit-level=high\n      - run: build";
        let head = "      - run: build";
        assert_eq!(
            detect_removed_security_steps(base, head),
            vec!["npm audit step removed".to_owned()]
        );
    }

    #[test]
    fn file_classifiers() {
        assert!(is_ci_file(".github/workflows/ci.yml"));
        assert!(is_ci_file(".gitlab-ci.yml"));
        assert!(!is_ci_file("src/app.ts"));
    }

    #[test]
    fn trusted_file_signals_name_each_matching_rule() {
        let root = std::path::Path::new("/project");
        let mut config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let rule: fallow_config::RulePackRule = serde_json::from_value(serde_json::json!({
            "id": "trusted",
            "kind": "gdp-proof-producer",
            "allowedFiles": ["src/proofs/**"]
        }))
        .unwrap();
        let mut off = rule.clone();
        off.id = "disabled".to_owned();
        off.severity = Some(Severity::Off);
        config.rule_packs = vec![fallow_config::RulePackDef {
            schema: None,
            version: 1,
            name: "proofs".to_owned(),
            description: None,
            rules: vec![rule, off],
        }];
        let changed: FxHashSet<PathBuf> =
            [root.join("src/proofs/admin.ts"), root.join("src/index.ts")]
                .into_iter()
                .collect();
        let signals = trusted_file_signals(Some(&config), root, &changed);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].kind, WeakeningKind::TrustedFileEdited);
        assert_eq!(signals[0].file, "src/proofs/admin.ts");
        assert_eq!(
            signals[0].evidence,
            "trusted proof producer file of proofs/trusted"
        );
        assert!(trusted_file_signals(None, root, &changed).is_empty());
    }
}
