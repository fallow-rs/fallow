//! Git registration of detached base snapshots.
//!
//! A base snapshot is a linked worktree only while it is created. Fallow then
//! removes its Git admin entry and keeps the directory, so Git-aware tools do
//! not see the snapshot while the base analysis reads it, and a process that
//! dies before cleanup leaves no registered worktree behind (issues #1815 and
//! #3885). The CLI audit cache and the programmatic base snapshot share this
//! lifecycle.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{EngineError, EngineResult};

/// Last segment of the gitdir that the stub of a deregistered snapshot names.
const UNREGISTERED_GITDIR_NAME: &str = "fallow-audit-unregistered";

/// Stub of older versions. Its gitdir is relative, so Git resolves it inside
/// the snapshot, where the untrusted base commit can supply a directory of
/// that name with its own config. It is recognized only to replace it.
const LEGACY_UNREGISTERED_GITDIR_STUB: &str = "gitdir: fallow-audit-unregistered\n";

/// Prefix of every admin entry and snapshot directory that Fallow creates.
const FALLOW_BASE_WORKTREE_PREFIX: &str = "fallow-audit-base-";

/// Advisory lock file inside `<git-common-dir>` that serializes Fallow
/// mutations of `<git-common-dir>/worktrees`.
const REPO_WORKTREE_ADMIN_LOCK_NAME: &str = "fallow-worktrees.lock";

#[cfg(windows)]
const WINDOWS_FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Gitfile contents written into `<snapshot>/.git` after Fallow deregisters
/// a base snapshot.
///
/// The `.git` file is REPLACED, never deleted: both discovery walkers use the
/// `ignore` crate with `require_git` on, whose gitignore handling is gated on
/// `<root>/.git` existing. Deleting the gitfile would silently stop the base
/// pass from honoring `.gitignore`, inflating base findings and skewing
/// audit's introduced-vs-inherited split.
///
/// The stub names the absolute path `<snapshot>/.git/fallow-audit-unregistered`.
/// That path can never exist, because `<snapshot>/.git` is this regular file,
/// and the committed tree cannot supply a `.git` entry. So a `git` command in
/// the snapshot fails and never reads a config from the untrusted base commit.
#[must_use]
pub fn unregistered_gitdir_stub(snapshot: &Path) -> String {
    let gitdir = snapshot.join(".git").join(UNREGISTERED_GITDIR_NAME);
    format!("gitdir: {}\n", gitdir.display())
}

/// Return whether `contents` is the stub of a deregistered snapshot at
/// `snapshot`, in the current or the legacy form.
#[must_use]
pub fn is_unregistered_gitdir_stub(snapshot: &Path, contents: &str) -> bool {
    if contents == LEGACY_UNREGISTERED_GITDIR_STUB {
        return true;
    }
    let Some(gitdir) = parse_worktree_gitdir(contents) else {
        return false;
    };
    let Some(gitfile) = gitdir
        .file_name()
        .is_some_and(|name| name == UNREGISTERED_GITDIR_NAME)
        .then(|| gitdir.parent())
        .flatten()
    else {
        return false;
    };
    if gitfile.file_name().is_none_or(|name| name != ".git") {
        return false;
    }
    gitfile
        .parent()
        .is_some_and(|owner| owner == snapshot || same_existing_path(owner, snapshot))
}

