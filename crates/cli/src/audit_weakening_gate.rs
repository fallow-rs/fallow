//! The `guardrail-weakening` gate of `fallow audit`
//! (`--fail-on-weakening` and `audit.failOnWeakening`).
//!
//! The gate fails the run when the change gives a weakening signal of an
//! armed kind. It reads the same signals as the review brief: the diff-risk
//! findings for tests, thresholds and suppressions, and the security scan of
//! the changed CI and source files. The scan runs only when the gate arms
//! `security-check-removed`. The gate is independent of the audit verdict.
//!
//! A check that cannot compare everything fails the gate: the security scan
//! that stops early, and an `unknown` policy change when the gate arms
//! `policy-relaxed`.

use std::path::{Path, PathBuf};

use fallow_config::WeakeningKind;
use fallow_output::{GateOutcome, GateStatus, PolicyChangeClassification, WeakeningSignal};
use rustc_hash::FxHashSet;

/// The weakening kinds that fail the run. Empty when the gate is off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WeakeningGate {
    armed: [bool; WeakeningKind::ALL.len()],
}

impl WeakeningGate {
    /// A gate that arms `kinds`. Off when `kinds` is empty.
    #[must_use]
    pub fn new(kinds: impl IntoIterator<Item = WeakeningKind>) -> Self {
        let mut armed = [false; WeakeningKind::ALL.len()];
        for kind in kinds {
            armed[kind as usize] = true;
        }
        Self { armed }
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
    /// The armed kinds.
    pub gate: WeakeningGate,
    /// The weakening signals of the armed kinds, ordered by file.
    pub signals: Vec<WeakeningSignal>,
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
    /// The `gate_outcomes` entry. `skipped` stands the gate down, for a
    /// shallow clone that compared no file.
    #[must_use]
    pub fn outcome(&self, skipped: bool) -> GateOutcome {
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
        GateOutcome {
            status,
            enforced: true,
            observed: Some(observed),
            threshold: Some(0.0),
            observed_adjustment: None,
            threshold_label: Some(self.gate.label()),
            files: Vec::new(),
        }
    }

    /// Whether the gate fails the run.
    #[must_use]
    pub fn fails(&self, skipped: bool) -> bool {
        !skipped && (!self.signals.is_empty() || !self.incomplete.is_empty())
    }
}

/// Evaluate the gate. `None` when the gate is off.
pub(super) fn evaluate(
    gate: WeakeningGate,
    diff_risk: &fallow_output::DiffRiskReport,
    scan: SecurityScanInput<'_>,
) -> Option<WeakeningGateResult> {
    if !gate.is_on() {
        return None;
    }
    let mut signals = super::weakening::signals_from_diff_risk(diff_risk);
    let mut incomplete = Vec::new();
    if gate.arms(WeakeningKind::SecurityCheckRemoved) {
        let result = super::security_scan::compute_security_step_signals(
            scan.root,
            scan.base_ref,
            scan.changed_files,
        );
        signals.extend(result.signals);
        if !result.complete {
            incomplete.push(Incomplete::SecurityScan);
        }
    }
    if gate.arms(WeakeningKind::PolicyRelaxed) {
        incomplete.extend(
            diff_risk
                .policy_changes
                .iter()
                .filter(|change| change.classification == PolicyChangeClassification::Unknown)
                .map(|change| Incomplete::Policy {
                    file: change
                        .head_path
                        .clone()
                        .or_else(|| change.base_path.clone())
                        .unwrap_or_default(),
                    evidence: change.evidence.clone(),
                }),
        );
    }
    if gate.arms(WeakeningKind::TrustedFileEdited) {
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
    signals.retain(|signal| gate.arms(signal.kind));
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    Some(WeakeningGateResult {
        gate,
        signals,
        incomplete,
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
    for signal in &result.signals {
        errln!(
            "  {}: {}: {}",
            fallow_output::display_text(&signal.file),
            signal.kind.as_str(),
            fallow_output::display_text(&signal.evidence)
        );
    }
    for incomplete in &result.incomplete {
        match incomplete {
            Incomplete::SecurityScan => errln!(
                "  The security scan stopped before it compared every changed CI and source file, \
                 so the gate fails."
            ),
            Incomplete::Policy { file, evidence } => errln!(
                "  {}: policy-relaxed: {} (Fallow cannot compare the value, so the gate fails)",
                fallow_output::display_text(file),
                fallow_output::display_text(evidence)
            ),
        }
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
            incomplete: Vec::new(),
        };
        assert!(result.fails(false));
        assert_eq!(result.outcome(false).status, GateStatus::Fail);
        assert!(!result.fails(true));
        assert_eq!(result.outcome(true).status, GateStatus::Skipped);
    }

    #[test]
    fn an_incomplete_scan_fails_the_gate_without_a_signal() {
        let result = WeakeningGateResult {
            gate: WeakeningGate::new([WeakeningKind::SecurityCheckRemoved]),
            signals: Vec::new(),
            incomplete: vec![Incomplete::SecurityScan],
        };
        assert!(result.fails(false));
        let outcome = result.outcome(false);
        assert_eq!(outcome.status, GateStatus::Fail);
        assert_eq!(outcome.observed, Some(0.0));
    }
}
