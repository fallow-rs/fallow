//! The `git log` walk that reads churn events.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::OnceLock;

#[path = "churn_prefetch.rs"]
mod prefetch;

use super::{ChurnEventState, parse_git_log_events_z};
use crate::git_env::git_command;

/// Function pointer signature used by `set_spawn_hook` to intercept the
/// `git log --numstat` subprocess. Lets the CLI route long-running git
/// log calls through its `ScopedChild` registry so SIGINT / SIGTERM
/// reap the subprocess instead of leaving it running after the parent
/// exits. See `crates/cli/src/signal/` and issue #477.
pub type ChurnSpawnHook = fn(&mut Command) -> std::io::Result<Output>;

static SPAWN_HOOK: OnceLock<ChurnSpawnHook> = OnceLock::new();

/// Install a spawn-hook that wraps the `git log` subprocess. Idempotent;
/// subsequent calls are no-ops. Called once from the CLI's `main()` to
/// route through the signal registry; defaults to `Command::output`
/// when not set so the function-pointer indirection stays free for tests
/// and embedders that don't care.
pub fn set_spawn_hook(hook: ChurnSpawnHook) {
    let _ = SPAWN_HOOK.set(hook);
}

fn spawn_output(command: &mut Command) -> std::io::Result<Output> {
    if let Some(hook) = SPAWN_HOOK.get() {
        hook(command)
    } else {
        command.output()
    }
}

/// Applies the cutoff to each commit and walks the full history. Git
/// accepts this flag from version 2.37.
const CUTOFF_FILTER_FLAG: &str = "--since-as-filter";
/// Stops the walk at the first commit that is older than the cutoff.
const CUTOFF_STOP_FLAG: &str = "--after";

/// The repository that a churn walk reads.
#[derive(Clone, Copy)]
pub(super) struct WalkRepo<'a> {
    /// The project root.
    pub root: &'a Path,
    /// The pack folder of the object store, or `None` when it is unknown.
    /// A promisor pack in it marks a partial clone.
    pub pack_dir: Option<&'a Path>,
}

impl<'a> WalkRepo<'a> {
    pub(super) const fn new(root: &'a Path, pack_dir: Option<&'a Path>) -> Self {
        Self { root, pack_dir }
    }
}

/// What one churn `git log` writes for each commit.
#[derive(Clone, Copy)]
enum LogOutput {
    /// The commit header and the `--numstat` lines that the churn parser
    /// reads.
    Numstat,
    /// Only the `--raw` diff lines, which name the blob ids of each change.
    /// Git writes them from the trees alone and fetches no blob.
    RawBlobIds,
}

/// Run `git log --numstat` over `revisions` and return event-level churn
/// state. `revisions` is a commit id, or an `<old>..<new>` range of commit
/// ids.
///
/// The cutoff is an absolute epoch and not a phrase that git resolves
/// against the wall clock, so two runs over one commit see the same window
/// boundary. Git applies it to each commit, as
/// [`super::ChurnEventState::retain_window`] does for cached events.
///
/// In a partial clone, `--numstat` makes git fetch the missing blobs of each
/// commit in a separate request (issue #5623). The walk first fetches all
/// missing blobs of the window in one request.
pub(super) fn analyze_churn_events(
    repo: WalkRepo<'_>,
    cutoff_secs: Option<u64>,
    revisions: &str,
    clock: &crate::clock::AnalysisClock,
) -> Option<ChurnEventState> {
    let root = repo.root;
    if repo.pack_dir.is_some_and(prefetch::has_promisor_pack) {
        prefetch::prefetch_window_blobs(root, cutoff_secs, revisions);
    }
    let output = run_churn_log(root, cutoff_secs, revisions, LogOutput::Numstat)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!("hotspot analysis skipped: git log failed: {stderr}");
        return None;
    }

    let mut state = parse_git_log_events_z(&output.stdout, root, clock.epoch_secs());
    state.git_log_bytes = output.stdout.len() as u64;
    Some(state)
}

