//! Inputs and resolution shared by programmatic analysis and mutation runs.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub mod audit_base;
pub mod context;
pub mod mutation;
pub mod run;
pub mod similar_code;

/// Structured error surface for the programmatic API.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ProgrammaticError {
    /// Human-readable description; also the `Display` output.
    pub message: String,
    /// Process exit code the CLI maps this failure to.
    pub exit_code: u8,
    /// Stable machine-readable code such as `FALLOW_INVALID_COVERAGE_PATH`.
    pub code: Option<String>,
    /// Optional remediation hint for the caller.
    pub help: Option<String>,
    /// Dotted path of the offending input, such as `health.coverage`.
    pub context: Option<String>,
}

impl ProgrammaticError {
    /// Create an error from the required message and exit code, with all
    /// optional fields left empty.
    #[must_use]
    pub fn new(message: impl Into<String>, exit_code: u8) -> Self {
        Self {
            message: message.into(),
            exit_code,
            code: None,
            help: None,
            context: None,
        }
    }

    /// Attach a remediation hint shown to the caller alongside the message.
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Attach a stable machine-readable code such as
    /// `FALLOW_INVALID_COVERAGE_PATH`.
    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// Attach the dotted path of the offending input, such as
    /// `health.coverage`.
    #[must_use]
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }
}

impl std::fmt::Display for ProgrammaticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ProgrammaticError {}

