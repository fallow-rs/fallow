//! The join of `fallow security survivors`: each verifier verdict is matched
//! to its candidates, and the kept candidates form the output. This module
//! also renders the human form of that output.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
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
use super::{SecuritySurvivorsOptions, push_survivor_group};
use crate::report::plural;

pub(super) fn build_survivors_output(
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
        schema_version: SecuritySurvivorsSchemaVersion::V2,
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

#[must_use]
pub(super) fn render_survivors_human(output: &SecuritySurvivorsOutput) -> String {
    let mut out = String::new();
    let s = &output.summary;
    let survivors = s.survivors;
    let _ = writeln!(
        out,
        "Security survivors: {survivors} verifier-retained candidate{}.",
        plural(survivors)
    );
    let covered = s.candidates.saturating_sub(s.unverdicted);
    let _ = writeln!(
        out,
        "Verdicts: {covered}/{} candidates covered, {} dismissed.",
        s.candidates, s.dismissed
    );
    if s.needs_human_review > 0 {
        let _ = writeln!(
            out,
            "Needs human review: {} candidate{}.",
            s.needs_human_review,
            plural(s.needs_human_review)
        );
    }
    if s.unverdicted > 0 {
        let _ = writeln!(
            out,
            "Unreviewed candidates: {} candidate{}.",
            s.unverdicted,
            plural(s.unverdicted)
        );
    }
    out.push_str(
        "Retained and human-review rows are verifier dispositions, not vulnerabilities proven by fallow.\n",
    );
    if s.unverdicted > 0 {
        out.push_str("Unreviewed candidates have no verifier disposition yet.\n");
    }

    if output.survivors.is_empty() && output.needs_human_review.is_empty() {
        if s.unverdicted > 0 {
            out.push_str("\nNo retained or human-review details to show yet.\n");
        } else {
            out.push_str("\nNo retained candidate details to show.\n");
        }
        return out;
    }

    push_survivor_group(&mut out, "Survivors", &output.survivors);
    push_survivor_group(&mut out, "Needs human review", &output.needs_human_review);
    out
}
