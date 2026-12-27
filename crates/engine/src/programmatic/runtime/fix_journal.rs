//! Backup journal written before `fallow fix` persists target files.
//!
//! Each apply run acquires an exclusive per-project lock, writes exact byte
//! copies of the original files and a `manifest.json` under
//! `<cache_dir>/fix-journal/<root-key>/<run-id>/`, and syncs every backup file,
//! the manifest, and the journal directory hierarchy before the first target
//! file is replaced. A clean apply syncs target parent directories and removes
//! the journal. If the process stops mid-batch, subsequent apply runs stop with
//! exit code 2 until the user runs `fallow fix --restore-journal` or
//! `fallow fix --discard-journal`.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fallow_io::path_guard::{cache_write_base, ensure_no_outside_link, is_protected_link_target};
use fallow_output::ProgrammaticError;
use serde::{Deserialize, Serialize};

use crate::fix_plan::content_hash;

/// Subdirectory under the cache directory that stores pending fix journals.
pub const JOURNAL_DIR_NAME: &str = "fix-journal";

/// Manifest filename inside a journal run directory.
pub const MANIFEST_FILE_NAME: &str = "manifest.json";

/// Error code emitted when a pending fix journal blocks a new apply run.
pub const PENDING_JOURNAL_ERROR_CODE: &str = "FALLOW_FIX_PENDING_JOURNAL";

/// Error code emitted when another apply or recovery holds the project lock.
pub const JOURNAL_LOCKED_ERROR_CODE: &str = "FALLOW_FIX_JOURNAL_LOCKED";

/// Serialized manifest stored in `<cache_dir>/fix-journal/<root-key>/<run-id>/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JournalManifest {
    /// Canonical project root that owns this journal.
    pub root: PathBuf,
    /// Ordered entries for every target file in the apply batch.
    pub entries: Vec<JournalEntry>,
}

/// Pre-apply state of a journaled target file.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JournalEntryState {
    /// Target file existed before apply and has a backup copy.
    Present,
    /// Target file did not exist before apply and was created by apply.
    Missing,
}

/// One target file recorded in [`JournalManifest`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JournalEntry {
    /// Target path relative to `root` when inside `root`, or the canonical path
    /// when a workspace config file resides in a parent directory.
    pub path: PathBuf,
    /// Explicit pre-apply state so a missing field cannot be mistaken for a
    /// newly created file.
    pub state: JournalEntryState,
    /// SHA-256 hex digest of the file before apply, or `None` when `state` is
    /// [`JournalEntryState::Missing`].
    pub sha256_before: Option<String>,
    /// SHA-256 hex digest of the file content prepared for apply.
    pub sha256_after: String,
    /// Backup file name inside the run directory, or `None` when `state` is
    /// [`JournalEntryState::Missing`].
    pub backup_file: Option<String>,
}

/// Input describing one staged target file to record in a new journal.
pub(super) struct JournalTarget<'a> {
    /// Canonicalized target path on disk.
    pub resolved: &'a Path,
    /// Original file bytes, or `None` when the apply creates a new file.
    pub original: Option<&'a [u8]>,
    /// SHA-256 hex digest of the prepared bytes to be persisted.
    pub sha256_after: String,
}

/// Result of restoring a pending fix journal.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct JournalRestoreReport {
    /// Relative paths restored from backup (or created files removed).
    pub restored: Vec<String>,
    /// Relative paths that already matched the pre-apply state.
    pub already_restored: Vec<String>,
    /// Relative paths left untouched because another process modified them or
    /// restoration could not verify safety.
    pub not_restored: Vec<String>,
}

/// Result of discarding pending fix journals.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct JournalDiscardReport {
    /// Whether at least one pending journal was removed.
    pub discarded: bool,
    /// Number of pending journal directories removed.
    pub journal_count: usize,
}

/// Per-project exclusive lock held across apply, restore, and discard.
struct JournalLock {
    file: File,
}

impl Drop for JournalLock {
    fn drop(&mut self) {
        // Explicitly unlock the open file description so a transient
        // fork-before-exec child in the same process cannot keep the lock held.
        let _ = self.file.unlock();
    }
}

