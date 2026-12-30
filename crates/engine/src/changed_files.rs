//! Changed-file helpers owned by the engine boundary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use fallow_types::results::{AnalysisResults, SecurityFinding};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::duplication::{self, DuplicationReport};
use crate::result_scope::{
    Anchor, ComponentRule, OwnerRule, ProjectFinding, ResultScope, SiteRule,
};

pub use crate::git_process::{
    AMBIENT_GIT_ENV_VARS, clear_ambient_git_env, git_command as git_command_in,
};

/// Function pointer signature used to intercept short-running git
/// subprocesses spawned by changed-file helpers.
pub type ChangedFilesSpawnHook = fn(&mut std::process::Command) -> std::io::Result<Output>;

static SPAWN_HOOK: OnceLock<ChangedFilesSpawnHook> = OnceLock::new();

/// Classification of a changed-file git failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangedFilesError {
    /// Git ref failed validation before invoking `git`.
    InvalidRef(String),
    /// `git` binary not found or not executable.
    GitMissing(String),
    /// Command ran but the directory is not a git repository.
    NotARepository,
    /// Command ran but the ref is invalid or another git error occurred.
    GitFailed(String),
}

impl ChangedFilesError {
    /// Human-readable clause suitable for embedding in an error message.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::InvalidRef(err) => format!("invalid git ref: {err}"),
            Self::GitMissing(err) => format!("failed to run git: {err}"),
            Self::NotARepository => "not a git repository".to_owned(),
            Self::GitFailed(stderr) => augment_git_failed(stderr),
        }
    }

    /// Stable kebab-case token naming this failure, for machine consumers.
    ///
    /// One token per variant, so a consumer can branch on the cause without
    /// matching prose. Published on the wire as
    /// `request_outcomes["changed-since"].reason`.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::InvalidRef(_) => "invalid-ref",
            Self::GitMissing(_) => "git-missing",
            Self::NotARepository => "not-a-repository",
            Self::GitFailed(_) => "git-failed",
        }
    }

    /// The full sentence for a run whose `--changed-since` request could not be
    /// applied: what was asked, what happened instead, and the next step.
    ///
    /// The one prose source for this fact. The CLI writes it to stderr and
    /// publishes the same string on the envelope, so a log a human read and a
    /// report a script read cannot say different things.
    ///
    /// Git's own stderr is folded onto one line: the sentence travels into a
    /// jq-rendered CI annotation and into a rendered pull-request comment, and
    /// a multi-line value there splits one fact across two log records.
    #[must_use]
    pub fn changed_since_message(&self, git_ref: &str) -> String {
        let cause = self
            .describe()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "--changed-since '{git_ref}' was ignored because {cause}, so this report covers \
             the whole project instead of the changed files. {}",
            self.changed_since_remedy()
        )
    }

    /// The next step for [`Self::changed_since_message`], one per cause.
    const fn changed_since_remedy(&self) -> &'static str {
        match self {
            Self::InvalidRef(_) => {
                "Pass a ref git can resolve, such as a branch name or a commit sha."
            }
            Self::GitMissing(_) => {
                "Install git and make it available on PATH, or drop --changed-since."
            }
            Self::NotARepository => {
                "Run fallow from inside the repository, or drop --changed-since."
            }
            Self::GitFailed(_) => {
                "Verify the ref exists in this repository, and check out with full history."
            }
        }
    }
}

fn augment_git_failed(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("not a valid object name")
        || lower.contains("unknown revision")
        || lower.contains("ambiguous argument")
        || lower.contains("bad revision")
    {
        format!(
            "{stderr} (shallow clone? try `git fetch --unshallow`, or set `fetch-depth: 0` on actions/checkout / `GIT_DEPTH: 0` in GitLab CI)"
        )
    } else {
        stderr.to_owned()
    }
}

static EXCLUDE_UNTRACKED: AtomicBool = AtomicBool::new(false);

/// Leave untracked files out of every changed-file set and changed diff of
/// this process.
///
/// `fallow audit --staged` sets this switch. It audits a temporary worktree
/// that holds the staged index. The only untracked entries in that worktree
/// are the dependency links that the audit adds, and they are not changes.
pub fn exclude_untracked_files() {
    EXCLUDE_UNTRACKED.store(true, Ordering::Relaxed);
}

fn untracked_files_excluded() -> bool {
    EXCLUDE_UNTRACKED.load(Ordering::Relaxed)
}

/// Install a spawn-hook for changed-file git subprocesses.
pub fn set_spawn_hook(hook: ChangedFilesSpawnHook) {
    let _ = SPAWN_HOOK.set(hook);
}

/// Whether `s` is the all-zero Git null OID (40 zeros for SHA-1 or 64 zeros
/// for SHA-256) that CI push events pass for `github.event.before` on a newly
/// created branch.
#[must_use]
pub(crate) fn is_git_null_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b == b'0')
}

/// Validate a user-supplied git ref before passing it to git.
///
/// A commit message search (`^{/text}` or `:/text`) is refused: git walks
/// the whole history for it, and the ref then names no fixed commit.
pub(crate) fn validate_git_ref(s: &str) -> Result<&str, String> {
    if s.is_empty() {
        return Err("git ref cannot be empty".to_string());
    }
    if is_git_null_oid(s) {
        return Err(
            "all-zero Git null OID is not a commit (CI push events pass this for \
             github.event.before on a newly created branch)"
                .to_string(),
        );
    }
    if s.starts_with('-') {
        return Err("git ref cannot start with '-'".to_string());
    }
    if s.contains("..") {
        return Err(
            "git ref cannot be a range: pass the base ref only, fallow compares it with HEAD"
                .to_string(),
        );
    }
    if s.contains("^{/") || s.contains(":/") {
        return Err("git ref cannot search commit messages".to_string());
    }
    let mut in_braces = false;
    for c in s.chars() {
        match c {
            '{' if in_braces => return Err("git ref has nested '{'".to_string()),
            '{' => in_braces = true,
            '}' => in_braces = false,
            ':' | ' ' if in_braces => {}
            c if c.is_ascii_alphanumeric()
                || matches!(c, '.' | '_' | '-' | '/' | '~' | '^' | '@' | '{' | '}') => {}
            _ => return Err(format!("git ref contains disallowed character: '{c}'")),
        }
    }
    if in_braces {
        return Err("git ref has unclosed '{'".to_string());
    }
    Ok(s)
}

/// The one path that a `git rev-parse` path query prints, without the line
/// end that git adds. Only one trailing `\n` (and a `\r` before it) goes, so
/// a path that ends in a space or another blank stays the same path. Output
/// that is not UTF-8 returns `None`: a lossy conversion would name another
/// path.
#[must_use]
pub fn git_path_line(stdout: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(stdout).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    Some(text.strip_suffix('\r').unwrap_or(text))
}

fn non_utf8_output(query: &str) -> ChangedFilesError {
    ChangedFilesError::GitFailed(format!(
        "git rev-parse {query} printed a path that is not UTF-8"
    ))
}

/// Resolve the canonical git toplevel for `cwd`.
pub fn resolve_git_toplevel(cwd: &Path) -> Result<PathBuf, ChangedFilesError> {
    let output = spawn_output(&mut git_command(cwd, &["rev-parse", "--show-toplevel"]))
        .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("not a git repository") {
            ChangedFilesError::NotARepository
        } else {
            ChangedFilesError::GitFailed(stderr.trim().to_owned())
        });
    }

    let trimmed =
        git_path_line(&output.stdout).ok_or_else(|| non_utf8_output("--show-toplevel"))?;
    if trimmed.is_empty() {
        return Err(ChangedFilesError::GitFailed(
            "git rev-parse --show-toplevel returned empty output".to_owned(),
        ));
    }

    let path = PathBuf::from(trimmed);
    Ok(dunce::canonicalize(&path).unwrap_or(path))
}

