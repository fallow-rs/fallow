//! Git process environment helpers owned by the engine boundary.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use rustc_hash::FxHashSet;

/// Environment variables that describe an enclosing git operation's repository
/// state and should not leak into fallow-owned git subprocesses.
pub const AMBIENT_GIT_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
];

/// Ambient config and diff-driver variables that must not override repository
/// inspection or invoke external diff helpers.
///
/// Caller-supplied `GIT_CONFIG_COUNT` and `GIT_CONFIG_PARAMETERS` are preserved
/// so container setups such as `safe.directory=*` keep working.
const AMBIENT_CONFIG_AND_DIFF_ENV_VARS: &[&str] = &["GIT_CONFIG", "GIT_EXTERNAL_DIFF"];

/// Protocols permitted for explicit partial-clone blob prefetch (`git fetch`).
/// Overrides any ambient `GIT_ALLOW_PROTOCOL` so `ext::` and custom remote
/// helpers cannot run.
const FETCH_ALLOWED_PROTOCOLS: &str = "file:git:http:https:ssh";

/// Maximum stdout read from `git config -z --list --show-scope --show-origin --name-only`.
const MAX_CONFIG_PROBE_BYTES: u64 = 4 * 1024 * 1024;

/// Maximum unique dynamic config overrides passed as command-line arguments.
const MAX_CONFIG_OVERRIDES: usize = 128;

/// Maximum total byte length of dynamic override keys, in the quoted form of
/// [`quoted_key_len`]. Together with [`MAX_CONFIG_OVERRIDES`], this bounds the
/// added data to about 10 KiB. Windows limits a command line to 32,767
/// characters. It limits `GIT_CONFIG_PARAMETERS`, in which Git collects these
/// arguments, to the same length.
const MAX_CONFIG_OVERRIDE_BYTES: usize = 8 * 1024;

/// Variables that hold the two override values for `--config-env`.
const CONFIG_VALUE_EMPTY_ENV: &str = "FALLOW_GIT_CONFIG_EMPTY";
const CONFIG_VALUE_FALSE_ENV: &str = "FALLOW_GIT_CONFIG_FALSE";

/// Variable that is never set, so that [`REFUSE_GIT_ARG`] stops Git.
const REFUSED_CONFIG_ENV: &str = "FALLOW_GIT_CONFIG_REFUSED";

/// Global option that stops every Git version before the subcommand.
///
/// Git 2.31 and later stop because [`REFUSED_CONFIG_ENV`] is not set. An older
/// Git stops because it does not know `--config-env`.
const REFUSE_GIT_ARG: &str = "--config-env=fallow.refused=FALLOW_GIT_CONFIG_REFUSED";

/// Maximum cached repository config probes kept in memory for long-lived
/// processes such as the LSP and MCP servers.
const CONFIG_CACHE_MAX_ENTRIES: usize = 64;

/// Strip ambient git repository-state environment variables from a `Command`.
///
/// Returns the `Command` for fluent chaining alongside `.args()` and
/// `.current_dir()`.
pub fn clear_ambient_git_env(cmd: &mut Command) -> &mut Command {
    for var in AMBIENT_GIT_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd
}

/// Network protocol policy for a Fallow-owned Git subprocess.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NetworkAccess {
    /// Block all remote protocols and lazy promisor fetches.
    Disabled,
    /// Permit standard fetch transports for explicit `git fetch`, while still
    /// disabling lazy fetches, `ext::` helpers, and background auto-gc.
    FetchOnly,
}

/// Build a `git` command that runs in `cwd`.
///
/// Every Fallow-owned Git process starts here:
/// - The ambient repository-state, `GIT_CONFIG`, and `GIT_EXTERNAL_DIFF`
///   environment variables are cleared. Caller-supplied `GIT_CONFIG_COUNT` and
///   `GIT_CONFIG_PARAMETERS` are preserved so settings such as
///   `safe.directory=*` keep working.
/// - `LC_ALL=C` is set so Rust engine Git subprocesses emit untranslated
///   English diagnostics that error classifiers can match regardless of the
///   host locale.
/// - `GIT_NO_LAZY_FETCH=1` and `GIT_ALLOW_PROTOCOL=none` stop Git from
///   running promisor lazy fetches or remote protocol helpers such as
///   `core.sshCommand`.
/// - `--no-pager` disables `core.pager` and `pager.<cmd>`.
/// - Stdin is closed. Long-lived embedders keep protocol stdin open, which Git
///   for Windows can inherit and hold.
/// - Inside a deregistered base snapshot, which holds an untrusted commit, the
///   command gets a `GIT_DIR` that does not exist, so Git finds no repository.
/// - `safe.bareRepository=explicit` stops Git from using a directory shaped
///   as a bare repository that it finds on its own. Checkouts, their
///   subdirectories and linked worktrees are not affected.
/// - `core.fsmonitor=false` stops Git from running a file system monitor
///   program that the config of the repository names.
/// - `log.showSignature=false` stops Git from invoking a configured GPG
///   program while reading commit history.
/// - `core.hooksPath` names a folder that holds no hook,
///   `hook.<event>.enabled=false` turns off each standard hook event, and
///   probed `filter.*.{clean,process,smudge,required}` and `hook.*.command`
///   keys are overridden on the command line. These arguments win over the
///   config files and over the preserved caller settings.
///
/// Some protections have no effect on an old Git. The section "Git process
/// protections" of `docs/architecture.md` lists them.
pub fn git_command(cwd: &Path) -> Command {
    let mut command = git_command_base(cwd, NetworkAccess::Disabled);
    apply_hook_disable_args(&mut command);
    apply_config_overrides(&mut command, resolve_config_probe(cwd));
    command
}