impl JournalLock {
    fn acquire(cache_dir: &Path, canonical_root: &Path) -> Result<Self, ProgrammaticError> {
        let write_base = cache_write_base(canonical_root, cache_dir);
        ensure_no_outside_link(&write_base, cache_dir).map_err(|error| {
            ProgrammaticError::new(format!("Cannot access fix journal cache dir: {error}"), 2)
        })?;
        std::fs::create_dir_all(cache_dir).map_err(|error| {
            ProgrammaticError::new(format!("Cannot create fix journal cache dir: {error}"), 2)
        })?;
        let lock_path = lock_file_path(cache_dir, canonical_root);
        ensure_no_outside_link(&write_base, &lock_path).map_err(|error| {
            ProgrammaticError::new(format!("Cannot access fix journal lock: {error}"), 2)
        })?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let file = options.open(&lock_path).map_err(|error| {
            ProgrammaticError::new(format!("Cannot open fix journal lock: {error}"), 2)
        })?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(ProgrammaticError::new(
                "Another `fallow fix` apply or journal recovery is currently running for this project. Wait for it to finish and try again.",
                2,
            )
            .with_code(JOURNAL_LOCKED_ERROR_CODE)),
            Err(std::fs::TryLockError::Error(error)) => Err(ProgrammaticError::new(
                format!("Cannot lock fix journal: {error}"),
                2,
            )),
        }
    }
}

/// Active journal directory on disk for an in-flight apply batch.
///
/// Holds the per-project exclusive lock until dropped, preventing concurrent
/// apply or recovery commands from racing with target persistence.
pub(super) struct FixJournal {
    journal_root: PathBuf,
    root_dir: PathBuf,
    run_dir: PathBuf,
    _lock: JournalLock,
}