fn same_existing_path(left: &Path, right: &Path) -> bool {
    match (dunce::canonicalize(left), dunce::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Return the deregistered snapshot that contains `dir`, if any.
///
/// The walk stops at the first `.git` entry. A Fallow stub marks a snapshot.
/// Any other `.git` entry is an ordinary repository boundary.
#[must_use]
pub fn enclosing_unregistered_snapshot(dir: &Path) -> Option<PathBuf> {
    let dir = std::path::absolute(dir).ok()?;
    for candidate in dir.ancestors() {
        let gitfile = candidate.join(".git");
        let Ok(metadata) = fs::symlink_metadata(&gitfile) else {
            continue;
        };
        if !is_regular_file(&metadata) {
            return None;
        }
        let contents = fs::read_to_string(&gitfile).ok()?;
        return is_unregistered_gitdir_stub(candidate, &contents).then(|| candidate.to_path_buf());
    }
    None
}

/// Keep a `git` command that runs in `cwd` from discovering a repository
/// inside a deregistered base snapshot.
///
/// The snapshot holds the untrusted base commit. It can contain a directory
/// that looks like a bare repository, and Git would read its config. When
/// `cwd` is inside a snapshot, the command gets a `GIT_DIR` that does not
/// exist and a `GIT_CEILING_DIRECTORIES` at the snapshot parent, so Git stops
/// with "not a git repository". Outside a snapshot, the command is unchanged.
pub fn confine_git_to_host(command: &mut Command, cwd: &Path) {
    let Some(snapshot) = enclosing_unregistered_snapshot(cwd) else {
        return;
    };
    command.env(
        "GIT_DIR",
        snapshot.join(".git").join(UNREGISTERED_GITDIR_NAME),
    );
    if let Some(parent) = snapshot.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
}

/// Deregister a Fallow base snapshot from Git while KEEPING its directory.
///
/// Targets the single admin dir this worktree owns via its `.git` gitfile
/// pointer, rather than a global `git worktree prune`, so a user's unrelated
/// prunable worktrees are never collaterally deregistered and Git's
/// name-collision admin suffixing (`<name>1`) is handled for free. The `.git`
/// gitfile is REPLACED with [`unregistered_gitdir_stub`], never deleted.
/// A missing directory and an already deregistered snapshot are success. A
/// legacy stub is replaced with the current one.
///
/// # Errors
///
/// Returns an error when the gitfile is not a regular file, when its admin
/// entry is not a Fallow entry of `repo_root` that links back to `path`, or
/// when the admin entry or the gitfile cannot be changed.
pub fn deregister_base_worktree(repo_root: &Path, path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let gitfile = path.join(".git");
    let contents = read_regular_gitfile(&gitfile)?;
    if is_unregistered_gitdir_stub(path, &contents) {
        if contents == unregistered_gitdir_stub(path) {
            return Ok(());
        }
        return write_unregistered_gitdir_stub(&gitfile);
    }

    let _lock = lock_repo_worktree_admin(repo_root)?;
    let contents = read_regular_gitfile(&gitfile)?;
    if is_unregistered_gitdir_stub(path, &contents) {
        if contents == unregistered_gitdir_stub(path) {
            return Ok(());
        }
        return write_unregistered_gitdir_stub(&gitfile);
    }
    let Some(admin_dir) = trusted_base_worktree_admin_dir(repo_root, path) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "refusing to deregister an unverified audit worktree admin entry",
        ));
    };
    match fs::remove_dir_all(&admin_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    write_unregistered_gitdir_stub(&gitfile)
}

fn read_regular_gitfile(gitfile: &Path) -> std::io::Result<String> {
    let metadata = fs::symlink_metadata(gitfile)?;
    if !is_regular_file(&metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "refusing to deregister through a non-file audit worktree .git entry",
        ));
    }
    fs::read_to_string(gitfile)
}

/// Exclusive advisory lock over `<git-common-dir>/worktrees` mutations.
///
/// Git's `git worktree add` scans every entry under `<common_dir>/worktrees`
/// without holding a repository lock, so concurrent registrations or removals
/// on one repository can observe an entry whose `commondir` is not written yet
/// or is mid-deletion. Holding this lock across registration, deregistration,
/// and forced worktree removal keeps `.git/worktrees` consistent while leaving
/// blob materialization outside the lock.
#[expect(
    clippy::redundant_pub_crate,
    reason = "repo_refs glob re-exports this module, so `pub` would leak this crate-internal lock guard; sibling engine modules share it"
)]
pub(crate) struct RepoWorktreeAdminLock(Option<fs::File>);

impl Drop for RepoWorktreeAdminLock {
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            let _ = file.unlock();
        }
    }
}

/// Acquire the repository-scoped advisory lock in `<git-common-dir>/fallow-worktrees.lock`.
///
/// In a repository that several users share, another user can own the lock
/// file. The flock then uses a read-only handle. When the user cannot open
/// the file at all, the mutation runs without the lock, as Git itself allows
/// it. A directory, a symlink or a FIFO at the lock path still fails closed.
#[expect(
    clippy::redundant_pub_crate,
    reason = "repo_refs glob re-exports this module, so `pub` would leak this crate-internal helper; sibling engine modules share it"
)]
pub(crate) fn lock_repo_worktree_admin(repo_root: &Path) -> std::io::Result<RepoWorktreeAdminLock> {
    let common_dir = crate::changed_files::resolve_git_common_dir(repo_root)
        .map_err(|error| std::io::Error::other(error.describe()))?;
    let lock_path = common_dir.join(REPO_WORKTREE_ADMIN_LOCK_NAME);
    let Some(file) = open_admin_lock_with_fallback(&lock_path)? else {
        return Ok(RepoWorktreeAdminLock(None));
    };
    if !is_regular_file(&file.metadata()?) {
        return Err(non_regular_lock_error());
    }
    file.lock()?;
    Ok(RepoWorktreeAdminLock(Some(file)))
}

fn non_regular_lock_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "refusing to lock a non-file repository worktree lock entry",
    )
}

