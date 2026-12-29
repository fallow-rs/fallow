//! The `git log` walk that reads churn events.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::OnceLock;

#[path = "churn_prefetch.rs"]
pub mod prefetch;

use super::{
    ChurnEventState, ChurnResult, SinceDuration, extend_churn_cache, parse_git_log_events_z,
    parse_since, path_to_cache_bytes, read_churn_cache,
};
use crate::churn_shallow::{ChurnCoverage, is_ancestor};
use crate::discover::SOURCE_EXTENSIONS;
use fallow_io::path_guard::CacheTarget;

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

/// Health scores and coupling only read source files. Audit routing and
/// callers of the public churn API also need paths such as JSON fixtures.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope<'a> {
    All,
    Sources(&'a [String]),
}

impl Scope<'_> {
    pub(super) fn cache_key(self, root: &Path) -> u64 {
        let mut bytes = path_to_cache_bytes(root);
        if let Self::Sources(extra) = self {
            bytes.push(0);
            bytes.extend_from_slice(SOURCE_EXTENSIONS.join(",").as_bytes());
            for path in extra {
                bytes.push(0);
                bytes.extend_from_slice(path.as_bytes());
            }
        }
        xxhash_rust::xxh3::xxh3_64(&bytes)
    }
}

pub fn analyze_health_churn<'a>(
    root: &Path,
    since: &SinceDuration,
    cache_dir: &Path,
    no_cache: bool,
    paths: impl Iterator<Item = &'a Path>,
) -> Option<(ChurnResult, bool)> {
    // Package entry points can be extensionless. Keep them literal and fall
    // back to the full walk for unrepresentable or oversized command lines.
    let mut extra = Vec::new();
    let mut budget = 16_384_usize;
    for path in paths.filter(|path| {
        !path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ext| SOURCE_EXTENSIONS.contains(&ext))
    }) {
        let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
            return super::analyze_scoped(root, since, since, cache_dir, no_cache, Scope::All);
        };
        let relative = relative.replace(std::path::MAIN_SEPARATOR, "/");
        let literal = format!(":(literal){relative}");
        let Some(remaining) = budget.checked_sub(literal.len() + 3) else {
            return super::analyze_scoped(root, since, since, cache_dir, no_cache, Scope::All);
        };
        budget = remaining;
        extra.push(literal);
    }
    extra.sort_unstable();
    super::analyze_scoped(
        root,
        since,
        since,
        cache_dir,
        no_cache,
        Scope::Sources(&extra),
    )
}

/// The repository that a churn walk reads.
#[derive(Clone, Copy)]
pub(super) struct WalkRepo<'a> {
    /// The project root.
    pub root: &'a Path,
    pub scope: Scope<'a>,
    /// The pack folder of the object store, or `None` when it is unknown.
    /// A promisor pack in it marks a partial clone.
    pub pack_dir: Option<&'a Path>,
}

#[cfg(test)]
impl<'a> WalkRepo<'a> {
    pub(super) const fn new(root: &'a Path, pack_dir: Option<&'a Path>) -> Self {
        Self {
            root,
            pack_dir,
            scope: Scope::All,
        }
    }
}

pub(super) fn try_reuse_churn_cache(
    mut repo: WalkRepo<'_>,
    cache_dir: &Path,
    wanted: &ChurnCoverage,
    clock: &crate::clock::AnalysisClock,
) -> Option<ChurnEventState> {
    let cache = read_churn_cache(CacheTarget::new(repo.root, cache_dir))?;
    let have = cache.coverage();
    // A full cache covers health too. Extend it with all paths so switching
    // between health and audit never loses authors or forces a full rebuild.
    let full;
    let wanted = if matches!(repo.scope, Scope::Sources(_))
        && have.root_key == Scope::All.cache_key(repo.root)
    {
        repo.scope = Scope::All;
        full = ChurnCoverage {
            root_key: have.root_key,
            ..wanted.clone()
        };
        &full
    } else {
        wanted
    };
    // A fetch that unshallows or deepens the clone adds history below the
    // cached commits. An extend scan never reaches that history, so only a
    // full walk gives the same events as a cold run.
    if !have.covers(wanted) {
        return None;
    }
    if have.head_sha == wanted.head_sha {
        return Some(cache.into_event_state(wanted.earliest_cutoff_secs));
    }
    if !is_ancestor(repo.root, &have.head_sha, &wanted.head_sha) {
        return None;
    }
    // Extend the entry over its own window, so a narrower request does not
    // shrink the entry that a wider request saved.
    let cached_since = parse_since(&cache.window_token).ok()?;
    let extended = have.extended_to(&wanted.head_sha, cached_since.window.cutoff_secs(clock));
    if !extended.covers(wanted) {
        return None;
    }
    let mut state = extend_churn_cache(repo, &cached_since, cache_dir, &extended, cache, clock)?;
    state.retain_window(wanted.earliest_cutoff_secs);
    Some(state)
}