/// Resolve the canonical git common directory for `cwd`.
pub fn resolve_git_common_dir(cwd: &Path) -> Result<PathBuf, ChangedFilesError> {
    let output = spawn_output(&mut git_command(
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("not a git repository") {
            ChangedFilesError::NotARepository
        } else {
            ChangedFilesError::GitFailed(stderr.trim().to_owned())
        });
    }

    let trimmed =
        git_path_line(&output.stdout).ok_or_else(|| non_utf8_output("--git-common-dir"))?;
    if trimmed.is_empty() {
        return Err(ChangedFilesError::GitFailed(
            "git rev-parse --git-common-dir returned empty output".to_owned(),
        ));
    }

    let path = PathBuf::from(trimmed);
    Ok(dunce::canonicalize(&path).unwrap_or(path))
}

/// Resolve the folder from which Git runs the hooks of `cwd`.
///
/// Git reads `core.hooksPath` when it is set, and resolves a relative value
/// against the work tree. Otherwise the folder is `hooks` in the common
/// directory, which a linked worktree shares with the main checkout. The
/// folder does not have to exist. Git prints a relative path against `cwd`,
/// so the probe works without `--path-format`, which needs Git 2.31.
///
/// # Errors
///
/// Returns the reason when git is missing, `cwd` is not in a repository, or
/// git prints anything other than one path.
pub fn resolve_git_hooks_dir(cwd: &Path) -> Result<PathBuf, ChangedFilesError> {
    let mut command = crate::git_process::git_command_with_repository_hooks(cwd);
    command.args(["rev-parse", "--git-path", "hooks"]);
    let output =
        spawn_output(&mut command).map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("not a git repository") {
            ChangedFilesError::NotARepository
        } else {
            ChangedFilesError::GitFailed(stderr.trim().to_owned())
        });
    }
    let trimmed =
        git_path_line(&output.stdout).ok_or_else(|| non_utf8_output("--git-path hooks"))?;
    if trimmed.is_empty() || trimmed.lines().count() != 1 {
        return Err(ChangedFilesError::GitFailed(format!(
            "git rev-parse --git-path hooks printed {trimmed:?}"
        )));
    }
    let base = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    Ok(fallow_io::path_guard::lexically_normalized(
        &base.join(trimmed),
    ))
}

/// Resolve the canonical git common directory and toplevel for `cwd` with
/// one `git rev-parse` call.
///
/// The result equals [`resolve_git_common_dir`] and [`resolve_git_toplevel`],
/// at the cost of one subprocess instead of two. It fails where either single
/// probe fails, for example in a bare repository, which has no toplevel, and
/// when git prints anything other than two paths. A caller that needs one of
/// the two paths in that case calls the single probe.
///
/// # Errors
///
/// Returns the reason when git is missing, `cwd` is not in a work tree, or the
/// output is not two paths.
pub fn resolve_git_common_dir_and_toplevel(
    cwd: &Path,
) -> Result<(PathBuf, PathBuf), ChangedFilesError> {
    let output = spawn_output(&mut git_command(
        cwd,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-toplevel",
        ],
    ))
    .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("not a git repository") {
            ChangedFilesError::NotARepository
        } else {
            ChangedFilesError::GitFailed(stderr.trim().to_owned())
        });
    }

    let raw =
        std::str::from_utf8(&output.stdout).map_err(|_| non_utf8_output("--show-toplevel"))?;
    let raw = raw.strip_suffix('\n').unwrap_or(raw);
    let mut lines = raw
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let (Some(common), Some(toplevel), None) = (lines.next(), lines.next(), lines.next()) else {
        return Err(ChangedFilesError::GitFailed(
            "git rev-parse did not print one common dir and one toplevel".to_owned(),
        ));
    };
    let canonical = |line: &str| {
        let path = PathBuf::from(line);
        dunce::canonicalize(&path).unwrap_or(path)
    };
    if common.is_empty() || toplevel.is_empty() {
        return Err(ChangedFilesError::GitFailed(
            "git rev-parse returned an empty path".to_owned(),
        ));
    }
    Ok((canonical(common), canonical(toplevel)))
}

#[path = "changed_files_committed.rs"]
mod committed;
pub use committed::{committed_changed_files_since, try_get_committed_renamed_files};

#[path = "changed_files_excluded.rs"]
mod excluded;
pub use excluded::{load_excluded_untracked_paths, set_excluded_untracked_paths};

/// Get files changed since a git ref.
fn try_get_changed_files(
    root: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let toplevel = resolve_git_toplevel(root)?;
    try_get_changed_files_with_toplevel(root, &toplevel, git_ref)
}

/// Resolve changed files for a git ref relative to a project root.
///
/// # Errors
///
/// Returns an error when git cannot resolve the ref or repository state.
pub fn changed_files(root: &Path, git_ref: &str) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    try_get_changed_files(root, git_ref)
}

/// Resolve several refs against one working tree. The HEAD diff and untracked
/// inventory do not depend on the ref, so a package-baseline run reads them
/// once while still resolving each ref's committed diff independently.
pub(crate) struct ChangedFilesBatch<'a> {
    cwd: &'a Path,
    toplevel: PathBuf,
    working_tree: Option<FxHashSet<PathBuf>>,
}

impl<'a> ChangedFilesBatch<'a> {
    pub(crate) fn new(cwd: &'a Path, first_ref: &str) -> Result<Self, ChangedFilesError> {
        validate_git_ref(first_ref).map_err(ChangedFilesError::InvalidRef)?;
        Ok(Self {
            cwd,
            toplevel: resolve_git_toplevel(cwd)?,
            working_tree: None,
        })
    }

    pub(crate) fn changed_files(
        &mut self,
        git_ref: &str,
    ) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
        let mut files = committed_changed_files(self.cwd, &self.toplevel, git_ref)?;
        if self.working_tree.is_none() {
            self.working_tree = Some(working_tree_changed_files(self.cwd, &self.toplevel)?);
        }
        if let Some(working_tree) = &self.working_tree {
            files.extend(working_tree.iter().cloned());
        }
        Ok(files)
    }
}

const WORKING_TREE_DIFF_ARGS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=dirty",
    "--name-only",
    "-z",
    "HEAD",
    "--",
];
const WORKING_TREE_RENAMES_ARGS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=dirty",
    "--name-status",
    "-z",
    "--find-renames",
    "HEAD",
    "--",
];
const UNTRACKED_FILES_ARGS: &[&str] = &[
    "ls-files",
    "--full-name",
    "--others",
    "--exclude-standard",
    "-z",
];

/// Get changed files and the git toplevel used to resolve them.
pub fn try_get_changed_files_with_toplevel(
    cwd: &Path,
    toplevel: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let (committed, working_tree) = std::thread::scope(|scope| {
        let working_tree = scope.spawn(|| working_tree_changed_files(cwd, toplevel));
        let committed = committed_changed_files_validated(cwd, toplevel, git_ref);
        let working_tree = working_tree
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        (committed, working_tree)
    });
    let mut files = committed?;
    files.extend(working_tree?);
    Ok(files)
}

fn committed_changed_files(
    cwd: &Path,
    toplevel: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    committed_changed_files_validated(cwd, toplevel, git_ref)
}

fn committed_changed_files_validated(
    cwd: &Path,
    toplevel: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    collect_git_paths(
        cwd,
        toplevel,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "-z",
            "--end-of-options",
            &format!("{git_ref}...HEAD"),
            "--",
        ],
    )
}

fn working_tree_changed_files(
    cwd: &Path,
    toplevel: &Path,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    if untracked_files_excluded() {
        return collect_git_paths(cwd, toplevel, WORKING_TREE_DIFF_ARGS);
    }
    let (tracked, untracked) = std::thread::scope(|scope| {
        let untracked = scope.spawn(|| {
            let mut paths = collect_git_paths(cwd, toplevel, UNTRACKED_FILES_ARGS)?;
            excluded::filter_excluded_untracked(&mut paths);
            Ok(paths)
        });
        let tracked = collect_git_paths(cwd, toplevel, WORKING_TREE_DIFF_ARGS);
        let untracked = untracked
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        (tracked, untracked)
    });
    let mut files = tracked?;
    files.extend(untracked?);
    Ok(files)
}

/// A file rename detected between a git ref's merge base and the working
/// tree, with absolute paths joined onto the git toplevel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedFile {
    /// Absolute pre-rename path (exists in the base tree).
    pub from: PathBuf,
    /// Absolute post-rename path (exists in the current tree).
    pub to: PathBuf,
}

