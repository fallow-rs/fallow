//! Cooperative cancellation of the programmatic analysis path.

use crate::programmatic::CombinedFlags;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::programmatic::AnalysisOptions;
use crate::programmatic::analysis_context::cancel_after_boundary;
use crate::programmatic::{CombinedOptions, DeadCodeOptions, FeatureFlagsOptions};
use fallow_output::ProgrammaticError;

use super::{combined::run_combined, dead_code::run_dead_code, feature_flags::run_feature_flags};

fn uncached_analysis(root: &Path, cancellation: Option<Arc<AtomicBool>>) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        // A cache hit can skip the parse loop, and with it the boundaries
        // that a cancelled run must reach.
        no_cache: true,
        cancellation,
        ..AnalysisOptions::default()
    }
}

fn dead_code_options(root: &Path, cancellation: Option<Arc<AtomicBool>>) -> DeadCodeOptions {
    DeadCodeOptions {
        analysis: uncached_analysis(root, cancellation),
        ..DeadCodeOptions::default()
    }
}

/// What a run that never started reports. Anything else means the analysis was
/// already under way when the token flipped.
const ENTRY_GUARD_STOP: &str = "analysis was cancelled before config load and file discovery";

const DEAD_CODE_STAGE: &str = "dead-code analysis";
const FLAGS_STAGE: &str = "feature-flag analysis";

fn assert_cancelled(error: &ProgrammaticError) {
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_CANCELLED"),
        "cancellation must carry its own code, got {error:?}"
    );
    assert_eq!(error.exit_code, 2);
}

/// Cancelling before the call short-circuits it. The assertion that matters is
/// the shape of the result: an empty report would read downstream as a project
/// with nothing wrong with it.
#[test]
fn a_cancelled_dead_code_run_fails_instead_of_reporting_an_empty_project() {
    let project = super::tests::dead_code_project();
    let root = project.path();

    let completed = run_dead_code(&dead_code_options(root, None)).expect("baseline analysis");
    assert!(
        !completed.results().unused_exports.is_empty(),
        "the fixture must have findings, so an empty report would be a plausible wrong answer"
    );

    let token = Arc::new(AtomicBool::new(true));
    let error = run_dead_code(&dead_code_options(root, Some(token)))
        .expect_err("a cancelled analysis must not return a report");
    assert_cancelled(&error);
    assert_eq!(
        error.message, ENTRY_GUARD_STOP,
        "a token set before the call must stop the run before it loads anything"
    );
}

#[test]
fn a_cancelled_combined_run_fails_instead_of_reporting_empty_sections() {
    let project = super::tests::dead_code_project();
    let token = Arc::new(AtomicBool::new(true));
    let error = run_combined(&CombinedOptions {
        analysis: uncached_analysis(project.path(), Some(token)),
        flags: CombinedFlags::ALL_DOMAINS
            .with(CombinedFlags::DEAD_CODE)
            .with(CombinedFlags::DUPLICATION)
            .with(CombinedFlags::HEALTH),
        ..CombinedOptions::default()
    })
    .expect_err("a cancelled combined analysis must not return sections");
    assert_cancelled(&error);
}

/// Cancelling an analysis that is already running stops it at a boundary it
/// had not reached, rather than letting it finish and discarding the result.
///
/// The token flips when the run passes its own `dead-code analysis` check, so
/// the run is under way whatever the speed of the host. The engine must then
/// stop at a later boundary. How much work a stop actually skips is asserted
/// where a counter for it exists, in `fallow_engine`'s
/// `a_cancelled_parse_stops_partway_and_leaves_no_truncated_cache_behind`,
/// which cancels a parse mid-flight and asserts on the module count.
#[test]
fn cancelling_a_running_analysis_stops_it_at_a_boundary_it_had_not_reached() {
    let project = super::tests::dead_code_project();
    let root = project.path();

    let completed = run_dead_code(&dead_code_options(root, None)).expect("baseline analysis");
    assert!(
        !completed.results().unused_exports.is_empty(),
        "the fixture must have findings, so an empty report would be a plausible wrong answer"
    );

    let token = Arc::new(AtomicBool::new(false));
    cancel_after_boundary::arm(&token, DEAD_CODE_STAGE);
    let error = run_dead_code(&dead_code_options(root, Some(Arc::clone(&token))))
        .expect_err("a cancelled analysis must not return a report");

    assert!(
        token.load(Ordering::SeqCst),
        "the run must have passed the armed boundary"
    );
    assert_cancelled(&error);
    assert_ne!(
        error.message, ENTRY_GUARD_STOP,
        "the run must have been under way when it was cancelled, not stopped at the entry guard"
    );
    assert_ne!(
        error.message,
        format!("analysis was cancelled before {DEAD_CODE_STAGE}"),
        "the token flipped after this check passed, so a later boundary must stop the run"
    );
    assert!(
        error.message.starts_with("analysis was cancelled before "),
        "the error must name the boundary the run stopped at: {}",
        error.message
    );
}

/// `featureFlags` is Api-backed in Code Mode and spends its time in the parse
/// loop, so the token has to reach the loop rather than only guard the entry.
/// The token flips when the scan passes its check after the session load, so
/// the session must hold the caller's token itself, not a copy of its value.
#[test]
fn a_cancelled_feature_flags_run_stops_past_its_entry_guard() {
    let project = super::tests::dead_code_project();
    let root = project.path();

    let flags_options = |cancellation: Option<Arc<AtomicBool>>| FeatureFlagsOptions {
        analysis: uncached_analysis(root, cancellation),
        top: None,
        retirement: None,
    };

    let token = Arc::new(AtomicBool::new(false));
    cancel_after_boundary::arm(&token, FLAGS_STAGE);
    let error = run_feature_flags(&flags_options(Some(Arc::clone(&token))))
        .expect_err("a cancelled scan must not return flags");

    assert!(
        token.load(Ordering::SeqCst),
        "the scan must have passed its entry guard"
    );
    assert_cancelled(&error);
    assert_ne!(
        error.message, ENTRY_GUARD_STOP,
        "the scan must have been under way when it was cancelled, not stopped at the entry guard"
    );
    assert_ne!(
        error.message,
        format!("analysis was cancelled before {FLAGS_STAGE}"),
        "the token flipped after this check passed, so a later boundary must stop the scan"
    );
}