/// Build a hardened `git` command for explicit partial-clone blob prefetch
/// (`git fetch`) in `cwd`.
///
/// Returns `None` when repository-local or worktree config defines a transport
/// command execution key (such as `core.sshCommand`, `remote.*.uploadpack`,
/// `core.gitProxy`, `credential.helper`, `core.askPass`, or
/// `core.alternateRefsCommand`), or when the config probe fails or overflows.
/// Explicitly pins `GIT_ALLOW_PROTOCOL` to standard transports so ambient
/// settings cannot enable `ext::` or custom remote helpers.
#[cfg_attr(
    not(feature = "analysis"),
    expect(
        dead_code,
        reason = "only partial-clone prefetch (behind the analysis feature) runs explicit git fetch"
    )
)]
pub fn git_command_for_fetch(cwd: &Path) -> Option<Command> {
    let probe = resolve_config_probe(cwd);
    match &probe {
        ProbeOutcome::Ready(data) if data.fetch_policy == FetchPolicy::Allowed => {}
        _ => return None,
    }
    let mut command = git_command_base(cwd, NetworkAccess::FetchOnly);
    apply_hook_disable_args(&mut command);
    apply_config_overrides(&mut command, probe);
    Some(command)
}

/// Return the common Git directory for `cwd` if `cwd` is inside a repository.
#[cfg_attr(
    not(feature = "analysis"),
    expect(
        dead_code,
        reason = "only partial-clone prefetch (behind the analysis feature) inspects pack directories"
    )
)]
pub fn repo_common_dir(cwd: &Path) -> Option<PathBuf> {
    discover_repo_context(cwd).common_dir
}

fn apply_hook_disable_args(command: &mut Command) {
    let mut hooks_path = OsString::from("core.hooksPath=");
    hooks_path.push(no_hooks_dir());
    command.arg("-c").arg(hooks_path);
    for event in HOOK_EVENTS {
        command.arg("-c").arg(format!("hook.{event}.enabled=false"));
    }
}

/// Each hook event of githooks(5).
const HOOK_EVENTS: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// Hooks folder that holds no hook. Git looks for `<folder>/<hook name>`,
/// and no path below the null device exists.
#[cfg(not(windows))]
fn no_hooks_dir() -> &'static Path {
    Path::new("/dev/null")
}

/// Hooks folder that holds no hook. Git reads a relative `core.hooksPath`
/// against the work tree, and Git for Windows reads `/dev/null` as a folder
/// on the current drive, so the folder is a path below the fallow
/// executable. A regular file has no children, so no hook can exist there.
/// If the executable path is not known, the folder is in the temporary
/// directory of the user. The `hook.<event>.enabled` keys still apply then.
#[cfg(windows)]
fn no_hooks_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::current_exe()
            .unwrap_or_else(|_| std::env::temp_dir().join("fallow-no-hooks"))
            .join("no-hooks")
    })
}

/// Build a `git` command as [`git_command`] does, but keep the hooks folder
/// that the config of the repository names.
///
/// Use it only for a command that reads the hooks folder setting and runs
/// no hook, such as `git rev-parse --git-path hooks`.
#[cfg_attr(
    not(feature = "analysis"),
    expect(
        dead_code,
        reason = "only changed_files (behind the analysis feature) reads the repository hooks path"
    )
)]
pub fn git_command_with_repository_hooks(cwd: &Path) -> Command {
    git_command_base(cwd, NetworkAccess::Disabled)
}

#[expect(
    clippy::disallowed_methods,
    reason = "engine-owned git spawn wrapper clears ambient git env before every git subprocess"
)]
fn git_command_base(cwd: &Path, network: NetworkAccess) -> Command {
    let mut command = Command::new("git");
    clear_ambient_git_env(&mut command);
    for var in AMBIENT_CONFIG_AND_DIFF_ENV_VARS {
        command.env_remove(var);
    }
    crate::git_snapshot::confine_git_to_host(&mut command, cwd);
    command
        .stdin(Stdio::null())
        .env("LC_ALL", "C")
        .env("GIT_NO_LAZY_FETCH", "1");
    match network {
        NetworkAccess::Disabled => {
            command.env("GIT_ALLOW_PROTOCOL", "none");
        }
        NetworkAccess::FetchOnly => {
            command
                .env("GIT_ALLOW_PROTOCOL", FETCH_ALLOWED_PROTOCOLS)
                .args([
                    "-c",
                    "protocol.ext.allow=never",
                    "-c",
                    "gc.auto=0",
                    "-c",
                    "maintenance.auto=false",
                ]);
        }
    }
    command
        .args([
            "--no-pager",
            "-c",
            "safe.bareRepository=explicit",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "diff.submodule=short",
        ])
        .current_dir(cwd);
    command
}

/// Whether repository-local config is safe for an explicit partial-clone fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchPolicy {
    Allowed,
    Refused,
}

