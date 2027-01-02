//! Typed analysis engine boundary for fallow consumers.
//!
//! `fallow-core` remains the internal orchestration backend. This crate owns
//! the typed boundary that editor, API, and embedding surfaces can depend on
//! without calling deprecated core entry points directly. Public modules should
//! expose owned engine runners, typed result structs, or narrowly scoped aliases
//! instead of broad core re-exports.
//!
//! User documentation for the analysis engine is on [fallow.tools](https://fallow.tools/docs/analysis/):
//!
//! - [Analysis overview](https://fallow.tools/docs/analysis/)
//! - [Duplication analysis](https://fallow.tools/docs/analysis/duplication/)
//! - [Similar code](https://fallow.tools/docs/analysis/similar-code/)

#![warn(missing_docs)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

#[macro_use(errln)]
extern crate fallow_io;

pub mod ci_env;
pub mod companion_install;
pub mod release_signature;
pub mod saved_file;
pub mod type_aware_setup;

/// Protocol constants shared with the semantic client.
pub mod type_aware_manifest;

#[cfg(feature = "analysis")]
use std::fmt;
#[cfg(all(test, feature = "analysis"))]
use std::path::Path;

/// Advisory test selection for a diff (`fallow project info --affected-tests`).
#[cfg(feature = "analysis")]
pub mod affected_tests;
#[cfg(feature = "analysis")]
mod api_entry_points;
#[cfg(feature = "analysis")]
pub mod audit;
/// In-memory delta base snapshot helpers for `fallow audit`.
#[cfg(feature = "analysis")]
pub mod audit_delta;
/// The private directory of this user that holds the audit base snapshots.
#[cfg(feature = "analysis")]
pub mod audit_snapshot_dir;
/// Finding-count and finding-identity baselines for suppressing known issues
/// across runs.
#[cfg(feature = "analysis")]
pub mod baseline;
#[cfg(feature = "analysis")]
pub mod baseline_growth;
#[cfg(feature = "analysis")]
pub mod baseline_location;
/// Read-only inspection of the persisted extraction cache, for `fallow doctor`.
#[cfg(feature = "analysis")]
pub mod cache_status;
#[cfg(feature = "analysis")]
pub mod change_coupling;
#[cfg(feature = "analysis")]
pub mod change_scope;
#[cfg(feature = "analysis")]
pub mod changed_files;
#[cfg(feature = "analysis")]
pub mod churn;
#[cfg(feature = "analysis")]
mod churn_shallow;
#[cfg(feature = "analysis")]
pub mod clock;
#[cfg(feature = "analysis")]
pub mod code_routes;
#[cfg(feature = "analysis")]
pub mod codeowners;
#[cfg(feature = "analysis")]
mod core_backend;
#[cfg(feature = "analysis")]
pub mod diff_risk;
/// The files that a workflow path filter misses (`fallow project info --workflow-paths`).
#[cfg(feature = "analysis")]
pub mod workflow_paths;
#[doc(hidden)]
#[cfg(feature = "analysis")]
pub use core_backend::{ListingScope, ProgressReporter, open_listing_scope, set_progress_factory};
#[cfg(feature = "analysis")]
mod clone_metadata;
#[cfg(feature = "analysis")]
pub mod critical_entries;
#[cfg(feature = "analysis")]
pub mod cross_reference;
#[cfg(feature = "analysis")]
mod custom_rules;
#[cfg(feature = "analysis")]
pub mod dead_code;
#[cfg(feature = "analysis")]
mod dead_code_export_hints;
#[cfg(feature = "analysis")]
pub mod diff_scope;
#[cfg(feature = "analysis")]
pub mod diff_source;
#[cfg(feature = "analysis")]
pub mod discover;
#[cfg(feature = "analysis")]
pub mod duplication;
#[cfg(feature = "analysis")]
mod effective_severity;
#[cfg(feature = "analysis")]
pub mod entry_weight;
#[cfg(feature = "analysis")]
pub mod error_severity;
#[cfg(feature = "analysis")]
mod feature_flags;
#[cfg(feature = "analysis")]
pub mod fix_plan;
#[cfg(feature = "analysis")]
pub mod flag_age;
#[cfg(feature = "analysis")]
mod flag_registry;
#[cfg(feature = "analysis")]
pub mod flag_report;
#[cfg(feature = "analysis")]
pub mod flag_retirement;
#[cfg(feature = "analysis")]
pub mod flag_vendor;
#[cfg(feature = "analysis")]
pub mod flags;
#[cfg(feature = "analysis")]
mod graph_queries;
#[cfg(feature = "analysis")]
pub mod ignore_list_notes;
#[cfg(feature = "analysis")]
pub mod import_bindings;
#[cfg(feature = "analysis")]
mod installed_package;
/// The installed files that a cached base result depends on.
#[cfg(feature = "analysis")]
pub mod installed_reads;
#[cfg(feature = "analysis")]
pub(crate) mod graph {
    pub use fallow_graph::graph::*;
}
#[cfg(feature = "analysis")]
mod base_worktree_context;
#[cfg(feature = "analysis")]
mod base_worktree_links;
#[cfg(feature = "analysis")]
mod base_worktree_orphans;
#[cfg(feature = "analysis")]
mod base_worktree_registration;
#[path = "git_env.rs"]
mod git_process;
mod git_snapshot;
#[cfg(feature = "analysis")]
mod resolved_audit_base;
/// Git commands with repository hooks disabled, also available without analysis.
pub mod git_env {
    pub use super::git_process::git_command;
}

