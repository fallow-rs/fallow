//! Resolve targets when reading the source and verify them before each write.
use crate::fix_plan::{EditPlan, SkippedFile, SourceReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rustc_hash::{FxHashMap, FxHashSet};
use tempfile::NamedTempFile;

/// One file's staged content.
struct PlannedWrite {
    path: PathBuf,
    content: Vec<u8>,
    expected: ExpectedTargetState,
    /// The canonical directory that the write must resolve in, when it is
    /// outside the project root, such as a workspace config file.
    base: Option<PathBuf>,
}

/// Disk state a fixer based its rewrite on.
enum ExpectedTargetState {
    Missing,
    Present {
        original: Vec<u8>,
        resolved: Option<PathBuf>,
    },
}

/// Outcome of [`CommitBatch::commit_when`].
pub(super) struct CommitOutcome {
    /// Absolute paths whose new content landed on disk.
    pub written: FxHashSet<PathBuf>,
    /// Per-path errors.
    pub failed: Vec<(PathBuf, std::io::Error)>,
}

impl CommitOutcome {
    fn empty() -> Self {
        Self {
            written: FxHashSet::default(),
            failed: Vec::new(),
        }
    }
}

pub(super) struct DiskReader {
    root: PathBuf,
    canonical_root: PathBuf,
    config: Option<(PathBuf, PathBuf)>,
    targets: Mutex<FxHashMap<PathBuf, PathBuf>>,
}

impl SourceReader for DiskReader {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        let target = dunce::canonicalize(path)?;
        let base = self
            .config
            .as_ref()
            .filter(|(config, _)| config == path)
            .map_or(&self.canonical_root, |(_, base)| base);
        ensure_within_root(base, &target)?;
        let bytes = std::fs::read(&target)?;
        self.targets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(path.to_owned())
            .or_insert(target);
        Ok(bytes)
    }
}

impl DiskReader {
    pub(super) fn new(root: &Path, config: Option<PathBuf>) -> std::io::Result<Self> {
        let config = config.map(|path| {
            let base = fallow_config::project_scope_base(root);
            (path, dunce::canonicalize(&base).unwrap_or(base))
        });
        Ok(Self {
            root: root.to_path_buf(),
            canonical_root: dunce::canonicalize(root)?,
            config,
            targets: Mutex::default(),
        })
    }
    pub(super) fn bind(self, plan: EditPlan) -> CommitBatch {
        let mut targets = self
            .targets
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entries: Vec<_> = plan
            .files
            .into_iter()
            .map(|file| {
                let resolved = targets.remove(&file.path);
                let base = self
                    .config
                    .as_ref()
                    .filter(|(config, _)| *config == file.path)
                    .map(|(_, base)| base.clone());
                PlannedWrite {
                    path: file.path,
                    content: file.after,
                    expected: ExpectedTargetState::Present {
                        original: file.before,
                        resolved,
                    },
                    base,
                }
            })
            .collect();
        entries.extend(plan.creations.into_iter().map(|file| PlannedWrite {
            path: file.path,
            content: file.content,
            expected: ExpectedTargetState::Missing,
            base: None,
        }));
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        CommitBatch {
            root: self.root,
            canonical_root: self.canonical_root,
            entries,
            skipped: plan.skipped,
        }
    }
}

fn is_symlink_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[derive(Clone, Copy)]
struct BatchRoots<'a> {
    root: &'a Path,
    canonical_root: &'a Path,
}

impl BatchRoots<'_> {
    fn display_target(self, path: &Path) -> String {
        let relative = path
            .strip_prefix(self.canonical_root)
            .or_else(|_| path.strip_prefix(self.root))
            .unwrap_or(path);
        relative.to_string_lossy().replace('\\', "/")
    }

    fn source_symlink_error(self, requested: &Path, resolved: &Path) -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "fix target `{}` is a symbolic link to `{}`; refusing to edit through a source symbolic link",
                self.display_target(requested),
                self.display_target(resolved),
            ),
        )
    }

    fn shared_target_error(self, first: &Path, second: &Path, resolved: &Path) -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "fix targets `{}` and `{}` resolve to the same file `{}`",
                self.display_target(first),
                self.display_target(second),
                self.display_target(resolved),
            ),
        )
    }
}

struct PersistHooks<S, P, A> {
    signal_stopped: S,
    persist_entry: P,
    after_persist: A,
}

