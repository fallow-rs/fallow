//! The verdict of a mutant, and the proof that a `killed` verdict needs.
//!
//! A mutant run only observes that a test failed. The failure can also come
//! from the host, so a run gives a [`KillClaim`]: the killers, and for each of
//! them the reason why it counts. [`KillClaim::judge`] compares the claim with
//! the control runs, and only a claim with a proof becomes a [`ProvenKill`].
//!
//! The result cache and the journal accept a [`SettledVerdict`]. Its `killed`
//! variant holds a [`ProvenKill`], and no code outside this module can create
//! one. So a kill that no check saw cannot get into a store. The status of an
//! unchecked kill is `pending`, so the score does not count it either.

use std::collections::BTreeMap;

use fallow_output::MutantStatus;

/// What ended a run in a kill.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Killer {
    Test(String),
    /// A test of this file with an id that more than one of its tests has. The
    /// id does not name the test.
    OneOf(String),
    /// An error of this test file outside its tests.
    File(String),
    /// The run named no test and no error.
    Run,
}

impl Killer {
    pub(super) const fn test(&self) -> Option<&String> {
        match self {
            Self::Test(test) => Some(test),
            Self::OneOf(_) | Self::File(_) | Self::Run => None,
        }
    }
}

/// The number of an `error` kill in [`super::error_proof::ErrorKills`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct KillId(pub(super) u64);

/// What the control runs show about one killer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Proof {
    /// No later control run gave a result for the test.
    Open,
    /// The test passed in a later control run.
    Proven,
    /// The test failed in a later control run.
    Failed,
}

/// Why a killer counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KillBasis {
    /// The failure is no thrown error, so it needs no control run.
    Direct,
    /// The test threw an error. The control runs of this kill decide.
    Error(KillId),
}

/// The killers that the runs of one mutant observed, each with its basis. A
/// killer that is not here has no proof.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct KillRecord(BTreeMap<Killer, KillBasis>);

impl KillRecord {
    pub(super) const fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub(super) fn add(&mut self, killer: Killer, basis: KillBasis) {
        self.0.insert(killer, basis);
    }

    /// Adds the killers of another part of the same run.
    pub(super) fn merge(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    fn proof(&self, killer: &Killer, proof_of: &impl Fn(KillId) -> Proof) -> Proof {
        match self.0.get(killer) {
            Some(KillBasis::Direct) => Proof::Proven,
            Some(KillBasis::Error(id)) => proof_of(*id),
            None => Proof::Open,
        }
    }
}

/// What the runs of an attempt show about a kill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum KillState {
    /// The killers that the runs observed. Empty when no test failed.
    Observed(KillRecord),
    /// A run observed a kill, and the run ended before a control run could
    /// decide about it.
    Unchecked,
    /// The control run of a kill did not pass.
    Refuted,
    /// No covering test passes with no active mutant any more, so the mutant
    /// did not run.
    NoTest,
}

impl KillState {
    pub(super) const NONE: Self = Self::Observed(KillRecord::new());

    fn into_record(self) -> KillRecord {
        match self {
            Self::Observed(record) => record,
            Self::Unchecked | Self::Refuted | Self::NoTest => KillRecord::new(),
        }
    }

    /// The state of a job with a run in more than one part. `self` is the
    /// state of the part that decides the status, `status`. Each other part
    /// that killed the mutant adds its killers.
    pub(super) fn with_parts<'a>(
        self,
        status: MutantStatus,
        killed: impl Iterator<Item = &'a Self>,
    ) -> Self {
        if status != MutantStatus::Killed {
            return self;
        }
        let mut record = self.into_record();
        for part in killed {
            record.merge(part.clone().into_record());
        }
        Self::Observed(record)
    }
}

/// The failing tests of a result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Killers {
    pub killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count.
    pub killing_tests: Vec<String>,
    /// True only for exact requested membership with terminal pass or fail results.
    pub is_matrix_complete: bool,
}

/// The kill that a run observed, before the control runs decide about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillClaim {
    killers: Killers,
    record: KillRecord,
    /// True when an earlier run of the edit passed. The runs then disagree, so
    /// a proven kill gives `flaky`.
    is_after_pass: bool,
}

/// A kill whose killers have a proof. Only this module creates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenKill(Killers);

/// A killer of a claim, and what the control runs show about it. `None` stands
/// for a kill that names no test.
type Candidate = (Option<String>, Proof);

impl KillClaim {
    pub(super) const fn new(killers: Killers, record: KillRecord) -> Self {
        Self {
            killers,
            record,
            is_after_pass: false,
        }
    }

    pub(super) const fn killers(&self) -> &Killers {
        &self.killers
    }