/// Git commands for the test fixtures of this crate and of the crates that
/// use it.
#[cfg(any(test, feature = "testing"))]
#[cfg(feature = "analysis")]
pub mod git_fixture;
#[cfg(feature = "analysis")]
mod git_identity;
#[cfg(feature = "analysis")]
pub mod guard;
#[cfg(feature = "analysis")]
pub mod health;
#[cfg(feature = "coverage")]
pub mod instrumented_inventory;
#[cfg(feature = "analysis")]
pub mod list_inventory;
#[cfg(feature = "analysis")]
pub mod module_graph;
/// The static half of mutation testing: mutant selection, test mapping,
/// pruning and ranking.
#[cfg(feature = "mutation")]
#[cfg(feature = "analysis")]
pub mod mutation;
#[cfg(feature = "analysis")]
pub mod package_baselines;
#[cfg(feature = "analysis")]
pub mod plugins;
#[cfg(feature = "analysis")]
pub mod post_edit;
#[cfg(feature = "analysis")]
pub mod programmatic;
#[cfg(feature = "analysis")]
pub mod project_analysis;
#[cfg(feature = "analysis")]
pub mod project_config;
/// Bounded reads of the project files that a change names.
pub mod project_text;
#[cfg(feature = "analysis")]
mod public_api;
#[cfg(feature = "analysis")]
pub mod repo_refs;
#[cfg(feature = "analysis")]
mod repo_refs_fast;
#[cfg(feature = "analysis")]
pub mod requested_rule_off;
#[cfg(feature = "analysis")]
pub mod resolved_run;
#[cfg(feature = "analysis")]
mod result_scope;
#[cfg(feature = "analysis")]
mod results;
#[cfg(feature = "analysis")]
mod run_beside;
#[cfg(feature = "analysis")]
mod runner_entry;
#[cfg(feature = "analysis")]
pub mod search_visibility;
#[cfg(feature = "analysis")]
mod security;
#[cfg(feature = "analysis")]
pub mod session;
#[cfg(feature = "analysis")]
mod session_graph;
#[cfg(feature = "analysis")]
mod session_reuse;
#[cfg(feature = "analysis")]
pub mod shell_quote;
#[cfg(feature = "analysis")]
pub mod similar_code;
#[cfg(feature = "analysis")]
pub mod sink_substitution;
pub mod source;
#[cfg(feature = "analysis")]
pub mod source_edits;
#[cfg(feature = "coverage")]
#[path = "health/coverage_v8/source_map_cache.rs"]
pub mod source_map_cache;
/// Stub executables for the tests of this crate and of the crates that use
/// it.
#[cfg(all(unix, any(test, feature = "testing")))]
#[cfg(feature = "analysis")]
pub mod stub_executable;
#[cfg(feature = "analysis")]
mod suppress;
#[cfg(feature = "analysis")]
pub mod test_paths;
/// Static test-to-production reach computation for test intelligence uploads.
#[cfg(feature = "analysis")]
pub mod test_reach;
#[cfg(feature = "analysis")]
mod test_side_dependencies;
#[cfg(feature = "analysis")]
pub mod test_side_imports;
#[cfg(feature = "analysis")]
pub mod thread_pool;
#[cfg(feature = "analysis")]
pub mod trace;
#[cfg(feature = "analysis")]
pub mod trace_chain;
#[cfg(feature = "analysis")]
pub mod trace_error;
#[cfg(feature = "analysis")]
pub mod unprovable;
#[cfg(any(feature = "analysis", feature = "coverage"))]
mod url_path;
/// Input validation shared by CLI-facing entry points: git refs, root paths,
/// and control-character rejection.
#[cfg(feature = "analysis")]
pub mod validate;
#[cfg(feature = "analysis")]
pub mod vital_signs;
#[cfg(feature = "analysis")]
pub mod viz;
#[cfg(feature = "analysis")]
pub mod warm_parse;
#[cfg(feature = "analysis")]
pub mod workspace_scope;
#[cfg(feature = "analysis")]
pub mod write_guard;

/// Result alias for typed engine operations.
#[cfg(feature = "analysis")]
pub type EngineResult<T> = Result<T, EngineError>;

/// Error type exposed by the typed engine boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(feature = "analysis")]
pub struct EngineError {
    message: String,
    code: Option<&'static str>,
    cancelled: bool,
}

#[cfg(feature = "analysis")]
impl EngineError {
    /// Create an engine error from a user-facing message.
    #[must_use]
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            cancelled: false,
        }
    }

    /// Create an engine error carrying a stable machine-readable error code.
    #[must_use]
    pub(crate) fn with_code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: Some(code),
            cancelled: false,
        }
    }

    /// Create the error an analysis returns when its caller cancelled it.
    ///
    /// `stage` names the pipeline boundary the run stopped at, so a caller can
    /// tell how far the analysis got before it was stopped.
    #[must_use]
    pub fn cancelled(stage: &str) -> Self {
        Self {
            message: format!("analysis was cancelled before {stage}"),
            code: None,
            cancelled: true,
        }
    }

    /// Stable machine-readable error code when this failure has one
    /// (for example `FALLOW_CODE_RULE_FAILED`).
    #[must_use]
    pub const fn code(&self) -> Option<&'static str> {
        self.code
    }

    /// Whether this error reports a caller-requested cancellation rather than
    /// a failed analysis.
    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// User-facing error message from the backend.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