/// Detect renamed files between a git ref's merge base and the current tree.
///
/// Covers the committed range (`<ref>...HEAD`) plus renames between `HEAD`
/// and the working tree, mirroring the tracked scope of
/// [`try_get_changed_files_with_toplevel`]. A rename committed as `a -> b` and
/// then made as `b -> c` is composed into one `a -> c` entry.
///
/// A move can also span the two ranges, for example a commit that deletes a
/// file and a working tree that adds it at a new path. When both ranges change
/// a file, a diff of the working tree against the merge base adds each such
/// move. The two range queries keep precedence:
/// each range has its own rename limit, and a later rewrite of a renamed file
/// stays a rename. The spanning diff is best effort: when it fails, for
/// example on a blob that a partial clone did not fetch, the range renames
/// stay.
///
/// Copies are intentionally not reported: a copy leaves the original in
/// place, so findings on the copy are genuinely new.
///
/// # Errors
///
/// Returns an error when git cannot resolve the ref or repository state.
pub fn try_get_renamed_files(
    root: &Path,
    git_ref: &str,
) -> Result<Vec<RenamedFile>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let toplevel = resolve_git_toplevel(root)?;
    let (committed, working) = std::thread::scope(|scope| {
        let working =
            scope.spawn(|| collect_git_name_status(root, &toplevel, WORKING_TREE_RENAMES_ARGS));
        let committed = committed::committed_name_status(root, &toplevel, git_ref);
        let working = working
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        (committed, working)
    });
    let (committed, working) = (committed?, working?);
    let may_span = committed.changes_a_file && working.changes_a_file;
    let mut renames = committed.renames;
    let mut index_by_to: FxHashMap<PathBuf, usize> = renames
        .iter()
        .enumerate()
        .map(|(index, rename)| (rename.to.clone(), index))
        .collect();
    for pair in working.renames {
        if let Some(index) = index_by_to.remove(&pair.from) {
            index_by_to.insert(pair.to.clone(), index);
            renames[index].to = pair.to;
        } else {
            index_by_to.insert(pair.to.clone(), renames.len());
            renames.push(pair);
        }
    }
    if may_span {
        add_spanning_renames(root, &toplevel, git_ref, &mut renames);
    }
    Ok(renames)
}

/// Detect files renamed between `git_ref` and the current working tree,
/// including direct moves from `git_ref` when `git_ref` is not an ancestor of
/// `HEAD` (such as `MERGE_HEAD` during a pending `--no-commit` merge).
///
/// # Errors
///
/// Returns an error when git cannot resolve the ref or repository state.
pub(crate) fn try_get_renamed_files_from_commit(
    root: &Path,
    git_ref: &str,
) -> Result<Vec<RenamedFile>, ChangedFilesError> {
    let mut renames = try_get_renamed_files(root, git_ref)?;
    let toplevel = resolve_git_toplevel(root)?;
    merge_renames_against_tree(root, &toplevel, git_ref, &mut renames);
    Ok(renames)
}

/// Add each move of the working tree against the merge base whose source and
/// destination no range rename uses. Best effort: a failed query adds nothing.
fn add_spanning_renames(
    root: &Path,
    toplevel: &Path,
    git_ref: &str,
    renames: &mut Vec<RenamedFile>,
) {
    let Ok(merge_base) = resolve_merge_base(root, git_ref) else {
        return;
    };
    merge_renames_against_tree(root, toplevel, &merge_base, renames);
}

/// Add each move of the working tree against `tree_ref` whose source and
/// destination `renames` do not already use. Best effort: a failed query adds
/// nothing.
fn merge_renames_against_tree(
    root: &Path,
    toplevel: &Path,
    tree_ref: &str,
    renames: &mut Vec<RenamedFile>,
) {
    let Ok(spanning) = collect_git_name_status(
        root,
        toplevel,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=dirty",
            "--name-status",
            "-z",
            "--find-renames",
            "--end-of-options",
            tree_ref,
            "--",
        ],
    ) else {
        return;
    };
    let mut sources: FxHashSet<PathBuf> = renames.iter().map(|r| r.from.clone()).collect();
    let mut destinations: FxHashSet<PathBuf> = renames.iter().map(|r| r.to.clone()).collect();
    for pair in spanning.renames {
        if !sources.contains(&pair.from) && !destinations.contains(&pair.to) {
            sources.insert(pair.from.clone());
            destinations.insert(pair.to.clone());
            renames.push(pair);
        }
    }
}

/// The merge base of `git_ref` and `HEAD`.
fn resolve_merge_base(root: &Path, git_ref: &str) -> Result<String, ChangedFilesError> {
    let output = spawn_output(&mut git_command(root, &["merge-base", git_ref, "HEAD"]))
        .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
    if !output.status.success() {
        return Err(changed_files_error_from_output(&output));
    }
    let merge_base = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if merge_base.is_empty() {
        return Err(ChangedFilesError::GitFailed(
            "git merge-base returned empty output".to_owned(),
        ));
    }
    Ok(merge_base)
}

/// The renames of one `--name-status -z` diff, and whether it changes a
/// file.
struct NameStatus {
    renames: Vec<RenamedFile>,
    changes_a_file: bool,
}

/// Run a `--name-status -z` diff and collect its `R` (rename) pairs.
///
/// The `-z` stream alternates status and path fields separated by NUL; rename
/// and copy statuses (`R<score>` / `C<score>`) carry two path fields (old then
/// new), every other status carries one.
fn collect_git_name_status(
    cwd: &Path,
    toplevel: &Path,
    args: &[&str],
) -> Result<NameStatus, ChangedFilesError> {
    let output = committed::spawn_diff_with_promisor_retry(cwd, args)?;

    if !output.status.success() {
        return Err(changed_files_error_from_output(&output));
    }

    let mut fields = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut status = NameStatus {
        renames: Vec::new(),
        changes_a_file: false,
    };
    while let Some(code) = fields.next() {
        let Some(first_path) = fields.next() else {
            break;
        };
        status.changes_a_file = true;
        match code.first() {
            Some(b'R') => {
                let Some(second_path) = fields.next() else {
                    break;
                };
                status.renames.push(RenamedFile {
                    from: toplevel.join(git_path_from_bytes(first_path)),
                    to: toplevel.join(git_path_from_bytes(second_path)),
                });
            }
            // Copies also carry two path fields but are conservatively treated
            // as new files, so only the extra field is consumed.
            Some(b'C') => {
                let _ = fields.next();
            }
            _ => {}
        }
    }
    Ok(status)
}

/// Return the raw git diff from a ref's merge base through the working tree.
///
/// The result includes committed, staged, unstaged, and untracked changes so it
/// covers the same scope as `try_get_changed_files`.
pub fn try_get_changed_diff(root: &Path, git_ref: &str) -> Result<String, ChangedFilesError> {
    changed_diff(root, git_ref, false)
}

/// Return a mutation scope diff with explicit rename and copy detection.
///
/// Ordinary copy detection considers modified sources without searching every
/// unchanged file. Git's configured similarity limit still applies.
pub fn try_get_mutation_diff(root: &Path, git_ref: &str) -> Result<String, ChangedFilesError> {
    changed_diff(root, git_ref, true)
}