    /// The killers of the claim: the killer that the result names, then each
    /// other test that failed.
    fn candidates(&self, proof_of: &impl Fn(KillId) -> Proof) -> Vec<Candidate> {
        let mut candidates: Vec<Candidate> = Vec::new();
        if self.killers.killed_by.is_none() {
            candidates.push((None, self.unnamed_proof(proof_of)));
        }
        let recorded = self.record.0.keys().filter_map(Killer::test);
        for test in self
            .killers
            .killed_by
            .iter()
            .chain(&self.killers.killing_tests)
            .chain(recorded)
        {
            if !candidates
                .iter()
                .any(|(known, _)| known.as_ref() == Some(test))
            {
                let proof = self.record.proof(&Killer::Test(test.clone()), proof_of);
                candidates.push((Some(test.clone()), proof));
            }
        }
        candidates
    }

    /// The proof of a kill that names no test. An error with no known file can
    /// come from each file of the record, so each of them needs its proof.
    fn unnamed_proof(&self, proof_of: &impl Fn(KillId) -> Proof) -> Proof {
        let proofs: Vec<Proof> = self
            .record
            .0
            .keys()
            .filter(|killer| killer.test().is_none())
            .map(|killer| self.record.proof(killer, proof_of))
            .collect();
        if proofs.contains(&Proof::Failed) {
            Proof::Failed
        } else if proofs.is_empty() || proofs.contains(&Proof::Open) {
            Proof::Open
        } else {
            Proof::Proven
        }
    }

    /// The tests of the claim that also failed in a control run.
    pub(super) fn failed_tests(&self, proof_of: impl Fn(KillId) -> Proof) -> Vec<String> {
        self.candidates(&proof_of)
            .into_iter()
            .filter(|(_, proof)| *proof == Proof::Failed)
            .filter_map(|(test, _)| test)
            .collect()
    }

    /// The verdict of the claim. `proof_of` gives what the control runs show
    /// about an `error` kill. One proven killer is sufficient, and the result
    /// then names only the proven killers. A proven kill after a pass is
    /// `flaky`.
    pub(super) fn judge(self, proof_of: impl Fn(KillId) -> Proof) -> MutantVerdict {
        let candidates = self.candidates(&proof_of);
        let has = |wanted: Proof| candidates.iter().any(|(_, proof)| *proof == wanted);
        if has(Proof::Proven) {
            if self.is_after_pass {
                return MutantVerdict::without_killer(MutantStatus::Flaky);
            }
            let killers = self
                .killers
                .only(&candidates, |proof| proof == Proof::Proven);
            return MutantVerdict::Settled(SettledVerdict::Killed(ProvenKill(killers)));
        }
        if has(Proof::Open) {
            let killers = self.killers.only(&candidates, |proof| proof == Proof::Open);
            return MutantVerdict::Unproven(UnprovenKill::Unchecked(Self { killers, ..self }));
        }
        MutantVerdict::Unproven(UnprovenKill::Refuted)
    }

    /// The proven kill of the claim, when each killer that the result names has
    /// a proof.
    pub(super) fn prove_all(&self, proof_of: impl Fn(KillId) -> Proof) -> Option<SettledVerdict> {
        match self.clone().judge(proof_of) {
            MutantVerdict::Settled(verdict @ SettledVerdict::Killed(_))
                if *verdict.killers() == self.killers =>
            {
                Some(verdict)
            }
            _ => None,
        }
    }
}

impl Killers {
    /// These killers with only the `candidates` whose proof `takes` accepts. A
    /// list without one of its killers is no complete matrix.
    fn only(&self, candidates: &[Candidate], takes: impl Fn(Proof) -> bool) -> Self {
        let taken = |test: Option<&String>| {
            candidates
                .iter()
                .any(|(known, proof)| known.as_ref() == test && takes(*proof))
        };
        let killed_by = if taken(self.killed_by.as_ref()) {
            self.killed_by.clone()
        } else {
            candidates
                .iter()
                .find(|(_, proof)| takes(*proof))
                .and_then(|(test, _)| test.clone())
        };
        let mut killing_tests = self.killing_tests.clone();
        killing_tests.retain(|test| taken(Some(test)));
        Self {
            is_matrix_complete: self.is_matrix_complete
                && killed_by == self.killed_by
                && killing_tests.len() == self.killing_tests.len(),
            killed_by,
            killing_tests,
        }
    }
}

/// A verdict other than `killed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotKilled {
    status: MutantStatus,
    killers: Killers,
}

/// A verdict that a store can keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettledVerdict {
    Killed(ProvenKill),
    NotKilled(NotKilled),
}

impl SettledVerdict {
    /// The verdict of an entry of the result cache or the journal. Both accept
    /// only a [`SettledVerdict`], so a stored kill had its proof at the time of
    /// the write.
    #[must_use]
    pub fn from_store(status: MutantStatus, killers: Killers) -> Self {
        if status == MutantStatus::Killed {
            Self::Killed(ProvenKill(killers))
        } else {
            Self::NotKilled(NotKilled { status, killers })
        }
    }

    #[must_use]
    pub const fn status(&self) -> MutantStatus {
        match self {
            Self::Killed(_) => MutantStatus::Killed,
            Self::NotKilled(verdict) => verdict.status,
        }
    }

    #[must_use]
    pub const fn killers(&self) -> &Killers {
        match self {
            Self::Killed(ProvenKill(killers)) | Self::NotKilled(NotKilled { killers, .. }) => {
                killers
            }
        }
    }
}