impl FixJournal {
    /// Acquire the per-project lock, verify no pending journal exists, and
    /// write and fsync all backup copies, `manifest.json`, and directory
    /// entries before the first edited target file is persisted.
    pub(super) fn create(
        cache_dir: &Path,
        canonical_root: &Path,
        targets: &[JournalTarget<'_>],
    ) -> std::io::Result<Self> {
        let lock = JournalLock::acquire(cache_dir, canonical_root)
            .map_err(|error| std::io::Error::other(error.message))?;
        let pending = find_pending_journals_locked(cache_dir, canonical_root)
            .map_err(|error| std::io::Error::other(error.message))?;
        if !pending.is_empty() {
            return Err(std::io::Error::other(pending_journal_error().message));
        }

        let journal_root = cache_dir.join(JOURNAL_DIR_NAME);
        let root_dir = root_journal_dir(cache_dir, canonical_root);
        let write_base = cache_write_base(canonical_root, cache_dir);
        ensure_no_outside_link(&write_base, &root_dir)?;
        std::fs::create_dir_all(&root_dir)?;

        let run_dir = create_unique_run_dir(&root_dir)?;
        match write_journal_contents(&journal_root, &root_dir, &run_dir, canonical_root, targets) {
            Ok(()) => Ok(Self {
                journal_root,
                root_dir,
                run_dir,
                _lock: lock,
            }),
            Err(error) => {
                let _ = remove_journal_dir(&journal_root, &root_dir, &run_dir);
                Err(error)
            }
        }
    }

    /// Remove the journal directory after a clean apply.
    pub(super) fn remove(self) -> std::io::Result<()> {
        remove_journal_dir(&self.journal_root, &self.root_dir, &self.run_dir)
    }
}

/// Deterministic per-root subdirectory name under `<cache_dir>/fix-journal/`.
#[must_use]
pub fn root_journal_key(canonical_root: &Path) -> String {
    let digest = content_hash(canonical_root.as_os_str().as_encoded_bytes());
    digest[..16].to_owned()
}

/// Per-root journal directory: `<cache_dir>/fix-journal/<root-key>`.
#[must_use]
pub fn root_journal_dir(cache_dir: &Path, canonical_root: &Path) -> PathBuf {
    cache_dir
        .join(JOURNAL_DIR_NAME)
        .join(root_journal_key(canonical_root))
}

fn lock_file_path(cache_dir: &Path, canonical_root: &Path) -> PathBuf {
    cache_dir.join(format!(
        ".fix-journal-{}.lock",
        root_journal_key(canonical_root)
    ))
}

/// Fail with exit code 2 if an unfinished fix journal exists for `root`.
///
/// # Errors
/// Returns [`ProgrammaticError`] with exit code 2 naming both recovery
/// commands when a pending journal is found, or if a journal manifest cannot
/// be read.
pub fn ensure_no_pending(cache_dir: &Path, root: &Path) -> Result<(), ProgrammaticError> {
    let canonical_root = canonicalize_root(root)?;
    let _lock = JournalLock::acquire(cache_dir, &canonical_root)?;
    let pending = find_pending_journals_locked(cache_dir, &canonical_root)?;
    if !pending.is_empty() {
        return Err(pending_journal_error());
    }
    Ok(())
}

/// Restore files from any pending fix journal for `root`.
///
/// Restores each file via temp-file-and-persist only when its current SHA-256
/// matches `sha256_after`. Files already matching `sha256_before` are recorded
/// in `already_restored`. Files modified externally (hash differs from both
/// `sha256_after` and `sha256_before`) are never overwritten and are listed in
/// `not_restored`.
///
/// # Errors
/// Returns [`ProgrammaticError`] with exit code 2 when no pending journal
/// exists for `root`, when another process holds the project journal lock, or
/// when a journal manifest cannot be read.
pub fn restore_pending_journal(
    cache_dir: &Path,
    root: &Path,
) -> Result<JournalRestoreReport, ProgrammaticError> {
    let canonical_root = canonicalize_root(root)?;
    let _lock = JournalLock::acquire(cache_dir, &canonical_root)?;
    let journal_root = cache_dir.join(JOURNAL_DIR_NAME);
    let root_dir = root_journal_dir(cache_dir, &canonical_root);
    let mut pending = find_pending_journals_locked(cache_dir, &canonical_root)?;
    if pending.is_empty() {
        return Err(ProgrammaticError::new(
            "No pending fix journal found for this project.",
            2,
        ));
    }

    // Restore newest journal first if more than one ever exists.
    pending.reverse();
    let scope_base = fallow_config::project_scope_base(&canonical_root);
    let canonical_scope_base =
        dunce::canonicalize(&scope_base).unwrap_or_else(|_| scope_base.clone());

    let mut report = JournalRestoreReport::default();
    for (run_dir, manifest) in pending {
        let mut journal_not_restored = false;
        let mut touched_dirs = rustc_hash::FxHashSet::default();
        for entry in &manifest.entries {
            match restore_entry(&run_dir, &canonical_root, &canonical_scope_base, entry) {
                EntryRestoreOutcome::Restored(path, parent_dir) => {
                    if let Some(dir) = parent_dir {
                        touched_dirs.insert(dir);
                    }
                    report.restored.push(path);
                }
                EntryRestoreOutcome::AlreadyRestored(path) => report.already_restored.push(path),
                EntryRestoreOutcome::NotRestored(path) => {
                    journal_not_restored = true;
                    report.not_restored.push(path);
                }
            }
        }
        if journal_not_restored {
            // Stop before touching older journals while a newer restore is incomplete.
            break;
        }
        for dir in touched_dirs {
            sync_dir(&dir).map_err(|error| {
                ProgrammaticError::new(
                    format!(
                        "Restored files, but failed to sync {}: {error}",
                        dir.display()
                    ),
                    2,
                )
            })?;
        }
        remove_journal_dir(&journal_root, &root_dir, &run_dir).map_err(|error| {
            ProgrammaticError::new(
                format!("Restored files, but failed to remove the fix journal: {error}"),
                2,
            )
        })?;
    }

    Ok(report)
}

/// Remove pending fix journals for `root` without modifying workspace files.
///
/// # Errors
/// Returns [`ProgrammaticError`] with exit code 2 if the journal directory
/// cannot be read or removed, or if another process holds the project lock.
pub fn discard_pending_journals(
    cache_dir: &Path,
    root: &Path,
) -> Result<JournalDiscardReport, ProgrammaticError> {
    let canonical_root = canonicalize_root(root)?;
    let _lock = JournalLock::acquire(cache_dir, &canonical_root)?;
    let journal_root = cache_dir.join(JOURNAL_DIR_NAME);
    let root_dir = root_journal_dir(cache_dir, &canonical_root);
    if !root_dir.exists() {
        return Ok(JournalDiscardReport::default());
    }
    let write_base = cache_write_base(&canonical_root, cache_dir);
    ensure_no_outside_link(&write_base, &root_dir).map_err(|error| {
        ProgrammaticError::new(format!("Cannot access fix journal directory: {error}"), 2)
    })?;

    let read_dir = std::fs::read_dir(&root_dir).map_err(|error| {
        ProgrammaticError::new(format!("Cannot read fix journal directory: {error}"), 2)
    })?;

    let mut removed = 0usize;
    for item in read_dir {
        let entry = item.map_err(|error| {
            ProgrammaticError::new(format!("Cannot read fix journal entry: {error}"), 2)
        })?;
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        let manifest_path = path.join(MANIFEST_FILE_NAME);
        if !manifest_path.exists() {
            continue;
        }
        let matches_root = match read_manifest(&manifest_path) {
            Ok(manifest) => manifest.root == canonical_root,
            // Because journals are isolated per root key, an unreadable manifest
            // inside this root's directory belongs to this root.
            Err(_) => true,
        };
        if matches_root {
            remove_journal_dir(&journal_root, &root_dir, &path).map_err(|error| {
                ProgrammaticError::new(format!("Failed to discard fix journal: {error}"), 2)
            })?;
            removed += 1;
        }
    }

    Ok(JournalDiscardReport {
        discarded: removed > 0,
        journal_count: removed,
    })
}

fn pending_journal_error() -> ProgrammaticError {
    ProgrammaticError::new(
        "A previous `fallow fix` apply did not finish and left a pending journal for this project. Run `fallow fix --restore-journal` to restore the original files or `fallow fix --discard-journal` to keep the current files and clear the journal.",
        2,
    )
    .with_code(PENDING_JOURNAL_ERROR_CODE)
}

fn canonicalize_root(root: &Path) -> Result<PathBuf, ProgrammaticError> {
    dunce::canonicalize(root).map_err(|error| {
        ProgrammaticError::new(format!("Failed to resolve project root: {error}"), 2)
    })
}

fn find_pending_journals_locked(
    cache_dir: &Path,
    canonical_root: &Path,
) -> Result<Vec<(PathBuf, JournalManifest)>, ProgrammaticError> {
    let root_dir = root_journal_dir(cache_dir, canonical_root);
    if !root_dir.exists() {
        return Ok(Vec::new());
    }
    let write_base = cache_write_base(canonical_root, cache_dir);
    ensure_no_outside_link(&write_base, &root_dir).map_err(|error| {
        ProgrammaticError::new(format!("Cannot access fix journal directory: {error}"), 2)
    })?;

    let read_dir = std::fs::read_dir(&root_dir).map_err(|error| {
        ProgrammaticError::new(format!("Cannot read fix journal directory: {error}"), 2)
    })?;

    let mut found = Vec::new();
    for item in read_dir {
        let entry = item.map_err(|error| {
            ProgrammaticError::new(format!("Cannot read fix journal entry: {error}"), 2)
        })?;
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        let manifest_path = path.join(MANIFEST_FILE_NAME);
        if !manifest_path.exists() {
            continue;
        }
        let manifest = read_manifest(&manifest_path).map_err(|error| {
            ProgrammaticError::new(
                format!(
                    "Found an unreadable fix journal at {}: {error}. Run `fallow fix --discard-journal` to clear it.",
                    manifest_path.display()
                ),
                2,
            )
            .with_code(PENDING_JOURNAL_ERROR_CODE)
        })?;
        if manifest.root == canonical_root {
            found.push((path, manifest));
        }
    }
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(found)
}

#[expect(
    clippy::filetype_is_file,
    reason = "journal files and created targets must be regular files, never symlinks or special files"
)]
fn is_regular_file(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_file()
}

