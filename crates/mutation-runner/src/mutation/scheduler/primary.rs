//! The first companion of a run, and the static test files that its runner
//! does not list.

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use super::super::protocol::{LinkFault, Ready, Request, Response};
use super::super::runner_select::Runner;
use super::super::transport::{CompanionLink, CompanionSpawner};
use super::{
    DryRunScope, ScheduleConfig, ScheduleError, ScheduleOutcome, SchedulePlan, start_link,
};

/// The first companion after `ready`, with the test files to dry-run.
pub(super) struct Primary {
    pub(super) link: Box<dyn CompanionLink>,
    pub(super) ready: Ready,
    pub(super) dry_files: Vec<String>,
    /// The static test files that the runner does not list.
    pub(super) undiscovered: Vec<String>,
}

/// Starts the first companion, sends `init`, and checks the runner version.
pub(super) fn start_primary(
    spawner: &dyn CompanionSpawner,
    plan: &SchedulePlan,
    config: &ScheduleConfig,
) -> Result<Primary, ScheduleError> {
    let (mut link, mut ready) = start_link(spawner, config)?;
    let runner_files: FxHashSet<&String> = ready.test_files.iter().collect();
    let (dry_files, undiscovered): (Vec<String>, Vec<String>) = plan
        .test_files
        .iter()
        .cloned()
        .partition(|file| runner_files.contains(file));
    let undiscovered = match without_unselected(link.as_mut(), config, undiscovered) {
        Ok(undiscovered) => undiscovered,
        Err(undiscovered) => {
            link.shutdown();
            (link, ready) = start_link(spawner, config)?;
            undiscovered
        }
    };
    Ok(Primary {
        link,
        ready,
        dry_files,
        undiscovered,
    })
}

/// The runner has already applied the project selection to its list.
pub(super) fn dry_run_files(
    config: &ScheduleConfig,
    ready: &Ready,
    mapped: Vec<String>,
    outcome: &mut ScheduleOutcome,
) -> Vec<String> {
    match config.dry_run_scope {
        DryRunScope::StaticReach => {
            super::reach_select::narrow(config.reach.as_ref(), ready, mapped, outcome)
        }
        DryRunScope::AllListed => {
            let mut listed = ready.test_files.clone();
            listed.sort_unstable();
            listed.dedup();
            listed
        }
    }
}

/// Gives the config of each later companion of the run. A runner that finds
/// its test files with a glob over the project (`bun-test` and `node-test`)
/// gets the test files of the first companion in `options.test_files`. A later
/// companion, also a restarted one, then does not glob again. The glob can
/// take minutes in a project with a large ignored folder (issue #6281).
/// `ready` is `None` when no companion started.
pub fn with_listed_test_files<'a>(
    config: &'a ScheduleConfig,
    ready: Option<&Ready>,
) -> Cow<'a, ScheduleConfig> {
    let globs = [Runner::BunTest, Runner::NodeTest]
        .iter()
        .any(|runner| runner.name() == config.init.runner);
    let Some(ready) = ready.filter(|ready| globs && !ready.test_files.is_empty()) else {
        return Cow::Borrowed(config);
    };
    if !config.init.options.test_files.is_empty() {
        return Cow::Borrowed(config);
    }
    let mut shared = config.clone();
    let options = &mut shared.init.options;
    options.test_files.clone_from(&ready.test_files);
    // The list already holds each accepted extra file, and an adapter reads
    // the extra files only when the list is empty.
    options.extra_test_files.clear();
    Cow::Owned(shared)
}

/// Removes the files that only an unselected Vitest project lists. With a
/// project selection, the runner does not list the test files of the other
/// projects, and these files are not undiscovered (issue #5507).
///
/// The listing only narrows a warning, so its failure never fails the run.
/// An `error` response keeps each file in the warning. Any other fault ends
/// the companion: the `Err` value keeps each file, and the caller starts a
/// new companion.
fn without_unselected(
    link: &mut dyn CompanionLink,
    config: &ScheduleConfig,
    undiscovered: Vec<String>,
) -> Result<Vec<String>, Vec<String>> {
    if undiscovered.is_empty() || config.init.options.projects.is_empty() {
        return Ok(undiscovered);
    }
    let request = Request::ListUnselected {
        test_files: undiscovered.clone(),
    };
    match link.request(&request, config.runner_timeout) {
        Ok(Response::UnselectedListed(listed)) => {
            let unselected: FxHashSet<&String> = listed.test_files.iter().collect();
            Ok(undiscovered
                .into_iter()
                .filter(|file| !unselected.contains(file))
                .collect())
        }
        Ok(_) | Err(LinkFault::Remote(_)) => Ok(undiscovered),
        Err(_) => Err(undiscovered),
    }
}