/// A kill with no proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnprovenKill {
    /// No control run decided about it, so the status is `pending`.
    Unchecked(KillClaim),
    /// No killer passed in its control run with no active mutant.
    Refuted,
}

/// The verdict of one mutant or one edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutantVerdict {
    Settled(SettledVerdict),
    Unproven(UnprovenKill),
    /// No covering test passes with no active mutant any more, so the mutant
    /// did not run.
    NoTest,
}

static NO_KILLERS: Killers = Killers {
    killed_by: None,
    killing_tests: Vec::new(),
    is_matrix_complete: false,
};

impl MutantVerdict {
    /// The verdict of a run with `status`. A `killed` run gives a claim. A
    /// kill whose test then has no pass without the mutant is refuted, also
    /// when no covering test is left.
    pub(super) fn observed(status: MutantStatus, killers: Killers, kill: KillState) -> Self {
        match (status, kill) {
            (MutantStatus::Killed, kill) => Self::Unproven(UnprovenKill::Unchecked(
                KillClaim::new(killers, kill.into_record()),
            )),
            (MutantStatus::Pending, KillState::Unchecked) => Self::Unproven(
                UnprovenKill::Unchecked(KillClaim::new(Killers::default(), KillRecord::new())),
            ),
            (MutantStatus::Pending, KillState::NoTest) => Self::NoTest,
            (MutantStatus::RuntimeError, KillState::Refuted | KillState::NoTest) => {
                Self::Unproven(UnprovenKill::Refuted)
            }
            (status, _) => Self::Settled(SettledVerdict::NotKilled(NotKilled { status, killers })),
        }
    }

    /// A verdict with no killer.
    pub(super) fn without_killer(status: MutantStatus) -> Self {
        Self::observed(status, Killers::default(), KillState::NONE)
    }

    /// The verdict of a kill in a run after a pass of the same edit.
    pub(super) fn after_pass(mut self) -> Self {
        if let Self::Unproven(UnprovenKill::Unchecked(claim)) = &mut self {
            claim.is_after_pass = true;
        }
        self
    }

    #[must_use]
    pub const fn status(&self) -> MutantStatus {
        match self {
            Self::Settled(verdict) => verdict.status(),
            Self::Unproven(UnprovenKill::Unchecked(_)) | Self::NoTest => MutantStatus::Pending,
            Self::Unproven(UnprovenKill::Refuted) => MutantStatus::RuntimeError,
        }
    }

    /// The status and the killers that the runs observed, for the decisions
    /// before the control runs end.
    pub(super) fn observed_run(&self) -> (MutantStatus, &Killers) {
        match self {
            Self::Unproven(UnprovenKill::Unchecked(claim)) => {
                (MutantStatus::Killed, &claim.killers)
            }
            verdict => (verdict.status(), verdict.killers()),
        }
    }

    /// Why the verdict is `pending`, when a kill or a lost test is the cause.
    #[must_use]
    pub const fn pending_cause(&self) -> Option<PendingCause> {
        match self {
            Self::Unproven(UnprovenKill::Unchecked(_)) => Some(PendingCause::UncheckedKill),
            Self::NoTest => Some(PendingCause::NoTest),
            Self::Settled(_) | Self::Unproven(UnprovenKill::Refuted) => None,
        }
    }

    #[must_use]
    pub fn killers(&self) -> &Killers {
        match self {
            Self::Settled(verdict) => verdict.killers(),
            Self::Unproven(_) | Self::NoTest => &NO_KILLERS,
        }
    }

    /// The claim that the control runs must still judge.
    pub(super) const fn claim(&self) -> Option<&KillClaim> {
        match self {
            Self::Unproven(UnprovenKill::Unchecked(claim)) => Some(claim),
            Self::Settled(_) | Self::Unproven(UnprovenKill::Refuted) | Self::NoTest => None,
        }
    }
}

/// Why a mutant that is not over a limit is `pending`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingCause {
    /// A test killed the mutant with an error, and the run ended before a
    /// control run of the test.
    UncheckedKill,
    /// No covering test passes with no active mutant any more.
    NoTest,
}

/// The accessors of a result with a verdict.
macro_rules! verdict_accessors {
    ($type:ty) => {
        impl $type {
            #[must_use]
            pub const fn status(&self) -> fallow_output::MutantStatus {
                self.verdict.status()
            }

            #[must_use]
            pub fn killed_by(&self) -> Option<&String> {
                self.verdict.killers().killed_by.as_ref()
            }

            /// All observed failing tests, sorted. Timeouts do not count.
            #[must_use]
            pub fn killing_tests(&self) -> &[String] {
                &self.verdict.killers().killing_tests
            }

            /// True only for exact requested membership with terminal pass or
            /// fail results.
            #[must_use]
            pub fn is_matrix_complete(&self) -> bool {
                self.verdict.killers().is_matrix_complete
            }
        }
    };
}
pub(super) use verdict_accessors;