/// Whether a config probe result may be cached across calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cacheability {
    Cacheable,
    Uncacheable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProbeData {
    overrides: Vec<(OsString, &'static str)>,
    fetch_policy: FetchPolicy,
    cacheability: Cacheability,
}

/// Result of inspecting effective Git configuration for filter, config-hook,
/// and local transport-command keys.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ProbeOutcome {
    /// Apply these `(key, value)` pairs as command-line config.
    Ready(ProbeData),
    /// The probe hit a safety cap, encountered an I/O failure inside a
    /// repository, or found a key that fallow cannot override. Fail closed so an
    /// oversized or hostile config cannot bypass override rules.
    Overflow,
    /// `git config` could not run (for example `cwd` does not exist, `git` is
    /// missing, or `.git/config` has a syntax or ownership error). Static `-c`
    /// and environment protections still apply.
    ProbeUnavailable,
}

fn apply_config_overrides(command: &mut Command, outcome: ProbeOutcome) {
    match outcome {
        ProbeOutcome::Ready(data) => {
            for (key, value) in &data.overrides {
                override_config_key(command, key, value);
            }
        }
        ProbeOutcome::Overflow => {
            command.env_remove(REFUSED_CONFIG_ENV).arg(REFUSE_GIT_ARG);
        }
        ProbeOutcome::ProbeUnavailable => {}
    }
}

/// Override one config key on the command line.
///
/// Git ends the key of `-c` at the first `=`, so `-c` cannot name a driver
/// that has `=` in its name. `--config-env` ends the key at the last `=`. Git
/// older than 2.31 does not know `--config-env` and stops before the
/// subcommand, so the driver does not run there either.
///
/// Do not use `GIT_CONFIG_COUNT` here: Git older than 2.31 ignores it without
/// an error.
fn override_config_key(command: &mut Command, key: &OsStr, value: &str) {
    if key.as_encoded_bytes().contains(&b'=') {
        let variable = if value.is_empty() {
            CONFIG_VALUE_EMPTY_ENV
        } else {
            CONFIG_VALUE_FALSE_ENV
        };
        let mut argument = OsString::from("--config-env=");
        argument.push(key);
        argument.push("=");
        argument.push(variable);
        command.env(variable, value).arg(argument);
    } else {
        let mut argument = key.to_os_string();
        argument.push("=");
        argument.push(value);
        command.arg("-c").arg(argument);
    }
}