/// The text of each root-relative path at the merge base of `git_ref` and
/// `HEAD`: the base of [`try_get_mutation_diff`]. A path that does not exist
/// at the merge base, or that is not UTF-8 text, is not in the result. A path
/// that exists but whose content does not read is an error.
pub fn try_read_merge_base_files(
    root: &Path,
    git_ref: &str,
    paths: &[String],
) -> Result<std::collections::BTreeMap<String, String>, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let merge_base = resolve_merge_base(root, git_ref)?;
    let mut texts = std::collections::BTreeMap::new();
    for path in paths {
        // `<commit>:./<path>` resolves the path from the working directory,
        // which is the project root, also below the repository root.
        let object = format!("{merge_base}:./{path}");
        let mut output = spawn_output(&mut git_command(root, &["cat-file", "blob", &object]))
            .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
        if !output.status.success() {
            // A path that is not in the merge-base tree is a new file. A path
            // that is in the tree but whose blob does not read, for example
            // in a partial clone without its remote, is an error: the base
            // text would be missing without a reason.
            let listed = spawn_output(&mut git_command(
                root,
                &["rev-parse", "--verify", "--quiet", &object],
            ))
            .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
            if listed.status.success() {
                let oid = String::from_utf8_lossy(&listed.stdout).trim().to_owned();
                if !oid.is_empty()
                    && crate::churn::prefetch::repo_has_promisor_pack(root)
                    && crate::churn::prefetch::prefetch_missing_blobs(root, &[oid])
                {
                    output = spawn_output(&mut git_command(root, &["cat-file", "blob", &object]))
                        .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
                }
                if !output.status.success() {
                    return Err(changed_files_error_from_output(&output));
                }
            } else {
                continue;
            }
        }
        if let Ok(text) = String::from_utf8(output.stdout) {
            texts.insert(path.clone(), text);
        }
    }
    Ok(texts)
}

/// Options of each patch diff that Fallow parses. The diff reader takes the
/// head path after `b/` and the base path after `a/`, so the prefixes are
/// explicit. `diff.mnemonicPrefix`, `diff.noprefix`, `diff.srcPrefix` and
/// `diff.dstPrefix` in a user config otherwise change them. A changed head
/// prefix drops each file of the diff, and a changed base prefix drops the
/// base path of a deleted file (#5983).
const PATCH_DIFF_ARGS: [&str; 5] = [
    "--no-ext-diff",
    "--no-textconv",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

fn changed_diff(
    root: &Path,
    git_ref: &str,
    detect_copies: bool,
) -> Result<String, ChangedFilesError> {
    validate_git_ref(git_ref).map_err(ChangedFilesError::InvalidRef)?;
    let toplevel = resolve_git_toplevel(root)?;
    let merge_base = resolve_merge_base(root, git_ref)?;

    let mut args = vec!["diff"];
    args.extend(PATCH_DIFF_ARGS);
    args.extend(["--ignore-submodules=dirty", "--relative", "--unified=0"]);
    if detect_copies {
        args.extend(["-M", "-C"]);
    }
    args.extend(["--end-of-options", &merge_base, "--"]);
    let output = committed::spawn_diff_with_promisor_retry(root, &args)?;

    if !output.status.success() {
        return Err(changed_files_error_from_output(&output));
    }

    let mut diff = String::from_utf8_lossy(&output.stdout).into_owned();
    append_untracked_diffs(root, &toplevel, &mut diff)?;
    Ok(diff)
}

fn append_untracked_diffs(
    root: &Path,
    toplevel: &Path,
    diff: &mut String,
) -> Result<(), ChangedFilesError> {
    if untracked_files_excluded() {
        return Ok(());
    }
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut untracked_paths = collect_git_paths(root, toplevel, UNTRACKED_FILES_ARGS)?;
    excluded::filter_excluded_untracked(&mut untracked_paths);
    let mut untracked: Vec<PathBuf> = untracked_paths
        .into_iter()
        .filter_map(|path| {
            path.strip_prefix(&canonical_root)
                .ok()
                .map(Path::to_path_buf)
        })
        .collect();
    untracked.sort_unstable();

    #[cfg(windows)]
    let empty_file = "NUL";
    #[cfg(not(windows))]
    let empty_file = "/dev/null";

    for path in untracked {
        let mut command = git_command(
            root,
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--unified=0",
                "--",
            ],
        );
        command.arg(empty_file).arg(untracked_path_arg(&path));
        let output =
            spawn_output(&mut command).map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(changed_files_error_from_output(&output));
        }
        if !diff.is_empty() && !diff.ends_with('\n') {
            diff.push('\n');
        }
        diff.push_str(&String::from_utf8_lossy(&output.stdout));
    }
    Ok(())
}

/// Forward-slashed relative path for the `git diff --no-index` argument.
/// Passing the native form on Windows makes git echo backslashes into the
/// `+++ b/` header, so every consumer keyed on forward-slashed diff paths
/// (added-line lookups included) silently misses the file.
fn untracked_path_arg(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn changed_files_error_from_output(output: &Output) -> ChangedFilesError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stderr.contains("not a git repository") {
        ChangedFilesError::NotARepository
    } else {
        ChangedFilesError::GitFailed(stderr.trim().to_owned())
    }
}

fn spawn_output(command: &mut Command) -> std::io::Result<Output> {
    if let Some(hook) = SPAWN_HOOK.get() {
        hook(command)
    } else {
        command.output()
    }
}

fn collect_git_paths(
    cwd: &Path,
    toplevel: &Path,
    args: &[&str],
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    let output = if args.first() == Some(&"diff") {
        committed::spawn_diff_with_promisor_retry(cwd, args)?
    } else {
        spawn_output(&mut git_command(cwd, args))
            .map_err(|e| ChangedFilesError::GitMissing(e.to_string()))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(if stderr.contains("not a git repository") {
            ChangedFilesError::NotARepository
        } else {
            ChangedFilesError::GitFailed(stderr.trim().to_owned())
        });
    }

    let files = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(git_path_from_bytes)
        .map(|path| toplevel.join(path))
        .collect();

    Ok(files)
}

/// Decode one NUL-separated `git` output path into a `PathBuf`.
///
/// Unix keeps the raw bytes, so a non-UTF-8 tree path survives intact.
/// Shared with `crate::churn`, which decodes the same `git` byte output under
/// the same semantics.
#[cfg(unix)]
pub(crate) fn git_path_from_bytes(path: &[u8]) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    PathBuf::from(OsString::from_vec(path.to_vec()))
}

/// Windows counterpart: there is no byte-oriented `OsString`, so decode
/// lossily and rewrite to backslash separators.
#[cfg(windows)]
pub(crate) fn git_path_from_bytes(path: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(path).replace('/', "\\"))
}

fn git_command(cwd: &Path, args: &[&str]) -> Command {
    let mut command = crate::git_env::git_command(cwd);
    // Older Git versions ignore unknown config keys and reject unknown diff options.
    command.args(["-c", "diff.relative=false"]).args(args);
    command
}

/// Scope dead-code results to findings affected by changed files.
///
/// Dependency-level issues stay unfiltered because whether a dependency is
/// unused is a graph-global fact, not a changed-file-local fact.
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn filter_results_by_changed_files(
    results: &mut AnalysisResults,
    changed_files: &FxHashSet<PathBuf>,
) {
    filter_results_by_path_scope(results, &NormalizedChangedFiles::new(changed_files));
}

/// Scope dead-code results like [`filter_results_by_changed_files`], but keep
/// every finding that an audit compares with its base.
///
/// A change can introduce a finding without a change to the file of that
/// finding: it removes the last use of a dependency, an export or a class
/// member, or a config change removes an entry point. `fallow audit --gate
/// new-only` compares these findings with the base, and reports only the ones
/// that the base did not report.
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn filter_results_by_changed_files_keeping_compared_findings(
    results: &mut AnalysisResults,
    changed_files: &FxHashSet<PathBuf>,
) {
    crate::audit::audit_keys::keeping_compared_findings(results, |results| {
        filter_results_by_changed_files(results, changed_files);
    });
}

/// Keep the dead-code findings with a file that `in_report` accepts.
///
/// A finding with several files stays complete when one of them is accepted.
/// The file of a dependency finding is its manifest or catalog file, and a
/// relative file is relative to `root`.
pub fn retain_findings_in_files(
    results: &mut AnalysisResults,
    root: &Path,
    in_report: impl Fn(&Path) -> bool,
) {
    let in_report = |path: &Path| {
        if path.is_absolute() {
            in_report(path)
        } else {
            in_report(&root.join(path))
        }
    };
    crate::result_scope::retain_in_scope(results, &ReportFiles(&in_report));
    results
        .unused_catalog_entries
        .retain(|finding| in_report(&finding.entry.path));
}

/// A test of finding files as a result scope that never edits a finding.
struct ReportFiles<'a, F: Fn(&Path) -> bool>(&'a F);

