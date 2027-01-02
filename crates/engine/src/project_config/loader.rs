//! The one loader of the fallow config file. Each engine entry point and the
//! programmatic API read the config file through [`load_config_file`], so the
//! trust policy and the error detail are the same on each surface.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fallow_code_mode::WorkerInstallDir;
use fallow_config::{
    CodeConfigAccess, CodeConfigError, CodeConfigState, CodeConfigTrust, CodeInputs,
    ConfigLoadOptions, EnvSnapshot, FallowConfig,
};
use fallow_types::MIGRATE_V4_HINT;

use super::code_evaluator::{WorkerEvaluator, code_inputs_changed};
use super::remote_extends::HttpRemoteExtendsFetcher;
use crate::EngineError;
use crate::shell_quote::shell_path_arg;

/// The options of [`load_config_file`].
///
/// The default refuses remote `extends` entries, keeps code-config trust unset,
/// and gives each fetch the default time limit.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConfigFileOptions {
    /// Permit `https://` entries in the `extends` chain of the config.
    pub allow_remote_extends: bool,
    /// Execution trust for `fallow.config.{ts,mts,js,mjs}`.
    pub code_config: CodeConfigTrust,
    /// The time limit of the fetch of one remote `extends` entry.
    pub extends_timeout: Duration,
    /// Bypass the on-disk cache (installs the code worker into a private temp dir).
    pub no_cache: bool,
    /// Explicit cache directory from `FALLOW_CACHE_DIR` or `--cache-dir` (never `cache.dir`).
    pub cache_dir: Option<PathBuf>,
    /// Extra roots searched when resolving bare package imports from a `BaseCopy` code config.
    pub fallback_roots: Vec<PathBuf>,
}

impl ConfigFileOptions {
    /// The options with the trust policies `allow_remote_extends` and
    /// `code_config`, and the time limit and cache directory of `env`.
    #[must_use]
    pub fn new(
        allow_remote_extends: bool,
        code_config: CodeConfigTrust,
        env: &EnvSnapshot,
    ) -> Self {
        Self {
            allow_remote_extends,
            code_config,
            extends_timeout: env.extends_timeout(),
            no_cache: false,
            cache_dir: env.cache_dir(),
            fallback_roots: Vec::new(),
        }
    }

    /// Sets whether the worker installs ephemerally instead of under the cache dir.
    #[must_use]
    pub const fn with_no_cache(mut self, no_cache: bool) -> Self {
        self.no_cache = no_cache;
        self
    }

    /// Overrides the worker cache directory (must come from CLI/env, never `cache.dir`).
    #[must_use]
    pub fn with_cache_dir(mut self, cache_dir: Option<PathBuf>) -> Self {
        if cache_dir.is_some() {
            self.cache_dir = cache_dir;
        }
        self
    }

    /// Sets fallback roots for resolving bare imports on a `BaseCopy` worktree.
    #[must_use]
    pub fn with_fallback_roots(mut self, fallback_roots: Vec<PathBuf>) -> Self {
        self.fallback_roots = fallback_roots;
        self
    }
}

impl Default for ConfigFileOptions {
    fn default() -> Self {
        let load = ConfigLoadOptions::default();
        Self {
            allow_remote_extends: load.allow_remote_extends,
            code_config: CodeConfigTrust::Unset,
            extends_timeout: load.extends_timeout,
            no_cache: false,
            cache_dir: None,
            fallback_roots: Vec::new(),
        }
    }
}

/// The config file of a project, before resolution.
#[derive(Debug)]
pub struct ConfigFile {
    /// The parsed config. This is the default config when no file exists.
    pub config: FallowConfig,
    /// The path of the loaded file. `None` when no file exists.
    pub path: Option<PathBuf>,
    /// The bytes of the loaded file and of its local `extends` chain.
    pub chain: ConfigChainSnapshot,
}

/// The bytes of a config file and of each local file of its `extends`
/// chain. The loader reads them before and after it parses the file, so a
/// long-lived caller can see that the parsed config is out of date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigChainSnapshot {
    /// Each file with its canonical target (when resolvable) and bytes, or
    /// `None` when the file did not read.
    files: Vec<(PathBuf, Option<PathBuf>, Option<Vec<u8>>)>,
    /// A file of the chain changed while the loader parsed it.
    changed_during_load: bool,
    /// Project root and read-time hashes for an evaluated code config.
    code_root: Option<PathBuf>,
    code_inputs: Option<CodeInputs>,
}

