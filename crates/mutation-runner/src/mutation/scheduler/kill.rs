//! The verdict of a mutant, and the proof that a `killed` verdict needs.
//!
//! A mutant run only observes that a test failed. The failure can also come
//! from the host, so a run gives a [`KillClaim`]: the killers, and for each of
//! them the reason why it counts. [`KillClaim::judge`] compares the claim with
//! the control runs, and only a claim with a proof becomes a [`ProvenKill`].
//!
//! The result cache and the journal accept a [`SettledVerdict`]. Its `killed`
//! variant holds a [`ProvenKill`], and no code outside this module can create
//! one. So a kill that no check saw cannot get into a store.

use std::collections::BTreeMap;

use fallow_output::MutantStatus;

/// What ended a run in a kill.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Killer {
    Test(String),
    /// An error of this test file outside its tests.
    File(String),
    /// The run named no test and no error.
    Run,
}

impl Killer {
    pub(super) const fn test(&self) -> Option<&String> {
        match self {
            Self::Test(test) => Some(test),
            Self::File(_) | Self::Run => None,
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

    pub(super) fn killers(&self) -> impl Iterator<Item = &Killer> {
        self.0.keys()
    }

    /// The tests that threw an error.
    pub(super) fn error_tests(&self) -> impl Iterator<Item = &String> {
        self.0
            .iter()
            .filter(|(_, basis)| matches!(basis, KillBasis::Error(_)))
            .filter_map(|(killer, _)| killer.test())
    }

    fn proof(&self, killer: &Killer, proof_of: &impl Fn(KillId) -> Proof) -> Proof {
        match self.0.get(killer) {
            Some(KillBasis::Direct) => Proof::Proven,
            Some(KillBasis::Error(id)) => proof_of(*id),
            None => Proof::Open,
        }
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

impl Killers {
    /// Removes `tests`. False, with no change, when no killer is left. A list
    /// without one of its killers is no complete matrix.
    pub(super) fn remove(&mut self, tests: &[String]) -> bool {
        let is_kept = |test: &String| !tests.contains(test);
        let first = self
            .killed_by
            .iter()
            .chain(self.killing_tests.iter())
            .find(|test| is_kept(test))
            .cloned();
        if first.is_none() {
            return false;
        }
        self.killed_by = first;
        self.killing_tests.retain(is_kept);
        self.is_matrix_complete = false;
        true
    }
}

/// The kill that a run observed, before the control runs decide about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillClaim {
    killers: Killers,
    record: KillRecord,
}

/// A kill whose killers have a proof. Only this module creates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenKill(Killers);

impl KillClaim {
    pub(super) const fn new(killers: Killers, record: KillRecord) -> Self {
        Self { killers, record }
    }

    /// Each killer that the result names, with its proof. A result with no
    /// killing test names the files of its errors.
    pub(super) fn proofs(&self, proof_of: impl Fn(KillId) -> Proof) -> Vec<(Killer, Proof)> {
        let named: Vec<Killer> = if self.killers.killed_by.is_some() {
            let mut tests: Vec<&String> = self
                .killers
                .killed_by
                .iter()
                .chain(&self.killers.killing_tests)
                .collect();
            tests.sort_unstable();
            tests.dedup();
            tests.into_iter().cloned().map(Killer::Test).collect()
        } else {
            let unnamed: Vec<Killer> = self
                .record
                .killers()
                .filter(|killer| killer.test().is_none())
                .cloned()
                .collect();
            if unnamed.is_empty() {
                vec![Killer::Run]
            } else {
                unnamed
            }
        };
        named
            .into_iter()
            .map(|killer| {
                let proof = self.record.proof(&killer, &proof_of);
                (killer, proof)
            })
            .collect()
    }

    /// The verdict of the claim. `proof_of` gives what the control runs show
    /// about an `error` kill. A failed killer does not count, and the other
    /// killers then decide.
    pub(super) fn judge(mut self, proof_of: impl Fn(KillId) -> Proof) -> MutantVerdict {
        let proofs = self.proofs(proof_of);
        if proofs.iter().any(|(_, proof)| *proof == Proof::Failed)
            && !self
                .killers
                .remove(&tests_with(&proofs, |proof| proof == Proof::Failed))
        {
            return MutantVerdict::Unproven(UnprovenKill::Refuted);
        }
        if proofs.iter().any(|(_, proof)| *proof == Proof::Open) {
            return MutantVerdict::Unproven(UnprovenKill::Unchecked(self));
        }
        MutantVerdict::Settled(SettledVerdict::Killed(ProvenKill(self.killers)))
    }

    /// [`Self::judge`] for a result that names only one killer. Each test of
    /// the record that threw can take its place.
    pub(super) fn judge_any(mut self, proof_of: impl Fn(KillId) -> Proof) -> MutantVerdict {
        let Some(first) = self.killers.killed_by.clone() else {
            return self.judge(proof_of);
        };
        let others = self.record.error_tests().filter(|test| **test != first);
        let tests: Vec<(String, Proof)> = std::iter::once(&first)
            .chain(others)
            .map(|test| {
                let proof = self.record.proof(&Killer::Test(test.clone()), &proof_of);
                (test.clone(), proof)
            })
            .collect();
        let find = |wanted: Proof| {
            tests
                .iter()
                .find(|(_, proof)| *proof == wanted)
                .map(|(test, _)| test.clone())
        };
        if let Some(proven) = find(Proof::Proven) {
            self.killers.killed_by = Some(proven);
            return MutantVerdict::Settled(SettledVerdict::Killed(ProvenKill(self.killers)));
        }
        match find(Proof::Open) {
            Some(open) => {
                self.killers.killed_by = Some(open);
                MutantVerdict::Unproven(UnprovenKill::Unchecked(self))
            }
            None => MutantVerdict::Unproven(UnprovenKill::Refuted),
        }
    }
}

/// The tests of `proofs` whose proof `takes` accepts.
pub(super) fn tests_with(proofs: &[(Killer, Proof)], takes: impl Fn(Proof) -> bool) -> Vec<String> {
    proofs
        .iter()
        .filter(|(_, proof)| takes(*proof))
        .filter_map(|(killer, _)| killer.test().cloned())
        .collect()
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
    /// No control run decided about it.
    Unchecked(KillClaim),
    /// Each killer also fails with no active mutant.
    Refuted,
}

/// The verdict of one mutant or one edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutantVerdict {
    Settled(SettledVerdict),
    Unproven(UnprovenKill),
}

static NO_KILLERS: Killers = Killers {
    killed_by: None,
    killing_tests: Vec::new(),
    is_matrix_complete: false,
};

impl MutantVerdict {
    /// The verdict of a run with `status`. A `killed` run gives a claim.
    pub(super) fn observed(status: MutantStatus, killers: Killers, record: KillRecord) -> Self {
        if status == MutantStatus::Killed {
            Self::Unproven(UnprovenKill::Unchecked(KillClaim::new(killers, record)))
        } else {
            Self::Settled(SettledVerdict::NotKilled(NotKilled { status, killers }))
        }
    }

    /// A verdict with no killer.
    pub(super) fn without_killer(status: MutantStatus) -> Self {
        Self::observed(status, Killers::default(), KillRecord::default())
    }

    #[must_use]
    pub const fn status(&self) -> MutantStatus {
        match self {
            Self::Settled(verdict) => verdict.status(),
            Self::Unproven(UnprovenKill::Unchecked(_)) => MutantStatus::Killed,
            Self::Unproven(UnprovenKill::Refuted) => MutantStatus::RuntimeError,
        }
    }

    #[must_use]
    pub fn killers(&self) -> &Killers {
        match self {
            Self::Settled(verdict) => verdict.killers(),
            Self::Unproven(UnprovenKill::Unchecked(claim)) => &claim.killers,
            Self::Unproven(UnprovenKill::Refuted) => &NO_KILLERS,
        }
    }

    /// The claim that the control runs must still judge.
    pub(super) const fn claim(&self) -> Option<&KillClaim> {
        match self {
            Self::Unproven(UnprovenKill::Unchecked(claim)) => Some(claim),
            Self::Settled(_) | Self::Unproven(UnprovenKill::Refuted) => None,
        }
    }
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