impl<F: Fn(&Path) -> bool> ResultScope for ReportFiles<'_, F> {
    fn keeps(&self, anchor: Anchor<'_>) -> bool {
        match anchor {
            Anchor::Line { path, .. } | Anchor::File { path } => (self.0)(path),
        }
    }

    fn keeps_project_finding(&self, finding: ProjectFinding<'_>) -> bool {
        match finding {
            ProjectFinding::ManifestDependency { manifest: path }
            | ProjectFinding::EmptyCatalogGroup { path }
            | ProjectFinding::CatalogReference { path }
            | ProjectFinding::DependencyOverride { path } => (self.0)(path),
            // The anchor has no path. `retain_findings_in_files` tests it.
            ProjectFinding::CatalogEntry => true,
        }
    }

    fn keeps_security_finding(&self, finding: &SecurityFinding) -> bool {
        (self.0)(&finding.path)
    }

    fn site_rule(&self) -> SiteRule {
        SiteRule::AnySite
    }

    fn owner_rule(&self) -> OwnerRule {
        OwnerRule::AnyOwner
    }

    fn component_rule(&self) -> ComponentRule {
        ComponentRule::All
    }
}

/// Path membership for one resolved result scope. Implementations own path
/// normalization so source and manifest findings use the same policy.
pub(crate) trait ChangedPathScope {
    fn contains(&self, path: &Path) -> bool;
    fn contains_workspace(&self, path: &Path) -> bool {
        self.contains(path)
    }
}

/// A changed-file set normalized the way every changed-file filter reads it.
#[derive(Debug, Clone, Default)]
pub(crate) struct NormalizedChangedFiles(FxHashSet<PathBuf>);

impl NormalizedChangedFiles {
    pub(crate) fn new(changed_files: &FxHashSet<PathBuf>) -> Self {
        Self(normalize_changed_files_set(changed_files))
    }
}

impl ChangedPathScope for NormalizedChangedFiles {
    fn contains(&self, path: &Path) -> bool {
        contains_normalized(&self.0, path)
    }

    fn contains_workspace(&self, path: &Path) -> bool {
        normalized_set_contains_path(&self.0, path)
    }
}

/// A path scope as a result scope: a finding is in scope when its file is.
struct ChangedPaths<'a, S: ChangedPathScope>(&'a S);

impl<S: ChangedPathScope> ResultScope for ChangedPaths<'_, S> {
    fn keeps(&self, anchor: Anchor<'_>) -> bool {
        match anchor {
            Anchor::Line { path, .. } | Anchor::File { path } => self.0.contains(path),
        }
    }

    fn keeps_project_finding(&self, finding: ProjectFinding<'_>) -> bool {
        match finding {
            ProjectFinding::ManifestDependency { .. } | ProjectFinding::CatalogEntry => true,
            ProjectFinding::EmptyCatalogGroup { path } => self.0.contains_workspace(path),
            ProjectFinding::CatalogReference { path }
            | ProjectFinding::DependencyOverride { path } => self.0.contains(path),
        }
    }

    fn keeps_security_finding(&self, finding: &SecurityFinding) -> bool {
        security_finding_touches_changed_path(finding, self.0)
    }

    fn site_rule(&self) -> SiteRule {
        SiteRule::AnySite
    }

    fn owner_rule(&self) -> OwnerRule {
        OwnerRule::TrimOwners
    }

    fn component_rule(&self) -> ComponentRule {
        ComponentRule::All
    }
}

pub(crate) fn filter_results_by_path_scope(
    results: &mut AnalysisResults,
    scope: &impl ChangedPathScope,
) {
    crate::result_scope::retain_in_scope(results, &ChangedPaths(scope));
}

fn security_finding_touches_changed_path(
    finding: &SecurityFinding,
    scope: &impl ChangedPathScope,
) -> bool {
    scope.contains(&finding.path)
        || finding.trace.iter().any(|hop| scope.contains(&hop.path))
        || finding.reachability.as_ref().is_some_and(|reachability| {
            reachability
                .untrusted_source_trace
                .iter()
                .any(|hop| scope.contains(&hop.path))
        })
}

fn normalize_changed_files_set(changed_files: &FxHashSet<PathBuf>) -> FxHashSet<PathBuf> {
    changed_files
        .iter()
        .map(|p| dunce::simplified(p).to_path_buf())
        .collect()
}

fn contains_normalized(normalized: &FxHashSet<PathBuf>, path: &Path) -> bool {
    normalized.contains(dunce::simplified(path))
}

fn normalized_set_contains_path(normalized: &FxHashSet<PathBuf>, path: &Path) -> bool {
    contains_normalized(normalized, path)
        || (path.is_relative() && normalized.iter().any(|changed| changed.ends_with(path)))
}

/// Scope duplication groups to clone groups touching at least one changed file.
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn filter_duplication_by_changed_files(
    report: &mut DuplicationReport,
    changed_files: &FxHashSet<PathBuf>,
    root: &Path,
) {
    filter_duplication_by_path_scope(report, &NormalizedChangedFiles::new(changed_files), root);
}

pub(crate) fn filter_duplication_by_path_scope(
    report: &mut DuplicationReport,
    scope: &impl ChangedPathScope,
    root: &Path,
) {
    report.retain_groups(|group| {
        group
            .instances
            .iter()
            .any(|instance| scope.contains(&instance.file))
    });
    report
        .range_marker_problems
        .retain(|finding| scope.contains(&finding.path));
    report
        .stale_suppressions
        .retain(|finding| scope.contains(&finding.path));
    duplication::refresh_scoped_report(report, root);
}