fn read_manifest(path: &Path) -> std::io::Result<JournalManifest> {
    let meta = std::fs::symlink_metadata(path)?;
    if !is_regular_file(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "journal manifest is not a regular file",
        ));
    }
    let bytes = std::fs::read(path)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

fn create_unique_run_dir(root_dir: &Path) -> std::io::Result<PathBuf> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let run_dir = root_dir.join(format!("{millis:016}-{pid}-{seq}"));
        match std::fs::create_dir(&run_dir) {
            Ok(()) => return Ok(run_dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to allocate a unique fix journal directory",
    ))
}

fn write_journal_contents(
    journal_root: &Path,
    root_dir: &Path,
    run_dir: &Path,
    canonical_root: &Path,
    targets: &[JournalTarget<'_>],
) -> std::io::Result<()> {
    let mut entries = Vec::with_capacity(targets.len());
    for (index, target) in targets.iter().enumerate() {
        let stored_path = target
            .resolved
            .strip_prefix(canonical_root)
            .map_or_else(|_| target.resolved.to_path_buf(), Path::to_path_buf);

        let (state, sha256_before, backup_file) = if let Some(original) = target.original {
            let name = format!("{index:04}.bak");
            let backup_path = run_dir.join(&name);
            write_new_file_synced(&backup_path, original)?;
            (
                JournalEntryState::Present,
                Some(content_hash(original)),
                Some(name),
            )
        } else {
            (JournalEntryState::Missing, None, None)
        };

        entries.push(JournalEntry {
            path: stored_path,
            state,
            sha256_before,
            sha256_after: target.sha256_after.clone(),
            backup_file,
        });
    }

    let manifest = JournalManifest {
        root: canonical_root.to_path_buf(),
        entries,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_manifest_atomic_synced(run_dir, &manifest_bytes)?;
    sync_dir(run_dir)?;
    sync_dir(root_dir)?;
    sync_dir(journal_root)?;
    Ok(())
}

fn write_new_file_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_manifest_atomic_synced(run_dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = tempfile::Builder::new()
        .prefix(".manifest-")
        .suffix(".tmp")
        .tempfile_in(run_dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(run_dir.join(MANIFEST_FILE_NAME))
        .map_err(|error| error.error)?;
    Ok(())
}

#[cfg(unix)]
fn is_unsupported_sync(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::Unsupported | std::io::ErrorKind::InvalidInput
    )
}

/// Sync directory metadata so newly created or renamed entries survive power
/// loss. Ignores filesystems that do not support directory `fsync`.
#[cfg(unix)]
pub(super) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    let file = File::open(dir)?;
    match file.sync_all() {
        Ok(()) => Ok(()),
        Err(error) if is_unsupported_sync(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Directory `fsync` is not supported on non-Unix platforms.
#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "matches the Unix sync_dir signature"
)]
pub(super) fn sync_dir(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

fn remove_journal_dir(journal_root: &Path, root_dir: &Path, run_dir: &Path) -> std::io::Result<()> {
    if run_dir.exists() {
        std::fs::remove_dir_all(run_dir)?;
    }
    let _ = std::fs::remove_dir(root_dir);
    let _ = std::fs::remove_dir(journal_root);
    Ok(())
}

enum EntryRestoreOutcome {
    Restored(String, Option<PathBuf>),
    AlreadyRestored(String),
    NotRestored(String),
}

fn restore_entry(
    run_dir: &Path,
    canonical_root: &Path,
    canonical_scope_base: &Path,
    entry: &JournalEntry,
) -> EntryRestoreOutcome {
    let target = if entry.path.is_absolute() {
        entry.path.clone()
    } else {
        canonical_root.join(&entry.path)
    };
    let display = fallow_types::path_util::display_relative(canonical_root, &target);
    let allowed_base = if entry.path.is_absolute() {
        canonical_scope_base
    } else {
        canonical_root
    };

    match entry.state {
        JournalEntryState::Present => {
            restore_present_entry(run_dir, allowed_base, &target, display, entry)
        }
        JournalEntryState::Missing
            if entry.sha256_before.is_none() && entry.backup_file.is_none() =>
        {
            restore_missing_entry(allowed_base, &target, display, &entry.sha256_after)
        }
        JournalEntryState::Missing => EntryRestoreOutcome::NotRestored(display),
    }
}

fn resolve_guarded_target(allowed_base: &Path, target: &Path) -> Option<PathBuf> {
    let resolved = dunce::canonicalize(target).ok()?;
    if !resolved.starts_with(allowed_base) || is_protected_link_target(allowed_base, &resolved) {
        return None;
    }
    Some(resolved)
}

fn restore_present_entry(
    run_dir: &Path,
    allowed_base: &Path,
    target: &Path,
    display: String,
    entry: &JournalEntry,
) -> EntryRestoreOutcome {
    let (Some(before_hash), Some(backup_name)) = (&entry.sha256_before, &entry.backup_file) else {
        return EntryRestoreOutcome::NotRestored(display);
    };
    // Read and verify the backup before inspecting the target file to minimize
    // the window between target verification and replacement.
    let Ok(backup_bytes) = read_safe_backup(run_dir, backup_name, before_hash) else {
        return EntryRestoreOutcome::NotRestored(display);
    };
    let Some(resolved) = resolve_guarded_target(allowed_base, target) else {
        return EntryRestoreOutcome::NotRestored(display);
    };
    let Ok(current_bytes) = std::fs::read(&resolved) else {
        return EntryRestoreOutcome::NotRestored(display);
    };
    let current_hash = content_hash(&current_bytes);
    if current_hash == *before_hash {
        return EntryRestoreOutcome::AlreadyRestored(display);
    }
    if current_hash != entry.sha256_after {
        return EntryRestoreOutcome::NotRestored(display);
    }
    if fallow_io::atomic_file::replace_user_file(&resolved, &backup_bytes).is_ok() {
        EntryRestoreOutcome::Restored(display, resolved.parent().map(Path::to_path_buf))
    } else {
        EntryRestoreOutcome::NotRestored(display)
    }
}

fn restore_missing_entry(
    allowed_base: &Path,
    target: &Path,
    display: String,
    after_hash: &str,
) -> EntryRestoreOutcome {
    match std::fs::symlink_metadata(target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            EntryRestoreOutcome::AlreadyRestored(display)
        }
        Ok(meta) if is_regular_file(&meta) => {
            let Some(resolved) = resolve_guarded_target(allowed_base, target) else {
                return EntryRestoreOutcome::NotRestored(display);
            };
            let Ok(current_bytes) = std::fs::read(&resolved) else {
                return EntryRestoreOutcome::NotRestored(display);
            };
            if content_hash(&current_bytes) != after_hash {
                return EntryRestoreOutcome::NotRestored(display);
            }
            if std::fs::remove_file(&resolved).is_ok() {
                EntryRestoreOutcome::Restored(display, resolved.parent().map(Path::to_path_buf))
            } else {
                EntryRestoreOutcome::NotRestored(display)
            }
        }
        _ => EntryRestoreOutcome::NotRestored(display),
    }
}

fn read_safe_backup(
    run_dir: &Path,
    backup_name: &str,
    expected_sha256: &str,
) -> std::io::Result<Vec<u8>> {
    let mut components = Path::new(backup_name).components();
    let Some(Component::Normal(_)) = components.next() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid backup filename",
        ));
    };
    if components.next().is_some() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "backup filename must not contain path separators",
        ));
    }
    let backup_path = run_dir.join(backup_name);
    let meta = std::fs::symlink_metadata(&backup_path)?;
    if !is_regular_file(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "backup entry is not a regular file",
        ));
    }
    let bytes = std::fs::read(&backup_path)?;
    if content_hash(&bytes) != expected_sha256 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "backup file checksum does not match manifest",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_skips_externally_modified_file_and_keeps_journal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let a = root.join("a.ts");
        let b = root.join("b.ts");
        std::fs::write(&a, b"const a = 1;\n").unwrap();
        std::fs::write(&b, b"const b = 1;\n").unwrap();

        let after_a = b"const a = 2;\n";
        let after_b = b"const b = 2;\n";
        let targets = [
            JournalTarget {
                resolved: &a,
                original: Some(b"const a = 1;\n"),
                sha256_after: content_hash(after_a),
            },
            JournalTarget {
                resolved: &b,
                original: Some(b"const b = 1;\n"),
                sha256_after: content_hash(after_b),
            },
        ];
        // Drop the journal handle to simulate a crashed process releasing its lock.
        drop(FixJournal::create(&cache_dir, &root, &targets).unwrap());

        // Simulate both files applied, then external edit to b.ts.
        std::fs::write(&a, after_a).unwrap();
        std::fs::write(&b, b"const b = 999; // external edit\n").unwrap();

        let report = restore_pending_journal(&cache_dir, &root).unwrap();
        assert_eq!(report.restored, vec!["a.ts"]);
        assert!(report.already_restored.is_empty());
        assert_eq!(report.not_restored, vec!["b.ts"]);
        assert_eq!(std::fs::read(&a).unwrap(), b"const a = 1;\n");
        assert_eq!(
            std::fs::read(&b).unwrap(),
            b"const b = 999; // external edit\n"
        );
        // Journal remains until discarded so the backup is not lost.
        assert!(ensure_no_pending(&cache_dir, &root).is_err());

        let discard = discard_pending_journals(&cache_dir, &root).unwrap();
        assert!(discard.discarded);
        assert_eq!(discard.journal_count, 1);
        ensure_no_pending(&cache_dir, &root).unwrap();
        // Discarding does not touch workspace files.
        assert_eq!(
            std::fs::read(&b).unwrap(),
            b"const b = 999; // external edit\n"
        );
    }

    #[test]
    fn restore_removes_untouched_created_file_but_preserves_modified_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let created_clean = root.join("clean.json");
        let created_edited = root.join("edited.json");

        let clean_bytes = b"{\"clean\":true}\n";
        let edited_bytes = b"{\"edited\":true}\n";
        let targets = [
            JournalTarget {
                resolved: &created_clean,
                original: None,
                sha256_after: content_hash(clean_bytes),
            },
            JournalTarget {
                resolved: &created_edited,
                original: None,
                sha256_after: content_hash(edited_bytes),
            },
        ];
        drop(FixJournal::create(&cache_dir, &root, &targets).unwrap());

        std::fs::write(&created_clean, clean_bytes).unwrap();
        std::fs::write(&created_edited, b"{\"user\":true}\n").unwrap();

        let report = restore_pending_journal(&cache_dir, &root).unwrap();
        assert_eq!(report.restored, vec!["clean.json"]);
        assert_eq!(report.not_restored, vec!["edited.json"]);
        assert!(!created_clean.exists());
        assert_eq!(
            std::fs::read(&created_edited).unwrap(),
            b"{\"user\":true}\n"
        );
    }

    #[test]
    fn restore_refuses_corrupted_backup_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let a = root.join("a.ts");
        std::fs::write(&a, b"before\n").unwrap();

        let targets = [JournalTarget {
            resolved: &a,
            original: Some(b"before\n"),
            sha256_after: content_hash(b"after\n"),
        }];
        let journal = FixJournal::create(&cache_dir, &root, &targets).unwrap();
        let run_dir = journal.run_dir.clone();
        drop(journal);
        std::fs::write(&a, b"after\n").unwrap();
        // Corrupt the backup file on disk.
        std::fs::write(run_dir.join("0000.bak"), b"corrupted\n").unwrap();

        let report = restore_pending_journal(&cache_dir, &root).unwrap();
        assert!(report.restored.is_empty());
        assert_eq!(report.not_restored, vec!["a.ts"]);
        assert_eq!(std::fs::read(&a).unwrap(), b"after\n");
    }

    #[test]
    fn active_apply_lock_blocks_concurrent_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let a = root.join("a.ts");
        std::fs::write(&a, b"before\n").unwrap();

        let targets = [JournalTarget {
            resolved: &a,
            original: Some(b"before\n"),
            sha256_after: content_hash(b"after\n"),
        }];
        let active_journal = FixJournal::create(&cache_dir, &root, &targets).unwrap();

        let restore_err = restore_pending_journal(&cache_dir, &root).unwrap_err();
        assert_eq!(restore_err.exit_code, 2);
        assert_eq!(restore_err.code.as_deref(), Some(JOURNAL_LOCKED_ERROR_CODE));

        let discard_err = discard_pending_journals(&cache_dir, &root).unwrap_err();
        assert_eq!(discard_err.exit_code, 2);
        assert_eq!(discard_err.code.as_deref(), Some(JOURNAL_LOCKED_ERROR_CODE));

        active_journal.remove().unwrap();
    }
}