/// What the churn walk requests from Git.
#[derive(Clone, Copy)]
enum LogOutput {
    /// Revision selection alone, before narrowing the diff.
    Commits,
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
    // A path-limited revision walk can prune a merged branch that changed
    // and reverted a source file while keeping a JSON change. Select commits
    // with the project path first, then limit only their diffs (#7921).
    let commits = if let Scope::Sources(extra) = repo.scope {
        let ids = run_churn_log(root, cutoff_secs, revisions, LogOutput::Commits)?;
        if !ids.status.success() {
            tracing::warn!(
                "churn revision selection failed: {}",
                String::from_utf8_lossy(&ids.stderr)
            );
            return None;
        }
        // Git defaults to HEAD if --stdin supplies no revisions.
        if ids.stdout.is_empty() {
            return Some(parse_git_log_events_z(&[], root, clock.epoch_secs()));
        }
        Some((ids.stdout, extra))
    } else {
        None
    };
    let diff = |kind| match &commits {
        Some((ids, extra)) => source_diffs(root, ids, kind, extra),
        None => run_churn_log(root, cutoff_secs, revisions, kind),
    };
    if repo.pack_dir.is_some_and(prefetch::has_promisor_pack)
        && let Some(raw) = diff(LogOutput::RawBlobIds)
        && raw.status.success()
    {
        prefetch::prefetch_window_blobs(root, &raw.stdout);
    }
    let output = diff(LogOutput::Numstat)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!("hotspot analysis skipped: git log failed: {stderr}");
        return None;
    }

    let mut state = parse_git_log_events_z(&output.stdout, root, clock.epoch_secs());
    state.git_log_bytes =
        (output.stdout.len() + commits.as_ref().map_or(0, |(ids, _)| ids.len())) as u64;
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
    let mut command = crate::git_env::git_command(root);
    command.current_dir(root).args(["log", revisions]);
    diff_options(&mut command, log_output);
    if let Some(cutoff) = cutoff_secs {
        command.arg(format!("{cutoff_flag}=@{cutoff}"));
    }
    // When the project root is a subdirectory, the `.` pathspec skips commits
    // and files outside it. It is a no-op at the toplevel.
    command.args(["--", "."]);
    command
}

fn diff_options(command: &mut Command, output: LogOutput) {
    command.args([
        "--no-show-signature",
        "--no-ext-diff",
        "--no-textconv",
        "--no-merges",
    ]);
    match output {
        LogOutput::Numstat => {
            command.args(["--numstat", "-z", "--format=format:%at|%ct|%H|%aE%x00"])
        }
        LogOutput::RawBlobIds => command.args(["--raw", "--no-abbrev", "--format="]),
        // `git rev-list` rejects an unknown flag without its name, so the
        // cutoff fallback for Git older than 2.37 needs `git log` here.
        LogOutput::Commits => {
            command.arg("--format=%H");
            return;
        }
    };
    // Diff paths are relative to the git toplevel. When the project root is a
    // subdirectory, `--relative` rewrites them relative to the root. It is a
    // no-op at the toplevel.
    command.args(["--no-renames", "--use-mailmap", "--relative"]);
}