pub(super) struct CommitBatch {
    root: PathBuf,
    canonical_root: PathBuf,
    entries: Vec<PlannedWrite>,
    pub(super) skipped: Vec<SkippedFile>,
}
impl CommitBatch {
    fn roots(&self) -> BatchRoots<'_> {
        BatchRoots {
            root: &self.root,
            canonical_root: &self.canonical_root,
        }
    }

    /// Materialize the same source rewrites for preview and commit.
    pub(super) fn file_edits(&self) -> std::io::Result<Vec<fallow_output::FixFileEdit>> {
        let roots = self.roots();
        let mut seen_resolved: FxHashMap<PathBuf, &Path> = FxHashMap::default();
        self.entries
            .iter()
            .map(|entry| {
                let (original, resolved) = match &entry.expected {
                    ExpectedTargetState::Missing => {
                        (None, resolve_target_for_staging(&entry.path)?)
                    }
                    ExpectedTargetState::Present {
                        original,
                        resolved: Some(path),
                    } => (Some(original.as_slice()), path.clone()),
                    ExpectedTargetState::Present { resolved: None, .. } => {
                        return Err(std::io::Error::other("Cannot resolve the fix target"));
                    }
                };
                ensure_within_root(
                    entry.base.as_deref().unwrap_or(roots.canonical_root),
                    &resolved,
                )?;
                if entry.base.is_none() && is_symlink_path(&entry.path) {
                    return Err(roots.source_symlink_error(&entry.path, &resolved));
                }
                if let Some(first) = seen_resolved.insert(resolved.clone(), entry.path.as_path()) {
                    return Err(roots.shared_target_error(first, &entry.path, &resolved));
                }
                super::approval::file_edit(
                    roots.canonical_root,
                    &entry.path,
                    &resolved,
                    original,
                    &entry.content,
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn commit(self) -> CommitOutcome {
        self.commit_when(None, || false, || true)
            .expect("the writes are allowed")
    }

    /// Stage every entry to a sibling `NamedTempFile`, write and fsync the
    /// recovery journal when `journal_cache_dir` is set, then promote each
    /// staged file to its final path.
    ///
    /// `is_stopped` runs before each entry is staged or checked.
    /// `begin_writes` runs after the last check and before the journal write
    /// and first promotion. When one of them ends the commit, the staged files
    /// go away, no target changes, and the result is `None`.
    pub(super) fn commit_when(
        self,
        journal_cache_dir: Option<&Path>,
        is_stopped: impl Fn() -> bool,
        begin_writes: impl FnOnce() -> bool,
    ) -> Option<CommitOutcome> {
        self.commit_when_with_hook(journal_cache_dir, is_stopped, begin_writes, |_, _| true)
    }

    fn commit_when_with_hook(
        self,
        journal_cache_dir: Option<&Path>,
        is_stopped: impl Fn() -> bool,
        begin_writes: impl FnOnce() -> bool,
        after_persist: impl FnMut(&Path, usize) -> bool,
    ) -> Option<CommitOutcome> {
        self.commit_when_with_hooks(
            journal_cache_dir,
            is_stopped,
            begin_writes,
            PersistHooks {
                signal_stopped: fallow_process::stop_requested,
                persist_entry: persist_staged_entry,
                after_persist,
            },
        )
    }

    fn commit_when_with_hooks<S, P, A>(
        self,
        journal_cache_dir: Option<&Path>,
        is_stopped: impl Fn() -> bool,
        begin_writes: impl FnOnce() -> bool,
        hooks: PersistHooks<S, P, A>,
    ) -> Option<CommitOutcome>
    where
        S: Fn() -> bool,
        P: FnMut(&Path, NamedTempFile, &Path, bool) -> std::io::Result<()>,
        A: FnMut(&Path, usize) -> bool,
    {
        if self.entries.is_empty() {
            return Some(CommitOutcome::empty());
        }

        let roots = BatchRoots {
            root: &self.root,
            canonical_root: &self.canonical_root,
        };
        let staged = match stage_and_revalidate_batch(roots, self.entries, &is_stopped)? {
            Ok(staged) => staged,
            Err(failure) => {
                return Some(CommitOutcome {
                    written: FxHashSet::default(),
                    failed: vec![failure],
                });
            }
        };

        if !begin_writes() {
            return None;
        }

        let journal = match journal_cache_dir {
            Some(cache_dir) => match create_batch_journal(cache_dir, roots, &staged) {
                Ok(journal) => Some(journal),
                Err(failure) => {
                    return Some(CommitOutcome {
                        written: FxHashSet::default(),
                        failed: vec![failure],
                    });
                }
            },
            None => None,
        };

        let result = persist_staged_batch(roots, staged, journal.is_some(), hooks);
        if result.completed
            && let Some(journal) = journal
            && (result.outcome.failed.is_empty()
                || (result.outcome.written.is_empty() && result.clean_rollback))
        {
            finish_batch_journal(journal, &result.persisted_dirs);
        }

        Some(result.outcome)
    }
}

fn stage_and_revalidate_batch(
    roots: BatchRoots<'_>,
    entries: Vec<PlannedWrite>,
    is_stopped: &impl Fn() -> bool,
) -> Option<Result<Vec<StagedEntry>, (PathBuf, std::io::Error)>> {
    let mut staged: Vec<StagedEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        if is_stopped() {
            return None;
        }
        match stage_one(roots.canonical_root, entry) {
            Ok(stage) => staged.push(stage),
            Err(error) => return Some(Err(error)),
        }
    }

    staged.sort_by(|a, b| a.requested.cmp(&b.requested));

    let mut seen_resolved: FxHashMap<&Path, &Path> = FxHashMap::default();
    for stage in &staged {
        if stage.base.is_none() && is_symlink_path(&stage.requested) {
            return Some(Err((
                stage.requested.clone(),
                roots.source_symlink_error(&stage.requested, &stage.resolved),
            )));
        }
        if let Some(first) = seen_resolved.insert(stage.resolved.as_path(), &stage.requested) {
            return Some(Err((
                stage.requested.clone(),
                roots.shared_target_error(first, &stage.requested, &stage.resolved),
            )));
        }
    }

    for stage in &staged {
        if is_stopped() {
            return None;
        }
        if let Err(error) = revalidate_staged_target(roots, stage) {
            return Some(Err((stage.requested.clone(), error)));
        }
    }
    for stage in &staged {
        if is_stopped() {
            return None;
        }
        if let Err(error) = revalidate_expected_state(stage) {
            return Some(Err((stage.requested.clone(), error)));
        }
    }
    Some(Ok(staged))
}

struct PersistedEntry {
    requested: PathBuf,
    resolved: PathBuf,
    sha256_after: String,
    expected: ExpectedTargetState,
    base: Option<PathBuf>,
}

struct PersistBatchResult {
    outcome: CommitOutcome,
    persisted_dirs: FxHashSet<PathBuf>,
    completed: bool,
    clean_rollback: bool,
}

fn persist_staged_entry(
    _requested: &Path,
    handle: NamedTempFile,
    resolved: &Path,
    noclobber: bool,
) -> std::io::Result<()> {
    if noclobber {
        handle.persist_noclobber(resolved).map_err(|e| e.error)?;
    } else {
        handle.persist(resolved).map_err(|e| e.error)?;
    }
    Ok(())
}

fn persist_staged_batch<S, P, A>(
    roots: BatchRoots<'_>,
    staged: Vec<StagedEntry>,
    has_journal: bool,
    mut hooks: PersistHooks<S, P, A>,
) -> PersistBatchResult
where
    S: Fn() -> bool,
    P: FnMut(&Path, NamedTempFile, &Path, bool) -> std::io::Result<()>,
    A: FnMut(&Path, usize) -> bool,
{
    let mut persisted: Vec<PersistedEntry> = Vec::with_capacity(staged.len());
    let mut persisted_dirs = FxHashSet::default();
    for (index, stage) in staged.into_iter().enumerate() {
        if (hooks.signal_stopped)() {
            let error =
                std::io::Error::new(std::io::ErrorKind::Interrupted, "fix interrupted by signal");
            return rollback_batch(
                roots.canonical_root,
                persisted,
                (stage.requested, error),
                persisted_dirs,
                has_journal,
            );
        }
        if let Err(error) =
            revalidate_staged_target(roots, &stage).and_then(|()| revalidate_expected_state(&stage))
        {
            return rollback_batch(
                roots.canonical_root,
                persisted,
                (stage.requested, error),
                persisted_dirs,
                has_journal,
            );
        }
        let noclobber = matches!(stage.expected, ExpectedTargetState::Missing);
        let persist_result =
            (hooks.persist_entry)(&stage.requested, stage.handle, &stage.resolved, noclobber);
        drop(stage.cleanup);
        match persist_result {
            Ok(()) => {
                if let Some(parent) = stage.resolved.parent() {
                    persisted_dirs.insert(parent.to_path_buf());
                }
                let requested = stage.requested.clone();
                persisted.push(PersistedEntry {
                    requested: stage.requested,
                    resolved: stage.resolved,
                    sha256_after: stage.sha256_after,
                    expected: stage.expected,
                    base: stage.base,
                });
                if !(hooks.after_persist)(&requested, index) {
                    let written = persisted.into_iter().map(|entry| entry.requested).collect();
                    return PersistBatchResult {
                        outcome: CommitOutcome {
                            written,
                            failed: Vec::new(),
                        },
                        persisted_dirs,
                        completed: false,
                        clean_rollback: false,
                    };
                }
            }
            Err(error) => {
                return rollback_batch(
                    roots.canonical_root,
                    persisted,
                    (stage.requested, error),
                    persisted_dirs,
                    has_journal,
                );
            }
        }
    }
    let written = persisted.into_iter().map(|entry| entry.requested).collect();
    PersistBatchResult {
        outcome: CommitOutcome {
            written,
            failed: Vec::new(),
        },
        persisted_dirs,
        completed: true,
        clean_rollback: true,
    }
}

fn rollback_batch(
    canonical_root: &Path,
    persisted: Vec<PersistedEntry>,
    first_failure: (PathBuf, std::io::Error),
    mut persisted_dirs: FxHashSet<PathBuf>,
    has_journal: bool,
) -> PersistBatchResult {
    let mut failed = vec![first_failure];
    let mut clean_rollback = true;
    for entry in persisted.into_iter().rev() {
        if let Some(parent) = entry.resolved.parent() {
            persisted_dirs.insert(parent.to_path_buf());
        }
        if let Err(error) = rollback_one(canonical_root, &entry, has_journal) {
            clean_rollback = false;
            failed.push((entry.requested, error));
        }
    }
    PersistBatchResult {
        outcome: CommitOutcome {
            written: FxHashSet::default(),
            failed,
        },
        persisted_dirs,
        completed: true,
        clean_rollback,
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "restored and created targets must be regular files, never symlinks or special files"
)]
fn is_regular_file(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_file()
}

fn rollback_message(message: &str, has_journal: bool) -> std::io::Error {
    if has_journal {
        std::io::Error::other(format!(
            "{message}; backup remains in the fix journal (run `fallow fix --restore-journal` or `fallow fix --discard-journal`)"
        ))
    } else {
        std::io::Error::other(message)
    }
}

fn rollback_error(context: &str, error: &std::io::Error, has_journal: bool) -> std::io::Error {
    let message = format!("{context}: {error}");
    rollback_message(&message, has_journal)
}

fn verify_rollback_target(
    base: &Path,
    resolved: &Path,
    has_journal: bool,
) -> std::io::Result<PathBuf> {
    let meta = std::fs::symlink_metadata(resolved).map_err(|error| {
        rollback_error(
            "cannot inspect written file for rollback",
            &error,
            has_journal,
        )
    })?;
    if !is_regular_file(&meta) {
        return Err(rollback_message(
            "rollback skipped because target is no longer a regular file",
            has_journal,
        ));
    }
    let current_resolved = dunce::canonicalize(resolved).map_err(|error| {
        rollback_error(
            "cannot resolve written file for rollback",
            &error,
            has_journal,
        )
    })?;
    if current_resolved != resolved || ensure_within_root(base, &current_resolved).is_err() {
        return Err(rollback_message(
            "rollback skipped because target path changed",
            has_journal,
        ));
    }
    Ok(current_resolved)
}

fn rollback_one(
    canonical_root: &Path,
    entry: &PersistedEntry,
    has_journal: bool,
) -> std::io::Result<()> {
    let base = entry.base.as_deref().unwrap_or(canonical_root);
    match &entry.expected {
        ExpectedTargetState::Present { original, .. } => {
            let target = verify_rollback_target(base, &entry.resolved, has_journal)?;
            let current = std::fs::read(&target).map_err(|error| {
                rollback_error("cannot read written file for rollback", &error, has_journal)
            })?;
            if current == *original {
                return Ok(());
            }
            if crate::fix_plan::content_hash(&current) != entry.sha256_after {
                return Err(rollback_message(
                    "rollback skipped because file changed after write",
                    has_journal,
                ));
            }
            fallow_io::atomic_file::replace_user_file(&target, original).map_err(|error| {
                rollback_error("failed to restore original bytes", &error, has_journal)
            })
        }
        ExpectedTargetState::Missing => {
            if std::fs::symlink_metadata(&entry.resolved)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            {
                return Ok(());
            }
            let target = verify_rollback_target(base, &entry.resolved, has_journal)?;
            let current = std::fs::read(&target).map_err(|error| {
                rollback_error("cannot read created file for rollback", &error, has_journal)
            })?;
            if crate::fix_plan::content_hash(&current) != entry.sha256_after {
                return Err(rollback_message(
                    "rollback skipped because created file changed after write",
                    has_journal,
                ));
            }
            std::fs::remove_file(&target).map_err(|error| {
                rollback_error("failed to remove created file", &error, has_journal)
            })
        }
    }
}

fn create_batch_journal(
    cache_dir: &Path,
    roots: BatchRoots<'_>,
    staged: &[StagedEntry],
) -> Result<super::journal::FixJournal, (PathBuf, std::io::Error)> {
    let targets: Vec<super::journal::JournalTarget<'_>> = staged
        .iter()
        .map(|stage| super::journal::JournalTarget {
            resolved: &stage.resolved,
            original: match &stage.expected {
                ExpectedTargetState::Present { original, .. } => Some(original.as_slice()),
                ExpectedTargetState::Missing => None,
            },
            sha256_after: stage.sha256_after.clone(),
        })
        .collect();
    let journal = super::journal::FixJournal::create(cache_dir, roots.canonical_root, &targets)
        .map_err(|error| (roots.canonical_root.to_path_buf(), error))?;

    // Revalidate targets immediately before the first replacement so an edit
    // that landed while writing the journal aborts before any target changes.
    for stage in staged {
        let recheck =
            revalidate_staged_target(roots, stage).and_then(|()| revalidate_expected_state(stage));
        if let Err(error) = recheck {
            let _ = journal.remove();
            return Err((stage.requested.clone(), error));
        }
    }
    Ok(journal)
}

fn finish_batch_journal(journal: super::journal::FixJournal, persisted_dirs: &FxHashSet<PathBuf>) {
    let mut dir_sync_ok = true;
    for dir in persisted_dirs {
        if let Err(error) = super::journal::sync_dir(dir) {
            tracing::warn!("failed to sync target directory {}: {error}", dir.display());
            dir_sync_ok = false;
        }
    }
    if dir_sync_ok && let Err(error) = journal.remove() {
        tracing::warn!("failed to remove completed fix journal: {error}");
    }
}

/// One staged write: a `NamedTempFile` plus the absolute paths the
/// caller asked for (`requested`) and the symlink-resolved path the
/// rename will actually write through (`resolved`). Tracking both is
/// required so the rename writes through symlinks (matching
/// `fallow_config::atomic_write`) while user-facing reporting still
/// references the path the user knows.
struct StagedEntry {
    handle: NamedTempFile,
    requested: PathBuf,
    resolved: PathBuf,
    sha256_after: String,
    expected: ExpectedTargetState,
    base: Option<PathBuf>,
    cleanup: SignalCleanup,
}

/// The registration of a staged temp file with the signal cleanup. A signal
/// ends fallow with `exit`, so the `NamedTempFile` destructor does not run,
/// and the temp file would stay in the project. The registration ends when
/// the entry drops: after the rename, or after the temp file was removed.
struct SignalCleanup(u64);

impl Drop for SignalCleanup {
    fn drop(&mut self) {
        fallow_process::deregister_cleanup_paths(self.0);
    }
}

/// Create a private temp file in `dir`, registered with the signal cleanup.
/// The short fixed name works for a target with the longest file name.
fn create_staging_file(dir: &Path) -> std::io::Result<(NamedTempFile, SignalCleanup)> {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = dir.join(format!(".fallow-fix-{}-{sequence}.tmp", std::process::id()));
    let (file, id) = fallow_process::create_cleanup_paths(vec![path.clone()], || {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // The new content is readable by the owner only until the rename,
        // as with `NamedTempFile`. `preserve_target_mode` then copies the
        // mode of an existing target.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options.open(&path)
    })?;
    let handle = NamedTempFile::from_parts(file, tempfile::TempPath::try_from_path(path)?);
    Ok((handle, SignalCleanup(id)))
}

fn stage_one(
    canonical_root: &Path,
    entry: PlannedWrite,
) -> Result<StagedEntry, (PathBuf, std::io::Error)> {
    let target = entry.path;
    let resolved = resolve_target_for_staging(&target).map_err(|error| (target.clone(), error))?;
    let base = entry.base.as_deref().unwrap_or(canonical_root);
    ensure_within_root(base, &resolved).map_err(|error| (target.clone(), error))?;
    let dir = resolved.parent().ok_or_else(|| {
        (
            target.clone(),
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "fix plan target has no parent directory",
            ),
        )
    })?;
    let sha256_after = crate::fix_plan::content_hash(&entry.content);
    let (mut handle, cleanup) =
        create_staging_file(dir).map_err(|error| (target.clone(), error))?;
    use std::io::Write;
    handle
        .write_all(&entry.content)
        .map_err(|error| (target.clone(), error))?;
    handle
        .as_file()
        .sync_all()
        .map_err(|error| (target.clone(), error))?;
    fallow_config::preserve_target_mode(handle.path(), &resolved);
    Ok(StagedEntry {
        handle,
        requested: target,
        resolved,
        sha256_after,
        expected: entry.expected,
        base: entry.base,
        cleanup,
    })
}

fn resolve_target_for_staging(target: &Path) -> std::io::Result<PathBuf> {
    match dunce::canonicalize(target) {
        Ok(resolved) => Ok(resolved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = target.parent().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "fix plan target has no parent directory",
                )
            })?;
            let file_name = target.file_name().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "fix plan target has no file name",
                )
            })?;
            Ok(dunce::canonicalize(parent)?.join(file_name))
        }
        Err(error) => Err(error),
    }
}

