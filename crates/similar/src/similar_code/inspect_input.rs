//! Bounded inputs for similar-code inspection and review.

use std::io::Read as _;
use std::path::Path;

use fallow_engine::programmatic::{AnalysisOptions, SimilarCodeInspectOptions};
use fallow_output::{SimilarCodeCandidateSnapshot, SimilarCodeInspectOutput};

use super::{
    MAX_REVIEW_INPUT_BYTES, candidate_input_error, inspect_similar_code, parse_candidate_document,
};
use crate::ProgrammaticResult;

/// Maximum byte count for a discovery document or inline snapshot.
pub const MAX_CANDIDATE_INPUT_BYTES: u64 = MAX_REVIEW_INPUT_BYTES as u64;

/// The candidate source for a read-only inspection.
#[derive(Debug, Clone, Copy)]
pub enum SimilarCodeInspectInput<'a> {
    /// A discovery report with one or more candidates.
    Candidates(&'a Path),
    /// A single JSON snapshot from a previous discovery call.
    Snapshot(&'a [u8]),
}

/// Inspect the requested candidate without model inference.
///
/// # Errors
///
/// Reject oversized or invalid input, an ID mismatch, or stale source.
pub fn inspect_similar_code_input(
    analysis: AnalysisOptions,
    candidate_id: &str,
    input: SimilarCodeInspectInput<'_>,
) -> ProgrammaticResult<SimilarCodeInspectOutput> {
    let snapshot = match input {
        SimilarCodeInspectInput::Candidates(path) => select_similar_code_candidate_snapshot(
            &read_bounded_candidate_file(path)?,
            candidate_id,
        )?,
        SimilarCodeInspectInput::Snapshot(bytes) => {
            parse_similar_code_candidate_snapshot(bytes, candidate_id)?
        }
    };
    inspect_similar_code(&SimilarCodeInspectOptions { analysis, snapshot })
}

/// Read a discovery document for inspection or review.
///
/// # Errors
///
/// Reject unreadable files and documents larger than 16 MiB.
pub fn read_bounded_candidate_file(path: &Path) -> ProgrammaticResult<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(|error| {
        candidate_input_error(format!("failed to read {}: {error}", path.display()))
    })?;
    let metadata = file.metadata().map_err(|error| {
        candidate_input_error(format!("failed to inspect {}: {error}", path.display()))
    })?;
    if metadata.len() > MAX_CANDIDATE_INPUT_BYTES {
        return Err(candidate_input_error(
            "similar-code candidate input exceeded the 16 MiB limit",
        ));
    }

    let mut bytes = Vec::new();
    file.take(MAX_CANDIDATE_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            candidate_input_error(format!("failed to read {}: {error}", path.display()))
        })?;
    if bytes.len() as u64 > MAX_CANDIDATE_INPUT_BYTES {
        return Err(candidate_input_error(
            "similar-code candidate input exceeded the 16 MiB limit",
        ));
    }
    Ok(bytes)
}

/// Select one bounded candidate snapshot from raw discovery JSON.
///
/// # Errors
///
/// Returns an error for oversized or malformed discovery JSON, duplicate
/// candidate identities, or an unknown requested candidate.
pub fn select_similar_code_candidate_snapshot(
    candidate_json: &[u8],
    candidate_id: &str,
) -> ProgrammaticResult<SimilarCodeCandidateSnapshot> {
    if candidate_json.len() > MAX_REVIEW_INPUT_BYTES {
        return Err(candidate_input_error(
            "similar-code candidate input exceeded the 16 MiB limit",
        ));
    }
    if candidate_id.trim().is_empty() {
        return Err(candidate_input_error("candidate_id must not be empty"));
    }
    let raw = parse_candidate_document(candidate_json).map_err(|error| {
        candidate_input_error(format!(
            "invalid similar-code candidate document: {}",
            error.message
        ))
    })?;
    let mut candidates = raw
        .candidates
        .into_iter()
        .filter(|candidate| candidate.candidate_id == candidate_id);
    let candidate = candidates.next().ok_or_else(|| {
        candidate_input_error("candidate_id was not present in the discovery document")
    })?;
    if candidates.next().is_some() {
        return Err(candidate_input_error(
            "candidate document contains duplicate candidate_id values",
        ));
    }
    Ok(SimilarCodeCandidateSnapshot {
        schema_version: raw.schema_version,
        generation: raw.generation,
        candidate,
        completion: raw.completion,
        diagnostics: raw.diagnostics,
    })
}

/// Validate one inline bounded candidate snapshot.
///
/// # Errors
///
/// Returns an error for oversized, malformed, or identity-mismatched input.
pub fn parse_similar_code_candidate_snapshot(
    snapshot_json: &[u8],
    candidate_id: &str,
) -> ProgrammaticResult<SimilarCodeCandidateSnapshot> {
    if snapshot_json.len() > MAX_REVIEW_INPUT_BYTES {
        return Err(candidate_input_error(
            "similar-code candidate snapshot exceeded the 16 MiB limit",
        ));
    }
    let snapshot: SimilarCodeCandidateSnapshot = serde_json::from_slice(snapshot_json)
        .map_err(|error| candidate_input_error(format!("invalid candidate snapshot: {error}")))?;
    if candidate_id.trim().is_empty() || snapshot.candidate.candidate_id != candidate_id {
        return Err(candidate_input_error(
            "candidate snapshot identity does not match candidate_id",
        ));
    }
    Ok(snapshot)
}