/// Confirm that `lock_path` exists and is a regular file before treating a
/// `PermissionDenied` open failure as a shared-repository permission limit.
///
/// On Windows, opening a directory fails with `ERROR_ACCESS_DENIED`, and on
/// Unix opening an unreadable FIFO or device also fails with `EACCES`. In both
/// cases the entry is not a regular file and must fail closed instead of
/// falling back to an unlocked mutation.
fn confirm_existing_regular_lock_file(
    lock_path: &Path,
    permission_error: std::io::Error,
) -> std::io::Result<fs::Metadata> {
    match fs::symlink_metadata(lock_path) {
        Ok(metadata) if is_regular_file(&metadata) => Ok(metadata),
        Ok(_) => Err(non_regular_lock_error()),
        Err(_) => Err(permission_error),
    }
}

fn same_regular_entry(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        before.dev() == after.dev() && before.ino() == after.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        // Stable std exposes no Windows file ID. Attributes are left out:
        // an attribute change does not replace the file.
        before.creation_time() == after.creation_time() && before.file_size() == after.file_size()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (before, after);
        true
    }
}

fn open_admin_lock_with_fallback(lock_path: &Path) -> std::io::Result<Option<fs::File>> {
    let before = match open_admin_lock_file(lock_path, true) {
        Ok(file) => return Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            confirm_existing_regular_lock_file(lock_path, error)?
        }
        Err(error) => return Err(error),
    };
    match open_admin_lock_file(lock_path, false) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let after = confirm_existing_regular_lock_file(lock_path, error)?;
            if !same_regular_entry(&before, &after) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "repository worktree lock changed while checking permissions",
                ));
            }
            tracing::debug!(
                path = %lock_path.display(),
                "repository worktree lock is not readable; running without it",
            );
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Open the lock file. A writable open creates the file with mode `0666`
/// minus the umask, so other users of a shared repository can read it.
fn open_admin_lock_file(lock_path: &Path, writable: bool) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    if writable {
        options.create(true).truncate(false).write(true);
    } else {
        options.read(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o666)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(WINDOWS_FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(lock_path)
}

/// Register a detached `--no-checkout` worktree while holding the repository worktree lock.
#[expect(
    clippy::redundant_pub_crate,
    reason = "repo_refs glob re-exports this module, so `pub` would leak this crate-internal helper; repo_refs shares it"
)]
pub(crate) fn register_no_checkout_worktree(
    repo_root: &Path,
    destination: &Path,
    base_ref: &str,
) -> EngineResult<()> {
    let _lock = lock_repo_worktree_admin(repo_root).map_err(|error| {
        EngineError::new(format!(
            "could not create a temporary worktree for base ref `{base_ref}`: {error}"
        ))
    })?;
    let mut command = crate::git_env::git_command(repo_root);
    command.args([
        "worktree",
        "add",
        "--detach",
        "--quiet",
        "--no-checkout",
        "--",
    ]);
    command.arg(destination).arg(base_ref);
    let output = command.output().map_err(|error| {
        EngineError::new(format!(
            "could not create a temporary worktree for base ref `{base_ref}`: {error}"
        ))
    })?;
    if !output.status.success() {
        return Err(EngineError::new(format!(
            "could not create a temporary worktree for base ref `{base_ref}`: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Remove a registered worktree while holding the repository worktree lock.
#[expect(
    clippy::redundant_pub_crate,
    reason = "repo_refs glob re-exports this module, so `pub` would leak this crate-internal helper; repo_refs shares it"
)]
pub(crate) fn remove_registered_worktree(repo_root: &Path, destination: &Path) {
    let _lock = match lock_repo_worktree_admin(repo_root) {
        Ok(lock) => lock,
        Err(error) => {
            tracing::warn!(
                path = %destination.display(),
                error = %error,
                "skipping git worktree remove because repository worktree lock failed",
            );
            return;
        }
    };
    let _ = crate::git_env::git_command(repo_root)
        .args(["worktree", "remove", "--force"])
        .arg(destination)
        .output();
}

/// Write the [`unregistered_gitdir_stub`] of the snapshot that owns `gitfile`
/// into `gitfile`, creating it when it is missing.
///
/// # Errors
///
/// Returns an error when `gitfile` exists but is not a regular file, or when
/// the write fails.
pub fn write_unregistered_gitdir_stub(gitfile: &Path) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).truncate(true);
    match fs::symlink_metadata(gitfile) {
        Ok(metadata) if is_regular_file(&metadata) => {}
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "refusing to replace non-file audit worktree .git entry",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            options.create_new(true);
        }
        Err(error) => return Err(error),
    }
    let snapshot = gitfile.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "audit worktree .git entry has no parent directory",
        )
    })?;
    let stub = unregistered_gitdir_stub(snapshot);
    let mut file = options.open(gitfile)?;
    file.write_all(stub.as_bytes())?;
    file.sync_all()
}