fn revalidate_staged_target(roots: BatchRoots<'_>, stage: &StagedEntry) -> std::io::Result<()> {
    let current = match dunce::canonicalize(&stage.requested) {
        Ok(current) => current,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && matches!(stage.expected, ExpectedTargetState::Missing) =>
        {
            stage.resolved.clone()
        }
        Err(error) => return Err(error),
    };
    ensure_within_root(
        stage.base.as_deref().unwrap_or(roots.canonical_root),
        &current,
    )?;
    if stage.base.is_none() && is_symlink_path(&stage.requested) {
        return Err(roots.source_symlink_error(&stage.requested, &current));
    }
    if current != stage.resolved {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "fix plan target changed while writes were staged",
        ));
    }
    Ok(())
}

fn revalidate_expected_state(stage: &StagedEntry) -> std::io::Result<()> {
    let changed = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "fix plan target changed after its rewrite was planned",
        )
    };
    match &stage.expected {
        ExpectedTargetState::Missing => match std::fs::symlink_metadata(&stage.requested) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(changed()),
            Err(error) => Err(error),
        },
        ExpectedTargetState::Present { original, resolved } => {
            let Some(expected_resolved) = resolved else {
                return Err(changed());
            };
            let current_resolved = dunce::canonicalize(&stage.requested).map_err(|_| changed())?;
            if &current_resolved != expected_resolved {
                return Err(changed());
            }
            let current = std::fs::read(&stage.requested).map_err(|_| changed())?;
            if current != *original {
                return Err(changed());
            }
            Ok(())
        }
    }
}