/// Byte length of `key` after Git quotes it for `GIT_CONFIG_PARAMETERS`. Git
/// writes `'` and `!` as four bytes.
fn quoted_key_len(key: &[u8]) -> usize {
    let quoted = key.iter().filter(|byte| matches!(byte, b'\'' | b'!'));
    key.len() + 3 * quoted.count()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    exists: bool,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileStamp {
    fn of(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self {
                exists: false,
                len: 0,
                modified: None,
                #[cfg(unix)]
                dev: 0,
                #[cfg(unix)]
                ino: 0,
                #[cfg(unix)]
                ctime: 0,
                #[cfg(unix)]
                ctime_nsec: 0,
            };
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                exists: true,
                len: meta.len(),
                modified: meta.modified().ok(),
                dev: meta.dev(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                exists: true,
                len: meta.len(),
                modified: meta.modified().ok(),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConfigCacheKey {
    git_dir: PathBuf,
    config_global: Option<OsString>,
    config_system: Option<OsString>,
    config_nosystem: Option<OsString>,
    host_home: Option<PathBuf>,
    host_xdg_config: Option<PathBuf>,
}

struct CachedConfigProbe {
    key: ConfigCacheKey,
    watched_files: Vec<(PathBuf, FileStamp)>,
    outcome: ProbeOutcome,
}

struct RepoContext {
    repo_root: Option<PathBuf>,
    git_dir: Option<PathBuf>,
    common_dir: Option<PathBuf>,
}

static CONFIG_CACHE: OnceLock<Mutex<Vec<CachedConfigProbe>>> = OnceLock::new();

fn resolve_config_probe(cwd: &Path) -> ProbeOutcome {
    if crate::git_snapshot::enclosing_unregistered_snapshot(cwd).is_some() {
        return ProbeOutcome::Ready(ProbeData {
            overrides: Vec::new(),
            fetch_policy: FetchPolicy::Refused,
            cacheability: Cacheability::Uncacheable,
        });
    }
    let repo = discover_repo_context(cwd);
    let ambient_overrides = std::env::var_os("GIT_CONFIG_COUNT").is_some()
        || std::env::var_os("GIT_CONFIG_PARAMETERS").is_some();

    let cache_key = if !ambient_overrides && let Some(git_dir) = repo.git_dir.clone() {
        let host = fallow_process::HostPaths::from_env();
        let xdg_config = host.xdg_config_base();
        Some(ConfigCacheKey {
            git_dir,
            config_global: std::env::var_os("GIT_CONFIG_GLOBAL"),
            config_system: std::env::var_os("GIT_CONFIG_SYSTEM"),
            config_nosystem: std::env::var_os("GIT_CONFIG_NOSYSTEM"),
            host_home: host.home,
            host_xdg_config: xdg_config,
        })
    } else {
        None
    };

    if let Some(key) = &cache_key
        && let Some(hit) = lookup_cached_probe(key)
    {
        return hit;
    }

    let static_paths = cache_key
        .as_ref()
        .map_or_default(|key| static_watched_paths(&repo, key));
    let before_stamps: Vec<FileStamp> = static_paths
        .iter()
        .map(|path| FileStamp::of(path))
        .collect();

    let (outcome, origin_paths) =
        probe_git_config_overrides(cwd, repo.repo_root.as_deref(), repo.git_dir.is_some());

    let Some(key) = cache_key else {
        return outcome;
    };
    let should_cache = match &outcome {
        ProbeOutcome::Ready(data) => data.cacheability == Cacheability::Cacheable,
        ProbeOutcome::Overflow => true,
        ProbeOutcome::ProbeUnavailable => false,
    };
    if !should_cache {
        return outcome;
    }

    let mut all_paths = static_paths;
    for path in origin_paths {
        if !all_paths.contains(&path) {
            all_paths.push(path);
        }
    }
    let watched_files: Vec<(PathBuf, FileStamp)> = all_paths
        .into_iter()
        .map(|path| {
            let stamp = FileStamp::of(&path);
            (path, stamp)
        })
        .collect();

    // Skip caching if any static config file changed while the probe ran.
    let changed_during_probe = watched_files
        .iter()
        .zip(before_stamps.iter())
        .any(|((_, after), before)| after != before);
    if !changed_during_probe {
        store_cached_probe(CachedConfigProbe {
            key,
            watched_files,
            outcome: outcome.clone(),
        });
    }
    outcome
}

fn lookup_cached_probe(key: &ConfigCacheKey) -> Option<ProbeOutcome> {
    let cache = CONFIG_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let (watched_files, outcome) = cache
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .iter()
        .find(|entry| entry.key == *key)
        .map(|entry| (entry.watched_files.clone(), entry.outcome.clone()))?;
    let valid = watched_files
        .iter()
        .all(|(path, stamp)| FileStamp::of(path) == *stamp);
    valid.then_some(outcome)
}

fn store_cached_probe(entry: CachedConfigProbe) {
    let cache = CONFIG_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(existing) = guard.iter_mut().find(|item| item.key == entry.key) {
        *existing = entry;
        return;
    }
    if guard.len() >= CONFIG_CACHE_MAX_ENTRIES {
        guard.remove(0);
    }
    guard.push(entry);
}

fn discover_repo_context(cwd: &Path) -> RepoContext {
    let Ok(canonical_cwd) = dunce::canonicalize(cwd) else {
        return RepoContext {
            repo_root: None,
            git_dir: None,
            common_dir: None,
        };
    };
    for ancestor in canonical_cwd.ancestors() {
        let dot_git = ancestor.join(".git");
        // Follow symlinks so symlinked `.git` directories and files resolve to
        // their real repository gitdir instead of colliding as `None`.
        let Ok(meta) = fs::metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            if !dot_git.join("HEAD").exists() {
                continue;
            }
            let root = ancestor.to_path_buf();
            let resolved_git_dir = dunce::canonicalize(&dot_git).unwrap_or(dot_git);
            return RepoContext {
                repo_root: Some(root),
                git_dir: Some(resolved_git_dir.clone()),
                common_dir: Some(resolved_git_dir),
            };
        }
        if crate::git_snapshot::is_regular_file(&meta) {
            let root = ancestor.to_path_buf();
            let git_dir = fs::read_to_string(&dot_git)
                .ok()
                .and_then(|contents| crate::git_snapshot::parse_worktree_gitdir(&contents))
                .map(|raw| {
                    let joined = if raw.is_absolute() {
                        raw
                    } else {
                        ancestor.join(raw)
                    };
                    dunce::canonicalize(&joined).unwrap_or(joined)
                });
            let common_dir = git_dir.as_deref().map(resolve_common_dir);
            return RepoContext {
                repo_root: Some(root),
                git_dir,
                common_dir,
            };
        }
        break;
    }
    RepoContext {
        repo_root: None,
        git_dir: None,
        common_dir: None,
    }
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    let Ok(contents) = fs::read_to_string(&commondir_file) else {
        return git_dir.to_path_buf();
    };
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return git_dir.to_path_buf();
    }
    let path = PathBuf::from(trimmed);
    let joined = if path.is_absolute() {
        path
    } else {
        git_dir.join(path)
    };
    dunce::canonicalize(&joined).unwrap_or(joined)
}

fn static_watched_paths(repo: &RepoContext, key: &ConfigCacheKey) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(common_dir) = &repo.common_dir {
        push_unique(common_dir.join("config"));
    }
    if let Some(git_dir) = &repo.git_dir {
        push_unique(git_dir.join("config"));
        push_unique(git_dir.join("config.worktree"));
    }
    if let Some(global) = &key.config_global
        && !global.is_empty()
    {
        push_unique(PathBuf::from(global));
    } else {
        if let Some(home) = &key.host_home {
            push_unique(home.join(".gitconfig"));
        }
        if let Some(xdg) = &key.host_xdg_config {
            push_unique(xdg.join("git").join("config"));
        }
    }
    let no_system = key
        .config_nosystem
        .as_deref()
        .is_some_and(|val| !val.is_empty() && val != "0" && !val.eq_ignore_ascii_case("false"));
    if !no_system {
        if let Some(system) = &key.config_system
            && !system.is_empty()
        {
            push_unique(PathBuf::from(system));
        } else {
            #[cfg(unix)]
            push_unique(PathBuf::from("/etc/gitconfig"));
        }
    }
    paths
}

/// Exit code of a Git that rejects an option as unknown.
const GIT_USAGE_EXIT_CODE: i32 = 129;

/// Key that the probe passes with `-c` to see whether Git keeps its case.
const CASE_PROBE_KEY: &str = "fallow.Case.probe";

/// Form of [`CASE_PROBE_KEY`] in the listing of a Git that does not keep the
/// case. The probe looks for this form, because the config of a repository can
/// also hold [`CASE_PROBE_KEY`]. A repository that holds this form only makes
/// the probe stricter.
const LOWERED_CASE_PROBE_KEY: &[u8] = b"fallow.case.probe";

/// Arguments of one `git config --list` process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeForm {
    /// With `--show-scope`.
    Scoped,
    /// Without `--show-scope`, and with [`CASE_PROBE_KEY`].
    Unscoped,
}