/// Shared options for all one-shot analyses.
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnalysisOptions {
    /// Project root to analyze. `None` resolves to the current working
    /// directory.
    pub root: Option<PathBuf>,
    /// Explicit config file path. `None` uses config discovery from the root.
    pub config_path: Option<PathBuf>,
    /// Permit `https://` config inheritance for this analysis call.
    pub allow_remote_extends: bool,
    /// Bypass the on-disk analysis cache for this call.
    pub no_cache: bool,
    /// Worker thread count. `None` picks the default; `Some(0)` is rejected.
    pub threads: Option<usize>,
    /// Explicit unified diff file that scopes changed-code analysis.
    ///
    /// Relative file paths resolve against the analysis root. Patch headers
    /// are placed relative to that root or its Git repository toplevel.
    /// A readable patch with foreign or ambiguous paths leaves the analysis
    /// at full scope and records a `not-applied` diff-filter request outcome.
    /// Empty and deletion-only patches apply an empty scope.
    ///
    /// A file that cannot be read fails the call with
    /// `FALLOW_INVALID_DIFF_FILE`: the caller named it and can fix it.
    /// An explicit file never falls back to `ambient_diff_file`.
    pub diff_file: Option<PathBuf>,
    /// Unified diff file inherited from the environment (`FALLOW_DIFF_FILE`)
    /// rather than named by the caller. Read only when `diff_file` is unset.
    ///
    /// A file that cannot be read or placed does not fail the call. The
    /// analysis runs at full scope and `request_outcomes["diff-filter"]` states
    /// the reason, exactly as the CLI does for the same variable: a caller
    /// cannot fix a CI environment it inherited (issue #2799).
    pub ambient_diff_file: Option<PathBuf>,
    /// Legacy convenience override. `true` forces production mode; `false`
    /// defers to config unless `production_override` is set.
    pub production: bool,
    /// Explicit production override from an embedder option. `None` means
    /// use the project config for the current analysis.
    pub production_override: Option<bool>,
    /// Git base reference that scopes analysis to files changed since it.
    ///
    /// A ref that does not resolve fails the call with
    /// `FALLOW_CHANGED_FILES_FAILED`: the caller named it and can fix it.
    pub changed_since: Option<String>,
    /// Git base reference inherited from the environment
    /// (`FALLOW_CHANGED_SINCE`) rather than named by the caller. Read only when
    /// `changed_since` is unset.
    ///
    /// A ref that does not resolve does not fail the call. The analysis runs at
    /// full scope and `request_outcomes["changed-since"]` states the reason,
    /// exactly as the CLI does for `--changed-since`.
    pub ambient_changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call,
    /// as `--no-package-baselines` does on the CLI. Every workspace package is
    /// then analyzed in full scope.
    pub no_package_baselines: bool,
    /// Ignore the `baselines` config section for this call, as
    /// `--no-baseline` does on the CLI. The analyses then report every
    /// finding that a configured baseline file would hide. A baseline that
    /// the caller passes to `run_dead_code_with_baseline` still applies.
    pub no_baseline: bool,
    /// Restrict analysis to the named workspace packages.
    pub workspace: Option<Vec<String>>,
    /// Restrict analysis to workspaces changed since the given git reference.
    pub changed_workspaces: Option<String>,
    /// Include rule and metric explanations (`_meta`) in machine output.
    pub explain: bool,
    /// Optional project-wide TypeScript semantic analysis. Disabled by default
    /// and never changes compiler or typed-lint ownership.
    pub type_aware: TypeAwareOptions,
    /// Caller-owned cooperative cancellation for this analysis.
    ///
    /// Setting the flag asks the analysis to stop at its next stage boundary
    /// and return a `FALLOW_CANCELLED` error. `None`, the default, is an
    /// analysis that always runs to completion.
    ///
    /// The field is on the shared options struct, but the entry points do not
    /// all honor it, so read the one being called before relying on it:
    ///
    /// - Cancelled at the entry, on both sides of the per-file parse loop, and
    ///   at each pipeline stage boundary: `run_dead_code`,
    ///   `run_circular_dependencies`, `run_boundary_violations`,
    ///   `run_architecture`,
    ///   `run_combined`, `run_duplication`, `run_feature_flags`, and the
    ///   four trace routes.
    /// - Cancelled only at the boundaries around config load and file
    ///   discovery, because they are the whole run: `run_project_info` and
    ///   `run_list_boundaries`.
    /// - Cancelled only at the entry, then run to completion:
    ///   `run_health`, which hands off to a runner that builds its own
    ///   session below these options.
    /// - Not cancellable at all: `run_decision_surface` and
    ///   `run_similar_code`.
    ///
    /// The stop is cooperative everywhere it exists, so it has no upper bound:
    /// it is only as prompt as the longest stage holding no check, and
    /// duplication detection and the dead-code detectors are each seconds of
    /// uninterruptible work on a large repository. A caller that needs a
    /// bounded stop has to run Fallow as a child process and kill it.
    #[serde(skip)]
    pub cancellation: Option<Arc<AtomicBool>>,
    /// The surface and the environment snapshot of the call. `None` means
    /// the Rust API with a snapshot of the process environment at the start
    /// of the call. The Node bindings set the Node surface. The surface
    /// decides which environment variables the call reads, see
    /// `docs/environment-variables.md`.
    #[serde(skip)]
    pub host: Option<run::HostInputs>,
}

/// Typed options for Fallow's optional TypeScript semantic companion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TypeAwareOptions {
    /// `Some(true)` turns on TypeScript semantic refinement for this call, as
    /// `--type-aware` does. `Some(false)` keeps the call syntactic, as
    /// `--no-type-aware` does, also when `FALLOW_TYPE_AWARE` or the config
    /// turns it on. `None` follows `FALLOW_TYPE_AWARE` and the config. The
    /// typed runners cannot run type-aware analysis from those layers, so they
    /// return `TYPE_AWARE_CONFIG_UNSUPPORTED` when a layer turns it on.
    pub enabled: Option<bool>,
    /// Explicit TypeScript project paths handed to the semantic sidecar.
    /// Empty defers to project discovery.
    pub projects: Vec<PathBuf>,
    /// How strictly semantic completion is required before results are kept.
    pub require: fallow_config::TypeAwareRequire,
}

impl TypeAwareOptions {
    /// The caller requested type-aware analysis for this call.
    #[must_use]
    pub const fn requested(&self) -> bool {
        matches!(self.enabled, Some(true))
    }
}
