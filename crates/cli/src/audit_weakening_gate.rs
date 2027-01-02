//! The `guardrail-weakening` gate of `fallow audit`
//! (`--fail-on-weakening` and `audit.failOnWeakening`).
//!
//! The gate fails the run when the change gives a weakening signal of an
//! armed kind. It reads the same signals as the review brief: the diff-risk
//! findings for tests, thresholds and suppressions, and the security scan of
//! the changed CI and source files. The scan runs only when the gate arms
//! `security-check-removed`. The gate is independent of the audit verdict.
//!
//! An agent gate (`--gate-marker agent`) computes every kind, also when the
//! gate is off, and reports the signals that no gate enforces. It also treats a
//! new comment that names `added-suppression` as a signal, because an agent
//! cannot review its own suppression.
//!
//! A config that turns the gate off does not hide that change: when the config
//! at the base arms `policy-relaxed`, the gate keeps that kind for the change.
//!
//! A check that cannot compare everything fails the gate: the security scan
//! that stops early, and an `unknown` policy change when the gate arms
//! `policy-relaxed`.

use std::path::{Path, PathBuf};

use fallow_config::WeakeningKind;
use fallow_engine::programmatic::brief::guardrail_scope;
use fallow_output::{
    GateOutcome, GateStatus, GuardrailSignal, PolicyChange, PolicyChangeClassification,
    WeakeningGuardrail, WeakeningSignal,
};
use rustc_hash::FxHashSet;

/// The weakening kinds that fail the run. Empty when the gate is off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WeakeningGate {
    armed: [bool; WeakeningKind::ALL.len()],
    /// The kinds come from the config of the change, so the change can edit
    /// them. The command line gives fixed kinds.
    from_config: bool,
}

impl WeakeningGate {
    /// A gate that arms `kinds`. Off when `kinds` is empty.
    #[must_use]
    pub fn new(kinds: impl IntoIterator<Item = WeakeningKind>) -> Self {
        let mut armed = [false; WeakeningKind::ALL.len()];
        for kind in kinds {
            armed[kind as usize] = true;
        }
        Self {
            armed,
            from_config: false,
        }
    }

    /// The gate of the config key. `None` is a config without the key.
    #[must_use]
    pub fn from_config(value: Option<&fallow_config::FailOnWeakening>) -> Self {
        Self {
            from_config: true,
            ..Self::new(value.map_or_default(fallow_config::FailOnWeakening::kinds))
        }
    }

    /// Keep base `audit.failOnWeakening` kinds armed when the change removes
    /// them from the config key, and arm `policy-relaxed` when the change sets
    /// the key over an unreadable base value or removes an unevaluated base
    /// config. Without this, a change could turn the gate off and pass it.
    fn with_base_policy(mut self, policy_changes: &[PolicyChange]) -> Self {
        if !self.from_config {
            return self;
        }
        for change in policy_changes {
            if change.key != "audit.failOnWeakening" {
                continue;
            }
            let overrides_unknown = !change.base_known
                && (change.head_path.is_some() || change.base_path.is_some())
                && change.classification == PolicyChangeClassification::Unknown;
            if overrides_unknown {
                self.armed[WeakeningKind::PolicyRelaxed as usize] = true;
            }
            if change.base_known
                && let Ok(value) =
                    serde_json::from_value::<fallow_config::FailOnWeakening>(change.before.clone())
            {
                for kind in value.kinds() {
                    self.armed[kind as usize] = true;
                }
            }
        }
        self
    }

    /// Whether the gate arms any kind.
    #[must_use]
    pub fn is_on(self) -> bool {
        self.armed.contains(&true)
    }

    /// Whether the gate arms `kind`.
    #[must_use]
    pub const fn arms(self, kind: WeakeningKind) -> bool {
        self.armed[kind as usize]
    }