impl ConfigChainSnapshot {
    /// Read the file at `path` and each local file that it extends. No path
    /// gives an empty snapshot.
    fn read(path: Option<&Path>) -> Self {
        let files = path
            .into_iter()
            .flat_map(FallowConfig::local_source_files)
            .map(|file| {
                let target = dunce::canonicalize(&file).ok();
                let bytes = read_chain_file(&file);
                (file, target, bytes)
            })
            .collect();
        Self {
            files,
            changed_during_load: false,
            code_root: None,
            code_inputs: None,
        }
    }

    /// The config file and each local file that it extends.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|(path, _, _)| path.as_path())
    }

    /// The snapshot `after` the parse, marked as changed when it differs
    /// from the snapshot `before` the parse.
    fn around_load(before: &Self, after: Self) -> Self {
        Self {
            changed_during_load: *before != after,
            ..after
        }
    }

    /// Attaches read-time module, `ctx.fs`, glob, and parse-time local `extends`
    /// snapshots from an evaluated code config.
    fn with_code_state(mut self, root: &Path, code: &CodeConfigState) -> Self {
        let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        self.code_root = Some(canonical_root);
        self.code_inputs = Some(code.inputs.clone());
        for ext in &code.extends_files {
            if !self.files.iter().any(|(path, _, _)| path == &ext.path) {
                self.files
                    .push((ext.path.clone(), ext.canonical.clone(), ext.bytes.clone()));
            }
        }
        self
    }

    /// Whether a file of the chain changed while the loader parsed it, or
    /// has other bytes or symlink target now.
    #[must_use]
    pub fn changed(&self) -> bool {
        if self.changed_during_load
            || self.files.iter().any(|(path, target, bytes)| {
                dunce::canonicalize(path).ok() != *target || read_chain_file(path) != *bytes
            })
        {
            return true;
        }
        if let (Some(root), Some(inputs)) = (&self.code_root, &self.code_inputs) {
            return code_inputs_changed(root, inputs);
        }
        false
    }
}

/// The bytes of a file of the `extends` chain: a regular file within the
/// size limit of the config read, else `None`.
fn read_chain_file(path: &Path) -> Option<Vec<u8>> {
    fallow_io::read_guard::read_bytes_bounded(path, fallow_io::read_guard::DEFAULT_MAX_READ_BYTES)
        .ok()
}

/// The error of [`load_config_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigLoadError {
    /// The config file cannot be read or parsed, or its `extends` chain is
    /// refused.
    Parse {
        /// The explicit config path. `None` for a discovered file, whose path
        /// is in `message`.
        path: Option<PathBuf>,
        /// The top error.
        message: String,
        /// The top error and its causes. For a discovered file, this is the
        /// same text as `message`.
        chain: String,
    },
    /// An executable code config (`fallow.config.{ts,mts,js,mjs}`) was refused
    /// by trust policy or failed during worker evaluation.
    Code {
        /// Path to the code config file.
        path: PathBuf,
        /// Structured code-config error details.
        error: Box<CodeConfigError>,
        /// Formatted error chain for diagnostics.
        chain: String,
    },
}

