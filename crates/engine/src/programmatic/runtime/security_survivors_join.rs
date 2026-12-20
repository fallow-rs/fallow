//! The join of `fallow security survivors`: each verifier verdict is matched
//! to its candidates, and the kept candidates form the output.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use fallow_output::{
    SecuritySurvivor, SecuritySurvivorsOutput, SecuritySurvivorsSchemaVersion,
    SecuritySurvivorsSummary, SecurityVerifierVerdict, SecurityVerifierVerdictStatus,
};
use fallow_types::envelope::{ElapsedMs, ToolVersion};
use fallow_types::results::SecurityFinding;

use super::survivors_input::{
    CandidateInput, load_candidate_map, load_verdicts, resolve_verdict_candidate,
    unknown_verdict_message,
};
/// Input reports for the verifier join.
pub struct SecuritySurvivorsOptions<'a> {
    /// Raw security candidate report.
    pub candidates: &'a std::path::Path,
    /// Verifier decisions keyed by candidate or group.
    pub verdicts: &'a std::path::Path,
    /// Observe the joined result count even when the review is incomplete.
    pub note_result_count: Option<&'a dyn Fn(usize)>,
    /// Reject a partial review.
    pub require_verdict_for_each_candidate: bool,
}

/// Join the two reports and check the requested verdict coverage.
///
/// # Errors
/// Returns an input diagnostic for missing, invalid or inconsistent reports.
pub fn run_survivors(
    opts: &SecuritySurvivorsOptions<'_>,
) -> super::ProgrammaticResult<SecuritySurvivorsOutput> {
    let output = build_survivors_output(opts, Instant::now()).map_err(super::input_error)?;
    if let Some(note_count) = opts.note_result_count {
        note_count(output.summary.survivors + output.summary.needs_human_review);
    }
    let missing = output.summary.unverdicted;
    if opts.require_verdict_for_each_candidate && missing != 0 {
        return Err(super::input_error(format!(
            "Verifier verdict file is missing verdicts for {missing} candidate{}.",
            if missing == 1 { "" } else { "s" }
        )));
    }
    Ok(output)
}

fn build_survivors_output(
    opts: &SecuritySurvivorsOptions<'_>,
    started: Instant,
) -> Result<SecuritySurvivorsOutput, String> {
    let CandidateInput {
        candidates,
        stable_ids,
        group_ids,
        workspace_diagnostics,
    } = load_candidate_map(opts.candidates)?;
    let verdicts = load_verdicts(opts.verdicts)?;
    let mut seen = BTreeSet::new();
    let mut survivors = BTreeMap::new();
    let mut needs_human_review = BTreeMap::new();
    let mut dismissed = 0;
    let mut record = |verdict: &SecurityVerifierVerdict, finding_id: &String| {
        let Some(candidate) = candidates.get(finding_id) else {
            return;
        };
        match verdict.verdict {
            SecurityVerifierVerdictStatus::Survivor => {
                survivors.insert(
                    finding_id.clone(),
                    survivor_from_verdict(verdict, candidate),
                );
            }
            SecurityVerifierVerdictStatus::Dismissed => dismissed += 1,
            SecurityVerifierVerdictStatus::NeedsHumanReview => {
                needs_human_review.insert(
                    finding_id.clone(),
                    survivor_from_verdict(verdict, candidate),
                );
            }
        }
    };

    // A verdict for one candidate wins over a verdict for its group, so the
    // group verdicts apply after every candidate verdict.
    let mut group_verdicts = Vec::new();
    for verdict in &verdicts {
        validate_verdict(verdict)?;
        let Some((finding_id, _)) =
            resolve_verdict_candidate(&candidates, &stable_ids, &verdict.finding_id)
        else {
            if let Some(members) = group_ids.get(&verdict.finding_id) {
                group_verdicts.push((verdict, members));
                continue;
            }
            return Err(unknown_verdict_message(&verdict.finding_id, &stable_ids));
        };
        if !seen.insert(finding_id.clone()) {
            return Err(format!(
                "Verifier verdict file has duplicate verdict for finding_id `{finding_id}`."
            ));
        }
        record(verdict, finding_id);
    }
    let mut seen_groups = BTreeSet::new();
    for (verdict, members) in group_verdicts {
        if !seen_groups.insert(verdict.finding_id.as_str()) {
            return Err(format!(
                "Verifier verdict file has duplicate verdict for stable_group_id `{}`.",
                verdict.finding_id
            ));
        }
        for finding_id in members {
            if seen.insert(finding_id.clone()) {
                record(verdict, finding_id);
            }
        }
    }

    let unverdicted = candidates.len().saturating_sub(seen.len());

    Ok(SecuritySurvivorsOutput {
        schema_version: SecuritySurvivorsSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        elapsed_ms: ElapsedMs(started.elapsed().as_millis() as u64),
        workspace_diagnostics,
        summary: SecuritySurvivorsSummary {
            candidates: candidates.len(),
            verdicts: verdicts.len(),
            survivors: survivors.len(),
            dismissed,
            needs_human_review: needs_human_review.len(),
            unverdicted,
        },
        survivors,
        needs_human_review,
    })
}

fn validate_verdict(verdict: &SecurityVerifierVerdict) -> Result<(), String> {
    if verdict.schema_version != "fallow-security-verdict/v1" {
        return Err(format!(
            "Verifier verdict for finding_id `{}` must use schema_version `fallow-security-verdict/v1`.",
            verdict.finding_id
        ));
    }
    if verdict.finding_id.is_empty() {
        return Err("Verifier verdict contains an empty finding_id.".to_owned());
    }
    Ok(())
}

fn survivor_from_verdict(
    verdict: &SecurityVerifierVerdict,
    candidate: &SecurityFinding,
) -> SecuritySurvivor {
    SecuritySurvivor {
        finding_id: candidate.finding_id.clone(),
        verdict: verdict.verdict,
        reason: verdict.reason.clone(),
        rationale: verdict.rationale.clone(),
        confidence: verdict.confidence.clone(),
        impact: verdict.impact.clone(),
        fix_direction: verdict.fix_direction.clone(),
        candidate: candidate.clone(),
    }
}