    /// `all`, or the armed kinds comma-separated in declaration order.
    #[must_use]
    pub fn label(self) -> String {
        if !self.armed.contains(&false) {
            return "all".to_owned();
        }
        WeakeningKind::ALL
            .into_iter()
            .filter(|kind| self.arms(*kind))
            .map(WeakeningKind::as_str)
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// What the gate found in one audit.
#[derive(Debug, Clone)]
pub struct WeakeningGateResult {
    /// The armed kinds. Off when only an agent gate asked for the signals.
    pub gate: WeakeningGate,
    /// The weakening signals of the armed kinds, ordered by file.
    pub signals: Vec<WeakeningSignal>,
    /// The signals of the kinds that the gate does not arm, ordered by file.
    /// Only an agent gate collects them.
    pub unenforced: Vec<WeakeningSignal>,
    /// The checks that could not compare everything. Each one fails the
    /// gate: an unread file or value can hide a weakening.
    pub incomplete: Vec<Incomplete>,
}

/// A check of the gate that could not compare everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incomplete {
    /// The security scan stopped before it compared every selected file.
    SecurityScan,
    /// Fallow cannot compare a gate setting or a seal. Holds the file and
    /// the evidence of the `unknown` policy change.
    Policy { file: String, evidence: String },
}

impl WeakeningGateResult {
    /// The result for a change without a file.
    #[must_use]
    pub const fn empty(gate: WeakeningGate) -> Self {
        Self {
            gate,
            signals: Vec::new(),
            unenforced: Vec::new(),
            incomplete: Vec::new(),
        }
    }

    /// The `guardrails.weakening` member of the report.
    #[must_use]
    pub fn guardrail(&self) -> WeakeningGuardrail {
        let entry = |enforced: bool| {
            move |signal: &WeakeningSignal| GuardrailSignal {
                signal: signal.clone(),
                enforced,
            }
        };
        let mut signals: Vec<GuardrailSignal> = self.signals.iter().map(entry(true)).collect();
        signals.extend(self.unenforced.iter().map(entry(false)));
        signals.sort_by(|a, b| a.signal.file.cmp(&b.signal.file));
        WeakeningGuardrail {
            enforced_kinds: WeakeningKind::ALL
                .into_iter()
                .filter(|kind| self.gate.arms(*kind))
                .collect(),
            signals,
            incomplete: self.incomplete.iter().map(Incomplete::describe).collect(),
        }
    }

    /// The `gate_outcomes` entry, or `None` when the gate is off. `skipped`
    /// stands the gate down, for a shallow clone that compared no file.
    #[must_use]
    pub fn outcome(&self, skipped: bool) -> Option<GateOutcome> {
        if !self.gate.is_on() {
            return None;
        }
        let status = if skipped {
            GateStatus::Skipped
        } else {
            crate::gates::status_of(self.fails(false))
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "a signal count stays far below 2^52"
        )]
        let observed = self.signals.len() as f64;
        Some(GateOutcome {
            status,
            enforced: true,
            observed: Some(observed),
            threshold: Some(0.0),
            observed_adjustment: None,
            threshold_label: Some(self.gate.label()),
            files: Vec::new(),
        })
    }

    /// Whether the gate fails the run.
    #[must_use]
    pub fn fails(&self, skipped: bool) -> bool {
        !skipped && (!self.signals.is_empty() || !self.incomplete.is_empty())
    }
}