impl ConfigLoadError {
    /// The top error, without its causes.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Parse { message, .. } => message,
            Self::Code { error, .. } => &error.message,
        }
    }

    /// The full error text: the error and its causes.
    #[must_use]
    pub fn chain(&self) -> &str {
        match self {
            Self::Parse { chain, .. } | Self::Code { chain, .. } => chain,
        }
    }

    /// Stable public error code for JSON, CLI, LSP, and MCP surfaces.
    #[must_use]
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::Parse { .. } => "FALLOW_CONFIG_LOAD_FAILED",
            Self::Code { error, .. } => error.kind.error_code(),
        }
    }

    /// Whether this error originated from a code config (untrusted or failed evaluation).
    #[must_use]
    pub const fn is_code_error(&self) -> bool {
        matches!(self, Self::Code { .. })
    }

    /// The top error for a command line that runs in `root`. `given` is the
    /// `--config` path as the user wrote it. Without `given`, an explicit
    /// file shows its loaded path. The migration commands in the text name
    /// the project and the config of the run.
    #[must_use]
    pub fn command_line_message(&self, root: &Path, given: Option<&Path>) -> String {
        match self {
            Self::Code { error, .. } => {
                let mut out = error.message.clone();
                if let Some(loc) = &error.location {
                    use std::fmt::Write as _;
                    let _ = write!(out, " ({}:{}:{})", loc.path.display(), loc.line, loc.col);
                }
                if let Some(hint) = &error.hint {
                    out.push_str("\n  help: ");
                    out.push_str(hint);
                }
                out
            }
            Self::Parse { path, message, .. } => {
                let explicit = path.as_deref().map(|path| given.unwrap_or(path));
                let message = if message.contains(MIGRATE_V4_HINT) {
                    let command = migrate_command(root, explicit);
                    let hint = format!("Run `{command}` to preview, then `{command} --write`.");
                    message.replace(MIGRATE_V4_HINT, &hint)
                } else {
                    message.clone()
                };
                match explicit {
                    Some(shown) => {
                        format!("failed to load config '{}': {message}", shown.display())
                    }
                    None => message,
                }
            }
        }
    }
}

/// The migration command for the project in `root`. The migration reads
/// `--config` relative to `--root`, but `config` is relative to the current
/// directory.
fn migrate_command(root: &Path, config: Option<&Path>) -> String {
    let real = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let below = |path: &Path, dir: &Path| {
        path.strip_prefix(dir)
            .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
    };
    let root = real(root);
    let cwd = std::env::current_dir().map_or_else(|_| root.clone(), |dir| real(&dir));
    let mut command = "fallow migrate v4".to_owned();
    if root != cwd {
        command.push_str(" --root ");
        command.push_str(&path_arg(&below(&root, &cwd)));
    }
    if let Some(config) = config {
        let config = if root == cwd {
            config.to_path_buf()
        } else {
            below(&real(config), &root)
        };
        command.push_str(" --config ");
        command.push_str(&path_arg(&config));
    }
    command
}

/// `path` as the value of an option in a shell command.
fn path_arg(path: &Path) -> String {
    shell_path_arg(&path.display().to_string()).unwrap_or_else(|| "<path>".to_owned())
}

impl From<ConfigLoadError> for EngineError {
    fn from(err: ConfigLoadError) -> Self {
        Self::new(format!("invalid config: {}", err.chain()))
    }
}

/// The config file that discovery finds from `root` up to the repository
/// root, without a load. A caller that only checks whether a project has a
/// config file, or that writes to the config file, calls this function.
#[must_use]
pub fn find_config_file(root: &Path) -> Option<PathBuf> {
    register_tracked_link_probe();
    FallowConfig::find_config_path(root)
}

/// Find the config file from `root` up to the repository root without loading
/// it, returning an error when a discovered config entry is a refused symlink.
///
/// # Errors
///
/// Returns an error if a discovered config entry is a refused symlink.
pub fn try_find_config_file(root: &Path) -> Result<Option<PathBuf>, String> {
    register_tracked_link_probe();
    FallowConfig::try_find_config_path(root)
}

/// Give config discovery the git probe for a config file link out of the
/// project: discovery allows such a link when git does not track it. A
/// host calls it at startup, so that each config discovery, also one
/// outside the project load, gets the same answer.
pub fn register_tracked_link_probe() {
    fallow_config::set_tracked_link_probe(git_tracks_entry);
}

/// Whether git tracks the entry at `path`. See
/// [`fallow_config::TrackedLinkProbe`].
fn git_tracks_entry(path: &Path) -> Option<bool> {
    let output = crate::git_env::git_command(path.parent()?)
        .args(["--literal-pathspecs", "ls-files", "-z", "--"])
        .arg(path.file_name()?)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(!output.stdout.is_empty())
}

/// Load the config file of a project: the file at `config_path`, else the
/// first config file that discovery finds from `root` up to the repository
/// root. A project without a config file gets the default config.
///
/// # Errors
///
/// Returns [`ConfigLoadError::Parse`] when the file cannot be read or parsed,
/// or when `options` refuses an entry of its `extends` chain.
pub fn load_config_file(
    root: &Path,
    config_path: Option<&Path>,
    options: ConfigFileOptions,
) -> Result<ConfigFile, ConfigLoadError> {
    load_snapshot_config(root, config_path, options, None)
}