/// True when `stderr` is the refusal of a Git that does not know
/// [`CUTOFF_FILTER_FLAG`].
fn is_unknown_cutoff_filter(stderr: &str) -> bool {
    stderr.contains(CUTOFF_FILTER_FLAG)
}

/// Run one churn `git log` with [`CUTOFF_FILTER_FLAG`], and again with
/// [`CUTOFF_STOP_FLAG`] when the Git does not know the first flag. `None`
/// when the process does not start.
fn run_churn_log(
    root: &Path,
    cutoff_secs: Option<u64>,
    revisions: &str,
    log_output: LogOutput,
) -> Option<std::process::Output> {
    let output = spawn_churn_log(root, cutoff_secs, revisions, CUTOFF_FILTER_FLAG, log_output)?;
    if !output.status.success()
        && is_unknown_cutoff_filter(&String::from_utf8_lossy(&output.stderr))
    {
        return spawn_churn_log(root, cutoff_secs, revisions, CUTOFF_STOP_FLAG, log_output);
    }
    Some(output)
}

fn spawn_churn_log(
    root: &Path,
    cutoff_secs: Option<u64>,
    revisions: &str,
    cutoff_flag: &str,
    log_output: LogOutput,
) -> Option<std::process::Output> {
    let mut command = churn_log_command(root, cutoff_secs, revisions, cutoff_flag, log_output);
    match spawn_output(&mut command) {
        Ok(output) => Some(output),
        Err(e) => {
            tracing::warn!("hotspot analysis skipped: failed to run git: {e}");
            None
        }
    }
}