/// Evaluate the gate. `None` when the gate is off and no agent gate runs the
/// audit.
pub(super) fn evaluate(
    gate: WeakeningGate,
    diff_risk: &fallow_output::DiffRiskReport,
    scan: SecurityScanInput<'_>,
) -> Option<WeakeningGateResult> {
    if !gate.is_on() && !scan.agent_gate && diff_risk.policy_changes.is_empty() {
        return None;
    }
    // A staged audit names HEAD as its base, so detection found no merged
    // commit. The merge that the commit concludes is in the checkout.
    let staged_refs = scan
        .staged_host
        .map(|host| fallow_engine::repo_refs::merged_default_branch_refs(host, "HEAD"));
    let scan = SecurityScanInput {
        inherited_refs: staged_refs.as_deref().unwrap_or(scan.inherited_refs),
        ..scan
    };
    // Each file of the config chain can select the value, so one local edit
    // makes every change of the merged config a part of the change.
    let sources = &diff_risk.policy_sources;
    let config_inherited = !scan.inherited_refs.is_empty()
        && sources.is_complete
        && sources.files.iter().all(|file| scan.inherits(file));
    let gate = if config_inherited {
        gate
    } else {
        gate.with_base_policy(&diff_risk.policy_changes)
    };
    if !gate.is_on() && !scan.agent_gate {
        return None;
    }
    let reads = |kind| scan.agent_gate || gate.arms(kind);
    let mut signals = super::weakening::signals_from_diff_risk(diff_risk);
    let mut incomplete = Vec::new();
    let mut ci_git_root_files = FxHashSet::default();
    let mut ci_git_root = None;
    if reads(WeakeningKind::SecurityCheckRemoved) {
        let result = super::security_scan::compute_security_step_signals(
            scan.root,
            scan.base_ref,
            scan.changed_files,
        );
        signals.extend(result.signals);
        ci_git_root_files = result.git_root_files;
        ci_git_root = result.git_root;
        if !result.complete && gate.arms(WeakeningKind::SecurityCheckRemoved) {
            incomplete.push(Incomplete::SecurityScan);
        }
    }
    if gate.arms(WeakeningKind::PolicyRelaxed) {
        incomplete.extend(unread_policies(diff_risk, config_inherited));
    }
    if reads(WeakeningKind::TrustedFileEdited) {
        signals.extend(super::weakening::trusted_file_signals(
            super::weakening::TrustedScan {
                config: scan.config,
                root: scan.root,
                base_ref: scan.base_ref,
                changed_files: scan.changed_files,
                lost_proof_rule: diff_risk.lost_proof_rule.as_ref(),
            },
        ));
    }
    // An agent gate also names a config change that can turn the gate off
    // when a package sets it. It does not block: most packages set no gate.
    if scan.agent_gate && !gate.arms(WeakeningKind::PolicyRelaxed) {
        signals.extend(unread_gate_signals(diff_risk));
    }
    signals.retain(|signal| {
        let from_config =
            signal.kind == WeakeningKind::PolicyRelaxed || sources.files.contains(&signal.file);
        let inherited = if from_config {
            config_inherited
        } else if signal.kind == WeakeningKind::SecurityCheckRemoved
            && ci_git_root_files.contains(&signal.file)
        {
            ci_git_root.as_deref().is_some_and(|top| {
                guardrail_scope::matches_inherited_file(top, &signal.file, scan.inherited_refs)
            })
        } else {
            scan.inherits(&signal.file)
        };
        reads(signal.kind) && !inherited
    });
    if scan.agent_gate {
        let mut accepted = vec!["HEAD".to_owned()];
        accepted.extend_from_slice(scan.inherited_refs);
        signals.extend(guardrail_scope::unaccepted_approvals(
            scan.root,
            scan.changed_files,
            &accepted,
        ));
    }
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    let (signals, unenforced) = signals
        .into_iter()
        .partition(|signal| gate.arms(signal.kind));
    Some(WeakeningGateResult {
        gate,
        signals,
        unenforced,
        incomplete,
    })
}

/// The policy changes that Fallow cannot compare. Only a head value that a
/// local file sets can come from the default branch: a package decides the
/// other values.
fn unread_policies(
    diff_risk: &fallow_output::DiffRiskReport,
    config_inherited: bool,
) -> impl Iterator<Item = Incomplete> {
    diff_risk
        .policy_changes
        .iter()
        .filter(|change| change.classification == PolicyChangeClassification::Unknown)
        .filter(move |change| change.head_path.is_none() || !config_inherited)
        .map(|change| Incomplete::Policy {
            file: change
                .head_path
                .clone()
                .or_else(|| change.base_path.clone())
                .unwrap_or_default(),
            evidence: change.evidence.clone(),
        })
}

/// One signal for a change of `audit.failOnWeakening` that Fallow cannot
/// compare, for an agent gate.
fn unread_gate_signals(
    diff_risk: &fallow_output::DiffRiskReport,
) -> impl Iterator<Item = WeakeningSignal> {
    diff_risk
        .policy_changes
        .iter()
        .filter(|change| {
            change.key == "audit.failOnWeakening"
                && change.classification == PolicyChangeClassification::Unknown
        })
        .map(|change| WeakeningSignal {
            kind: WeakeningKind::PolicyRelaxed,
            file: change
                .head_path
                .clone()
                .or_else(|| change.base_path.clone())
                .or_else(|| diff_risk.policy_sources.files.first().cloned())
                .unwrap_or_default(),
            evidence: change.evidence.clone(),
        })
}

/// The inputs of the security scan.
#[derive(Clone, Copy)]
pub(super) struct SecurityScanInput<'a> {
    /// The resolved config of the head run, which holds the rule packs.
    pub config: Option<&'a fallow_config::ResolvedConfig>,
    pub root: &'a Path,
    pub base_ref: &'a str,
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// Commits of the default branch that the change merged. A signal of a
    /// file that one of them has in the same state is no part of the change.
    pub inherited_refs: &'a [String],
    /// The checkout of a staged audit, whose `root` is a temporary worktree.
    pub staged_host: Option<&'a Path>,
    /// The gate of a coding agent runs the audit (`--gate-marker agent`).
    pub agent_gate: bool,
}

impl SecurityScanInput<'_> {
    fn inherits(&self, file: &str) -> bool {
        guardrail_scope::matches_inherited_file(self.root, file, self.inherited_refs)
    }
}