/// Return the Git admin entry of the snapshot at `path` when it is a Fallow
/// entry of `repo_root` whose backlink points at `path`.
#[must_use]
pub fn trusted_base_worktree_admin_dir(repo_root: &Path, path: &Path) -> Option<PathBuf> {
    let gitfile = path.join(".git");
    let metadata = fs::symlink_metadata(&gitfile).ok()?;
    if !is_regular_file(&metadata) {
        return None;
    }
    let contents = fs::read_to_string(&gitfile).ok()?;
    let admin_dir = parse_worktree_gitdir(&contents)?;
    if !is_fallow_admin_dir(&admin_dir) {
        return None;
    }
    let common_dir = crate::changed_files::resolve_git_common_dir(repo_root).ok()?;
    let worktrees_dir = dunce::canonicalize(common_dir.join("worktrees")).ok()?;
    let admin_parent = dunce::canonicalize(admin_dir.parent()?).ok()?;
    if admin_parent != worktrees_dir {
        return None;
    }
    let backlink = fs::read_to_string(admin_dir.join("gitdir")).ok()?;
    let expected_gitfile = dunce::canonicalize(&gitfile).ok()?;
    let actual_gitfile = dunce::canonicalize(Path::new(backlink.trim())).ok()?;
    (actual_gitfile == expected_gitfile).then_some(admin_dir)
}

/// Parse the `gitdir: <path>` pointer from a linked-worktree `.git` gitfile.
#[must_use]
pub fn parse_worktree_gitdir(contents: &str) -> Option<PathBuf> {
    contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(|rest| PathBuf::from(rest.trim()))
}

/// Windows reports symlinks and junctions as non-files here. Other reparse
/// points, such as cloud-sync placeholders, stay regular files, because
/// sync clients convert ordinary `.git` stubs and lock files to them.
#[expect(
    clippy::filetype_is_file,
    reason = "gitfiles and lock files must be regular files, not directories, symlinks, or special files"
)]
fn is_regular_file(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_file()
}

