//! Local companion cleanup and the lock shared with setup.

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use fallow_config::OutputFormat;
use fallow_engine::type_aware_setup::{CleanupPlan, cleanup_plan, store_root};

use crate::error::emit_error_with_style;
use crate::exit_codes::INVALID_INPUT;
use crate::json_style::JsonStyle;

/// Prefix of the temporary directory of an install that is not complete.
pub const PARTIAL_PREFIX: &str = ".partial-";
/// Prefix of a previous install while a new one moves into its place.
pub const PREVIOUS_PREFIX: &str = ".previous-";
/// Lock file that a running setup holds, so cleanup keeps its temporary
/// directories.
const SETUP_LOCK: &str = ".setup.lock";

pub fn remove_dir_if_present(path: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

/// Inputs of `fallow setup type-aware cleanup`.
pub struct CleanupInput {
    pub yes: bool,
    pub output: OutputFormat,
    pub json_style: JsonStyle,
}

/// Run `fallow setup type-aware cleanup`: remove every install in the setup
/// directory except the one that discovery uses, and the temporary and
/// previous directories of an interrupted setup. While a setup runs, its
/// directories stay.
pub fn run_cleanup(input: &CleanupInput) -> ExitCode {
    let fail =
        |message: &str, code| emit_error_with_style(message, code, input.output, input.json_style);
    if !matches!(input.output, OutputFormat::Human) {
        return fail(
            "setup type-aware cleanup supports human output only",
            INVALID_INPUT,
        );
    }
    let Some(store) = store_root() else {
        fallow_output::host::sink::outln!("No type-aware setup directory exists.");
        return ExitCode::SUCCESS;
    };
    let plan = cleanup_targets(&store);
    if plan.remove.is_empty() {
        fallow_output::host::sink::outln!("No older type-aware companions to remove.");
        return ExitCode::SUCCESS;
    }
    if !input.yes {
        if !std::io::stdin().is_terminal() {
            return fail(
                "non-interactive type-aware cleanup requires `--yes`",
                INVALID_INPUT,
            );
        }
        eprintln!("Fallow will remove these directories:");
        for dir in &plan.remove {
            eprintln!("  {}", dir.display());
        }
        if let Some(keep) = &plan.keep {
            eprintln!("Fallow keeps {}, which it uses now.", keep.display());
        }
        eprint!("Type `yes` to continue: ");
        let _ = std::io::stderr().flush();
        let mut confirmation = String::new();
        if std::io::stdin().read_line(&mut confirmation).is_err() || confirmation.trim() != "yes" {
            return fail("setup type-aware cleanup cancelled", INVALID_INPUT);
        }
    }
    match remove_all(&plan.remove) {
        Ok(()) => {
            for dir in &plan.remove {
                fallow_output::host::sink::outln!("Removed {}", dir.display());
            }
            ExitCode::SUCCESS
        }
        Err(error) => fail(&error, INVALID_INPUT),
    }
}

/// The cleanup plan of the API, plus the temporary directories of an
/// interrupted setup.
pub fn cleanup_targets(store: &Path) -> CleanupPlan {
    let mut plan = cleanup_plan(store);
    if setup_is_running(store) {
        return plan;
    }
    if let Ok(entries) = std::fs::read_dir(store) {
        plan.remove.extend(
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && entry.file_name().to_str().is_some_and(|name| {
                            name.starts_with(PARTIAL_PREFIX) || name.starts_with(PREVIOUS_PREFIX)
                        })
                })
                .map(|entry| entry.path()),
        );
    }
    plan.remove.sort();
    plan
}

/// The setup lock of a store. The lock is free again when this value drops.
#[derive(Debug)]
pub struct StoreLock {
    pub(super) file: std::fs::File,
}

impl Drop for StoreLock {
    /// Unlocks the file, because a close alone can keep the lock. A child that
    /// another thread forks holds a copy of the descriptor until it calls
    /// exec, and the lock stays until each copy is closed (issue #6742).
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Hold the setup lock of `store` until the returned value drops.
pub fn lock_store(store: &Path) -> Result<StoreLock, String> {
    let path = store.join(SETUP_LOCK);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    match try_lock_briefly(&file) {
        Ok(true) => Ok(StoreLock { file }),
        Ok(false) => Err(format!(
            "another `fallow setup type-aware setup` runs for {}; wait until it ends",
            store.display()
        )),
        Err(error) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// True when a setup holds the lock of `store`. An unknown state counts as
/// running, so cleanup never removes a directory that a setup still uses.
fn setup_is_running(store: &Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .open(store.join(SETUP_LOCK))
    else {
        return false;
    };
    !matches!(try_lock_briefly(&file), Ok(true))
}

/// Try the lock a few times. A child process that another thread forks while
/// a lock file is open keeps that lock until it starts its program, so a busy
/// lock is checked again for a short time. A real setup holds the lock for
/// seconds.
fn try_lock_briefly(file: &std::fs::File) -> std::io::Result<bool> {
    const ATTEMPTS: u32 = 10;
    const PAUSE: Duration = Duration::from_millis(20);
    for attempt in 1..=ATTEMPTS {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => {
                if attempt < ATTEMPTS {
                    std::thread::sleep(PAUSE);
                }
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
    Ok(false)
}

pub fn remove_all(dirs: &[PathBuf]) -> Result<(), String> {
    for dir in dirs {
        remove_dir_if_present(dir)?;
    }
    Ok(())
}