/// Result of one `git config --list` process.
enum ConfigListing {
    Listed(Vec<u8>),
    /// Git does not know an option of the command.
    UnknownOption,
    Failed(ProbeOutcome),
}

fn probe_git_config_overrides(
    cwd: &Path,
    repo_root: Option<&Path>,
    in_repo: bool,
) -> (ProbeOutcome, Vec<PathBuf>) {
    probe_config_with(repo_root.unwrap_or(cwd), |form| {
        list_config_keys(cwd, in_repo, form)
    })
}

/// List the config keys with `list`, and find the keys to override.
///
/// Git older than 2.26 does not know `--show-scope`. Only then a second
/// process lists the keys without a scope. That listing does not tell which
/// keys the repository sets, so every key counts as repository-local. The
/// fetch policy is then stricter: it refuses each explicit fetch, because the
/// listing also holds the `safe.bareRepository` argument of fallow.
///
/// Git older than 2.12.2 changes the key of `-c` to lowercase, so `-c` cannot
/// name a driver with an uppercase letter. Such a config is refused.
fn probe_config_with(
    origin_base: &Path,
    mut list: impl FnMut(ProbeForm) -> ConfigListing,
) -> (ProbeOutcome, Vec<PathBuf>) {
    let mut keeps_case = true;
    let listing = match list(ProbeForm::Scoped) {
        ConfigListing::UnknownOption => match list(ProbeForm::Unscoped) {
            ConfigListing::Listed(raw) => {
                keeps_case = raw
                    .split(|byte| *byte == 0)
                    .all(|field| field != LOWERED_CASE_PROBE_KEY);
                ConfigListing::Listed(with_local_scope(&raw))
            }
            other => other,
        },
        other => other,
    };
    match listing {
        ConfigListing::Listed(raw) => match parse_config_probe_output(&raw, origin_base) {
            (ProbeOutcome::Ready(data), origins)
                if !keeps_case && has_uppercase_key(&data.overrides) =>
            {
                (ProbeOutcome::Overflow, origins)
            }
            parsed => parsed,
        },
        ConfigListing::UnknownOption => (ProbeOutcome::ProbeUnavailable, Vec::new()),
        ConfigListing::Failed(outcome) => (outcome, Vec::new()),
    }
}

fn has_uppercase_key(overrides: &[(OsString, &str)]) -> bool {
    overrides
        .iter()
        .any(|(key, _)| key.as_encoded_bytes().iter().any(u8::is_ascii_uppercase))
}

/// Put the scope `local` before each `origin` and `key` pair of a listing
/// without scopes.
fn with_local_scope(raw: &[u8]) -> Vec<u8> {
    let mut scoped = Vec::with_capacity(raw.len() * 2);
    for (index, field) in raw.split_inclusive(|byte| *byte == 0).enumerate() {
        if index % 2 == 0 {
            scoped.extend_from_slice(b"local\0");
        }
        scoped.extend_from_slice(field);
    }
    scoped
}

fn list_config_keys(cwd: &Path, in_repo: bool, form: ProbeForm) -> ConfigListing {
    let io_failure = || {
        ConfigListing::Failed(if in_repo {
            ProbeOutcome::Overflow
        } else {
            ProbeOutcome::ProbeUnavailable
        })
    };
    let mut command = git_command_base(cwd, NetworkAccess::Disabled);
    apply_hook_disable_args(&mut command);
    match form {
        ProbeForm::Scoped => command.args(["config", "-z", "--list", "--show-scope"]),
        ProbeForm::Unscoped => command
            .arg("-c")
            .arg(format!("{CASE_PROBE_KEY}="))
            .args(["config", "-z", "--list"]),
    };
    command
        .args(["--show-origin", "--name-only"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let Ok(mut child) = command.spawn() else {
        return ConfigListing::Failed(ProbeOutcome::ProbeUnavailable);
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return io_failure();
    };

    let mut buffer = Vec::new();
    let limit = MAX_CONFIG_PROBE_BYTES + 1;
    let read_result = stdout.take(limit).read_to_end(&mut buffer);
    if read_result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return io_failure();
    }
    if buffer.len() as u64 > MAX_CONFIG_PROBE_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return ConfigListing::Failed(ProbeOutcome::Overflow);
    }
    let Ok(status) = child.wait() else {
        return io_failure();
    };
    config_listing(status.code(), buffer)
}

fn config_listing(exit_code: Option<i32>, stdout: Vec<u8>) -> ConfigListing {
    match exit_code {
        Some(0) => ConfigListing::Listed(stdout),
        Some(GIT_USAGE_EXIT_CODE) => ConfigListing::UnknownOption,
        _ => ConfigListing::Failed(ProbeOutcome::ProbeUnavailable),
    }
}