/// Fail unless the resolved `target` is inside the project root and not in a
/// `.git` or `node_modules` directory below it. A fix target is a source or
/// manifest file of the project, so a target there came through a symlink.
fn ensure_within_root(canonical_root: &Path, target: &Path) -> std::io::Result<()> {
    if !target.starts_with(canonical_root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "fix plan target {} resolves outside project root {}",
                target.to_string_lossy().replace('\\', "/"),
                canonical_root.to_string_lossy().replace('\\', "/")
            ),
        ));
    }
    if fallow_io::path_guard::is_protected_link_target(canonical_root, target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "fix plan target {} resolves into a .git or node_modules directory",
                target.to_string_lossy().replace('\\', "/")
            ),
        ));
    }
    Ok(())
}

impl CommitOutcome {
    pub(super) fn had_failures(&self) -> bool {
        !self.failed.is_empty()
    }
}

/// Write the plan and record the result in `fixes`. `None` when the host
/// stopped the run before the first write.
pub(super) fn commit_fix_plan(
    opts: &FixRequest<'_>,
    plan: CommitBatch,
    fixes: &mut [serde_json::Value],
) -> Option<CommitOutcome> {
    if opts.mode.is_preview() {
        return Some(CommitOutcome::empty());
    }
    let begin_writes = || {
        opts.stop
            .write_gate
            .is_none_or(super::WriteGate::begin_writes)
    };
    let outcome = plan.commit_when(
        Some(&opts.config.cache_dir),
        || opts.stop.is_cancelled(),
        begin_writes,
    )?;
    approval::record_writes(opts.root(), fixes, &outcome);
    let batch_aborted = outcome.written.is_empty() && !outcome.failed.is_empty();
    patch_applied_field_on_failure(fixes, &outcome.failed, batch_aborted);
    Some(outcome)
}

