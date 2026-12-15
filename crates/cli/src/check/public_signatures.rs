//! The public signature evidence of a check run, for the audit review brief.

use std::path::{Path, PathBuf};

use fallow_engine::programmatic::PublicApiEntryPoints;
use fallow_engine::programmatic::public_signature_coverage::{
    PublicSignatureSide, public_signature_side, signature_query_paths,
};

/// The public signature evidence of one check run.
#[derive(Debug)]
pub enum PublicApiSignatures {
    /// The run did not ask for signatures, or it ran without type-aware
    /// analysis.
    Absent,
    /// The companion failed the batch with the signature query, so the run
    /// sent the batch again without it. Each entry point then has no
    /// signature data. A later run can get the evidence, so the audit base
    /// snapshot cache must not keep this run.
    FellBack(PublicSignatureSide),
    /// The evidence of each published entry point.
    Collected(PublicSignatureSide),
}

impl PublicApiSignatures {
    /// The evidence of a type-aware run that asked for the signatures of
    /// `query_paths`. A run without an outcome has no signature data for any
    /// entry point.
    pub(super) fn from_outcome(
        outcome: Option<&mut fallow_type_aware::SemanticDeadCodeOutcome>,
        query_paths: Option<&[PathBuf]>,
        entry_points: &PublicApiEntryPoints,
        root: &Path,
    ) -> Self {
        let Some(query_paths) = query_paths else {
            return Self::Absent;
        };
        let fell_back = outcome
            .as_ref()
            .is_some_and(|outcome| outcome.public_signatures_fell_back);
        let evidence = outcome.and_then(|outcome| outcome.public_signatures.take());
        let side = public_signature_side(root, entry_points, query_paths, evidence);
        if fell_back {
            Self::FellBack(side)
        } else {
            Self::Collected(side)
        }
    }

    /// The evidence when the type-aware pass failed and degraded under
    /// `best-effort`. Marks the run as fallen back so the audit base snapshot
    /// cache does not persist the transient outage.
    pub(super) fn from_degraded(
        query_paths: Option<&[PathBuf]>,
        entry_points: &PublicApiEntryPoints,
        root: &Path,
    ) -> Self {
        let Some(query_paths) = query_paths else {
            return Self::Absent;
        };
        Self::FellBack(public_signature_side(root, entry_points, query_paths, None))
    }

    /// The signature evidence, if the run asked for it.
    pub const fn side(&self) -> Option<&PublicSignatureSide> {
        match self {
            Self::Collected(side) | Self::FellBack(side) => Some(side),
            Self::Absent => None,
        }
    }

    /// Whether the signature query fell back.
    pub const fn fell_back(&self) -> bool {
        matches!(self, Self::FellBack(_))
    }
}

/// The paths of the signature query, when the run asks for signatures.
pub(super) fn query_paths(
    requested: bool,
    entry_points: &PublicApiEntryPoints,
) -> Option<Vec<PathBuf>> {
    requested.then(|| signature_query_paths(entry_points))
}