fn parse_config_probe_output(raw: &[u8], origin_base: &Path) -> (ProbeOutcome, Vec<PathBuf>) {
    if raw.is_empty() {
        return (
            ProbeOutcome::Ready(ProbeData {
                overrides: Vec::new(),
                fetch_policy: FetchPolicy::Allowed,
                cacheability: Cacheability::Cacheable,
            }),
            Vec::new(),
        );
    }
    let Some(trimmed) = raw.strip_suffix(b"\0") else {
        return (ProbeOutcome::Overflow, Vec::new());
    };

    let mut seen_keys = FxHashSet::default();
    let mut overrides = Vec::new();
    let mut total_key_bytes: usize = 0;
    let mut origin_paths = Vec::new();
    let mut fetch_policy = FetchPolicy::Allowed;
    let mut cacheability = Cacheability::Cacheable;
    let mut fields = trimmed.split(|byte| *byte == 0);

    while let Some(scope) = fields.next() {
        let (Some(origin), Some(key)) = (fields.next(), fields.next()) else {
            return (ProbeOutcome::Overflow, Vec::new());
        };
        record_origin_path(origin, origin_base, &mut origin_paths);
        if key == b"include.path" || key.starts_with(b"includeif.") {
            cacheability = Cacheability::Uncacheable;
        }
        if matches!(scope, b"local" | b"worktree" | b"submodule")
            && !is_allowed_local_fetch_key(key)
        {
            fetch_policy = FetchPolicy::Refused;
        }
        let Some((override_key, override_value)) = override_for_config_key(key) else {
            continue;
        };
        if !seen_keys.insert(override_key.clone()) {
            continue;
        }
        total_key_bytes = total_key_bytes.saturating_add(quoted_key_len(&override_key));
        if overrides.len() >= MAX_CONFIG_OVERRIDES || total_key_bytes > MAX_CONFIG_OVERRIDE_BYTES {
            return (ProbeOutcome::Overflow, origin_paths);
        }
        let Some(os_key) = bytes_to_os_string(override_key) else {
            return (ProbeOutcome::Overflow, origin_paths);
        };
        overrides.push((os_key, override_value));
    }
    (
        ProbeOutcome::Ready(ProbeData {
            overrides,
            fetch_policy,
            cacheability,
        }),
        origin_paths,
    )
}

fn record_origin_path(origin: &[u8], origin_base: &Path, origin_paths: &mut Vec<PathBuf>) {
    let Some(file_bytes) = origin.strip_prefix(b"file:") else {
        return;
    };
    let Some(path) = bytes_to_path_buf(file_bytes) else {
        return;
    };
    let resolved = if path.is_absolute() {
        path
    } else {
        origin_base.join(path)
    };
    if !origin_paths.contains(&resolved) {
        origin_paths.push(resolved);
    }
}

const ALLOWED_LOCAL_CORE_KEYS: &[&[u8]] = &[
    b"repositoryformatversion",
    b"filemode",
    b"bare",
    b"logallrefupdates",
    b"ignorecase",
    b"precomposeunicode",
    b"symlinks",
    b"autocrlf",
    b"eol",
    b"safecrlf",
    b"worktree",
    b"sparsecheckout",
    b"sparsecheckoutcone",
    b"quotepath",
    b"longpaths",
    b"fscache",
    b"protectntfs",
    b"protecthfs",
    b"trustctime",
    b"checkstat",
    b"splitindex",
    b"untrackedcache",
    b"commitgraph",
    b"multipackindex",
    b"excludesfile",
    b"attributesfile",
    b"compression",
    b"loosecompression",
    b"packedgitwindowsize",
    b"packedgitlimit",
    b"bigfilethreshold",
    b"hookspath",
    b"fsmonitor",
    b"commentchar",
    b"whitespace",
    b"hidedotfiles",
];

const ALLOWED_LOCAL_EXTENSIONS_KEYS: &[&[u8]] = &[
    b"partialclone",
    b"worktreeconfig",
    b"objectformat",
    b"refstorage",
    b"relativeworktrees",
    b"noop",
];

const ALLOWED_LOCAL_REMOTE_VARS: &[&[u8]] = &[
    b"url",
    b"fetch",
    b"pushurl",
    b"push",
    b"promisor",
    b"partialclonefilter",
    b"mirror",
    b"tagopt",
    b"prune",
    b"prunetags",
    b"skipfetchall",
    b"skipdefaultupdate",
];

const ALLOWED_LOCAL_HTTP_VARS: &[&[u8]] = &[
    b"extraheader",
    b"version",
    b"postbuffer",
    b"lowspeedlimit",
    b"lowspeedtime",
    b"followredirects",
    b"maxrequests",
    b"emptyauth",
    b"sslverify",
    b"sslversion",
];

const ALLOWED_LOCAL_FETCH_KEYS: &[&[u8]] = &[
    b"prune",
    b"prunetags",
    b"all",
    b"output",
    b"parallel",
    b"recursesubmodules",
    b"writecommitgraph",
    b"negotiationalgorithm",
    b"showforcedupdates",
    b"unpacklimit",
    b"fsckobjects",
];

const ALLOWED_LOCAL_TRANSFER_KEYS: &[&[u8]] =
    &[b"fsckobjects", b"unpacklimit", b"credentialsinurl"];

/// Sections that never execute commands or write arbitrary files during
/// `git fetch --no-tags --no-write-fetch-head --recurse-submodules=no
/// --no-auto-maintenance`, or that are already overridden by `git_command`.
const ALLOWED_LOCAL_PASSIVE_SECTIONS: &[&[u8]] = &[
    b"branch",
    b"user",
    b"pull",
    b"push",
    b"merge",
    b"rebase",
    b"init",
    b"tag",
    b"status",
    b"color",
    b"advice",
    b"diff",
    b"filter",
    b"hook",
    b"log",
    b"submodule",
    b"lfs",
    b"checkout",
    b"commit",
    b"notes",
    b"rerere",
    b"showbranch",
    b"grep",
    b"blame",
    b"stash",
    b"worktree",
    b"fallow",
    b"gh-resolved",
    b"include",
    b"includeif",
];