/// Walk every fix entry produced by the per-rule fixers and flip
/// `applied` to false for any entry whose target path landed in the
/// commit's `failed` set. The fixer pushed entries with optimistic
/// `applied: true`; this is the post-commit correction.
fn patch_applied_field_on_failure(
    fixes: &mut [serde_json::Value],
    failed: &[(PathBuf, std::io::Error)],
    batch_aborted: bool,
) {
    if failed.is_empty() {
        return;
    }
    let failed_paths: rustc_hash::FxHashSet<PathBuf> =
        failed.iter().map(|(p, _)| p.clone()).collect();
    for entry in fixes.iter_mut() {
        let target = entry.get("__target").and_then(|v| v.as_str());
        let Some(target_str) = target else { continue };
        if batch_aborted || failed_paths.contains(&PathBuf::from(target_str)) {
            entry["applied"] = serde_json::json!(false);
        }
    }
}

/// Remove the orchestrator-private `__target` correlation field from
/// every fix entry before serialization. The field is an implementation
/// detail; the public JSON shape stays unchanged.
pub(super) fn strip_target_sidechannel(fixes: &mut [serde_json::Value]) {
    for entry in fixes.iter_mut() {
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("__target");
        }
    }
}

use super::{FixRequest, approval};

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop that comes after the staging changes no target, and the staged
    /// files go away.
    #[test]
    fn a_stopped_commit_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("a.ts");
        std::fs::write(&target, "before").unwrap();
        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage(target.clone(), b"after".to_vec());
        assert!(plan.commit_when(None, || false, || false).is_none());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "before");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn a_stop_ends_the_staging_of_the_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut plan = CommitBatch::for_root(&root).unwrap();
        for name in ["a.ts", "b.ts", "c.ts"] {
            std::fs::write(root.join(name), "before").unwrap();
            plan.stage(root.join(name), b"after".to_vec());
        }
        let most_staged = std::cell::Cell::new(0);
        let is_stopped = || {
            let staged = std::fs::read_dir(&root).unwrap().count() - 3;
            most_staged.set(most_staged.get().max(staged));
            staged == 1
        };
        assert!(plan.commit_when(None, is_stopped, || true).is_none());
        assert_eq!(most_staged.get(), 1);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
        assert_eq!(
            std::fs::read_to_string(root.join("a.ts")).unwrap(),
            "before"
        );
    }

    /// A signal ends fallow without destructors, so each staged temp file
    /// must be known to the signal cleanup until the rename moves it into
    /// place. Else Ctrl-C during a fix leaves temp files in the project.
    #[test]
    fn a_staged_temp_file_is_registered_for_the_signal_cleanup_until_it_drops() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let target = root.join("a.txt");
        let stage = stage_one(
            &root,
            PlannedWrite {
                path: target,
                content: b"new".to_vec(),
                expected: ExpectedTargetState::Missing,
                base: None,
            },
        )
        .unwrap();
        let id = stage.cleanup.0;
        let temp = stage.handle.path().to_path_buf();
        assert!(temp.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&temp).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "the staged content is private until the rename"
            );
        }
        assert!(fallow_process::is_cleanup_registered(id));
        drop(stage);
        assert!(!temp.exists());
        assert!(!fallow_process::is_cleanup_registered(id));
    }

    /// A file system limits a name to 255 bytes. The temp name must not
    /// grow with the name of the target.
    #[cfg(unix)]
    #[test]
    fn commit_writes_a_target_with_a_name_at_the_length_limit() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(format!("{}.ts", "a".repeat(250)));
        std::fs::write(&target, "old").unwrap();
        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(target.clone(), b"new".to_vec());
        let outcome = plan.commit();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    }

    #[test]
    fn simulated_interrupt_between_persists_leaves_journal_and_restores_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let a = root.join("a.ts");
        let b = root.join("b.ts");
        let orig_a = b"export const a = 1;\r\n";
        let orig_b = b"export const b = 2;\n";
        std::fs::write(&a, orig_a).unwrap();
        std::fs::write(&b, orig_b).unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage(a.clone(), b"const a = 1;\r\n".to_vec());
        plan.stage(b.clone(), b"const b = 2;\n".to_vec());

        // Simulate a crash right after persisting the first file (index 0).
        let outcome = plan
            .commit_when_with_hook(
                Some(&cache_dir),
                || false,
                || true,
                |_path, index| index != 0,
            )
            .unwrap();
        assert_eq!(outcome.written.len(), 1);
        assert!(outcome.failed.is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), b"const a = 1;\r\n");
        assert_eq!(std::fs::read(&b).unwrap(), orig_b);

        // Subsequent apply must be blocked with exit code 2 naming both recovery commands.
        let err = super::super::journal::ensure_no_pending(&cache_dir, &root).unwrap_err();
        assert_eq!(err.exit_code, 2);
        assert!(
            err.message.contains("fallow fix --restore-journal"),
            "{}",
            err.message
        );
        assert!(
            err.message.contains("fallow fix --discard-journal"),
            "{}",
            err.message
        );

        // Restoring recovers all files byte-for-byte and removes the journal.
        let report = super::super::journal::restore_pending_journal(&cache_dir, &root).unwrap();
        assert_eq!(report.restored, vec!["a.ts"]);
        assert_eq!(report.already_restored, vec!["b.ts"]);
        assert!(report.not_restored.is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), orig_a);
        assert_eq!(std::fs::read(&b).unwrap(), orig_b);
        super::super::journal::ensure_no_pending(&cache_dir, &root).unwrap();
        assert!(!cache_dir.join("fix-journal").exists());
    }

    #[test]
    fn clean_commit_removes_fix_journal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let cache_dir = root.join(".fallow");
        let a = root.join("a.ts");
        std::fs::write(&a, b"before").unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage(a.clone(), b"after".to_vec());

        let outcome = plan
            .commit_when(Some(&cache_dir), || false, || true)
            .unwrap();
        assert!(outcome.failed.is_empty());
        assert_eq!(std::fs::read(&a).unwrap(), b"after");
        assert!(!cache_dir.join("fix-journal").exists());
    }

    #[test]
    fn commit_writes_every_staged_entry() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        std::fs::write(&a, "original_a").unwrap();
        std::fs::write(&b, "original_b").unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(a.clone(), b"new_a".to_vec());
        plan.stage(b.clone(), b"new_b".to_vec());

        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());
        assert_eq!(outcome.written.len(), 2);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new_a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new_b");
    }

    #[test]
    fn commit_stage_failure_leaves_project_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.txt");
        let bad = dir.path().join("nonexistent").join("bad.txt");
        std::fs::write(&good, "original_good").unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(good.clone(), b"new_good".to_vec());
        plan.stage(bad, b"new_bad".to_vec());

        let outcome = plan.commit();
        assert!(!outcome.failed.is_empty(), "bad path should surface");
        assert!(outcome.written.is_empty(), "no rename should have run");
        assert_eq!(
            std::fs::read_to_string(&good).unwrap(),
            "original_good",
            "the good file must be untouched when any stage in the batch fails"
        );
    }

    #[test]
    fn source_change_after_staging_aborts_entire_batch() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("z-source.ts");
        let other = dir.path().join("a-other.ts");
        std::fs::write(&source, "original source").unwrap();
        std::fs::write(&other, "original other").unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(source.clone(), b"fixed source".to_vec());
        plan.stage(other.clone(), b"fixed other".to_vec());
        std::fs::write(&source, "external source edit").unwrap();

        let outcome = plan.commit();

        assert!(outcome.written.is_empty(), "no target may be promoted");
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, source);
        assert!(outcome.failed[0].1.to_string().contains("changed"));
        assert_eq!(
            std::fs::read_to_string(&source).unwrap(),
            "external source edit"
        );
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "original other");
    }

    #[test]
    fn package_manifest_change_after_staging_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("package.json");
        std::fs::write(&manifest, r#"{"dependencies":{"a":"1"}}"#).unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(manifest.clone(), b"{}\n".to_vec());
        std::fs::write(&manifest, r#"{"dependencies":{"b":"2"}}"#).unwrap();

        let outcome = plan.commit();

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, manifest);
        assert_eq!(
            std::fs::read_to_string(&manifest).unwrap(),
            r#"{"dependencies":{"b":"2"}}"#
        );
    }

    #[test]
    fn planned_config_creation_aborts_when_target_appears() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".fallowrc.json");

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(config.clone(), b"{\"rules\":{}}\n".to_vec());
        std::fs::write(&config, "external config").unwrap();

        let outcome = plan.commit();

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, config);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "external config");
    }

    #[cfg(unix)]
    #[test]
    fn retargeted_symlink_aborts_before_promotion() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let first = root.join("first.json");
        let second = root.join("second.json");
        let link = root.join(".fallowrc.json");
        std::fs::write(&first, "same content").unwrap();
        std::fs::write(&second, "same content").unwrap();
        std::os::unix::fs::symlink(&first, &link).unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage_existing_within(link.clone(), root, b"same content", b"fixed".to_vec());
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&second, &link).unwrap();

        let outcome = plan.commit();

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, link);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "same content");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "same content");
    }

    #[test]
    fn commit_empty_plan_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let plan = CommitBatch::for_root(dir.path()).unwrap();
        let outcome = plan.commit();
        assert!(outcome.written.is_empty());
        assert!(outcome.failed.is_empty());
    }

    #[test]
    fn stage_with_duplicate_path_keeps_last_write() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("dup.txt");
        std::fs::write(&p, "orig").unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(p.clone(), b"first".to_vec());
        plan.stage(p.clone(), b"second".to_vec());

        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "second");
    }

    #[cfg(unix)]
    #[test]
    fn commit_preserves_target_file_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.ts");
        std::fs::write(&file, "original\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();

        let mut plan = CommitBatch::for_root(dir.path()).unwrap();
        plan.stage(file.clone(), b"rewritten\n".to_vec());
        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());

        let post_mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            post_mode, 0o644,
            "post-commit mode must match pre-commit mode, not the NamedTempFile default"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "rewritten\n");
    }

    #[cfg(unix)]
    #[test]
    fn commit_writes_through_symlink_to_the_real_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let real = root.join("real.json");
        let link = root.join(".fallowrc.json");
        std::fs::write(&real, "original").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage_existing_within(link.clone(), root, b"original", b"rewritten".to_vec());
        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "symlink must survive commit",
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "rewritten");
    }

    #[cfg(unix)]
    #[test]
    fn commit_rejects_symlink_target_in_the_git_dir_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "store").unwrap();
        let config_link = root.join("config.ts");
        let package_link = root.join("pkg.ts");
        std::os::unix::fs::symlink(root.join(".git/config"), &config_link).unwrap();
        std::os::unix::fs::symlink(root.join("node_modules/pkg/index.js"), &package_link).unwrap();

        for link in [&config_link, &package_link] {
            let mut plan = CommitBatch::for_root(&root).unwrap();
            plan.stage(link.clone(), b"rewritten".to_vec());
            let outcome = plan.commit();
            assert!(outcome.written.is_empty());
            assert_eq!(outcome.failed.len(), 1);
        }
        assert_eq!(
            std::fs::read_to_string(root.join(".git/config")).unwrap(),
            "[core]\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("node_modules/pkg/index.js")).unwrap(),
            "store"
        );
    }

    #[cfg(unix)]
    #[test]
    fn commit_rejects_symlink_target_outside_root_without_writing_batch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();

        let inside = root.join("inside.ts");
        let link = root.join("outside-link.ts");
        let outside = dir.path().join("outside.ts");
        std::fs::write(&inside, "inside original").unwrap();
        std::fs::write(&outside, "outside original").unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage(inside.clone(), b"inside rewritten".to_vec());
        plan.stage(link.clone(), b"outside rewritten".to_vec());
        let outcome = plan.commit();

        assert!(outcome.written.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, link);
        assert_eq!(std::fs::read_to_string(&inside).unwrap(), "inside original");
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "outside original"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_write_within_a_base_may_resolve_above_the_root_but_not_out_of_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap().join("repo");
        let root = base.join("packages/app");
        std::fs::create_dir_all(&root).unwrap();
        let shared = base.join("shared.json");
        let outside = dir.path().join("outside.json");
        std::fs::write(&shared, "{}").unwrap();
        std::fs::write(&outside, "{}").unwrap();
        std::os::unix::fs::symlink(&shared, root.join("a.json")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("b.json")).unwrap();

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage_existing_within(root.join("a.json"), base.clone(), b"{}", b"[]".to_vec());
        assert!(plan.commit().failed.is_empty());
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), "[]");

        let mut plan = CommitBatch::for_root(&root).unwrap();
        plan.stage_existing_within(root.join("b.json"), base, b"{}", b"[]".to_vec());
        assert_eq!(plan.commit().failed.len(), 1);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "{}");
    }

    #[test]
    fn aborted_batch_marks_every_planned_fix_unapplied() {
        let root = Path::new("/project");
        let changed = root.join("changed.ts");
        let untouched = root.join("untouched.ts");
        let mut fixes = vec![
            serde_json::json!({
                "applied": true,
                "__target": changed.display().to_string(),
            }),
            serde_json::json!({
                "applied": true,
                "__target": untouched.display().to_string(),
            }),
        ];
        let failed = vec![(
            changed,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "target changed"),
        )];

        patch_applied_field_on_failure(&mut fixes, &failed, true);

        assert_eq!(fixes[0]["applied"], false);
        assert_eq!(fixes[1]["applied"], false);
    }

    impl CommitBatch {
        pub(super) fn for_root(root: &Path) -> std::io::Result<Self> {
            Ok(DiskReader::new(root, None)?.bind(EditPlan::default()))
        }
        pub(super) fn stage(&mut self, path: PathBuf, content: Vec<u8>) {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.path == path) {
                entry.content = content;
                return;
            }
            let expected = match std::fs::read(&path) {
                Ok(original) => ExpectedTargetState::Present {
                    original,
                    resolved: dunce::canonicalize(&path).ok(),
                },
                Err(_) => ExpectedTargetState::Missing,
            };
            self.entries.push(PlannedWrite {
                path,
                expected,
                content,
                base: None,
            });
        }
        #[cfg(unix)]
        fn stage_existing_within(
            &mut self,
            path: PathBuf,
            base: PathBuf,
            original: &[u8],
            content: Vec<u8>,
        ) {
            let expected = ExpectedTargetState::Present {
                original: original.to_vec(),
                resolved: dunce::canonicalize(&path).ok(),
            };
            self.entries.push(PlannedWrite {
                path,
                expected,
                content,
                base: Some(base),
            });
        }
    }

    use crate::fix_plan::{EncodingError, EncodingMetadata, classify_source};
    use fallow_config::atomic_write;
    fn read_source(
        root: &Path,
        path: &Path,
    ) -> Result<Option<(String, EncodingMetadata)>, EncodingError> {
        DiskReader::new(root, None)
            .and_then(|reader| reader.read(path))
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|text| classify_source(&text))
            .transpose()
    }
    #[test]
    fn atomic_write_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        std::fs::write(&path, "old content").unwrap();
        atomic_write(&path, b"new content").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new content");
    }

    #[test]
    fn atomic_write_no_leftover_temp_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        atomic_write(&path, b"data").unwrap();
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file_name(), "test.ts");
    }

    #[test]
    fn atomic_write_to_nonexistent_dir_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent_dir").join("file.ts");
        let result = atomic_write(&path, b"content");
        assert!(result.is_err());
    }

    #[test]
    fn read_source_returns_none_for_path_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("outside.ts");
        std::fs::write(&outside, "content").unwrap();

        let result = read_source(&root, &outside).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn read_source_returns_none_for_symlink_target_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside.ts");
        let link = root.join("link.ts");
        std::fs::write(&outside, "private content").unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let result = read_source(&root, &link).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn read_source_returns_none_for_symlink_target_in_the_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let link = root.join("head.ts");
        std::os::unix::fs::symlink(root.join(".git/HEAD"), &link).unwrap();

        let result = read_source(&root, &link).unwrap();
        assert!(result.is_none());
    }

    /// A worktree of a bare repository lies inside the common Git directory.
    /// Its own files stay readable, and a link into the Git directory is
    /// still refused.
    #[cfg(unix)]
    #[test]
    fn read_source_reads_a_file_of_a_worktree_inside_a_bare_repository() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("proj.git");
        let linked = bare.join("worktrees/main");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::create_dir_all(bare.join("hooks")).unwrap();
        std::fs::write(linked.join("commondir"), "../..\n").unwrap();
        let root = bare.join("main");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".git"), format!("gitdir: {}\n", linked.display())).unwrap();
        let file = root.join("src/a.ts");
        std::fs::write(&file, "export const a = 1;\n").unwrap();
        std::fs::write(bare.join("hooks/pre-commit"), "keep").unwrap();
        let link = root.join("src/hook.ts");
        std::os::unix::fs::symlink(bare.join("hooks/pre-commit"), &link).unwrap();

        assert!(read_source(&root, &file).unwrap().is_some());
        assert!(read_source(&root, &link).unwrap().is_none());
    }

    #[test]
    fn read_source_returns_none_for_nonexistent_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let missing = root.join("missing.ts");

        let result = read_source(root, &missing).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn read_source_detects_lf_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("lf.ts");
        std::fs::write(&file, "line1\nline2\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
        assert_eq!(content, "line1\nline2\n");
    }

    #[test]
    fn read_source_detects_crlf_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("crlf.ts");
        std::fs::write(&file, "line1\r\nline2\r\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(meta.line_ending, "\r\n");
        assert!(!meta.had_bom);
        assert_eq!(content, "line1\r\nline2\r\n");
    }

    #[test]
    fn read_source_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("empty.ts");
        std::fs::write(&file, "").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(content, "");
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
    }

    #[test]
    fn read_source_strips_utf8_bom_and_flags_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("bom.ts");
        std::fs::write(&file, "\u{FEFF}export const x = 1;\nexport const y = 2;\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert!(meta.had_bom, "BOM presence must be flagged on metadata");
        assert!(
            !content.starts_with('\u{FEFF}'),
            "returned content must have the BOM stripped",
        );
        assert_eq!(content, "export const x = 1;\nexport const y = 2;\n");
        assert_eq!(meta.line_ending, "\n");
    }

    #[test]
    fn read_source_detects_mixed_crlf_lf_and_returns_err() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("mixed.ts");
        std::fs::write(
            &file,
            "export const a = 1;\r\nexport const b = 2;\nexport const c = 3;\r\n",
        )
        .unwrap();

        let err = read_source(root, &file).unwrap_err();
        match err {
            EncodingError::MixedLineEndings {
                crlf_count,
                lf_only_count,
                lone_cr_count,
            } => {
                assert_eq!(crlf_count, 2, "two CRLF lines");
                assert_eq!(lf_only_count, 1, "one bare-LF line");
                assert_eq!(lone_cr_count, 0, "no bare CR");
            }
        }
    }

    #[test]
    fn read_source_mixed_with_bom_is_still_mixed_after_strip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("bom-mixed.ts");
        std::fs::write(&file, "\u{FEFF}a\r\nb\nc\r\n").unwrap();

        let err = read_source(root, &file).unwrap_err();
        assert!(matches!(err, EncodingError::MixedLineEndings { .. }));
    }

    /// The fixers split lines on `\n` only. A bare CR does not end a line for
    /// them, but it ends a line for the parser, so the edit offsets would be
    /// wrong. The file is refused like a mixed CRLF and LF file.
    #[test]
    fn classify_source_refuses_a_bare_carriage_return_line_ending() {
        for raw in [
            "export const a = 1;\rexport const b = 2;\r",
            "export const a = 1;\nexport const b = 2;\rexport const c = 3;\n",
            "export const a = 1;\r\nexport const b = 2;\rexport const c = 3;\r\n",
        ] {
            let err = classify_source(raw).unwrap_err();
            assert!(
                matches!(
                    err,
                    EncodingError::MixedLineEndings {
                        lone_cr_count: 1..,
                        ..
                    }
                ),
                "{raw:?} must be refused, got {err:?}",
            );
        }
    }

    #[test]
    fn classify_source_single_line_no_newline_defaults_to_lf() {
        let (_, meta) = classify_source("single line").unwrap();
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
    }
}

#[cfg(test)]
#[path = "fix_commit_tests.rs"]
mod rollback_and_target_tests;