#[cfg(feature = "analysis")]
impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(feature = "analysis")]
impl std::error::Error for EngineError {}

#[cfg(feature = "analysis")]
fn engine_error(err: impl fmt::Display) -> EngineError {
    EngineError::new(err.to_string())
}

#[cfg(all(test, feature = "analysis"))]
mod rule_matrix_tests;

#[cfg(test)]
#[cfg(feature = "analysis")]
mod tests {
    use super::*;
    use crate::{
        project_analysis::ProjectAnalysisArtifactOptions,
        project_config::{
            ProjectConfigOptions, config_for_project, config_for_project_analysis,
            resolve_cache_max_size_bytes,
        },
        session::AnalysisSession,
    };
    use fallow_config::ProductionAnalysis;
    use fallow_types::output_format::OutputFormat;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn engine_resolves_parse_cache_size_policy() {
        let mut config = fallow_config::FallowConfig::default().resolve(
            PathBuf::from("/repo"),
            OutputFormat::Json,
            1,
            false,
            true,
            None,
        );
        assert_eq!(
            resolve_cache_max_size_bytes(&config),
            fallow_extract::cache::DEFAULT_CACHE_MAX_SIZE
        );

        config.cache_max_size_mb = Some(3);
        assert_eq!(resolve_cache_max_size_bytes(&config), 3 * 1024 * 1024);

        config.cache_max_size_mb = Some(u32::MAX);
        assert_eq!(
            resolve_cache_max_size_bytes(&config),
            (u32::MAX as usize).saturating_mul(1024 * 1024)
        );
    }

    #[test]
    fn engine_root_does_not_reexport_broad_surface_modules() {
        let source = fs::read_to_string(
            std::path::PathBuf::from(
                std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
            )
            .join("src/lib.rs"),
        )
        .expect("read engine lib");
        let public_surface = source
            .split("#[cfg(test)]")
            .next()
            .expect("engine lib has public surface before tests");
        let forbidden_exports = [
            "pub use flags::",
            "pub use git_env::",
            "pub use public_api::",
            "pub use results::",
            "pub use security::",
            "pub use suppress::",
            "health_shared_parse_data_from_artifacts",
        ];

        for forbidden in forbidden_exports {
            assert!(
                !public_surface.contains(forbidden),
                "engine root must expose typed modules, not `{forbidden}`"
            );
        }
    }

    #[test]
    fn engine_session_owns_dead_code_pipeline_sequence() {
        // The session splits its dead-code pipeline across these two files.
        let src = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("src");
        let session_source = ["session.rs", "session_graph.rs"]
            .map(|file| fs::read_to_string(src.join(file)).expect("read engine session"))
            .concat();
        assert!(
            !session_source.contains("analyze_with_owned_parse_result_from_discovery"),
            "engine session must not delegate dead-code orchestration to the old core monolith"
        );
        for required_phase in [
            "prepare_dead_code_backend_prelude",
            "discover_dead_code_entry_points",
            "try_load_dead_code_graph_cache",
            "resolve_dead_code_imports",
            "build_dead_code_graph",
            "run_dead_code_detectors",
        ] {
            assert!(
                session_source.contains(required_phase),
                "engine session must explicitly sequence `{required_phase}`"
            );
        }
    }

    #[test]
    fn engine_session_owns_analysis_discovery() {
        let session_source = fs::read_to_string(
            std::path::PathBuf::from(
                std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
            )
            .join("src/session.rs"),
        )
        .expect("read engine session");
        assert!(
            session_source.contains("crate::discover::prepare_analysis_discovery"),
            "engine session must build discovery through the engine discovery boundary"
        );
        assert!(
            session_source.contains("prepare_analysis_discovery_with_workspaces"),
            "engine session must reuse workspace metadata captured during config load"
        );
        assert!(
            session_source.contains("workspace_discovery_ms.is_some()"),
            "AnalysisSession::from_config must only reuse workspace metadata when ProjectConfig preloaded it"
        );
        assert!(
            !session_source.contains("core_backend::prepare_analysis_discovery"),
            "engine session must not delegate discovery orchestration to core_backend"
        );
    }

    #[test]
    fn analysis_session_loads_config_and_discovered_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");

