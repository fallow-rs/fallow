//! The hidden `fallow telemetry claim-prompt` command.
//!
//! The MCP server can ask the person once, in a form, whether to share
//! usage data. Several servers can run on one machine at once, so the CLI
//! keeps one ask count for all of them in `telemetry-prompt.json`, next to
//! `telemetry.json`. This command answers whether a server may ask now, and
//! records the ask when it may. The count and the time stay on this
//! machine and are never uploaded.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::telemetry::{
    ConfigReadError, DEBUG_ENV, EffectiveMode, MODE_ENV, ModeSource, admin_disabled, config_path,
    effective_config, read_config_from,
};

/// The most forms that the MCP servers of one machine send in total.
const MAX_PROMPTS: u8 = 2;

/// The least time between two forms.
const MIN_PROMPT_GAP: Duration = Duration::from_hours(14 * 24);

const PROMPT_FILE_NAME: &str = "telemetry-prompt.json";
const PROMPT_LOCK_NAME: &str = "telemetry-prompt.lock";

/// The asks so far on this machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
struct PromptState {
    count: u8,
    /// Seconds since the Unix epoch of the last ask.
    last_at: u64,
}

/// Answer whether the MCP server may ask now, and record the ask when it
/// may. Prints `{"ask": <bool>}` and always exits 0.
pub(super) fn claim_prompt() -> ExitCode {
    let ask = config_path().is_some_and(|path| claim_at(&path, now_secs()));
    fallow_output::host::sink::outln!("{}", serde_json::json!({ "ask": ask }));
    ExitCode::SUCCESS
}

/// The whole decision for the telemetry config at `config`, at `now`.
fn claim_at(config: &Path, now: u64) -> bool {
    if !may_ask_here(config) {
        return false;
    }
    let Some(dir) = config.parent() else {
        return false;
    };
    // An unwritable config folder cannot keep the count, so every new
    // container or session would ask again.
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let Some(_lock) = PromptLock::acquire(&dir.join(PROMPT_LOCK_NAME)) else {
        return false;
    };
    let path = dir.join(PROMPT_FILE_NAME);
    let state = read_state(&path);
    if !allows_ask(state, now) {
        return false;
    }
    let next = PromptState {
        count: state.count.saturating_add(1),
        last_at: now,
    };
    write_state(&path, next)
}

/// True when nothing on this machine has decided yet: no kill switch, no
/// CI, no environment override, and no recorded decision of the person.
fn may_ask_here(config: &Path) -> bool {
    if admin_disabled()
        || fallow_engine::ci_env::is_ci()
        || std::env::var_os(MODE_ENV).is_some()
        || std::env::var_os(DEBUG_ENV).is_some()
    {
        return false;
    }
    let effective = effective_config();
    if effective.mode != EffectiveMode::Off
        || !matches!(
            effective.source,
            ModeSource::UserConfig | ModeSource::Default
        )
    {
        return false;
    }
    config_allows_prompt(config)
}

/// True when `config` does not exist yet or records no decision and telemetry
/// is off. Corrupt, unreadable, or newer-schema files return `false` so they
/// do not trigger a fresh consent prompt.
fn config_allows_prompt(config: &Path) -> bool {
    match read_config_from(config) {
        Ok(config) => !config.explicit_decision && !config.enabled,
        Err(ConfigReadError::Missing) => true,
        Err(_) => false,
    }
}

/// True when the count and the gap allow one more ask at `now`.
fn allows_ask(state: PromptState, now: u64) -> bool {
    state.count < MAX_PROMPTS
        && (state.count == 0 || now.saturating_sub(state.last_at) >= MIN_PROMPT_GAP.as_secs())
}

/// The recorded state. A missing file counts as no ask yet. A file that
/// cannot be read or parsed counts as the full limit, so damage to the file
/// never gives a machine new asks.
fn read_state(path: &Path) -> PromptState {
    let full = PromptState {
        count: MAX_PROMPTS,
        last_at: 0,
    };
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or(full),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PromptState::default(),
        Err(_) => full,
    }
}

