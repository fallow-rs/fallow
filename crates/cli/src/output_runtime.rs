//! CLI-owned runtime state for root output serialization.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static TELEMETRY_ANALYSIS_RUN_ID: Mutex<Option<String>> = Mutex::new(None);

/// The baseline this run loaded, recorded for the `recheck-baseline` next step.
static LOADED_BASELINE: Mutex<Option<LoadedBaselineRecheck>> = Mutex::new(None);

/// The `workspaces.patterns` of the config this run loaded, recorded for the
/// `scope-workspaces` next step. The render layer does not get the config, so
/// the config loader records the patterns, like the loaded baseline.
static WORKSPACE_PATTERNS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether workspace discovery for this run found at least one workspace package,
/// keyed by the raw and canonicalized project root.
static HAS_WORKSPACES: Mutex<Option<(PathBuf, PathBuf, bool)>> = Mutex::new(None);

/// Record the `workspaces.patterns` of the config that this run loaded.
pub fn set_workspace_patterns(patterns: &[String]) {
    if let Ok(mut current) = WORKSPACE_PATTERNS.lock() {
        patterns.clone_into(&mut current);
    }
}

/// Record whether workspace discovery found any workspace packages for `root`.
pub fn set_has_workspaces(root: &Path, has_workspaces: bool) {
    let raw = root.to_path_buf();
    let canonical = dunce::canonicalize(root).unwrap_or_else(|_| raw.clone());
    if let Ok(mut current) = HAS_WORKSPACES.lock() {
        *current = Some((raw, canonical, has_workspaces));
    }
}

/// Whether workspace discovery found any workspace packages for `root`, when known.
#[must_use]
pub fn has_workspaces_for(root: &Path) -> Option<bool> {
    HAS_WORKSPACES.lock().ok().and_then(|value| {
        value
            .as_ref()
            .filter(|(raw, canonical, _)| raw == root || canonical == root)
            .map(|(_, _, has)| *has)
    })
}

/// The `workspaces.patterns` of the config that this run loaded.
#[must_use]
pub fn workspace_patterns() -> Vec<String> {
    WORKSPACE_PATTERNS
        .lock()
        .map(|patterns| patterns.clone())
        .unwrap_or_default()
}

/// What the `recheck-baseline` next step needs about the loaded baseline.
///
/// Recorded at load time rather than threaded through the render layer. Every
/// JSON render site already receives the staleness object, but none of them
/// receives the path the caller wrote, and the path is the only part a
/// consumer cannot reconstruct from the envelope. One slot per process is
/// honest because a standalone command loads at most one baseline; `command`
/// is what keeps a `dupes` render from offering a `dead-code` path when a
/// single process ran both.
#[derive(Clone, Debug)]
pub struct LoadedBaselineRecheck {
    /// The command that loaded it, as `fallow <command>` spells it.
    pub command: &'static str,
    /// The `--baseline` path exactly as the caller wrote it.
    pub path: String,
    /// Entries the baseline carried.
    pub baseline_entries: usize,
    /// The channels that stop the run from judging this baseline.
    pub scope_reasons: fallow_output::BaselineScopeReasons,
    /// The mode the file records.
    pub saved_mode: fallow_output::BaselineMode,
}

pub fn set_loaded_baseline(loaded: LoadedBaselineRecheck) {
    if let Ok(mut current) = LOADED_BASELINE.lock() {
        *current = Some(loaded);
    }
}

/// Clear the state a previous command run left in this process.
///
/// A process that runs a second command, such as an embedder or a test
/// harness, must not offer the baseline path that the first run loaded.
pub fn reset_run_state() {
    if let Ok(mut current) = LOADED_BASELINE.lock() {
        *current = None;
    }
    if let Ok(mut current) = WORKSPACE_PATTERNS.lock() {
        current.clear();
    }
    if let Ok(mut current) = HAS_WORKSPACES.lock() {
        *current = None;
    }
    crate::baseline_growth::reset();
}

/// The loaded baseline, when `command` is the command that loaded it.
#[must_use]
pub fn loaded_baseline_for(command: &str) -> Option<LoadedBaselineRecheck> {
    LOADED_BASELINE
        .lock()
        .ok()
        .and_then(|loaded| loaded.clone())
        .filter(|loaded| loaded.command == command)
}

pub fn set_telemetry_analysis_run_id(run_id: Option<String>) {
    if let Ok(mut current) = TELEMETRY_ANALYSIS_RUN_ID.lock() {
        *current = run_id;
    }
}

#[must_use]
pub fn telemetry_analysis_run_id() -> Option<String> {
    TELEMETRY_ANALYSIS_RUN_ID
        .lock()
        .ok()
        .and_then(|id| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second command run in one process must not offer the baseline path
    /// that the first run loaded. The command name is unique to this test, so
    /// other tests that load a baseline in parallel cannot fill the slot.
    #[test]
    fn reset_clears_the_loaded_baseline() {
        const COMMAND: &str = "output-runtime-reset-test";
        set_loaded_baseline(LoadedBaselineRecheck {
            command: COMMAND,
            path: "fallow-baseline.json".to_owned(),
            baseline_entries: 1,
            scope_reasons: fallow_output::BaselineScopeReasons::default(),
            saved_mode: fallow_output::BaselineMode::default(),
        });

        reset_run_state();

        assert!(loaded_baseline_for(COMMAND).is_none());
    }
}