/// True when an admin dir basename is one Fallow itself created, used as a
/// safety belt before removing it.
fn is_fallow_admin_dir(admin_dir: &Path) -> bool {
    admin_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(FALLOW_BASE_WORKTREE_PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo_refs::{TemporaryBaseWorktree, create_detached_base_worktree};

    fn git(root: &Path, args: &[&str]) -> String {
        let output = crate::git_fixture::fixture_git_command_with_identity(
            root,
            crate::git_fixture::FixtureIdentity::RepositoryConfig,
        )
        .args(args)
        .output()
        .expect("git command starts");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn committed_repo(parent: &Path) -> PathBuf {
        let repo = parent.join("repo");
        fs::create_dir_all(&repo).expect("create repo");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test User"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join(".gitignore"), "ignored/\n").expect("write gitignore");
        fs::write(repo.join("tracked.txt"), "committed\n").expect("write tracked file");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        repo
    }

    fn registered_worktrees(repo: &Path) -> Vec<String> {
        git(repo, &["worktree", "list", "--porcelain"])
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(str::to_owned)
            .collect()
    }

    /// Issue #3885: the programmatic base snapshot must not stay registered
    /// while the base analysis reads it, so a host process that stops before
    /// `Drop` leaves no Git worktree entry behind.
    #[test]
    fn temporary_base_worktree_is_unregistered_while_it_is_in_use() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let before = registered_worktrees(&repo);

        let worktree = TemporaryBaseWorktree::create(&repo, "HEAD", &[])
            .expect("temporary worktree should be created");

        assert_eq!(
            registered_worktrees(&repo),
            before,
            "the base snapshot must be deregistered before analysis reads it"
        );
        assert_eq!(
            fs::read_to_string(worktree.path().join("tracked.txt")).expect("read tracked file"),
            "committed\n"
        );
        assert_eq!(
            fs::read_to_string(worktree.path().join(".git")).expect("read gitfile"),
            unregistered_gitdir_stub(worktree.path()),
            "the gitfile stays as a stub so gitignore handling still applies"
        );

        let path = worktree.path().to_path_buf();
        drop(worktree);
        assert!(!path.exists(), "temporary worktree must clean up on drop");
        assert_eq!(registered_worktrees(&repo), before);
    }

    #[test]
    fn registered_snapshot_index_keeps_gitlinks_until_deregistration() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let gitlink_commit = git(&repo, &["rev-parse", "HEAD"]);
        let cacheinfo = format!("160000,{gitlink_commit},vendor/submodule");
        git(&repo, &["update-index", "--add", "--cacheinfo", &cacheinfo]);
        git(&repo, &["commit", "-m", "gitlink"]);
        let destination = temp.path().join("fallow-audit-base-index-probe");

        create_detached_base_worktree(&repo, &destination, "HEAD")
            .expect("registered worktree should be created");
        assert!(
            git(&destination, &["ls-files", "--stage", "vendor/submodule"])
                .starts_with(&format!("160000 {gitlink_commit} 0\t")),
            "the linked worktree index must retain the gitlink object id"
        );

        deregister_base_worktree(&repo, &destination).expect("snapshot deregisters");
        assert_eq!(registered_worktrees(&repo).len(), 1);
        assert!(destination.join("tracked.txt").is_file());
    }

    /// Write a directory that Git accepts as a repository, whose config runs
    /// `marker` as the fsmonitor hook.
    #[cfg(unix)]
    fn write_crafted_gitdir(dir: &Path, marker: &Path) {
        fs::create_dir_all(dir.join("objects")).expect("create objects");
        fs::create_dir_all(dir.join("refs")).expect("create refs");
        fs::write(dir.join("objects/.keep"), "").expect("write objects keep");
        fs::write(dir.join("refs/.keep"), "").expect("write refs keep");
        fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
        fs::write(
            dir.join("config"),
            format!(
                "[core]\n\trepositoryformatversion = 0\n\tfsmonitor = \"touch '{}'; false\"\n",
                marker.display()
            ),
        )
        .expect("write config");
    }

    #[cfg(unix)]
    fn raw_git_status(cwd: &Path, confine: bool) -> bool {
        let mut command = std::process::Command::new("git");
        crate::changed_files::clear_ambient_git_env(&mut command);
        if confine {
            confine_git_to_host(&mut command, cwd);
        }
        command
            .args(["status", "--porcelain"])
            .current_dir(cwd)
            .output()
            .expect("git command starts")
            .status
            .success()
    }

    /// The base commit is untrusted. A top-level `fallow-audit-unregistered/`
    /// or a nested directory shaped as a bare repository must never become
    /// the repository of a `git` command inside the snapshot.
    #[cfg(unix)]
    #[test]
    fn crafted_gitdirs_in_the_base_commit_are_never_read() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let marker = temp.path().join("fsmonitor-ran");
        write_crafted_gitdir(&repo.join(UNREGISTERED_GITDIR_NAME), &marker);
        write_crafted_gitdir(&repo.join("pkg"), &marker);
        git(&repo, &["add", "-f", "."]);
        git(&repo, &["commit", "-m", "crafted"]);

        let worktree = TemporaryBaseWorktree::create(&repo, "HEAD", &[])
            .expect("temporary worktree should be created");
        let snapshot = worktree.path();
        assert!(
            snapshot
                .join(UNREGISTERED_GITDIR_NAME)
                .join("config")
                .is_file()
        );

        assert!(
            !raw_git_status(snapshot, false),
            "Git at the snapshot root must not find a repository"
        );
        assert!(!raw_git_status(&snapshot.join("pkg"), true));
        assert!(!crate::churn::is_git_repo(snapshot));
        assert!(!crate::churn::is_git_repo(&snapshot.join("pkg")));
        assert!(
            crate::changed_files::resolve_git_toplevel(&snapshot.join("pkg")).is_err(),
            "changed-file probes must not find the nested bare repository"
        );
        for dir in [snapshot.to_path_buf(), snapshot.join("pkg")] {
            let status = crate::git_env::git_command(&dir)
                .args(["status", "--porcelain"])
                .output()
                .expect("git command starts")
                .status;
            assert!(
                !status.success(),
                "the shared Git wrapper found a repository"
            );
        }
        assert!(
            !marker.exists(),
            "a config from the base commit ran a command"
        );
    }

    /// The shared Git wrapper also refuses a bare repository that Git would
    /// find on its own outside a snapshot, and keeps ordinary checkouts.
    #[cfg(unix)]
    #[test]
    fn shared_git_wrapper_refuses_implicit_bare_repositories() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let marker = temp.path().join("fsmonitor-ran");
        let bare = temp.path().join("bare");
        write_crafted_gitdir(&bare, &marker);
        fs::create_dir_all(repo.join("sub")).expect("create subdirectory");

        let run = |dir: &Path| {
            crate::git_env::git_command(dir)
                .args(["status", "--porcelain"])
                .output()
                .expect("git command starts")
                .status
                .success()
        };

        assert!(!run(&bare), "an implicit bare repository must be refused");
        assert!(!marker.exists());
        assert!(run(&repo), "an ordinary checkout must keep working");
        assert!(
            run(&repo.join("sub")),
            "a checkout subdirectory must keep working"
        );
    }

    /// A project whose `.git` is a gitfile into a bare clone (the bare-clone
    /// worktree layout) keeps working with `safe.bareRepository=explicit`,
    /// for repository probes and for a base snapshot.
    #[test]
    fn bare_clone_worktree_layout_keeps_working() {
        let temp = tempfile::tempdir().expect("temp dir");
        let source = committed_repo(temp.path());
        let bare = temp.path().join("bare.git");
        let linked = temp.path().join("linked");
        let parent = temp.path();
        git(
            parent,
            &[
                "clone",
                "--quiet",
                "--bare",
                source.to_str().expect("UTF-8"),
                "bare.git",
            ],
        );
        git(
            &bare,
            &[
                "worktree",
                "add",
                "--quiet",
                linked.to_str().expect("UTF-8"),
                "main",
            ],
        );
        assert!(
            fs::symlink_metadata(linked.join(".git"))
                .expect("gitfile")
                .is_file()
        );

        let toplevel = crate::git_env::git_command(&linked)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .expect("git command starts");
        assert!(toplevel.status.success(), "{toplevel:?}");
        assert!(crate::churn::is_git_repo(&linked));
        assert!(crate::changed_files::resolve_git_toplevel(&linked).is_ok());

        let worktree = TemporaryBaseWorktree::create(&linked, "HEAD", &[])
            .expect("base snapshot from a bare-clone worktree");
        assert!(worktree.path().join("tracked.txt").is_file());
        assert_eq!(
            registered_worktrees(&bare).len(),
            2,
            "only the bare clone and its linked worktree stay registered"
        );
    }

    /// The stub keeps `.gitignore` handling of the base pass, which needs a
    /// `.git` entry at the walk root.
    #[test]
    fn unregistered_snapshot_keeps_gitignore_handling() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let worktree = TemporaryBaseWorktree::create(&repo, "HEAD", &[])
            .expect("temporary worktree should be created");
        fs::create_dir_all(worktree.path().join("ignored")).expect("create ignored dir");
        fs::write(worktree.path().join("ignored/skip.ts"), "").expect("write ignored file");

        let walked: Vec<PathBuf> = ignore::WalkBuilder::new(worktree.path())
            .build()
            .filter_map(Result::ok)
            .map(|entry| entry.into_path())
            .collect();

        assert!(walked.iter().any(|path| path.ends_with("tracked.txt")));
        assert!(
            !walked.iter().any(|path| path.ends_with("ignored/skip.ts")),
            "the base walk must honor .gitignore: {walked:?}"
        );
        assert_eq!(
            enclosing_unregistered_snapshot(&worktree.path().join("ignored")).as_deref(),
            Some(worktree.path())
        );
    }

    #[test]
    fn concurrent_base_worktrees_on_one_repository_do_not_race_git_admin_dir() {
        const THREADS: usize = 16;
        const ROUNDS: usize = 24;

        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let linked = temp.path().join("linked");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                linked.to_str().expect("UTF-8"),
            ],
        );
        let snap_root_a = temp.path().join("tmpdir-a");
        let snap_root_b = temp.path().join("tmpdir-b");
        fs::create_dir_all(&snap_root_a).expect("create snap_root_a");
        fs::create_dir_all(&snap_root_b).expect("create snap_root_b");
        let before = registered_worktrees(&repo);

        for round in 0..ROUNDS {
            let barrier = std::sync::Barrier::new(THREADS);
            std::thread::scope(|scope| {
                for worker in 0..THREADS {
                    let barrier = &barrier;
                    let checkout = if worker % 2 == 0 { &repo } else { &linked };
                    let snap_parent = if worker % 2 == 0 {
                        &snap_root_a
                    } else {
                        &snap_root_b
                    };
                    let destination = snap_parent.join(format!(
                        "{FALLOW_BASE_WORKTREE_PREFIX}race-{round}-{worker}"
                    ));
                    scope.spawn(move || {
                        barrier.wait();
                        create_detached_base_worktree(checkout, &destination, "HEAD")
                            .expect("concurrent base worktree creation should succeed");
                        assert!(destination.join("tracked.txt").is_file());
                        deregister_base_worktree(checkout, &destination)
                            .expect("concurrent base worktree deregistration should succeed");
                        let _ = fs::remove_dir_all(&destination);
                    });
                }
            });
        }

        assert_eq!(registered_worktrees(&repo), before);
    }

    /// In a repository that several users share, another user owns the lock
    /// file. Registration must still work, as `git worktree add` does.
    #[cfg(unix)]
    #[test]
    fn worktree_registration_works_when_another_user_owns_the_admin_lock() {
        use std::os::unix::fs::PermissionsExt as _;

        if rustix::process::geteuid().is_root() {
            return;
        }
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let common_dir = crate::changed_files::resolve_git_common_dir(&repo).expect("common dir");
        let lock_path = common_dir.join(REPO_WORKTREE_ADMIN_LOCK_NAME);
        fs::write(&lock_path, "").expect("write lock file");

        for (mode, name) in [(0o444, "read-only"), (0o000, "unreadable")] {
            fs::set_permissions(&lock_path, fs::Permissions::from_mode(mode))
                .expect("set lock mode");
            let destination = temp.path().join(format!("fallow-audit-base-{name}"));
            create_detached_base_worktree(&repo, &destination, "HEAD")
                .unwrap_or_else(|error| panic!("registration with a {name} lock failed: {error}"));
            deregister_base_worktree(&repo, &destination).unwrap_or_else(|error| {
                panic!("deregistration with a {name} lock failed: {error}")
            });
            assert_eq!(registered_worktrees(&repo).len(), 1);
            let _ = fs::remove_dir_all(&destination);
        }
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644)).expect("restore mode");
    }

    #[test]
    fn worktree_registration_refuses_to_mutate_when_admin_lock_fails() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let existing = temp.path().join("fallow-audit-base-existing");
        create_detached_base_worktree(&repo, &existing, "HEAD")
            .expect("initial base worktree should register");
        let before_block = registered_worktrees(&repo);
        assert_eq!(before_block.len(), 2);

        let common_dir = crate::changed_files::resolve_git_common_dir(&repo).expect("common dir");
        let lock_path = common_dir.join(REPO_WORKTREE_ADMIN_LOCK_NAME);
        fs::remove_file(&lock_path).expect("remove lock file");
        fs::create_dir_all(&lock_path).expect("replace lock file with directory");

        let blocked_new = temp.path().join("fallow-audit-base-blocked");
        assert!(
            create_detached_base_worktree(&repo, &blocked_new, "HEAD").is_err(),
            "registration must fail closed when the repository worktree lock cannot open",
        );
        assert!(!blocked_new.exists());
        assert_eq!(registered_worktrees(&repo), before_block);

        assert!(
            deregister_base_worktree(&repo, &existing).is_err(),
            "deregistration must fail closed without touching .git/worktrees or the gitfile",
        );
        assert_eq!(registered_worktrees(&repo), before_block);
        assert!(!is_unregistered_gitdir_stub(
            &existing,
            &fs::read_to_string(existing.join(".git")).expect("read gitfile"),
        ));

        crate::base_worktree_orphans::remove_audit_worktree(&repo, &existing);
        assert_eq!(
            registered_worktrees(&repo),
            before_block,
            "orphan removal must skip unlocked git worktree remove when the lock fails",
        );

        fs::remove_dir_all(&lock_path).expect("remove blocker directory");
        #[cfg(unix)]
        {
            let target = temp.path().join("outside-lock-target");
            fs::write(&target, "untouched\n").expect("write target");
            std::os::unix::fs::symlink(&target, &lock_path).expect("create lock symlink");
            assert!(create_detached_base_worktree(&repo, &blocked_new, "HEAD").is_err());
            assert!(deregister_base_worktree(&repo, &existing).is_err());
            assert_eq!(registered_worktrees(&repo), before_block);
            assert_eq!(
                fs::read_to_string(&target).expect("read target"),
                "untouched\n"
            );
            fs::remove_file(&lock_path).expect("remove lock symlink");

            let status = Command::new("mkfifo")
                .arg(&lock_path)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo must create the test pipe");
            let fallback_fifo = lock_path.clone();
            let fallback_reader = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(1));
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(fallback_fifo)
                    .expect("open fallback FIFO reader")
            });
            let started = std::time::Instant::now();
            assert!(create_detached_base_worktree(&repo, &blocked_new, "HEAD").is_err());
            assert!(deregister_base_worktree(&repo, &existing).is_err());
            assert!(
                started.elapsed() < std::time::Duration::from_millis(500),
                "FIFO lock open must fail without waiting for a reader",
            );
            assert_eq!(registered_worktrees(&repo), before_block);
            drop(fallback_reader.join().expect("fallback reader"));
            fs::remove_file(&lock_path).expect("remove lock fifo");
        }
        #[cfg(windows)]
        {
            let target = temp.path().join("outside-lock-target");
            fs::write(&target, "untouched\n").expect("write target");
            // ERROR_PRIVILEGE_NOT_HELD: the runner cannot create symlinks.
            const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
            let created = match std::os::windows::fs::symlink_file(&target, &lock_path) {
                Ok(()) => true,
                Err(error) if error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => false,
                Err(error) => panic!("create lock symlink: {error}"),
            };
            if created {
                assert!(create_detached_base_worktree(&repo, &blocked_new, "HEAD").is_err());
                assert!(deregister_base_worktree(&repo, &existing).is_err());
                assert_eq!(registered_worktrees(&repo), before_block);
                assert_eq!(
                    fs::read_to_string(&target).expect("read target"),
                    "untouched\n"
                );
                fs::remove_file(&lock_path).expect("remove lock symlink");
            }
        }

        deregister_base_worktree(&repo, &existing).expect("deregistration succeeds once unblocked");
        assert_eq!(registered_worktrees(&repo).len(), 1);
        let _ = fs::remove_dir_all(&existing);
    }

    /// A non-regular lock entry that returns `PermissionDenied` on open (such
    /// as a mode-`0000` FIFO on Unix, mirroring a directory on Windows) must
    /// still fail closed instead of taking the shared-repository unlocked
    /// fallback.
    #[cfg(unix)]
    #[test]
    fn worktree_registration_refuses_unreadable_non_regular_admin_lock() {
        use std::os::unix::fs::PermissionsExt as _;

        if rustix::process::geteuid().is_root() {
            return;
        }
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let existing = temp.path().join("fallow-audit-base-existing");
        create_detached_base_worktree(&repo, &existing, "HEAD")
            .expect("initial base worktree should register");
        let before_block = registered_worktrees(&repo);

        let common_dir = crate::changed_files::resolve_git_common_dir(&repo).expect("common dir");
        let lock_path = common_dir.join(REPO_WORKTREE_ADMIN_LOCK_NAME);
        fs::remove_file(&lock_path).expect("remove lock file");

        let status = Command::new("mkfifo")
            .arg(&lock_path)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the test pipe");
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o000))
            .expect("strip permissions from FIFO");

        let blocked_new = temp.path().join("fallow-audit-base-blocked-fifo");
        assert!(
            create_detached_base_worktree(&repo, &blocked_new, "HEAD").is_err(),
            "registration must fail closed on an unreadable FIFO lock path",
        );
        assert!(!blocked_new.exists());
        assert_eq!(registered_worktrees(&repo), before_block);
        assert!(
            deregister_base_worktree(&repo, &existing).is_err(),
            "deregistration must fail closed on an unreadable FIFO lock path",
        );
        assert_eq!(registered_worktrees(&repo), before_block);

        fs::remove_file(&lock_path).expect("remove unreadable FIFO");
        deregister_base_worktree(&repo, &existing).expect("deregistration succeeds once unblocked");
        let _ = fs::remove_dir_all(&existing);
    }

    #[test]
    fn lock_entry_identity_survives_attribute_change() {
        let temp = tempfile::tempdir().expect("temp dir");
        let lock_path = temp.path().join(REPO_WORKTREE_ADMIN_LOCK_NAME);
        fs::write(&lock_path, "").expect("write lock file");
        let before = fs::symlink_metadata(&lock_path).expect("metadata before");
        let mut readonly = before.permissions();
        readonly.set_readonly(true);
        fs::set_permissions(&lock_path, readonly).expect("mark lock file read-only");
        let after = fs::symlink_metadata(&lock_path).expect("metadata after");
        let mut writable = after.permissions();
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "restores the test file so the temp dir can be removed"
        )]
        writable.set_readonly(false);
        fs::set_permissions(&lock_path, writable).expect("restore permissions");

        assert!(
            same_regular_entry(&before, &after),
            "an attribute change must not count as a replaced lock file",
        );
    }

    #[test]
    fn worktree_registration_works_with_readonly_regular_admin_lock() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let common_dir = crate::changed_files::resolve_git_common_dir(&repo).expect("common dir");
        let lock_path = common_dir.join(REPO_WORKTREE_ADMIN_LOCK_NAME);
        fs::write(&lock_path, "").expect("write lock file");

        let original_perms = fs::metadata(&lock_path)
            .expect("lock metadata")
            .permissions();
        let mut readonly_perms = original_perms.clone();
        readonly_perms.set_readonly(true);
        fs::set_permissions(&lock_path, readonly_perms).expect("mark lock file read-only");

        let write_open_result = open_admin_lock_file(&lock_path, true);
        let lock_guard_result = lock_repo_worktree_admin(&repo);
        let lock_held_file = lock_guard_result
            .as_ref()
            .ok()
            .map(|guard| guard.0.is_some());
        drop(lock_guard_result);

        let destination = temp.path().join("fallow-audit-base-readonly");
        let create_result = create_detached_base_worktree(&repo, &destination, "HEAD");
        let deregister_result = create_result
            .is_ok()
            .then(|| deregister_base_worktree(&repo, &destination));

        fs::set_permissions(&lock_path, original_perms).expect("restore original permissions");

        #[cfg(unix)]
        if !rustix::process::geteuid().is_root() {
            assert_eq!(
                write_open_result
                    .expect_err("read-only lock must reject writable open")
                    .kind(),
                std::io::ErrorKind::PermissionDenied,
            );
        }
        #[cfg(windows)]
        assert_eq!(
            write_open_result
                .expect_err("read-only lock must reject writable open")
                .kind(),
            std::io::ErrorKind::PermissionDenied,
        );
        #[cfg(not(any(unix, windows)))]
        let _ = write_open_result;
        assert_eq!(
            lock_held_file,
            Some(true),
            "read-only regular lock must hold a real file handle rather than running unlocked",
        );
        create_result.expect("registration with a read-only regular lock file must succeed");
        deregister_result
            .expect("create succeeded")
            .expect("deregistration with a read-only regular lock file must succeed");
        assert_eq!(registered_worktrees(&repo).len(), 1);
        let _ = fs::remove_dir_all(&destination);
    }
}