/// The churn `git log` command over `revisions` with `cutoff_flag`.
fn churn_log_command(
    root: &Path,
    cutoff_secs: Option<u64>,
    revisions: &str,
    cutoff_flag: &str,
    log_output: LogOutput,
) -> Command {
    let mut command = git_command(root);
    command.arg("log").arg(revisions);
    match log_output {
        LogOutput::Numstat => {
            command.args(["--numstat", "-z", "--format=format:%at|%ct|%H|%aE%x00"])
        }
        LogOutput::RawBlobIds => command.args(["--raw", "--no-abbrev", "--format="]),
    };
    command
        .args(["--no-merges", "--no-renames", "--use-mailmap"])
        .current_dir(root);
    if let Some(cutoff) = cutoff_secs {
        command.arg(format!("{cutoff_flag}=@{cutoff}"));
    }
    // numstat paths are relative to the git toplevel. When the project root
    // is a subdirectory, `--relative` rewrites them relative to the root, and
    // the `.` pathspec skips commits and files outside it. Both are no-ops at
    // the toplevel.
    command.args(["--relative", "--", "."]);
    command
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{
        ChurnCoverage, analyze_churn_cached, analyze_fresh_churn, extend_churn_cache, get_head_sha,
        parse_since, read_churn_cache,
    };
    use super::is_unknown_cutoff_filter;
    use fallow_types::path_guard::CacheTarget;

    fn git(root: &Path, args: &[&str]) {
        let status = crate::git_fixture::fixture_git_command_with_identity(
            root,
            crate::git_fixture::FixtureIdentity::RepositoryConfig,
        )
        .args(args)
        .status()
        .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }

    /// Commit one new file and return the commit id.
    fn commit(root: &Path, name: &str) -> String {
        std::fs::write(root.join(name), "export const value = 1;\n").expect("write file");
        git(root, &["add", "."]);
        git(root, &["commit", "--quiet", "-m", name]);
        get_head_sha(root).expect("head sha")
    }

    fn init_repo(root: &Path) {
        git(root, &["init", "--quiet"]);
        git(root, &["config", "user.email", "churn@example.test"]);
        git(root, &["config", "user.name", "Churn Test"]);
        git(root, &["config", "commit.gpgsign", "false"]);
    }

    #[test]
    fn fresh_walk_reads_the_recorded_revision() {
        let repo = tempfile::tempdir().expect("create repo");
        let root = repo.path();
        init_repo(root);
        let first = commit(root, "a.ts");
        commit(root, "b.ts");

        let since = parse_since("1y").expect("window");
        let clock = crate::clock::AnalysisClock::for_repo(root);
        let coverage = ChurnCoverage {
            head_sha: first,
            earliest_cutoff_secs: since.window.cutoff_secs(&clock),
            ..ChurnCoverage::default()
        };
        let cache = tempfile::tempdir().expect("create cache dir");
        let state = analyze_fresh_churn(
            super::WalkRepo::new(root, None),
            &since,
            cache.path(),
            true,
            &coverage,
            &clock,
        )
        .expect("fresh walk");

        assert!(state.files.contains_key(&root.join("a.ts")));
        assert!(
            !state.files.contains_key(&root.join("b.ts")),
            "the walk must stop at the recorded revision"
        );
    }

    #[test]
    fn extension_walk_ends_at_the_recorded_revision() {
        let repo = tempfile::tempdir().expect("create repo");
        let root = repo.path();
        init_repo(root);
        commit(root, "a.ts");
        let since = parse_since("1y").expect("window");
        let cache_dir = tempfile::tempdir().expect("create cache dir");
        analyze_churn_cached(root, &since, cache_dir.path(), false).expect("cold run");

        let second = commit(root, "b.ts");
        commit(root, "c.ts");
        let clock = crate::clock::AnalysisClock::for_repo(root);
        let cache = read_churn_cache(CacheTarget::inside(cache_dir.path())).expect("saved entry");
        let extended = cache
            .coverage()
            .extended_to(&second, since.window.cutoff_secs(&clock));
        let state = extend_churn_cache(
            super::WalkRepo::new(root, None),
            &since,
            cache_dir.path(),
            &extended,
            cache,
            &clock,
        )
        .expect("extension");

        assert!(state.files.contains_key(&root.join("b.ts")));
        assert!(
            !state.files.contains_key(&root.join("c.ts")),
            "the extension must end at the recorded revision"
        );
    }

    #[cfg(unix)]
    /// Number of promisor packs of the clone at `root`. Git writes one
    /// promisor pack for each fetch from the promisor remote.
    fn promisor_pack_count(root: &Path) -> usize {
        std::fs::read_dir(root.join(".git/objects/pack"))
            .expect("read pack folder")
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "promisor")
            })
            .count()
    }

    #[cfg(unix)]
    /// A blobless clone of a history in which each commit changes one file.
    /// Returns the source repository, the clone and the folder that holds both.
    fn blobless_clone() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("create folder");
        let source = dir.path().join("source");
        std::fs::create_dir(&source).expect("create source");
        init_repo(&source);
        for round in 0..6 {
            commit_round(&source, round);
        }
        let bare = dir.path().join("remote.git");
        git(
            dir.path(),
            &["clone", "--quiet", "--bare", "source", "remote.git"],
        );
        git(&bare, &["config", "uploadpack.allowFilter", "true"]);
        git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let url = format!("file://{}", bare.display());
        git(
            dir.path(),
            &[
                "clone",
                "--quiet",
                "--no-checkout",
                "--filter=blob:none",
                &url,
                "clone",
            ],
        );
        let clone = dir.path().join("clone");
        (dir, source, clone)
    }

    /// Commit a new content of `a.ts` and `b.ts` in `source`.
    #[cfg(unix)]
    fn commit_round(source: &Path, round: u32) {
        std::fs::write(source.join("a.ts"), format!("export const a = {round};\n"))
            .expect("write a.ts");
        std::fs::write(source.join("b.ts"), format!("export const b = {round};\n"))
            .expect("write b.ts");
        git(source, &["add", "."]);
        git(
            source,
            &["commit", "--quiet", "-m", &format!("round {round}")],
        );
    }

    // The `file://` URL of a Windows path is not a plain prefix, and a clone
    // from a plain path ignores `--filter`.
    #[test]
    #[cfg(unix)]
    fn blobless_clone_fetches_the_window_blobs_in_one_batch() {
        let (_dir, source, clone) = blobless_clone();
        let since = parse_since("1y").expect("window");
        let packs_before = promisor_pack_count(&clone);

        let cache = tempfile::tempdir().expect("create cache dir");
        let (result, _) =
            analyze_churn_cached(&clone, &since, cache.path(), true).expect("partial clone walk");

        assert_eq!(
            promisor_pack_count(&clone) - packs_before,
            1,
            "the walk must fetch the missing blobs in one batch, not once per commit"
        );
        let full_cache = tempfile::tempdir().expect("create cache dir");
        let (full, _) =
            analyze_churn_cached(&source, &since, full_cache.path(), true).expect("full walk");
        for name in ["a.ts", "b.ts"] {
            let partial_file = &result.files[&clone.join(name)];
            let full_file = &full.files[&source.join(name)];
            assert_eq!(partial_file.commits, full_file.commits, "{name} commits");
            assert_eq!(
                partial_file.lines_added, full_file.lines_added,
                "{name} added"
            );
            assert_eq!(
                partial_file.lines_deleted, full_file.lines_deleted,
                "{name} deleted"
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn blobless_clone_extension_fetches_the_new_blobs_in_one_batch() {
        let (_dir, source, clone) = blobless_clone();
        let since = parse_since("1y").expect("window");
        let cache = tempfile::tempdir().expect("create cache dir");
        analyze_churn_cached(&clone, &since, cache.path(), false).expect("cold run");

        for round in 6..10 {
            commit_round(&source, round);
        }
        let bare = clone.with_file_name("remote.git");
        git(
            &bare,
            &[
                "fetch",
                "--quiet",
                "../source",
                "+refs/heads/*:refs/heads/*",
            ],
        );
        git(&clone, &["fetch", "--quiet", "origin", "HEAD"]);
        git(&clone, &["reset", "--quiet", "--soft", "FETCH_HEAD"]);
        let packs_before = promisor_pack_count(&clone);

        let (result, reused) =
            analyze_churn_cached(&clone, &since, cache.path(), false).expect("extension");

        assert!(reused, "the second run must extend the cached history");
        assert_eq!(
            promisor_pack_count(&clone) - packs_before,
            1,
            "the extension must fetch the missing blobs in one batch"
        );
        assert_eq!(result.files[&clone.join("a.ts")].commits, 10);
    }

    #[test]
    fn unknown_cutoff_filter_is_detected() {
        assert!(is_unknown_cutoff_filter(
            "fatal: unrecognized argument: --since-as-filter=@1"
        ));
        assert!(!is_unknown_cutoff_filter("fatal: bad revision 'abc'"));
    }

    #[test]
    #[cfg(unix)]
    fn churn_cache_reads_no_cache_file_link_out_of_the_cache_dir() {
        let state = super::super::ChurnEventState {
            files: rustc_hash::FxHashMap::default(),
            author_pool: Vec::new(),
            commit_pool: Vec::new(),
            git_log_bytes: 0,
        };
        let outside = tempfile::tempdir().expect("outside directory");
        let coverage = ChurnCoverage {
            head_sha: "abc123".to_owned(),
            ..ChurnCoverage::default()
        };
        super::super::save_churn_cache(
            CacheTarget::inside(outside.path()),
            "1y",
            &state,
            &coverage,
        );
        assert!(read_churn_cache(CacheTarget::inside(outside.path())).is_some());

        let cache_dir = tempfile::tempdir().expect("cache directory");
        std::os::unix::fs::symlink(
            outside.path().join("churn.bin"),
            cache_dir.path().join("churn.bin"),
        )
        .expect("link");
        assert!(read_churn_cache(CacheTarget::inside(cache_dir.path())).is_none());
    }
}