#[cfg(test)]
#[path = "changed_files_rename_tests.rs"]
mod rename_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::{
        duplication::{CloneGroup, CloneInstance, DuplicationStats},
        output_dead_code::{
            EmptyCatalogGroupFinding, UnusedDependencyFinding, UnusedExportFinding,
            UnusedFileFinding,
        },
        results::{
            DependencyLocation, EmptyCatalogGroup, UnusedDependency, UnusedExport, UnusedFile,
        },
    };

    #[test]
    fn git_path_line_strips_only_the_line_end() {
        assert_eq!(git_path_line(b"/work/web \n"), Some("/work/web "));
        assert_eq!(git_path_line(b"/work/web\t\r\n"), Some("/work/web\t"));
        assert_eq!(git_path_line(b" /work/web"), Some(" /work/web"));
        assert_eq!(git_path_line(b"/work/web\n\n"), Some("/work/web\n"));
        assert_eq!(git_path_line(b"/work/\xff\n"), None);
    }

    /// One reason token per cause, because each carries a different remedy and
    /// a consumer branches on the token rather than on the prose.
    #[test]
    fn every_changed_files_cause_reports_its_own_reason() {
        let reasons = [
            ChangedFilesError::InvalidRef("unclosed brace".to_owned()).reason(),
            ChangedFilesError::GitMissing("no such file".to_owned()).reason(),
            ChangedFilesError::NotARepository.reason(),
            ChangedFilesError::GitFailed("unknown revision".to_owned()).reason(),
        ];
        assert_eq!(
            reasons,
            [
                "invalid-ref",
                "git-missing",
                "not-a-repository",
                "git-failed"
            ]
        );
        let unique: std::collections::BTreeSet<&str> = reasons.iter().copied().collect();
        assert_eq!(
            unique.len(),
            reasons.len(),
            "two causes must not share a token"
        );
    }

    /// The published sentence and the stderr line are the same string, so the
    /// remedy cannot drift between a log a human read and a report a script
    /// read. It names the ref, says the report widened, and ends with a next
    /// step.
    #[test]
    fn the_changed_since_message_names_the_ref_the_widening_and_the_next_step() {
        let message = ChangedFilesError::NotARepository.changed_since_message("origin/main");
        assert!(
            message.contains("--changed-since 'origin/main'"),
            "{message}"
        );
        assert!(message.contains("covers the whole project"), "{message}");
        assert!(message.ends_with("or drop --changed-since."), "{message}");
    }

    /// Git writes multi-line stderr, and the sentence travels into a CI
    /// annotation and a rendered comment where a newline splits one fact
    /// across two records.
    #[test]
    fn the_changed_since_message_folds_git_stderr_onto_one_line() {
        let message = ChangedFilesError::GitFailed(
            "fatal: ambiguous argument 'x'\nUse '--' to separate paths".to_owned(),
        )
        .changed_since_message("x");
        assert!(!message.contains('\n'), "{message}");
        assert!(
            message.contains("ambiguous argument 'x' Use '--'"),
            "{message}"
        );
    }

    #[test]
    fn git_diff_sets_relative_paths_through_config() {
        let command = git_command(Path::new("."), &["diff", "--name-only"]);
        let args: Vec<_> = command.get_args().filter_map(|arg| arg.to_str()).collect();
        assert!(args.ends_with(&["-c", "diff.relative=false", "diff", "--name-only"]));
        assert!(!args.contains(&"--no-relative"));
    }

    #[test]
    fn git_command_clears_parent_git_environment() {
        let command = git_command(Path::new("."), &["status"]);
        let envs: Vec<_> = command.get_envs().collect();

        for var in AMBIENT_GIT_ENV_VARS {
            assert!(
                envs.iter()
                    .any(|(key, value)| key.to_str() == Some(*var) && value.is_none()),
                "{var} should be cleared from the command env",
            );
        }
    }

    #[test]
    fn try_get_changed_files_not_a_repository() {
        let temp = tempfile::tempdir().expect("tempdir");
        let result = try_get_changed_files(temp.path(), "main");
        assert!(matches!(result, Err(ChangedFilesError::NotARepository)));
    }

    #[test]
    fn batched_refs_match_independent_changed_file_scopes() {
        let repo = tempfile::tempdir().expect("tempdir");
        for args in [
            &["init", "--quiet"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test User"][..],
            &["config", "commit.gpgsign", "false"][..],
        ] {
            run_git(repo.path(), args);
        }
        for name in ["committed.ts", "staged.ts", "unstaged.ts"] {
            std::fs::write(repo.path().join(name), "old\n").expect("initial file");
        }
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "--quiet", "-m", "base"]);
        run_git(repo.path(), &["branch", "base"]);

        std::fs::write(repo.path().join("committed.ts"), "new\n").expect("committed change");
        run_git(repo.path(), &["add", "committed.ts"]);
        run_git(repo.path(), &["commit", "--quiet", "-m", "change"]);
        std::fs::write(repo.path().join("staged.ts"), "new\n").expect("staged change");
        run_git(repo.path(), &["add", "staged.ts"]);
        std::fs::write(repo.path().join("unstaged.ts"), "new\n").expect("unstaged change");
        std::fs::write(repo.path().join("untracked.ts"), "new\n").expect("untracked file");

        let mut batch = ChangedFilesBatch::new(repo.path(), "base").expect("batch");
        for reference in ["base", "HEAD"] {
            let batched = batch.changed_files(reference).expect("batched changes");
            let independent = changed_files(repo.path(), reference).expect("independent changes");
            assert_eq!(batched, independent, "{reference} scope changed");
        }
    }

    #[test]
    fn relative_diff_config_preserves_repository_paths_from_a_subdirectory() {
        let repo = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(repo.path()).unwrap();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        run_git(&root, &["init", "--quiet"]);
        run_git(&root, &["config", "user.email", "test@example.com"]);
        run_git(&root, &["config", "user.name", "Test User"]);
        run_git(&root, &["config", "diff.relative", "true"]);
        std::fs::write(sub.join("a.ts"), "export const a = 1;").unwrap();
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "-qm", "base"]);
        run_git(&root, &["branch", "base"]);
        run_git(&sub, &["mv", "a.ts", "b.ts"]);
        run_git(&root, &["commit", "-qm", "rename"]);
        run_git(&sub, &["mv", "b.ts", "c.ts"]);

        let changed = changed_files(&sub, "base").unwrap();
        for name in ["b.ts", "c.ts"] {
            assert!(changed.contains(&sub.join(name)), "{changed:?}");
        }
        assert_eq!(
            try_get_renamed_files(&sub, "base").unwrap(),
            vec![RenamedFile {
                from: sub.join("a.ts"),
                to: sub.join("c.ts")
            }]
        );
    }

    #[cfg(unix)]
    #[test]
    fn changed_files_preserve_special_filenames() {
        let repo = tempfile::tempdir().expect("tempdir");
        for args in [
            &["init", "--quiet"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test User"][..],
            &["config", "commit.gpgsign", "false"][..],
            &["config", "tag.gpgsign", "false"][..],
        ] {
            run_git(repo.path(), args);
        }
        std::fs::write(repo.path().join("initial.ts"), "initial\n").expect("initial fixture");
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "--quiet", "-m", "initial"]);
        run_git(repo.path(), &["tag", "base"]);

        let canonical_root = repo.path().canonicalize().expect("canonical repo");
        let special_files = [
            "src/line\nbreak.ts",
            "src/space name.ts",
            "src/quote\"name.ts",
            "src/back\\slash.ts",
            "src/unicode-λ.ts",
        ]
        .map(|path| canonical_root.join(path));
        std::fs::create_dir_all(canonical_root.join("src")).expect("source dir");
        for special in &special_files {
            std::fs::write(special, "changed\n").expect("special fixture");
        }

        let changed = try_get_changed_files(repo.path(), "base").expect("changed files");
        for special in special_files {
            assert!(
                changed.contains(&special),
                "missing {special:?}: {changed:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn git_path_bytes_use_windows_separators() {
        assert_eq!(
            git_path_from_bytes(b"src/nested/file.ts"),
            PathBuf::from(r"src\nested\file.ts")
        );
    }

    #[test]
    fn changed_diff_covers_staged_unstaged_and_untracked_files() {
        let repo = tempfile::tempdir().expect("tempdir");
        for args in [
            &["init", "--quiet"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test User"][..],
            &["config", "commit.gpgsign", "false"][..],
            &["config", "tag.gpgsign", "false"][..],
        ] {
            run_git(repo.path(), args);
        }
        std::fs::write(repo.path().join("staged.ts"), "old\n").expect("staged fixture");
        std::fs::write(repo.path().join("unstaged.ts"), "old\n").expect("unstaged fixture");
        run_git(repo.path(), &["add", "."]);
        run_git(repo.path(), &["commit", "--quiet", "-m", "initial"]);
        run_git(repo.path(), &["tag", "base"]);

        std::fs::write(repo.path().join("committed.ts"), "committed\n").expect("committed fixture");
        run_git(repo.path(), &["add", "committed.ts"]);
        run_git(
            repo.path(),
            &["commit", "--quiet", "-m", "committed change"],
        );

        std::fs::write(repo.path().join("staged.ts"), "staged\n").expect("staged edit");
        run_git(repo.path(), &["add", "staged.ts"]);
        std::fs::write(repo.path().join("unstaged.ts"), "unstaged\n").expect("unstaged edit");
        std::fs::write(repo.path().join("untracked.ts"), "untracked\n").expect("untracked edit");

        for diff in [
            try_get_changed_diff(repo.path(), "base"),
            try_get_mutation_diff(repo.path(), "base"),
        ] {
            let diff = diff.expect("complete changeset diff");
            let index = fallow_output::DiffIndex::from_unified_diff(&diff);

            assert!(diff.contains("b/committed.ts"), "{diff}");
            assert!(diff.contains("b/staged.ts"), "{diff}");
            assert!(diff.contains("b/unstaged.ts"), "{diff}");
            assert!(diff.contains("b/untracked.ts"), "{diff}");
            assert_eq!(index.hunk_count(), 4);
            assert_eq!(index.net_lines(), 2);
        }
    }

    /// The diff parser keys files on the `b/` head prefix. A repository
    /// config that sets a diff prefix key must not change
    /// the prefixes of the diff that Fallow reads (#5983).
    #[test]
    fn changed_diff_ignores_diff_prefix_config() {
        for (key, value) in [
            ("diff.mnemonicPrefix", "true"),
            ("diff.noprefix", "true"),
            ("diff.srcPrefix", "x/"),
            ("diff.dstPrefix", "y/"),
        ] {
            let repo = tempfile::tempdir().expect("tempdir");
            for args in [
                &["init", "--quiet"][..],
                &["config", "user.email", "test@example.com"][..],
                &["config", "user.name", "Test User"][..],
                &["config", "commit.gpgsign", "false"][..],
                &["config", "tag.gpgsign", "false"][..],
            ] {
                run_git(repo.path(), args);
            }
            std::fs::write(repo.path().join("a.ts"), "old\n").expect("fixture");
            run_git(repo.path(), &["add", "."]);
            run_git(repo.path(), &["commit", "--quiet", "-m", "initial"]);
            run_git(repo.path(), &["tag", "base"]);
            std::fs::write(repo.path().join("a.ts"), "new\n").expect("edit");
            std::fs::write(repo.path().join("untracked.ts"), "u\n").expect("untracked");
            run_git(repo.path(), &["config", key, value]);

            for diff in [
                try_get_changed_diff(repo.path(), "base"),
                try_get_mutation_diff(repo.path(), "base"),
            ] {
                let diff = diff.expect("diff");
                assert!(diff.contains("--- a/a.ts"), "{key}: {diff}");
                assert!(diff.contains("+++ b/a.ts"), "{key}: {diff}");
                assert!(diff.contains("+++ b/untracked.ts"), "{key}: {diff}");
                let index = fallow_output::DiffIndex::from_unified_diff(&diff);
                assert_eq!(index.hunk_count(), 2, "{key}: {diff}");
            }
        }
    }

    /// A tracked file with the name of a revision must not make git read
    /// the revision as a path.
    #[test]
    fn a_file_named_as_a_revision_does_not_stop_the_diff() {
        let repo = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(repo.path()).expect("canonical root");
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test User"][..],
            &["config", "commit.gpgsign", "false"][..],
        ] {
            run_git(&root, args);
        }
        std::fs::write(root.join("a.ts"), "old\n").expect("initial file");
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "--quiet", "-m", "base"]);
        let base = crate::git_fixture::fixture_git_capture(&root, &["rev-parse", "HEAD"]);
        run_git(&root, &["branch", "base"]);
        for name in ["HEAD", "base...HEAD", base.as_str()] {
            std::fs::write(root.join(name), "x\n").expect("revision-named file");
        }
        run_git(&root, &["mv", "a.ts", "b.ts"]);
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "--quiet", "-m", "change"]);
        run_git(&root, &["mv", "b.ts", "c.ts"]);

        let changed = changed_files(&root, "base").expect("changed files");
        for name in ["HEAD", "c.ts"] {
            assert!(changed.contains(&root.join(name)), "{changed:?}");
        }
        assert_eq!(
            try_get_renamed_files(&root, "base").expect("renamed files"),
            vec![RenamedFile {
                from: root.join("a.ts"),
                to: root.join("c.ts")
            }]
        );
        let diff = try_get_changed_diff(&root, "base").expect("changed diff");
        assert!(diff.contains("b/HEAD"), "{diff}");
    }

    /// A `diff.external` program of the user prints its own diff format, so
    /// the changed diff must not use it.
    #[cfg(unix)]
    #[test]
    fn the_changed_diff_ignores_an_external_diff_program() {
        let repo = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(repo.path()).expect("canonical root");
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test User"][..],
            &["config", "commit.gpgsign", "false"][..],
        ] {
            run_git(&root, args);
        }
        std::fs::write(root.join("a.ts"), "old\n").expect("initial file");
        run_git(&root, &["add", "."]);
        run_git(&root, &["commit", "--quiet", "-m", "base"]);
        run_git(&root, &["branch", "base"]);
        std::fs::write(root.join("a.ts"), "new\n").expect("change");
        std::fs::write(root.join("b.ts"), "added\n").expect("untracked file");
        let tool = repo.path().join("silent-diff.sh");
        crate::stub_executable::write_stub_executable(&tool, "#!/bin/sh\nexit 0\n");
        run_git(
            &root,
            &[
                "config",
                "diff.external",
                tool.to_str().expect("utf-8 path"),
            ],
        );

        for diff in [
            try_get_changed_diff(&root, "base").expect("changed diff"),
            try_get_mutation_diff(&root, "base").expect("mutation diff"),
        ] {
            assert!(diff.contains("+new"), "{diff}");
            assert!(diff.contains("+added"), "{diff}");
        }
    }

    fn run_git(root: &Path, args: &[&str]) {
        let output = crate::git_fixture::fixture_git_command_with_identity(
            root,
            crate::git_fixture::FixtureIdentity::RepositoryConfig,
        )
        .args(args)
        .output()
        .expect("git command");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn untracked_path_arg_uses_forward_slashes() {
        assert_eq!(
            super::untracked_path_arg(Path::new("src\\nested\\b.ts")),
            "src/nested/b.ts"
        );
        assert_eq!(super::untracked_path_arg(Path::new("src/b.ts")), "src/b.ts");
    }

    #[test]
    fn changed_files_error_describe_matches_core_contract() {
        assert_eq!(
            ChangedFilesError::InvalidRef("bad ref".to_string()).describe(),
            "invalid git ref: bad ref"
        );
        assert_eq!(
            ChangedFilesError::GitMissing("not found".to_string()).describe(),
            "failed to run git: not found"
        );
        assert_eq!(
            ChangedFilesError::NotARepository.describe(),
            "not a git repository"
        );
        assert!(
            ChangedFilesError::GitFailed("unknown revision main".to_string())
                .describe()
                .contains("fetch-depth: 0")
        );
        assert!(
            ChangedFilesError::GitFailed("fatal: bad revision 'main...HEAD'".to_string())
                .describe()
                .contains("fetch-depth: 0")
        );
    }

    #[test]
    fn filter_results_keeps_only_changed_file_findings() {
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/repo/a.ts"),
            }));
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: PathBuf::from("/repo/b.ts"),
            }));
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: PathBuf::from("/repo/a.ts"),
                export_name: "foo".to_owned(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));

        let mut changed = FxHashSet::default();
        changed.insert(PathBuf::from("/repo/a.ts"));

        filter_results_by_changed_files(&mut results, &changed);

        assert_eq!(results.unused_files.len(), 1);
        assert_eq!(
            results.unused_files[0].file.path,
            PathBuf::from("/repo/a.ts")
        );
        assert_eq!(results.unused_exports.len(), 1);
    }

    #[test]
    fn filter_results_preserves_graph_global_dependency_findings() {
        let mut results = AnalysisResults::default();
        results
            .unused_dependencies
            .push(UnusedDependencyFinding::with_actions(UnusedDependency {
                package_name: "lodash".to_owned(),
                location: DependencyLocation::Dependencies,
                path: PathBuf::from("/repo/package.json"),
                line: 3,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            }));

        let changed = FxHashSet::default();
        filter_results_by_changed_files(&mut results, &changed);

        assert_eq!(results.unused_dependencies.len(), 1);
    }

    /// Retention for `deprecated-export-in-use` keys on the file that declares
    /// the export. A change that only adds a consumer does not surface an old
    /// deprecated export (documented v1 behavior).
    #[test]
    fn filter_results_keeps_deprecated_export_only_when_its_declaring_file_changed() {
        let finding = |path: &str| {
            fallow_types::output_dead_code::DeprecatedExportInUseFinding::with_actions(
                fallow_types::results::DeprecatedExportInUse {
                    path: PathBuf::from(path),
                    export_name: "old".to_owned(),
                    is_type_only: false,
                    line: 2,
                    col: 0,
                    span_start: 0,
                    deprecated_reason: None,
                    consumer_count: 1,
                    consumers: vec![fallow_types::results::DeprecatedExportConsumer {
                        path: PathBuf::from("/repo/consumer.ts"),
                        line: 1,
                        col: 0,
                        kind: fallow_types::results::DeprecatedConsumerKind::NamedImport,
                    }],
                    public_api: false,
                },
            )
        };
        let mut results = AnalysisResults::default();
        results
            .deprecated_exports_in_use
            .push(finding("/repo/a.ts"));
        results
            .deprecated_exports_in_use
            .push(finding("/repo/b.ts"));

        let mut changed = FxHashSet::default();
        changed.insert(PathBuf::from("/repo/a.ts"));
        changed.insert(PathBuf::from("/repo/consumer.ts"));
        filter_results_by_changed_files(&mut results, &changed);

        let kept: Vec<_> = results
            .deprecated_exports_in_use
            .iter()
            .map(|f| f.export.path.clone())
            .collect();
        assert_eq!(kept, vec![PathBuf::from("/repo/a.ts")]);
    }

    #[test]
    fn filter_results_keeps_relative_manifest_finding_when_manifest_changed() {
        let mut results = AnalysisResults::default();
        results
            .empty_catalog_groups
            .push(EmptyCatalogGroupFinding::with_actions(EmptyCatalogGroup {
                catalog_name: "legacy".to_owned(),
                path: PathBuf::from("pnpm-workspace.yaml"),
                line: 4,
                delegated: false,
            }));

        let mut changed = FxHashSet::default();
        changed.insert(PathBuf::from("/repo/pnpm-workspace.yaml"));

        filter_results_by_changed_files(&mut results, &changed);

        assert_eq!(results.empty_catalog_groups.len(), 1);
    }

    #[test]
    fn filter_duplication_keeps_groups_with_changed_instances_and_recomputes_stats() {
        let mut report = DuplicationReport {
            clone_groups: vec![
                CloneGroup {
                    instances: vec![
                        CloneInstance {
                            is_symlink: false,
                            file: PathBuf::from("/repo/a.ts"),
                            start_line: 1,
                            end_line: 5,
                            start_col: 0,
                            end_col: 10,
                            fragment: "code".to_owned(),
                            added: None,
                            token_end: None,
                        },
                        CloneInstance {
                            is_symlink: false,
                            file: PathBuf::from("/repo/b.ts"),
                            start_line: 1,
                            end_line: 5,
                            start_col: 0,
                            end_col: 10,
                            fragment: "code".to_owned(),
                            added: None,
                            token_end: None,
                        },
                    ],
                    token_count: 20,
                    line_count: 5,
                    similarity: None,
                    ..Default::default()
                },
                CloneGroup {
                    instances: vec![
                        CloneInstance {
                            is_symlink: false,
                            file: PathBuf::from("/repo/c.ts"),
                            start_line: 1,
                            end_line: 5,
                            start_col: 0,
                            end_col: 10,
                            fragment: "other".to_owned(),
                            added: None,
                            token_end: None,
                        },
                        CloneInstance {
                            is_symlink: false,
                            file: PathBuf::from("/repo/d.ts"),
                            start_line: 1,
                            end_line: 5,
                            start_col: 0,
                            end_col: 10,
                            fragment: "other".to_owned(),
                            added: None,
                            token_end: None,
                        },
                    ],
                    token_count: 20,
                    line_count: 5,
                    similarity: None,
                    ..Default::default()
                },
            ],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                total_files: 4,
                files_with_clones: 4,
                total_lines: 100,
                duplicated_lines: 20,
                total_tokens: 200,
                duplicated_tokens: 80,
                clone_groups: 2,
                clone_families: 0,
                clone_instances: 4,
                duplication_percentage: 20.0,
                clone_groups_below_min_occurrences: 0,
                clone_groups_below_test_minimum: 0,
                clone_groups_ignored: 0,
                near_candidates_skipped: 0,
            },
        };

        let mut changed = FxHashSet::default();
        changed.insert(PathBuf::from("/repo/a.ts"));

        filter_duplication_by_changed_files(&mut report, &changed, Path::new("/repo"));

        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(report.stats.clone_groups, 1);
        assert_eq!(report.stats.clone_instances, 2);
    }

    /// A changed-file scope keeps the family order of every other path: the
    /// file set. The larger family has the later file set, so an order by
    /// duplicated lines puts it first.
    #[test]
    fn changed_file_scope_orders_families_by_file_set() {
        let group = |files: [&str; 2], line_count: usize| CloneGroup {
            instances: files
                .iter()
                .map(|file| CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from(file),
                    start_line: 1,
                    end_line: line_count,
                    start_col: 0,
                    end_col: 10,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                })
                .collect(),
            token_count: line_count * 10,
            line_count,
            similarity: None,
            ..Default::default()
        };
        let mut report = DuplicationReport {
            clone_groups: vec![
                group(["/repo/y.ts", "/repo/z.ts"], 46),
                group(["/repo/a.ts", "/repo/b.ts"], 7),
            ],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let changed: FxHashSet<PathBuf> = ["/repo/a.ts", "/repo/y.ts"]
            .into_iter()
            .map(PathBuf::from)
            .collect();

        filter_duplication_by_changed_files(&mut report, &changed, Path::new("/repo"));

        let order: Vec<&PathBuf> = report
            .clone_families
            .iter()
            .map(|family| &family.files[0])
            .collect();
        assert_eq!(
            order,
            [&PathBuf::from("/repo/a.ts"), &PathBuf::from("/repo/y.ts")]
        );
    }

    /// The combined probe gives the same two paths as the two single probes,
    /// from the repository root and from a subdirectory.
    #[test]
    fn one_probe_resolves_the_common_dir_and_the_toplevel() {
        let repo = tempfile::tempdir().expect("tempdir");
        run_git(repo.path(), &["init", "--quiet"]);
        let nested = repo.path().join("packages/app");
        std::fs::create_dir_all(&nested).expect("nested dir");
        for cwd in [repo.path(), nested.as_path()] {
            let (common, toplevel) =
                resolve_git_common_dir_and_toplevel(cwd).expect("combined probe");
            assert_eq!(common, resolve_git_common_dir(cwd).expect("common dir"));
            assert_eq!(toplevel, resolve_git_toplevel(cwd).expect("toplevel"));
        }
    }

    /// A bare repository has a common dir but no work tree, so the combined
    /// probe fails and a caller falls back to the single probes.
    #[test]
    fn the_combined_probe_fails_without_a_work_tree() {
        let repo = tempfile::tempdir().expect("tempdir");
        run_git(repo.path(), &["init", "--quiet", "--bare"]);
        assert!(resolve_git_common_dir_and_toplevel(repo.path()).is_err());
        // Fallow Git commands pass safe.bareRepository=explicit, so the single
        // probe also refuses a bare repository that Git finds on its own.
        assert!(resolve_git_common_dir(repo.path()).is_err());
    }

    #[test]
    fn parallel_changed_files_merges_committed_tracked_and_untracked_and_keeps_error_order() {
        let repo = tempfile::tempdir().expect("tempdir");
        run_git(repo.path(), &["init", "--quiet", "-b", "main"]);
        run_git(repo.path(), &["config", "user.name", "Test"]);
        run_git(repo.path(), &["config", "user.email", "test@example.com"]);

        std::fs::write(repo.path().join("base.ts"), "export const base = 1;\n").expect("write");
        std::fs::write(repo.path().join("tracked.ts"), "export const t = 1;\n").expect("write");
        run_git(repo.path(), &["add", "."]);
        run_git(
            repo.path(),
            &["-c", "commit.gpgsign=false", "commit", "-m", "base"],
        );

        std::fs::write(repo.path().join("committed.ts"), "export const c = 1;\n").expect("write");
        run_git(repo.path(), &["add", "committed.ts"]);
        run_git(
            repo.path(),
            &["-c", "commit.gpgsign=false", "commit", "-m", "committed"],
        );

        std::fs::write(repo.path().join("tracked.ts"), "export const t = 2;\n").expect("write");
        std::fs::write(repo.path().join("untracked.ts"), "export const u = 1;\n").expect("write");

        let toplevel = resolve_git_toplevel(repo.path()).expect("toplevel");
        let files =
            try_get_changed_files_with_toplevel(repo.path(), &toplevel, "HEAD~1").expect("files");
        assert!(files.contains(&toplevel.join("committed.ts")));
        assert!(files.contains(&toplevel.join("tracked.ts")));
        assert!(files.contains(&toplevel.join("untracked.ts")));
        assert!(!files.contains(&toplevel.join("base.ts")));

        // An unknown ref fails with the committed-diff GitFailed error rather
        // than masking it behind working-tree queries.
        let err = try_get_changed_files_with_toplevel(repo.path(), &toplevel, "nonexistent-ref")
            .expect_err("unknown ref must fail");
        assert!(matches!(err, ChangedFilesError::GitFailed(_)));
    }
}