pub fn load_snapshot_config(
    root: &Path,
    config_path: Option<&Path>,
    options: ConfigFileOptions,
    head_root: Option<&Path>,
) -> Result<ConfigFile, ConfigLoadError> {
    let install_root = head_root.unwrap_or(root);
    let install_dir = if options.no_cache {
        WorkerInstallDir::Ephemeral
    } else {
        let cache_dir = options.cache_dir.as_deref().map_or_else(
            || install_root.join(".fallow"),
            |dir| {
                if dir.is_absolute() {
                    dir.to_path_buf()
                } else {
                    install_root.join(dir)
                }
            },
        );
        WorkerInstallDir::Cache(cache_dir)
    };
    let code_access = match options.code_config {
        CodeConfigTrust::Unset => CodeConfigAccess::Unset,
        CodeConfigTrust::Deny => CodeConfigAccess::Denied,
        CodeConfigTrust::Allow => CodeConfigAccess::Evaluate(Arc::new(WorkerEvaluator::new(
            install_dir,
            options.fallback_roots,
        ))),
    };
    let mut load_options = ConfigLoadOptions::new(options.allow_remote_extends)
        .with_extends_timeout(options.extends_timeout)
        .with_code_config(code_access);
    if let Some(head) = head_root {
        load_options = load_options.with_head_root(head);
    }
    load_config_file_with_options(root, config_path, load_options)
}

/// Each config load of the engine ends here. The load reads manifests and
/// checks paths against the scope base of the project. A long-lived process
/// can load a config before any analysis starts, so the load opens its own
/// read scopes. Without them it uses the scope base of the run before. A CLI
/// snapshot keeps its scopes.
pub(super) fn load_config_file_with_options(
    root: &Path,
    config_path: Option<&Path>,
    mut load_options: ConfigLoadOptions,
) -> Result<ConfigFile, ConfigLoadError> {
    let _read_scopes = crate::core_backend::begin_analysis_read_scopes();
    #[cfg(any(test, feature = "testing"))]
    load_count::record(root);
    register_tracked_link_probe();
    if load_options.allow_remote_extends && load_options.remote_fetcher.is_none() {
        load_options = load_options.with_remote_fetcher(Arc::new(HttpRemoteExtendsFetcher));
    }
    let file = load_config_file_unchecked(root, config_path, load_options)?;
    file.config.record_outside_values(root);
    if let Err(errors) = file.config.check_file_path_keys_inside(root) {
        let message = format!("invalid config:\n  - {}", errors.join("\n  - "));
        return Err(ConfigLoadError::Parse {
            path: file.path,
            chain: message.clone(),
            message,
        });
    }
    Ok(file)
}

fn load_config_file_unchecked(
    root: &Path,
    config_path: Option<&Path>,
    load_options: ConfigLoadOptions,
) -> Result<ConfigFile, ConfigLoadError> {
    if let Some(path) = config_path {
        let before = ConfigChainSnapshot::read(Some(path));
        return FallowConfig::load_for_root(path, root, load_options)
            .map(|config| {
                let mut chain = ConfigChainSnapshot::around_load(
                    &before,
                    ConfigChainSnapshot::read(Some(path)),
                );
                if let Some(code) = &config.code {
                    chain = chain.with_code_state(root, code);
                }
                ConfigFile {
                    config,
                    path: Some(path.to_path_buf()),
                    chain,
                }
            })
            .map_err(|err| {
                if let Some(code_err) = fallow_config::code_error_from_report(&err) {
                    ConfigLoadError::Code {
                        path: path.to_path_buf(),
                        error: Box::new(code_err.clone()),
                        chain: format!("{err:#}"),
                    }
                } else {
                    explicit_load_error(path, &err)
                }
            });
    }
    let discovered_before =
        FallowConfig::try_find_config_path_with_trust(root, load_options.code_config.trust())
            .ok()
            .flatten();
    let before = ConfigChainSnapshot::read(discovered_before.as_deref());
    match FallowConfig::find_and_load_report(root, load_options) {
        Ok(Some((config, path))) => {
            let mut chain =
                ConfigChainSnapshot::around_load(&before, ConfigChainSnapshot::read(Some(&path)));
            if let Some(code) = &config.code {
                chain = chain.with_code_state(root, code);
            }
            Ok(ConfigFile {
                config,
                chain,
                path: Some(path),
            })
        }
        Ok(None) => Ok(ConfigFile {
            config: FallowConfig::default(),
            path: None,
            chain: ConfigChainSnapshot::around_load(&before, ConfigChainSnapshot::default()),
        }),
        Err((discovered, report)) => {
            if let Some(code_err) = fallow_config::code_error_from_report(&report) {
                let path = discovered.unwrap_or_else(|| code_err.path.clone());
                return Err(ConfigLoadError::Code {
                    path,
                    error: Box::new(code_err.clone()),
                    chain: format!("{report:#}"),
                });
            }
            let msg = report.to_string();
            let message = match discovered {
                Some(path) if !msg.contains(&path.display().to_string()) => {
                    format!("Failed to parse {}: {msg}", path.display())
                }
                _ => msg,
            };
            Err(ConfigLoadError::Parse {
                path: None,
                chain: message.clone(),
                message,
            })
        }
    }
}

