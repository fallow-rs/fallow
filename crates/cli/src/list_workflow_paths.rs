//! `fallow project info --workflow-paths`: the runtime imports that the path
//! filter of a GitHub Actions workflow misses.
//!
//! Stdout carries the filters with a gap. The counts and the notes go to
//! stderr.

use std::process::ExitCode;

use fallow_output::{
    MissedWorkflowFileOutput, WorkflowFilterSkipReason, WorkflowPathGapOutput,
    WorkflowPathsListing, display_text,
};

use super::ListOptions;
use crate::report::sink::stdoutln;

/// The most files that the human report shows for one filter.
const MAX_FILES: usize = 5;

/// Check the workflow path filters of the project.
pub(super) fn collect(
    opts: &ListOptions<'_>,
    session: &fallow_engine::programmatic::AnalysisSession,
) -> Result<WorkflowPathsListing, ExitCode> {
    // GitHub reads the workflows and the changed paths from the root of the
    // repository, so a project below it has other paths than the filters.
    if let Some(toplevel) = crate::base_worktree::git_toplevel(opts.root)
        && dunce::canonicalize(opts.root).is_ok_and(|root| root != toplevel)
    {
        return Err(crate::error::emit_input_error(
            &format!(
                "project info --workflow-paths needs the root of the git repository, because GitHub workflow filters use paths from there. Run it with --root {}",
                toplevel.display()
            ),
            opts.output,
        ));
    }
    fallow_engine::workflow_paths::workflow_paths_for_session(session).map_err(|err| {
        crate::error::emit_input_error(&format!("Analysis error: {err}"), opts.output)
    })
}

/// Print the filters with a gap on stdout, everything else on stderr.
pub(super) fn print_human(listing: &WorkflowPathsListing) {
    if listing.filter_count == 0 && listing.skipped.is_empty() {
        errln!("No path filters in .github/workflows");
        return;
    }
    errln!(
        "{} workflow path {}: {} with a gap, {} skipped",
        listing.filter_count,
        if listing.filter_count == 1 {
            "filter"
        } else {
            "filters"
        },
        listing.gaps.len(),
        listing.skipped.len()
    );
    for gap in &listing.gaps {
        print_gap(gap);
    }
    print_skipped(listing);
    if !listing.gaps.is_empty() {
        errln!(
            "For the events in parentheses, a change of only these files does not start the workflow. Add their directories to the filter, or put `# fallow-ignore-next-line workflow-path-gap` on the line before it. This check is advisory."
        );
    }
}

fn print_gap(gap: &WorkflowPathGapOutput) {
    let heading = format!(
        "{}:{} ({}) misses {} of {} files that its code imports from outside the matching pattern",
        gap.workflow,
        gap.line,
        gap.events.join(", "),
        gap.missed_count,
        gap.covered_count + gap.missed_count
    );
    stdoutln!("{}", display_text(&heading));
    for MissedWorkflowFileOutput { path, imported_by } in shown_files(&gap.missed_files) {
        stdoutln!(
            "  {}",
            display_text(&format!("{path} (imported by {imported_by})"))
        );
    }
    let hidden = gap.missed_count.saturating_sub(MAX_FILES);
    if hidden > 0 {
        stdoutln!(
            "  ... and {hidden} more {}; run with --format json to see them",
            plural(hidden)
        );
    }
    if gap.transitive_missed_count > 0 {
        stdoutln!(
            "  These load {} more {} that the filter does not select",
            gap.transitive_missed_count,
            plural(gap.transitive_missed_count)
        );
    }
}

/// The files to show, one per directory before a second file of a directory,
/// so a large directory does not hide the others.
fn shown_files(files: &[MissedWorkflowFileOutput]) -> Vec<&MissedWorkflowFileOutput> {
    let mut seen = rustc_hash::FxHashSet::default();
    let (first, rest): (Vec<_>, Vec<_>) = files.iter().partition(|file| {
        seen.insert(
            file.path
                .rsplit_once('/')
                .map_or("", |(directory, _)| directory),
        )
    });
    let mut shown: Vec<_> = first.into_iter().chain(rest).take(MAX_FILES).collect();
    shown.sort_by(|a, b| a.path.cmp(&b.path));
    shown
}

fn print_skipped(listing: &WorkflowPathsListing) {
    for (reason, text) in [
        (
            WorkflowFilterSkipReason::Narrow,
            "narrow: the filter misses at least as many of these files as it selects",
        ),
        (
            WorkflowFilterSkipReason::ExcludedByPattern,
            "excluded: a `!` or `paths-ignore` pattern matches each missed import",
        ),
        (
            WorkflowFilterSkipReason::Suppressed,
            "suppressed: a comment accepts the filter",
        ),
        (
            WorkflowFilterSkipReason::UnsupportedPattern,
            "unsupported: the GitHub documentation does not define a pattern",
        ),
        (
            WorkflowFilterSkipReason::InvalidFilter,
            "invalid: GitHub does not accept the filter",
        ),
        (
            WorkflowFilterSkipReason::InvalidYaml,
            "unreadable: the workflow file is not valid YAML",
        ),
        (
            WorkflowFilterSkipReason::TagsOnly,
            "without effect: GitHub does not read path filters for a push of a tag",
        ),
    ] {
        let rows: Vec<_> = listing
            .skipped
            .iter()
            .filter(|row| row.reason == reason)
            .collect();
        if rows.is_empty() {
            continue;
        }
        errln!("Skipped {} {text}", rows.len());
        // A filter that fallow cannot read or that has no effect needs a repair, so name it.
        if matches!(
            reason,
            WorkflowFilterSkipReason::UnsupportedPattern
                | WorkflowFilterSkipReason::InvalidFilter
                | WorkflowFilterSkipReason::InvalidYaml
                | WorkflowFilterSkipReason::TagsOnly
        ) {
            for row in rows {
                let line = row.line.map_or(String::new(), |line| format!(":{line}"));
                errln!("  {}", display_text(&format!("{}{line}", row.workflow)));
            }
        }
    }
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "file" } else { "files" }
}