impl Incomplete {
    fn describe(&self) -> String {
        match self {
            Self::SecurityScan => "The security scan stopped before it compared every changed CI \
                                   and source file, so the gate fails."
                .to_owned(),
            Self::Policy { file, evidence } => format!(
                "{}: policy-relaxed: {} (Fallow cannot compare the value, so the gate fails)",
                fallow_output::display_text(file),
                fallow_output::display_text(evidence)
            ),
        }
    }
}

/// Print one stderr note when the change gives a signal that no gate enforces.
pub(super) fn note_unenforced(result: &WeakeningGateResult) {
    if result.unenforced.is_empty() {
        return;
    }
    errln!(
        "Note: this change weakens {} that no gate enforces. Tell the user:",
        if result.unenforced.len() == 1 {
            "1 check".to_owned()
        } else {
            format!("{} checks", result.unenforced.len())
        }
    );
    print_signals(&result.unenforced);
}

fn print_signals(signals: &[WeakeningSignal]) {
    for signal in signals {
        errln!(
            "  {}: {}: {}",
            fallow_output::display_text(&signal.file),
            signal.kind.as_str(),
            fallow_output::display_text(&signal.evidence)
        );
    }
}

/// Print the stderr line of a failed gate, with one line for each signal.
pub fn print_failure(result: &WeakeningGateResult) {
    let count = result.signals.len();
    let noun = if count == 1 { "signal" } else { "signals" };
    errln!(
        "{}",
        crate::report::human_status_line(
            crate::report::HumanStatus::Failure,
            format_args!(
                "Guardrail-weakening gate failed: the change gives {count} weakening {noun} ({}).",
                result.gate.label()
            )
        )
    );
    print_signals(&result.signals);
    for incomplete in &result.incomplete {
        errln!("  {}", incomplete.describe());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(kind: WeakeningKind, file: &str) -> WeakeningSignal {
        WeakeningSignal {
            kind,
            file: file.to_owned(),
            evidence: "e".to_owned(),
        }
    }

    #[test]
    fn label_names_all_or_the_armed_kinds() {
        assert_eq!(WeakeningGate::new(WeakeningKind::ALL).label(), "all");
        assert_eq!(
            WeakeningGate::new([
                WeakeningKind::SecurityCheckRemoved,
                WeakeningKind::TestWeakened
            ])
            .label(),
            "test-weakened,security-check-removed"
        );
        assert!(!WeakeningGate::default().is_on());
    }

    #[test]
    fn a_shallow_clone_stands_the_gate_down() {
        let result = WeakeningGateResult {
            gate: WeakeningGate::new([WeakeningKind::TestWeakened]),
            signals: vec![signal(WeakeningKind::TestWeakened, "a.test.ts")],
            unenforced: Vec::new(),
            incomplete: Vec::new(),
        };
        assert!(result.fails(false));
        assert_eq!(result.outcome(false).expect("on").status, GateStatus::Fail);
        assert!(!result.fails(true));
        assert_eq!(
            result.outcome(true).expect("on").status,
            GateStatus::Skipped
        );
    }

    #[test]
    fn an_incomplete_scan_fails_the_gate_without_a_signal() {
        let result = WeakeningGateResult {
            gate: WeakeningGate::new([WeakeningKind::SecurityCheckRemoved]),
            signals: Vec::new(),
            unenforced: Vec::new(),
            incomplete: vec![Incomplete::SecurityScan],
        };
        assert!(result.fails(false));
        let outcome = result.outcome(false).expect("on");
        assert_eq!(outcome.status, GateStatus::Fail);
        assert_eq!(outcome.observed, Some(0.0));
    }

    #[test]
    fn with_base_policy_restores_non_policy_relaxed_kinds() {
        let change = PolicyChange {
            key: "audit.failOnWeakening".to_owned(),
            base_path: Some(".fallowrc.json".to_owned()),
            head_path: Some(".fallowrc.json".to_owned()),
            before: serde_json::json!(["test-weakened"]),
            after: serde_json::json!(false),
            base_known: true,
            head_known: true,
            classification: PolicyChangeClassification::Relaxed,
            evidence: "audit.failOnWeakening: - test-weakened".to_owned(),
            witness: None,
        };
        let restored =
            WeakeningGate::from_config(None).with_base_policy(std::slice::from_ref(&change));
        assert!(restored.arms(WeakeningKind::TestWeakened));
        assert!(!restored.arms(WeakeningKind::PolicyRelaxed));

        // Explicit CLI override keeps its own kinds.
        let cli_off = WeakeningGate::new([]).with_base_policy(&[change]);
        assert!(!cli_off.is_on());
    }
}
