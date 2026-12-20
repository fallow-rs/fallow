//! Render the verifier decisions for the terminal.
use super::{SecuritySurvivorsOutput, plural, push_survivor_group};
use std::fmt::Write as _;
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