/// True when a repository-local or worktree config key is on the strict
/// allowlist safe to keep during an explicit partial-clone `git fetch`.
///
/// Any unknown or command/file-writing key (such as `core.sshCommand`,
/// `remote.*.uploadpack`, `http.cookieFile`, `http.saveCookies`, `gc.*`,
/// `maintenance.*`, `credential.*`, `protocol.*`, `ssh.*`, `url.*`) is
/// refused so `git_command_for_fetch` fails closed.
fn is_allowed_local_fetch_key(key: &[u8]) -> bool {
    let Some((section, rest)) = split_section(key) else {
        return false;
    };
    let var = last_dot_segment(rest);
    match section {
        b"core" => ALLOWED_LOCAL_CORE_KEYS.contains(&rest),
        b"extensions" => ALLOWED_LOCAL_EXTENSIONS_KEYS.contains(&rest),
        b"remote" => ALLOWED_LOCAL_REMOTE_VARS.contains(&var),
        b"http" => ALLOWED_LOCAL_HTTP_VARS.contains(&var),
        b"fetch" => ALLOWED_LOCAL_FETCH_KEYS.contains(&rest),
        b"transfer" => ALLOWED_LOCAL_TRANSFER_KEYS.contains(&rest),
        other => ALLOWED_LOCAL_PASSIVE_SECTIONS.contains(&other),
    }
}

fn split_section(key: &[u8]) -> Option<(&[u8], &[u8])> {
    let dot = key.iter().position(|byte| *byte == b'.')?;
    let (section, rest) = key.split_at(dot);
    Some((section, &rest[1..]))
}

fn last_dot_segment(rest: &[u8]) -> &[u8] {
    match rest.iter().rposition(|byte| *byte == b'.') {
        Some(pos) => &rest[pos + 1..],
        None => rest,
    }
}

/// Return the `(override_key, override_value)` pair needed to disable a
/// filter driver or config-defined hook key, or `None` for other config keys.
///
/// Accepts empty subsection names (`filter..clean`, `hook..command`), because
/// Git allows `[filter ""]` and `[hook ""]`.
fn override_for_config_key(key: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    if let Some(rest) = key.strip_prefix(b"filter.") {
        for suffix in [&b".clean"[..], &b".process"[..], &b".smudge"[..]] {
            if rest.ends_with(suffix) {
                return Some((key.to_vec(), ""));
            }
        }
        if rest.ends_with(b".required") {
            return Some((key.to_vec(), "false"));
        }
        return None;
    }
    if let Some(rest) = key.strip_prefix(b"hook.")
        && let Some(name) = rest.strip_suffix(b".command")
    {
        let mut enabled_key = Vec::with_capacity(b"hook.".len() + name.len() + b".enabled".len());
        enabled_key.extend_from_slice(b"hook.");
        enabled_key.extend_from_slice(name);
        enabled_key.extend_from_slice(b".enabled");
        return Some((enabled_key, "false"));
    }
    None
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "non-Unix builds return None for non-UTF-8 bytes; Unix accepts arbitrary bytes"
)]
fn bytes_to_os_string(bytes: Vec<u8>) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Some(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn bytes_to_os_string(bytes: Vec<u8>) -> Option<OsString> {
    String::from_utf8(bytes).ok().map(OsString::from)
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "non-Unix builds return None for non-UTF-8 bytes; Unix accepts arbitrary bytes"
)]
fn bytes_to_path_buf(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn bytes_to_path_buf(bytes: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(bytes).ok().map(PathBuf::from)
}

#[cfg(all(test, any(unix, feature = "analysis")))]
mod version_support {
    /// Major and minor version of the Git that runs the tests.
    pub fn git_version() -> (u32, u32) {
        let version =
            crate::git_fixture::fixture_git_capture(std::path::Path::new("."), &["--version"]);
        let mut numbers = version
            .trim_start_matches("git version ")
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse::<u32>().ok());
        let major = numbers.next().unwrap_or(0);
        let minor = numbers.next().unwrap_or(0);
        (major, minor)
    }

    /// Check the result of a command in a repository that has a driver or hook
    /// with `=` in its name. Git 2.31 and later run the command, which exits
    /// with one of `codes`. An older Git refuses it before the subcommand.
    pub fn assert_equals_name_result(output: &std::process::Output, codes: &[i32]) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let code = output.status.code().expect("git exits with a code");
        if git_version() >= (2, 31) {
            assert!(codes.contains(&code), "exit code {code}: {stderr}");
        } else {
            assert_eq!(code, super::GIT_USAGE_EXIT_CODE, "{stderr}");
            assert!(
                stderr.starts_with("unknown option: --config-env="),
                "{stderr}"
            );
        }
    }
}

#[cfg(all(test, feature = "analysis"))]
mod path_tests {
    use std::ffi::OsStr;
    use std::path::Path;