/// Write the state. `false` when the write fails: an ask that cannot be
/// counted must not happen.
fn write_state(path: &Path, state: PromptState) -> bool {
    let Ok(raw) = serde_json::to_string(&state) else {
        return false;
    };
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, raw).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// An advisory OS lock on `telemetry-prompt.lock`, so that two servers that
/// claim at the same time cannot both ask. The claim does not wait for the
/// lock. The kernel releases the lock when the last copy of the descriptor
/// closes, also when the process dies, so a leftover lock file never blocks a
/// claim. The lock file is never removed: a racer that opens the path after a
/// removal would lock a different inode.
struct PromptLock {
    file: std::fs::File,
}

impl PromptLock {
    fn acquire(path: &Path) -> Option<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .ok()?;
        file.try_lock().ok()?;
        Some(Self { file })
    }
}

impl Drop for PromptLock {
    /// Unlocks the file, because a close alone can keep the lock. A child that
    /// another thread forks holds a copy of the descriptor until it calls
    /// exec, and the lock stays until each copy is closed (issue #6742).
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    #[test]
    fn the_first_ask_is_allowed() {
        assert!(allows_ask(PromptState::default(), 0));
    }

    #[test]
    fn a_second_ask_waits_fourteen_days() {
        let first = PromptState {
            count: 1,
            last_at: 100 * DAY,
        };
        assert!(!allows_ask(first, 113 * DAY));
        assert!(allows_ask(first, 114 * DAY));
    }

    #[test]
    fn no_third_ask() {
        let second = PromptState {
            count: MAX_PROMPTS,
            last_at: 0,
        };
        assert!(!allows_ask(second, 1_000 * DAY));
    }

    #[test]
    fn a_claim_is_counted_and_the_next_claim_waits() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(PROMPT_FILE_NAME);
        assert!(write_state(
            &path,
            PromptState {
                count: 0,
                last_at: 0
            }
        ));
        assert_eq!(read_state(&path).count, 0);
        let lock = dir.path().join(PROMPT_LOCK_NAME);
        let held = PromptLock::acquire(&lock).expect("first lock");
        assert!(PromptLock::acquire(&lock).is_none(), "the lock is held");
        // A child between fork and exec holds a copy of the descriptor too.
        let _forked = held.file.try_clone().expect("copy of the descriptor");
        drop(held);
        assert!(
            PromptLock::acquire(&lock).is_some(),
            "the lock is free again"
        );
    }

    #[test]
    fn a_missing_state_counts_as_no_ask() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(PROMPT_FILE_NAME);
        assert_eq!(read_state(&path), PromptState::default());
    }

    #[test]
    fn a_damaged_state_counts_as_the_full_limit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(PROMPT_FILE_NAME);
        std::fs::write(&path, "not json").expect("write");
        assert!(!allows_ask(read_state(&path), u64::MAX));
    }

    #[test]
    fn a_lock_file_of_a_dead_process_does_not_block_a_claim() {
        let dir = tempfile::tempdir().expect("temp dir");
        let lock = dir.path().join(PROMPT_LOCK_NAME);
        std::fs::write(&lock, "dead-claim").expect("write lock");
        let held = PromptLock::acquire(&lock).expect("a leftover lock file is free");
        assert!(PromptLock::acquire(&lock).is_none(), "the lock is held");
        drop(held);
        assert!(
            PromptLock::acquire(&lock).is_some(),
            "the lock is free again"
        );
    }

    #[test]
    fn corrupt_or_newer_telemetry_config_does_not_allow_prompt() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing.json");
        assert!(config_allows_prompt(&missing));

        let corrupt = dir.path().join("corrupt.json");
        std::fs::write(&corrupt, "{ broken json").expect("write corrupt");
        assert!(!config_allows_prompt(&corrupt));

        let newer = dir.path().join("newer.json");
        std::fs::write(&newer, r#"{"schema_version": 99, "future": true}"#).expect("write newer");
        assert!(!config_allows_prompt(&newer));
    }
}
