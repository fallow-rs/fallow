//! The first companion of a run, and the static test files that its runner
//! does not list.

use rustc_hash::FxHashSet;

use super::super::protocol::{LinkFault, Ready, Request, Response};
use super::super::transport::{CompanionLink, CompanionSpawner};
use super::{ScheduleConfig, ScheduleError, SchedulePlan, start_link};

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
