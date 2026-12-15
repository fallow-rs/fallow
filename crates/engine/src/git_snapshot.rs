//! Identify detached audit snapshots before any Git read.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Last segment of the gitdir that the stub of a deregistered snapshot names.
pub const UNREGISTERED_GITDIR_NAME: &str = "fallow-audit-unregistered";

/// Stub of older versions. Its gitdir is relative, so Git resolves it inside
/// the snapshot, where the untrusted base commit can supply a directory of
/// that name with its own config. It is recognized only to replace it.
const LEGACY_UNREGISTERED_GITDIR_STUB: &str = "gitdir: fallow-audit-unregistered\n";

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
#[cfg(feature = "analysis")]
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
pub fn is_regular_file(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_file()
}