fn source_diffs(root: &Path, ids: &[u8], output: LogOutput, extra: &[String]) -> Option<Output> {
    let mut command = crate::git_env::git_command(root);
    command
        .current_dir(root)
        .args(["log", "--no-walk=unsorted", "--stdin"]);
    diff_options(&mut command, output);
    // In Git's default pathspec syntax a leading star crosses slashes.
    // A caller's literal or glob mode would silently drop nested files.
    command
        .env_remove("GIT_LITERAL_PATHSPECS")
        .env_remove("GIT_GLOB_PATHSPECS")
        .env_remove("GIT_NOGLOB_PATHSPECS")
        .env_remove("GIT_ICASE_PATHSPECS")
        .arg("--")
        .args(SOURCE_EXTENSIONS.iter().map(|ext| format!("*.{ext}")))
        .args(extra);
    prefetch::run_with_input(&mut command, ids)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{
        ChurnCoverage, analyze_churn_cached, analyze_fresh_churn, extend_churn_cache, get_head_sha,
        parse_since, read_churn_cache,
    };
    use super::is_unknown_cutoff_filter;
    use fallow_io::path_guard::CacheTarget;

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
    fn health_limits_diffs_without_hiding_authors_from_audit() {
        let dir = tempfile::tempdir().expect("repo");
        let repo = dir.path();
        init_repo(repo);
        let root = repo.join("app");
        std::fs::create_dir_all(root.join("src")).expect("nested project");
        commit(repo, "outside.ts");
        commit(repo, "app/src/view.tsx");
        commit(repo, "app/fixture.json");
        commit(repo, "app/cli[1]");
        let bin = root.join("cli[1]");
        let cache = tempfile::tempdir().expect("cache");
        let since = parse_since("1y").expect("window");
        let health = || {
            super::analyze_health_churn(
                &root,
                &since,
                cache.path(),
                false,
                std::iter::once(bin.as_path()),
            )
            .expect("health")
        };
        let (cold, hit) = health();
        assert!(!hit);
        assert_eq!(cold.files.len(), 2);
        assert_eq!(cold.files[&bin].commits, 1);
        assert_eq!(cold.files[&root.join("src/view.tsx")].lines_added, 1);
        assert!(health().1);

        commit(repo, "app/main.ts");
        commit(repo, "app/data.json");
        let (extended, hit) = health();
        assert!(hit);
        assert_eq!(extended.files.len(), 3);
        assert_eq!(extended.files[&root.join("main.ts")].commits, 1);

        let (all, hit) = analyze_churn_cached(&root, &since, cache.path(), false).expect("audit");
        assert!(!hit, "source history cannot answer an all-file request");
        assert_eq!(all.files.len(), 5);
        for path in ["fixture.json", "data.json"] {
            let file = &all.files[&root.join(path)];
            assert_eq!(file.lines_added, 1);
            assert_eq!(file.authors.len(), 1);
        }
        assert!(
            health().1,
            "full history also covers health at the same HEAD"
        );
        commit(repo, "app/next.json");
        assert!(health().1);
        let (audit, hit) = analyze_churn_cached(&root, &since, cache.path(), false).expect("audit");
        assert!(hit);
        assert_eq!(audit.files[&root.join("next.json")].authors.len(), 1);
    }

    #[test]
    fn source_diffs_keep_reverted_edits_on_a_merged_branch() {
        let dir = tempfile::tempdir().expect("repo");
        let root = dir.path();
        init_repo(root);
        commit(root, "a.ts");
        git(root, &["checkout", "-qb", "feature"]);
        std::fs::write(root.join("a.ts"), "export const value = 2;\n").expect("edit");
        git(root, &["commit", "-qam", "edit"]);
        git(root, &["checkout", "HEAD^", "--", "a.ts"]);
        commit(root, "feature.json");
        git(root, &["checkout", "-q", "-"]);
        commit(root, "other.json");
        git(root, &["merge", "-q", "--no-edit", "feature"]);
        let since = parse_since("1y").expect("window");
        let (health, _) = super::analyze_health_churn(root, &since, root, true, std::iter::empty())
            .expect("health");
        let file = &health.files[&root.join("a.ts")];
        assert_eq!(
            (file.commits, file.lines_added, file.lines_deleted),
            (3, 3, 2)
        );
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
    /// A blobless clone with source changes and a separate JSON file.
    /// Returns the source repository, the clone and the folder that holds both.
    fn blobless_clone() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("create folder");
        let source = dir.path().join("source");
        std::fs::create_dir(&source).expect("create source");
        init_repo(&source);
        for round in 0..6 {
            commit_round(&source, round);
        }
        commit(&source, "fixture.json");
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

    #[test]
    #[cfg(unix)]
    fn health_prefetch_leaves_the_json_blob_missing() {
        let (_dir, _source, clone) = blobless_clone();
        let since = parse_since("1y").expect("window");
        let (result, _) =
            super::analyze_health_churn(&clone, &since, &clone, true, std::iter::empty())
                .expect("health");
        assert_eq!(result.files.len(), 2);
        // Only fixture.json should remain missing after both source files were diffed.
        let objects = crate::git_env::git_command(&clone)
            .current_dir(&clone)
            .args(["rev-list", "--objects", "--missing=print", "HEAD"])
            .output()
            .expect("list objects");
        assert!(objects.status.success());
        let missing = String::from_utf8_lossy(&objects.stdout)
            .lines()
            .filter(|line| line.starts_with('?'))
            .count();
        assert_eq!(missing, 1);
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
    fn commit_selection_reports_unknown_cutoff_flag_in_stderr() {
        let dir = tempfile::tempdir().expect("repo");
        let root = dir.path();
        init_repo(root);
        commit(root, "a.ts");

        let output = super::spawn_churn_log(
            root,
            Some(1),
            "HEAD",
            "--no-such-cutoff",
            super::LogOutput::Commits,
        )
        .expect("spawn git");
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--no-such-cutoff"),
            "stderr must name the unknown cutoff flag so the --after fallback fires: {stderr}"
        );
    }

    #[test]
    fn commit_selection_ignores_log_show_signature() {
        let dir = tempfile::tempdir().expect("repo");
        let root = dir.path();
        init_repo(root);
        commit(root, "a.ts");

        let meta = crate::git_env::git_command(root)
            .args(["log", "-1", "--format=%T %ct", "HEAD"])
            .output()
            .expect("read commit metadata");
        assert!(meta.status.success());
        let meta = String::from_utf8_lossy(&meta.stdout);
        let (tree, timestamp) = meta
            .trim()
            .split_once(' ')
            .expect("tree and commit timestamp");

        // Git rejects an unknown signature armor without starting gpg, so this
        // test fails without `--no-show-signature` even when gpg is absent.
        let commit_object = format!(
            "tree {tree}\n\
             author Churn Test <churn@example.test> {timestamp} +0000\n\
             committer Churn Test <churn@example.test> {timestamp} +0000\n\
             gpgsig -----BEGIN FAKE SIGNATURE-----\n \
              fake\n \
              -----END FAKE SIGNATURE-----\n\n\
             signed\n"
        );
        let mut hash_object = crate::git_env::git_command(root);
        hash_object.args(["hash-object", "-t", "commit", "-w", "--stdin"]);
        let hashed = super::prefetch::run_with_input(&mut hash_object, commit_object.as_bytes())
            .expect("hash commit");
        assert!(hashed.status.success());
        let signed = String::from_utf8_lossy(&hashed.stdout).trim().to_owned();

        git(root, &["update-ref", "HEAD", &signed]);
        git(root, &["config", "log.showSignature", "true"]);

        let output = super::spawn_churn_log(
            root,
            None,
            "HEAD",
            super::CUTOFF_FILTER_FLAG,
            super::LogOutput::Commits,
        )
        .expect("spawn git");
        assert!(
            output.status.success(),
            "commit selection failed with log.showSignature=true: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), signed);

        let since = parse_since("1y").expect("window");
        let (health, _) = super::analyze_health_churn(root, &since, root, true, std::iter::empty())
            .expect("health with log.showSignature=true");
        assert_eq!(health.files[&root.join("a.ts")].commits, 1);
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