/// The error of an explicit config path. The alternate format of a config
/// error report adds each cause to the top error.
fn explicit_load_error(path: &Path, err: &impl std::fmt::Display) -> ConfigLoadError {
    ConfigLoadError::Parse {
        path: Some(path.to_path_buf()),
        message: err.to_string(),
        chain: format!("{err:#}"),
    }
}

/// A count of the calls of [`load_config_file`] for each project root, for
/// tests that check how often one call reads the config file.
#[cfg(any(test, feature = "testing"))]
pub mod load_count {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    use rustc_hash::FxHashMap;

    static LOADS: Mutex<Option<FxHashMap<PathBuf, usize>>> = Mutex::new(None);

    pub(super) fn record(root: &Path) {
        let mut loads = LOADS.lock().unwrap_or_else(PoisonError::into_inner);
        *loads
            .get_or_insert_with(FxHashMap::default)
            .entry(root.to_path_buf())
            .or_default() += 1;
    }

    /// The number of config loads for `root` since the process started. Each
    /// test uses its own temporary root, so tests that run in parallel do not
    /// change the count of another test.
    #[must_use]
    pub fn config_loads(root: &Path) -> usize {
        LOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|loads| loads.get(root).copied())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_load_counts_for_its_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join(".git")).expect("git marker");
        assert_eq!(load_count::config_loads(dir.path()), 0);
        for _ in 0..2 {
            load_config_file(dir.path(), None, ConfigFileOptions::default()).expect("loads");
        }
        assert_eq!(load_count::config_loads(dir.path()), 2);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn an_untracked_config_link_out_of_the_checkout_loads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outer = dunce::canonicalize(dir.path()).expect("canonical");
        let root = outer.join("project");
        std::fs::create_dir(&root).expect("project");
        let git = |args: &[&str]| {
            let status = crate::git_fixture::fixture_git_command(&root)
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(outer.join("dotfiles.json"), r#"{ "entry": ["src/a.ts"] }"#)
            .expect("config");
        std::os::unix::fs::symlink(outer.join("dotfiles.json"), root.join(".fallowrc.json"))
            .expect("link");

        let file = load_config_file(&root, None, ConfigFileOptions::default()).expect("loads");
        assert_eq!(file.config.entry, vec!["src/a.ts".to_owned()]);
        assert!(find_config_file(&root).is_some());

        git(&["add", ".fallowrc.json"]);
        assert!(load_config_file(&root, None, ConfigFileOptions::default()).is_err());
        assert!(find_config_file(&root).is_none());
    }

    /// No server listens on port 1, so the fetch fails at once and offline.
    const UNREACHABLE_REMOTE_EXTENDS: &str = r#"{ "extends": "https://127.0.0.1:1/fallow.json" }"#;

    fn project(config: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        std::fs::create_dir(root.join(".git")).expect("git marker");
        std::fs::write(root.join(".fallowrc.json"), config).expect("config");
        (dir, root)
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn config_path_keys_through_a_link_out_of_the_root_are_refused() {
        let outside = tempfile::tempdir().expect("tempdir");
        for config in [
            r#"{ "codeowners": "linked/CODEOWNERS" }"#,
            r#"{ "health": { "coverage": "linked/coverage-final.json" } }"#,
            r#"{ "baselines": { "duplication": "linked/duplication.json" } }"#,
        ] {
            let (_dir, root) = project(config);
            std::os::unix::fs::symlink(outside.path(), root.join("linked")).expect("link");
            let err =
                load_config_file(&root, None, ConfigFileOptions::default()).expect_err(config);
            assert!(err.chain().contains("outside"), "{config}: {}", err.chain());
        }
        let (_dir, root) = project(r#"{ "codeowners": "missing/CODEOWNERS" }"#);
        load_config_file(&root, None, ConfigFileOptions::default()).expect("a missing file loads");
    }

    #[test]
    fn explicit_error_keeps_the_path_and_the_cause_chain() {
        let (_dir, root) = project(r#"{ "production": "yes" }"#);
        let path = root.join(".fallowrc.json");
        let cause = FallowConfig::load(&path).expect_err("wrong type");
        let err = load_config_file(&root, Some(&path), ConfigFileOptions::default())
            .expect_err("wrong type");
        assert_eq!(
            err,
            ConfigLoadError::Parse {
                path: Some(path),
                message: cause.to_string(),
                chain: format!("{cause:#}"),
            }
        );
    }

    /// An error with one cause. Its alternate format adds the cause, as the
    /// default handler of a `miette::Report` does.
    struct WrappedError;

    impl std::fmt::Display for WrappedError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Failed to read config file")?;
            if f.alternate() {
                f.write_str(": no such file")?;
            }
            Ok(())
        }
    }

    #[test]
    fn explicit_error_chain_adds_each_cause() {
        let err = explicit_load_error(Path::new("fallow.json"), &WrappedError);
        assert_eq!(
            err,
            ConfigLoadError::Parse {
                path: Some(PathBuf::from("fallow.json")),
                message: "Failed to read config file".to_owned(),
                chain: "Failed to read config file: no such file".to_owned(),
            }
        );
    }

    #[test]
    fn file_options_take_the_extends_timeout_of_the_snapshot() {
        let env = EnvSnapshot::from_pairs(&[("FALLOW_EXTENDS_TIMEOUT_SECS", "9")], None);
        assert_eq!(
            ConfigFileOptions::new(true, CodeConfigTrust::Unset, &env).extends_timeout,
            Duration::from_secs(9)
        );
        assert_eq!(
            ConfigFileOptions::default().extends_timeout,
            Duration::from_secs(5)
        );
    }

    #[cfg(not(feature = "remote-extends"))]
    #[test]
    fn remote_extends_with_opt_in_requires_the_transport_feature() {
        let (_dir, root) = project(UNREACHABLE_REMOTE_EXTENDS);
        let options = ConfigFileOptions::new(true, CodeConfigTrust::Unset, &EnvSnapshot::none());
        for config_path in [None, Some(root.join(".fallowrc.json"))] {
            let ConfigLoadError::Parse { path, chain, .. } =
                load_config_file(&root, config_path.as_deref(), options.clone())
                    .expect_err("no transport")
            else {
                panic!("expected parse error");
            };
            assert_eq!(path, config_path);
            assert!(
                chain.contains("requires the `remote-extends` feature"),
                "{chain}"
            );
        }
    }

    #[cfg(feature = "remote-extends")]
    #[test]
    fn remote_extends_is_fetched_with_the_opt_in() {
        let (_dir, root) = project(UNREACHABLE_REMOTE_EXTENDS);
        let options = ConfigFileOptions::new(true, CodeConfigTrust::Unset, &EnvSnapshot::none());
        for config_path in [None, Some(root.join(".fallowrc.json"))] {
            let err = load_config_file(&root, config_path.as_deref(), options.clone())
                .expect_err("fetch fails");
            assert!(
                err.chain().contains("Failed to fetch remote config"),
                "{err:?}"
            );
        }
    }

    #[test]
    fn discovered_error_has_no_path_and_one_text() {
        let (_dir, root) = project(r#"{ "rules": "#);
        let cause = FallowConfig::find_and_load(&root).expect_err("syntax error");
        let err =
            load_config_file(&root, None, ConfigFileOptions::default()).expect_err("syntax error");
        assert_eq!(
            err,
            ConfigLoadError::Parse {
                path: None,
                message: cause.clone(),
                chain: cause,
            }
        );
    }

    #[test]
    fn the_chain_snapshot_sees_an_edit_of_each_local_file() {
        let (_dir, root) = project(r#"{ "extends": "./base.json" }"#);
        let base = root.join("base.json");
        std::fs::write(&base, r#"{ "entry": ["a.ts"] }"#).expect("base");
        let config = root.join(".fallowrc.json");
        for config_path in [None, Some(config.as_path())] {
            let file =
                load_config_file(&root, config_path, ConfigFileOptions::default()).expect("loads");
            assert!(!file.chain.changed());
            std::fs::write(&base, r#"{ "entry": ["b.ts"] }"#).expect("same-size edit");
            assert!(file.chain.changed());
            std::fs::write(&base, r#"{ "entry": ["a.ts"] }"#).expect("restore");
        }
    }

    #[test]
    fn a_chain_that_differs_around_the_parse_counts_as_changed() {
        let (_dir, root) = project("{}");
        let config = root.join(".fallowrc.json");
        let before = ConfigChainSnapshot::read(Some(&config));
        std::fs::write(&config, r#"{ "entry": [] }"#).expect("edit during the parse");
        let after = ConfigChainSnapshot::read(Some(&config));
        assert!(ConfigChainSnapshot::around_load(&before, after.clone()).changed());
        assert!(!ConfigChainSnapshot::around_load(&after.clone(), after).changed());
        assert!(
            ConfigChainSnapshot::around_load(&before, ConfigChainSnapshot::default()).changed(),
            "a discovered file that is gone at the parse counts as changed"
        );
    }

    #[test]
    fn remote_extends_is_refused_by_default() {
        let (_dir, root) = project(r#"{ "extends": "https://example.com/fallow.json" }"#);
        let err = load_config_file(&root, None, ConfigFileOptions::default()).expect_err("refused");
        assert!(err.chain().contains("Remote config extends"), "{err:?}");
    }

    #[test]
    fn a_project_without_a_file_gets_the_default_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join(".git")).expect("git marker");
        let file = load_config_file(dir.path(), None, ConfigFileOptions::default())
            .expect("defaults load");
        assert_eq!(file.path, None);
        assert_eq!(
            file.config.production,
            fallow_config::ProductionConfig::default()
        );
    }

    /// Run `load_config_file` for `root` on a thread: `Some(true)` when the
    /// load fails within a few seconds, `None` when it does not return.
    #[cfg(unix)]
    fn load_fails_in_time(root: &Path) -> Option<bool> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let _ = sender.send(load_config_file(&root, None, ConfigFileOptions::default()));
        });
        receiver
            .recv_timeout(std::time::Duration::from_secs(20))
            .ok()
            .map(|result| result.is_err())
    }

    /// A project with a `.git` entry whose config extends `entry`.
    #[cfg(unix)]
    fn project_extending(entry: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        std::fs::create_dir(root.join(".git")).expect("git marker");
        std::fs::write(
            root.join(".fallowrc.json"),
            format!(r#"{{ "extends": "{entry}" }}"#),
        )
        .expect("config");
        (dir, root)
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_pipe_in_the_extends_chain_is_refused_without_a_wait() {
        let (_dir, root) = project_extending("./pipe.json");
        let status = std::process::Command::new("mkfifo")
            .arg(root.join("pipe.json"))
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the test pipe");

        assert_eq!(load_fails_in_time(&root), Some(true));
        let files = FallowConfig::local_source_files(&root.join(".fallowrc.json"));
        assert!(
            !files.iter().any(|file| file.ends_with("pipe.json")),
            "{files:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_device_in_the_extends_chain_is_refused() {
        for device in ["null", "zero"] {
            let probe = tempfile::tempdir().expect("tempdir");
            let depth = dunce::canonicalize(probe.path())
                .expect("canonical")
                .components()
                .count();
            // The project is another temp dir with the same parent, so it has
            // `depth` components with the file system root. Its `depth - 1`
            // parents lead to the file system root, and one more `..`
            // stays there.
            let up = "../".repeat(depth);
            let (_dir, root) = project_extending(&format!("{up}dev/{device}"));

            let files = FallowConfig::local_source_files(&root.join(".fallowrc.json"));
            assert!(
                !files.iter().any(|file| file.starts_with("/dev")),
                "{device}: {files:?}"
            );
            assert_eq!(load_fails_in_time(&root), Some(true), "{device}");
        }
    }
}