        assert_eq!(session.root(), temp.path());
        assert!(session.config_path().is_none());
        assert!(session.files().iter().any(|file| {
            file.path
                .strip_prefix(temp.path())
                .is_ok_and(|path| path == Path::new("src/index.ts"))
        }));
    }

    #[test]
    fn analysis_session_applies_config_adjustment_before_discovery() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "export const value = 1;\n").expect("source file");
        std::fs::write(src.join("index.test.ts"), "export const testValue = 1;\n")
            .expect("test source file");

        let session = AnalysisSession::load_with_config(temp.path(), None, |config| {
            config.runtime = config
                .runtime
                .with(fallow_config::ResolvedConfigFlags::PRODUCTION);
        })
        .expect("session loads");

        let relative_paths: Vec<_> = session
            .files()
            .iter()
            .filter_map(|file| file.path.strip_prefix(temp.path()).ok())
            .collect();
        assert!(relative_paths.contains(&Path::new("src/index.ts")));
        assert!(!relative_paths.contains(&Path::new("src/index.test.ts")));
    }

    #[test]
    fn analysis_session_config_adjustment_invalidates_preloaded_workspaces() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("package.json"),
            r#"{"name":"root","workspaces":["packages/*"]}"#,
        )
        .expect("root package");
        std::fs::create_dir_all(temp.path().join("packages/a")).expect("workspace dir");
        std::fs::create_dir_all(temp.path().join("packages/ignored")).expect("ignored dir");
        std::fs::write(
            temp.path().join("packages/a/package.json"),
            r#"{"name":"a","main":"src/index.ts"}"#,
        )
        .expect("workspace package");

        let session = AnalysisSession::load_with_config(temp.path(), None, |config| {
            config.ignore_patterns = globset::GlobSetBuilder::new()
                .add(globset::Glob::new("packages/ignored").expect("ignore glob"))
                .build()
                .expect("ignore set")
                .into();
        })
        .expect("session loads");

        assert!(
            session
                .workspaces()
                .iter()
                .all(|workspace| workspace.name != "ignored"),
            "config mutations that affect workspace discovery must not reuse preloaded workspaces"
        );
        assert!(
            !session
                .workspace_diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.path.ends_with("packages/ignored")),
            "config mutations that affect workspace diagnostics must not reuse stale diagnostics"
        );
    }

    #[test]
    fn analysis_session_captures_workspace_diagnostics() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("package.json"),
            r#"{"name":"diagnostic-root","workspaces":["packages/*"]}"#,
        )
        .expect("package json");
        std::fs::create_dir_all(temp.path().join("packages/empty")).expect("workspace dir");
        std::fs::create_dir(temp.path().join("src")).expect("src dir");
        std::fs::write(
            temp.path().join("src/index.ts"),
            "export const value = 1;\n",
        )
        .expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");

        assert!(session.workspace_diagnostics().iter().any(|diagnostic| {
            diagnostic.kind.id() == "glob-matched-no-package-json"
                && diagnostic.path.ends_with("packages/empty")
        }));
    }

    #[test]
    fn analysis_session_from_resolved_config_discovers_workspaces() {
        let temp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            temp.path().join("package.json"),
            r#"{"name":"root","workspaces":["packages/*"]}"#,
        )
        .expect("root package");
        std::fs::create_dir_all(temp.path().join("packages/a/src")).expect("workspace dir");
        std::fs::write(
            temp.path().join("packages/a/package.json"),
            r#"{"name":"pkg-a","main":"src/index.ts"}"#,
        )
        .expect("workspace package");
        std::fs::write(
            temp.path().join("packages/a/src/index.ts"),
            "export const value = 1;\n",
        )
        .expect("workspace source");

        let config = fallow_config::FallowConfig::default().resolve(
            temp.path().to_path_buf(),
            OutputFormat::Json,
            1,
            false,
            true,
            None,
        );
        let session = AnalysisSession::from_resolved_config(config).expect("session");

        assert!(
            session
                .workspaces()
                .iter()
                .any(|workspace| workspace.name == "pkg-a"),
            "resolved-config sessions must expose workspaces found during fallback discovery"
        );
    }

    #[test]
    fn analysis_session_can_be_consumed_into_pipeline_parts() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let parts = session.into_parts();

        assert_eq!(parts.config.root, temp.path());
        assert!(parts.config_path.is_none());
        assert!(parts.files.iter().any(|file| {
            file.path
                .strip_prefix(temp.path())
                .is_ok_and(|path| path == Path::new("src/index.ts"))
        }));
    }

    #[test]
    fn analysis_session_parses_only_its_discovered_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        std::fs::write(src.join("late.ts"), "export const late = 1;\n").expect("late source file");
        let parts = session.parsed_parts_uncached(false);

        assert_eq!(parts.config.root, temp.path());
        assert!(parts.config_path.is_none());
        assert!(parts.modules.iter().any(|module| {
            parts.files[module.file_id.0 as usize]
                .path
                .strip_prefix(temp.path())
                .is_ok_and(|path| path == Path::new("src/index.ts"))
        }));
        assert!(parts.modules.iter().all(|module| {
            !parts.files[module.file_id.0 as usize]
                .path
                .ends_with("late.ts")
        }));
    }

    #[test]
    fn analysis_session_reuses_complexity_parse_for_plain_parse() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            src.join("index.ts"),
            "export function value() { return 1; }\n",
        )
        .expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let first = session.parsed_parts(true);
        assert!(!first.modules.is_empty());

        let second = session.parsed_parts(false);

        assert!(!second.modules.is_empty());
        assert!(second.parse_ms.abs() < f64::EPSILON);
        assert!(second.parse_cpu_ms.abs() < f64::EPSILON);
    }

    #[test]
    fn dead_code_reused_parse_path_uses_engine_pipeline() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "import './util';\n").expect("entry file");
        std::fs::write(src.join("util.ts"), "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let parts = session.parsed_parts_uncached(false);
        let analysis = crate::dead_code::analyze_with_parse_result(&parts.config, &parts.modules)
            .expect("reused parse analysis succeeds");

        assert!(analysis.graph.is_some());
        assert!(analysis.modules.is_none());
        assert!(analysis.files.is_none());
        assert!(
            analysis
                .file_hashes
                .keys()
                .any(|path| path.ends_with("util.ts"))
        );
    }

    #[test]
    fn analysis_session_reparses_when_cached_source_changes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            src.join("index.ts"),
            "import { value } from './util';\nconsole.log(value);\n",
        )
        .expect("entry file");
        let util_path = src.join("util.ts");
        std::fs::write(&util_path, "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let first = session
            .analyze_project_with(&fallow_config::DuplicationConfig::default(), true)
            .expect("first analysis succeeds");
        assert!(first.dead_code.results.unused_exports.is_empty());

        std::fs::write(
            &util_path,
            "export const value = 1;\nexport const addedUnused = 2;\n",
        )
        .expect("updated source file");

        let second = session
            .analyze_project_with(&fallow_config::DuplicationConfig::default(), true)
            .expect("second analysis succeeds");
        assert!(
            second
                .dead_code
                .results
                .unused_exports
                .iter()
                .any(|finding| finding.export.export_name == "addedUnused")
        );
    }

    #[test]
    fn analysis_session_returns_combined_project_analysis() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        let repeated =
            "export function repeated() {\n  return ['alpha', 'beta', 'gamma'].join(',');\n}\n";
        std::fs::write(src.join("a.ts"), repeated).expect("source file");
        std::fs::write(src.join("b.ts"), repeated).expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let mut config = session.config().duplication.clone();
        config.min_tokens = 1;
        config.min_lines = 1;

        let analysis = session
            .analyze_project_with(&config, true)
            .expect("project analysis succeeds");

        assert!(analysis.dead_code.modules.is_some());
        assert!(analysis.dead_code.files.is_some());
        assert!(!analysis.duplication.clone_groups.is_empty());
    }

    #[test]
    fn analysis_session_reuses_discovery_for_dead_code() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(src.join("index.ts"), "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        std::fs::write(src.join("late.ts"), "export const late = 1;\n").expect("late source file");

        let analysis = session.analyze_dead_code().expect("analysis succeeds");

        assert!(
            analysis
                .results
                .unused_files
                .iter()
                .all(|finding| !finding.file.path.ends_with("late.ts")),
            "session analysis must not rediscover files added after session load"
        );
    }

    /// The editor session loads the config with `config_for_project`, so the
    /// `production.ignore` globs must reach discovery there too (issue #4622).
    #[test]
    fn editor_session_applies_production_ignore() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        std::fs::create_dir_all(root.join("scripts")).expect("scripts dir");
        std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("index");
        std::fs::write(root.join("scripts/seed.ts"), "export const s = 1;\n").expect("seed");
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{ "production": { "deadCode": true, "ignore": ["scripts/**"] } }"#,
        )
        .expect("config");

        let session = AnalysisSession::load_with_config_options(
            root,
            None,
            fallow_config::ConfigLoadOptions::default(),
            |_| {},
        )
        .expect("session");
        let files: Vec<String> = session
            .files()
            .iter()
            .map(|file| file.path.to_string_lossy().replace('\\', "/"))
            .collect();

        assert!(
            files.iter().any(|file| file.ends_with("/src/index.ts")),
            "{files:?}"
        );
        assert!(
            !files.iter().any(|file| file.ends_with("/scripts/seed.ts")),
            "production.ignore drops scripts/ in the editor session: {files:?}"
        );
    }

    #[test]
    fn analysis_session_returns_retained_artifacts() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            src.join("index.ts"),
            "export function used() { return 1; }\nused();\n",
        )
        .expect("source file");

        let config = config_for_project(temp.path(), None)
            .expect("config")
            .config;
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let artifacts = session
            .analyze_dead_code_with_artifacts(true, true)
            .expect("analysis succeeds");

        assert!(artifacts.graph.is_some());
        assert!(artifacts.modules.is_some_and(|modules| !modules.is_empty()));
        assert!(artifacts.files.is_some_and(|files| !files.is_empty()));
    }

    #[test]
    fn analysis_session_returns_reuse_artifacts_with_fingerprints_and_scope() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        let source = src.join("index.ts");
        std::fs::write(&source, "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let mut changed_files = rustc_hash::FxHashSet::default();
        changed_files.insert(source.clone());
        let artifacts = session
            .analyze_dead_code_with_session_artifacts(false, true, Some(changed_files))
            .expect("analysis succeeds");

        assert!(artifacts.analysis.graph.is_some());
        assert!(
            artifacts
                .changed_files
                .as_ref()
                .is_some_and(|changed| changed.contains(&source))
        );
        assert!(
            artifacts
                .source_fingerprints
                .get(&source)
                .is_some_and(|fingerprint| fingerprint.file_size > 0)
        );
    }

    #[test]
    fn analysis_session_keeps_the_graph_without_trace_work() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            temp.path().join("package.json"),
            r#"{"name": "graph-only", "main": "src/index.ts"}"#,
        )
        .expect("package.json");
        std::fs::write(src.join("index.ts"), "export { a } from './mod';\n").expect("index");
        std::fs::write(src.join("mod.ts"), "export const a = 1;\n").expect("mod");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let artifacts = session
            .analyze_dead_code_keeping_graph()
            .expect("analysis succeeds");

        let graph = artifacts.graph.as_ref().expect("the graph is kept");
        assert!(
            artifacts.timings.is_none(),
            "the graph-only run collects no pipeline timings"
        );
        let re_exports = crate::module_graph::named_re_exports(graph);
        assert_eq!(re_exports.len(), 1, "{re_exports:?}");
        assert_eq!(re_exports[0].exported_name, "a");
        assert_eq!(re_exports[0].imported_name, "a");
        assert!(re_exports[0].path.ends_with("src/index.ts"));
        assert!(re_exports[0].source_path.ends_with("src/mod.ts"));
    }

    #[test]
    fn analysis_session_returns_project_artifacts_with_reuse_metadata() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        let source = src.join("index.ts");
        std::fs::write(&source, "export const value = 1;\n").expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let mut changed_files = rustc_hash::FxHashSet::default();
        changed_files.insert(source.clone());
        let artifacts = session
            .analyze_project_with_artifacts(
                &session.config().duplication,
                ProjectAnalysisArtifactOptions {
                    retain_complexity_artifacts: true,
                    retain_graph: true,
                    changed_files: Some(changed_files),
                    collect_source_fingerprints: true,
                    source_hashes: crate::project_analysis::SourceHashes::WithGraph,
                },
            )
            .expect("project analysis succeeds");

        assert!(artifacts.dead_code.graph.is_some());
        assert!(
            artifacts
                .changed_files
                .as_ref()
                .is_some_and(|changed| changed.contains(&source))
        );
        assert!(
            artifacts
                .source_fingerprints
                .as_ref()
                .and_then(|fingerprints| fingerprints.get(&source))
                .is_some_and(|fingerprint| fingerprint.file_size > 0)
        );

        let lightweight = session
            .analyze_project_with_artifacts(
                &session.config().duplication,
                ProjectAnalysisArtifactOptions::default(),
            )
            .expect("project analysis succeeds");
        assert!(
            lightweight.source_fingerprints.is_none(),
            "source fingerprints should be opt-in for lightweight editor analysis"
        );

        let output = artifacts.into_output();
        assert!(output.dead_code.modules.is_some());
        assert!(output.dead_code.files.is_some());
    }

    #[test]
    fn project_artifacts_focus_duplication_to_changed_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        let repeated =
            "export function repeated() {\n  return ['alpha', 'beta', 'gamma'].join(',');\n}\n";
        let a = src.join("a.ts");
        std::fs::write(&a, repeated).expect("source file");
        std::fs::write(src.join("b.ts"), repeated).expect("source file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let mut config = session.config().duplication.clone();
        config.min_tokens = 1;
        config.min_lines = 1;

        let full = session
            .analyze_project_with_artifacts(&config, ProjectAnalysisArtifactOptions::default())
            .expect("project analysis succeeds");
        assert!(!full.duplication.clone_groups.is_empty());

        let mut unrelated = rustc_hash::FxHashSet::default();
        unrelated.insert(src.join("unrelated.ts"));
        let focused_empty = session
            .analyze_project_with_artifacts(
                &config,
                ProjectAnalysisArtifactOptions {
                    changed_files: Some(unrelated),
                    ..ProjectAnalysisArtifactOptions::default()
                },
            )
            .expect("project analysis succeeds");
        assert!(focused_empty.duplication.clone_groups.is_empty());

        let mut changed = rustc_hash::FxHashSet::default();
        changed.insert(a);
        let focused = session
            .analyze_project_with_artifacts(
                &config,
                ProjectAnalysisArtifactOptions {
                    changed_files: Some(changed),
                    ..ProjectAnalysisArtifactOptions::default()
                },
            )
            .expect("project analysis succeeds");
        assert!(!focused.duplication.clone_groups.is_empty());
    }

    #[test]
    fn analysis_session_runs_duplication_with_default_skip_metadata() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        let generated = temp.path().join("storybook-static");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::create_dir(&generated).expect("generated dir");
        let repeated =
            "export function repeated() {\n  return ['alpha', 'beta', 'gamma'].join(',');\n}\n";
        std::fs::write(src.join("a.ts"), repeated).expect("source file");
        std::fs::write(src.join("b.ts"), repeated).expect("source file");
        std::fs::write(generated.join("generated.ts"), repeated).expect("generated file");

        let session = AnalysisSession::load(temp.path(), None).expect("session loads");
        let mut config = session.config().duplication.clone();
        config.min_tokens = 1;
        config.min_lines = 1;

        let analysis = session.find_duplication_with_defaults(&config, None);

        assert!(!analysis.report.clone_groups.is_empty());
        assert!(analysis.default_ignore_skips.total > 0);
    }

    #[test]
    fn trace_symbol_chain_uses_retained_engine_analysis() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            src.join("util.ts"),
            "export function helper() { return 1; }\n",
        )
        .expect("util source");
        std::fs::write(
            src.join("index.ts"),
            "import { helper } from './util';\nexport const value = helper();\n",
        )
        .expect("index source");

        let project_config = config_for_project_analysis(
            temp.path(),
            None,
            ProjectConfigOptions {
                output: OutputFormat::Json,
                no_cache: true,
                threads: 1,
                production_override: None,
                quiet: true,
                analysis: ProductionAnalysis::DeadCode,
                allow_remote_extends: false,
            },
        )
        .expect("project config loads");
        let session = AnalysisSession::from_config(project_config);
        let trace = crate::trace_chain::trace_symbol_chain_with_session(
            &session,
            fallow_types::trace_chain::SymbolChainQuery {
                file: "src/util.ts",
                symbol: "helper",
                depth: 1,
                directions: fallow_types::trace_chain::TraceDirections {
                    callers: true,
                    callees: false,
                },
            },
        )
        .expect("trace succeeds")
        .expect("trace target exists");

        assert!(trace.symbol_found);
        assert_eq!(trace.file, Path::new("src/util.ts"));
        assert!(trace.callers.is_some_and(|callers| {
            callers
                .iter()
                .any(|caller| caller.file == Path::new("src/index.ts"))
        }));
    }

    fn workspace_fixture_path(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../tests/fixtures")
        .join(name)
    }

    fn trace_symbol_chain_fixture(
        fixture: &str,
        file: &str,
        symbol: &str,
        directions: fallow_types::trace_chain::TraceDirections,
        depth: u32,
    ) -> fallow_types::trace_chain::SymbolChainTrace {
        let root = workspace_fixture_path(fixture);
        let session = AnalysisSession::load(&root, None).expect("session loads");
        crate::trace_chain::trace_symbol_chain_with_session(
            &session,
            fallow_types::trace_chain::SymbolChainQuery {
                file,
                symbol,
                depth,
                directions,
            },
        )
        .expect("trace succeeds")
        .expect("trace target exists")
    }

    fn symbol_chain_hop_files(
        hops: &[fallow_types::trace_chain::ChainHop],
    ) -> std::collections::BTreeSet<String> {
        hops.iter()
            .map(|hop| hop.file.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn trace_symbol_chain_caller_set_matches_import_symbol_callers() {
        let trace = trace_symbol_chain_fixture(
            "e8-symbol-chain",
            "src/format.ts",
            "formatDate",
            fallow_types::trace_chain::TraceDirections {
                callers: true,
                callees: false,
            },
            1,
        );

        assert!(trace.symbol_found, "formatDate is an export of format.ts");
        assert!(
            trace.best_effort,
            "symbol-level chains are labeled best-effort"
        );

        let callers = trace.callers.expect("callers were requested");
        let actual = symbol_chain_hop_files(&callers);
        let expected: std::collections::BTreeSet<String> =
            ["src/report.ts".to_string(), "src/middle.ts".to_string()]
                .into_iter()
                .collect();
        assert_eq!(actual, expected);

        for hop in &callers {
            assert_eq!(hop.imported_as, "formatDate");
            assert_eq!(hop.local_name, "formatDate");
            assert_eq!(hop.depth, 1);
            assert!(!hop.type_only);
        }
    }

    #[test]
    fn trace_symbol_chain_reports_unresolved_callees() {
        let trace = trace_symbol_chain_fixture(
            "e8-symbol-chain",
            "src/report.ts",
            "buildReport",
            fallow_types::trace_chain::TraceDirections {
                callers: false,
                callees: true,
            },
            1,
        );

        assert!(trace.symbol_found, "buildReport is an export of report.ts");

        let unresolved = trace
            .unresolved_callees
            .expect("callees were requested, so unresolved_callees is present");
        let callees: Vec<&str> = unresolved
            .iter()
            .map(|callee| callee.callee.as_str())
            .collect();

        assert!(
            callees.contains(&"localHelper"),
            "the local helper callee must be reported as unresolved, got {callees:?}"
        );
        assert!(
            callees.contains(&"parseInt"),
            "the global callee must be reported as unresolved, got {callees:?}"
        );
        assert!(
            !callees.contains(&"formatDate"),
            "an imported callee resolves to an edge and is not unresolved, got {callees:?}"
        );

        let local_helper = unresolved
            .iter()
            .find(|callee| callee.callee == "localHelper")
            .expect("local helper is unresolved");
        assert_eq!(
            local_helper.reason,
            fallow_types::trace_chain::UnresolvedReason::LocalOrGlobal
        );

        let callees_hops = trace.callees.expect("callees were requested");
        let resolved_files = symbol_chain_hop_files(&callees_hops);
        assert!(
            resolved_files.contains("src/format.ts"),
            "the resolved import-symbol callee edge to format.ts must be present, got {resolved_files:?}"
        );
    }

    /// A star collision, a real export, and a name nobody declares must be
    /// three distinguishable outcomes: before this, the first two of those
    /// three collapsed into one byte-identical "not found" answer.
    #[test]
    fn trace_symbol_chain_separates_ambiguous_from_unique_and_absent() {
        let both_directions = fallow_types::trace_chain::TraceDirections {
            callers: true,
            callees: true,
        };

        let ambiguous = trace_symbol_chain_fixture(
            "effective-export-ambiguous-star",
            "src/barrel.ts",
            "foo",
            both_directions,
            1,
        );
        assert!(
            !ambiguous.symbol_found,
            "an ambiguous name is genuinely not exported by the barrel"
        );
        let collision = ambiguous
            .star_export_ambiguity
            .expect("the barrel's star sources collide on foo");
        let sources: Vec<String> = collision
            .sources
            .iter()
            .map(|source| source.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(sources, vec!["src/left.ts", "src/right.ts"]);
        assert_eq!(
            collision.namespaces,
            vec![fallow_types::semantic::SemanticNamespace::Value]
        );
        assert!(
            ambiguous.reason.contains("src/left.ts")
                && ambiguous.reason.contains("src/right.ts")
                && ambiguous.reason.contains("ambiguous"),
            "the reason must name the colliding origins, got {}",
            ambiguous.reason
        );

        let unique = trace_symbol_chain_fixture(
            "effective-export-ambiguous-star",
            "src/left.ts",
            "foo",
            both_directions,
            1,
        );
        assert!(unique.symbol_found, "left.ts really exports foo");
        assert!(
            unique.star_export_ambiguity.is_none(),
            "a declaring module is not itself ambiguous"
        );

        let absent = trace_symbol_chain_fixture(
            "effective-export-ambiguous-star",
            "src/barrel.ts",
            "nonExistent",
            both_directions,
            1,
        );
        assert!(!absent.symbol_found);
        assert!(
            absent.star_export_ambiguity.is_none(),
            "an unknown name has no collision to report"
        );
        assert!(
            absent.reason.starts_with("symbol not found as an export"),
            "the unknown-name reason is unchanged, got {}",
            absent.reason
        );
        assert_ne!(
            absent.reason, ambiguous.reason,
            "ambiguous and absent must not report the same reason"
        );
    }

    /// `export type *` sources colliding over value declarations produce a
    /// collision that exists only in type space, and the trace must report it
    /// in that namespace rather than staying silent.
    #[test]
    fn trace_symbol_chain_reports_a_type_only_star_collision() {
        let ambiguous = trace_symbol_chain_fixture(
            "effective-export-ambiguous-type-only-star",
            "src/barrel.ts",
            "Foo",
            fallow_types::trace_chain::TraceDirections {
                callers: true,
                callees: true,
            },
            1,
        );

        assert!(!ambiguous.symbol_found);
        let collision = ambiguous
            .star_export_ambiguity
            .expect("the barrel's type-only star sources collide on Foo");
        let sources: Vec<String> = collision
            .sources
            .iter()
            .map(|source| source.to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(sources, vec!["src/left.ts", "src/right.ts"]);
        assert_eq!(
            collision.namespaces,
            vec![fallow_types::semantic::SemanticNamespace::Type]
        );
        assert!(
            ambiguous.reason.contains("src/left.ts") && ambiguous.reason.contains("ambiguous"),
            "the reason must name the colliding origins, got {}",
            ambiguous.reason
        );
    }

    #[test]
    fn trace_export_uses_retained_engine_analysis_for_star_reexport() {
        let temp = tempfile::tempdir().expect("tempdir");
        let src = temp.path().join("src");
        std::fs::create_dir(&src).expect("src dir");
        std::fs::write(
            src.join("merged.ts"),
            "export const Merged = 1;\nexport const unusedControl = 2;\n",
        )
        .expect("merged source");
        std::fs::write(src.join("barrel.ts"), "export * from './merged';\n")
            .expect("barrel source");
        std::fs::write(
            src.join("index.ts"),
            "import { Merged } from './barrel';\nconsole.log(Merged);\n",
        )
        .expect("index source");

        let config = config_for_project(temp.path(), None)
            .expect("config")
            .config;
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.as_ref().expect("graph is retained");
        let trace = crate::trace::trace_export(graph, session.root(), "src/merged.ts", "Merged")
            .expect("trace exists");

        assert!(trace.is_used, "trace should agree the value export is used");
        assert_eq!(
            trace.direct_references.len(),
            1,
            "trace should include the consumer named import"
        );
    }

    #[test]
    fn trace_export_credits_entry_type_reexport_through_star_barrel() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        std::fs::create_dir_all(root.join("src/kit")).expect("src/kit dir");
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{ "entry": ["src/index.ts"] }"#,
        )
        .expect("fallowrc");
        std::fs::write(
            root.join("src/index.ts"),
            "export type { ViaStar } from './kit';\n",
        )
        .expect("src/index.ts");
        std::fs::write(root.join("src/kit/index.ts"), "export * from './types';\n")
            .expect("src/kit/index.ts");
        std::fs::write(
            root.join("src/kit/types.ts"),
            "export type ViaStar = { a: string };\n",
        )
        .expect("src/kit/types.ts");

        let config = config_for_project(root, None).expect("config").config;
        let session = AnalysisSession::from_resolved_config(config).expect("session");
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.as_ref().expect("graph is retained");
        let trace =
            crate::trace::trace_export(graph, session.root(), "src/kit/types.ts", "ViaStar")
                .expect("trace exists");

        assert!(
            trace.is_used,
            "entry type re-export through a star barrel must mark declaration as used, got {trace:?}"
        );
        assert_eq!(trace.direct_references.len(), 1);
        assert_eq!(trace.direct_references[0].kind, "re-export");
        assert_eq!(
            trace.reason,
            "Used by 1 file(s), re-exported through 2 barrel(s)"
        );
        let star_hop = trace
            .re_export_chains
            .iter()
            .find(|hop| hop.barrel_file.to_string_lossy().replace('\\', "/") == "src/kit/index.ts")
            .expect("star barrel hop must appear in re_export_chains");
        assert_eq!(
            star_hop.reference_count, 1,
            "star barrel hop must reflect the entry re-export reference"
        );
    }
}

#[cfg(feature = "analysis")]
mod shared_state;