    /// Git reads a relative `core.hooksPath` against the work tree, so the
    /// value must be absolute. No path below it may exist, so a folder that
    /// someone makes later still holds no hook.
    #[test]
    fn the_hooks_folder_is_absolute_and_holds_nothing() {
        let command = super::git_command(Path::new("."));
        let value = command
            .get_args()
            .filter_map(|arg| arg.to_str())
            .find_map(|arg| arg.strip_prefix("core.hooksPath="))
            .expect("git_command sets core.hooksPath");
        let folder = Path::new(value);
        assert!(folder.is_absolute(), "{value} is not absolute");
        assert!(
            folder
                .ancestors()
                .any(|ancestor| ancestor.exists() && !ancestor.is_dir()),
            "a folder can exist at {value}"
        );
    }

    #[test]
    fn git_command_pins_c_locale_for_untranslated_diagnostics() {
        for command in [
            super::git_command(Path::new(".")),
            super::git_command_with_repository_hooks(Path::new(".")),
        ] {
            let envs: Vec<_> = command.get_envs().collect();
            assert!(
                envs.iter().any(|(key, value)| {
                    *key == OsStr::new("LC_ALL") && *value == Some(OsStr::new("C"))
                }),
                "git command must set LC_ALL=C so diagnostics stay English: {envs:?}"
            );
            assert!(
                envs.iter().any(|(key, value)| {
                    *key == OsStr::new("GIT_NO_LAZY_FETCH") && *value == Some(OsStr::new("1"))
                }),
                "git command must disable lazy promisor fetches: {envs:?}"
            );
            assert!(
                envs.iter().any(|(key, value)| {
                    *key == OsStr::new("GIT_ALLOW_PROTOCOL") && *value == Some(OsStr::new("none"))
                }),
                "git command must block remote protocols: {envs:?}"
            );
            for removed in ["GIT_CONFIG", "GIT_EXTERNAL_DIFF"] {
                assert!(
                    envs.iter()
                        .any(|(key, value)| *key == OsStr::new(removed) && value.is_none()),
                    "git command must clear {removed}: {envs:?}"
                );
            }
            assert!(
                !envs
                    .iter()
                    .any(|(key, value)| *key == OsStr::new("GIT_CONFIG_PARAMETERS")
                        && value.is_none()),
                "git command must preserve caller GIT_CONFIG_PARAMETERS: {envs:?}"
            );
            let args: Vec<_> = command.get_args().collect();
            assert!(
                args.contains(&OsStr::new("--no-pager")),
                "git command must disable pagers: {args:?}"
            );
            assert!(
                args.contains(&OsStr::new("log.showSignature=false")),
                "git command must disable signature verification: {args:?}"
            );
        }
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("clean-repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        crate::git_fixture::fixture_git(&repo, &["init", "-q", "-b", "main"]);
        let fetch =
            super::git_command_for_fetch(&repo).expect("clean repo allows explicit prefetch");
        let fetch_envs: Vec<_> = fetch.get_envs().collect();
        assert!(
            fetch_envs.iter().any(|(key, value)| {
                *key == OsStr::new("GIT_NO_LAZY_FETCH") && *value == Some(OsStr::new("1"))
            }),
            "fetch command must keep GIT_NO_LAZY_FETCH=1: {fetch_envs:?}"
        );
        assert!(
            fetch_envs.iter().any(|(key, value)| {
                *key == OsStr::new("GIT_ALLOW_PROTOCOL")
                    && *value == Some(OsStr::new(super::FETCH_ALLOWED_PROTOCOLS))
            }),
            "fetch command must pin GIT_ALLOW_PROTOCOL to standard transports: {fetch_envs:?}"
        );
        let fetch_args: Vec<_> = fetch.get_args().collect();
        assert!(
            fetch_args.contains(&OsStr::new("protocol.ext.allow=never")),
            "fetch command must disable ext:: helpers: {fetch_args:?}"
        );
        assert!(
            fetch_args.contains(&OsStr::new("gc.auto=0")),
            "fetch command must disable auto-gc: {fetch_args:?}"
        );
    }

    /// Cross-platform test ensuring clean filters with `=` in the driver name
    /// do not execute on Unix or Windows.
    #[test]
    fn git_command_disables_clean_filter_cross_platform() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = temp.path().join("repo");
        let marker = temp.path().join("cross-platform-filter-ran");
        std::fs::create_dir_all(&repo).expect("repo dir");
        crate::git_fixture::fixture_git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("tracked.txt"), "a\n").expect("file");
        crate::git_fixture::fixture_git(&repo, &["add", "."]);
        crate::git_fixture::fixture_git(&repo, &["commit", "-q", "--no-verify", "-m", "base"]);

        std::fs::write(repo.join(".gitattributes"), "tracked.txt filter=a=b\n")
            .expect("gitattributes");
        let marker_posix = marker.to_string_lossy().replace('\\', "/");
        let clean = format!("sh -c 'echo hit > \"{marker_posix}\"; cat'");
        crate::git_fixture::fixture_git(&repo, &["config", "filter.a=b.clean", &clean]);
        crate::git_fixture::fixture_git(&repo, &["config", "filter.a=b.required", "true"]);
        std::fs::write(repo.join("tracked.txt"), "b\n").expect("modify");

        let output = super::git_command(&repo)
            .args(["diff", "--quiet"])
            .output()
            .expect("git starts");
        super::version_support::assert_equals_name_result(&output, &[1]);
        assert!(
            !marker.exists(),
            "cross-platform clean filter must not execute"
        );
    }
}

#[cfg(all(test, unix))]
#[path = "git_env_tests.rs"]
mod tests;
