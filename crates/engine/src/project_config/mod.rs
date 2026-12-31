//! Project config resolution owned by the engine boundary.

#[cfg(any(test, feature = "testing"))]
use std::path::PathBuf;

use fallow_config::{EnvSnapshot, FallowConfig, ProductionAnalysis, ResolvedConfig};
use fallow_types::output_format::OutputFormat;

use crate::resolved_run::steps::GivenSettings;
pub(crate) use crate::resolved_run::steps::{collect_workspace_metadata, resolve_with_env_from};

mod code_evaluator;
pub(crate) use code_evaluator::evaluate_glob_matches;
pub(crate) use code_evaluator::extract_relative_specifiers;
pub use code_evaluator::{code_inputs_changed, collect_code_config_watch_paths};
#[cfg(any(test, feature = "testing"))]
mod direct_load;
mod loader;
#[cfg(any(test, feature = "testing"))]
mod production_flags;
#[cfg(feature = "remote-extends")]
mod remote_extends;

#[cfg(not(feature = "remote-extends"))]
mod remote_extends {
    #[derive(Debug)]
    pub(super) struct HttpRemoteExtendsFetcher;

    impl fallow_config::RemoteExtendsFetcher for HttpRemoteExtendsFetcher {
        fn fetch(
            &self,
            _url: &str,
            _timeout: std::time::Duration,
        ) -> Result<serde_json::Value, String> {
            Err("Remote `extends` requires the `remote-extends` feature of `fallow-engine`.".into())
        }
    }
}

#[cfg(any(test, feature = "testing"))]
pub(crate) use direct_load::default_project_config;
#[cfg(test)]
pub(crate) use direct_load::{
    ProjectConfigOptions, config_for_project_analysis, config_for_project_analysis_with_env,
    config_for_project_with_env,
};
#[cfg(any(test, feature = "testing"))]
pub use direct_load::{
    config_for_project, config_for_project_with_load_options, config_for_project_with_production,
};

pub(crate) use code_evaluator::WorkerEvaluator;
#[cfg(any(test, feature = "testing"))]
pub use code_evaluator::eval_count;
#[cfg(any(test, feature = "testing"))]
pub use loader::load_count;
pub(crate) use loader::load_snapshot_config;
pub use loader::{
    ConfigChainSnapshot, ConfigFile, ConfigFileOptions, ConfigLoadError, find_config_file,
    load_config_file, register_tracked_link_probe, try_find_config_file,
};
#[cfg(any(test, feature = "testing"))]
pub use production_flags::ProductionFlags;

/// The production mode of each analysis of one run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProductionModes {
    /// Production mode of the dead-code analysis.
    pub dead_code: bool,
    /// Production mode of the health analysis.
    pub health: bool,
    /// Production mode of the duplication analysis.
    pub duplication: bool,
}

impl ProductionModes {
    /// The production mode of one analysis.
    #[must_use]
    pub const fn for_analysis(self, analysis: ProductionAnalysis) -> bool {
        match analysis {
            ProductionAnalysis::DeadCode => self.dead_code,
            ProductionAnalysis::Health => self.health,
            ProductionAnalysis::Duplication => self.duplication,
        }
    }

    /// Whether health can reuse the dead-code parse: both run in the same mode.
    #[must_use]
    pub const fn dead_code_matches_health(self) -> bool {
        self.dead_code == self.health
    }

    /// Whether duplication can reuse the dead-code files: both run in the same
    /// mode.
    #[must_use]
    pub(crate) const fn dead_code_matches_duplication(self) -> bool {
        self.dead_code == self.duplication
    }

    /// Whether all three analyses run in the same mode.
    #[must_use]
    pub const fn all_match(self) -> bool {
        self.dead_code_matches_health() && self.dead_code_matches_duplication()
    }
}

/// The resolved config of one mode entry, with the config file path and the
/// workspace metadata of the load. A session holds it. Outside this crate
/// only tests and benchmarks (feature `testing`) see the type.
mod project {
    use std::path::PathBuf;

    use fallow_config::{ResolvedConfig, WorkspaceDiagnostic, WorkspaceInfo};

    use super::DuplicationScope;

    /// Resolved project config plus the config file path when one was loaded.
    #[derive(Debug)]
    pub struct ProjectConfig {
        /// Fully resolved config for the project.
        pub config: ResolvedConfig,
        /// Path of the loaded config file; `None` when defaults were used.
        pub path: Option<PathBuf>,
        /// Workspace metadata discovered under the project root.
        pub workspaces: Vec<WorkspaceInfo>,
        /// Diagnostics from workspace discovery (undeclared or invalid members).
        pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
        /// Workspace discovery wall time in milliseconds, when measured.
        pub(crate) workspace_discovery_ms: Option<f64>,
        /// The files that duplication analyzes.
        pub(crate) duplication: DuplicationScope,
    }
}

#[cfg(any(test, feature = "testing"))]
pub use project::ProjectConfig;
#[cfg(not(any(test, feature = "testing")))]
pub(crate) use project::ProjectConfig;

/// The files that duplication analyzes.
#[derive(Debug, Clone)]
pub(crate) enum DuplicationScope {
    /// The production mode of duplication equals the mode of the session
    /// config, so duplication analyzes the files of the session.
    SameAsSession,
    /// The production mode of duplication differs from the mode of the
    /// session config. The session resolves this config, which has the
    /// `production` setting of duplication, and walks its files on the first
    /// duplication call.
    Own {
        config: Box<FallowConfig>,
        options: ResolveOptions,
        env: Box<EnvSnapshot>,
        /// The settings that win over `env`. The session writes them on the
        /// config after it resolves the config with `env`.
        given: Box<GivenSettings>,
    },
}

/// The run settings that resolution records on the config.
#[derive(Debug, Clone, Copy)]
pub struct ResolveOptions {
    /// Output format the resolved config carries into rendering.
    pub output: OutputFormat,
    /// Worker thread count recorded on the resolved config.
    pub threads: usize,
    /// Bypass the parse cache for this run.
    pub no_cache: bool,
    /// Suppress progress notes on stderr.
    pub quiet: bool,
}

#[cfg(any(test, feature = "testing"))]
impl crate::resolved_run::steps::ModeEntry {
    /// The project config of this mode entry.
    fn into_project_config(
        self,
        path: Option<PathBuf>,
        duplication: DuplicationScope,
    ) -> ProjectConfig {
        ProjectConfig {
            config: self.config,
            path,
            workspaces: self.workspaces,
            workspace_diagnostics: self.workspace_diagnostics,
            workspace_discovery_ms: Some(self.workspace_discovery_ms),
            duplication,
        }
    }
}

/// Resolve the parse-cache size limit for a resolved config.
#[must_use]
pub(crate) fn resolve_cache_max_size_bytes(config: &ResolvedConfig) -> usize {
    config
        .cache_max_size_mb
        .map_or(fallow_extract::cache::DEFAULT_CACHE_MAX_SIZE, |mb| {
            (mb as usize).saturating_mul(1024 * 1024)
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use fallow_config::EnvVar;

    use crate::resolved_run::steps::apply_env_overrides_from;

    fn lookup_from(vars: &[(&str, &str)]) -> EnvSnapshot {
        EnvSnapshot::from_pairs(vars, None)
    }

    #[test]
    fn env_overrides_reach_every_host_config() {
        let root = Path::new("/repo");
        let mut config = default_project_config(root).config;

        apply_env_overrides_from(
            &mut config,
            &lookup_from(&[
                ("FALLOW_MAX_FILE_SIZE", "7"),
                ("FALLOW_CACHE_DIR", ".cache/fallow"),
                ("FALLOW_CACHE_MAX_SIZE", "64"),
            ]),
        );

        assert_eq!(
            config.max_file_size_bytes,
            fallow_config::resolve_max_file_size_bytes(Some(7))
        );
        assert_eq!(config.cache_dir, root.join(".cache/fallow"));
        assert_eq!(config.cache_max_size_mb, Some(64));
    }

    /// `FALLOW_CACHE_MAX_SIZE` gives the same limit when a host passes it to
    /// `resolve` and when the engine applies it after `resolve`.
    #[test]
    fn cache_max_size_env_gives_one_limit_before_and_after_resolve() {
        let root = Path::new("/repo");
        let resolve = |configured: Option<u32>, argument: Option<u32>| {
            FallowConfig {
                cache: fallow_config::CacheConfig {
                    dir: None,
                    max_size_mb: configured,
                },
                ..FallowConfig::default()
            }
            .resolve(
                root.to_path_buf(),
                OutputFormat::Human,
                1,
                false,
                true,
                argument,
            )
        };
        let values: [&[(&str, &str)]; 5] = [
            &[],
            &[("FALLOW_CACHE_MAX_SIZE", "64")],
            &[("FALLOW_CACHE_MAX_SIZE", " 8 ")],
            &[("FALLOW_CACHE_MAX_SIZE", "0")],
            &[("FALLOW_CACHE_MAX_SIZE", "many")],
        ];
        for configured in [None, Some(5)] {
            for vars in values {
                let argument = lookup_from(vars)
                    .get(EnvVar::CacheMaxSize)
                    .and_then(fallow_config::cache_max_size_from_env_value);
                let before = resolve(configured, argument);
                let mut after = resolve(configured, None);
                apply_env_overrides_from(&mut after, &lookup_from(vars));
                assert_eq!(
                    before.cache_max_size_mb, after.cache_max_size_mb,
                    "{configured:?} {vars:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_or_empty_env_values_keep_the_config() {
        let root = Path::new("/repo");
        let mut config = default_project_config(root).config;
        let before_dir = config.cache_dir.clone();
        let before_max = config.cache_max_size_mb;

        apply_env_overrides_from(
            &mut config,
            &lookup_from(&[("FALLOW_CACHE_DIR", ""), ("FALLOW_CACHE_MAX_SIZE", "0")]),
        );

        assert_eq!(config.cache_dir, before_dir);
        assert_eq!(config.cache_max_size_mb, before_max);
    }

    #[test]
    fn package_baselines_env_turns_the_map_off_only_for_a_false_value() {
        let root = Path::new("/repo");
        let with_map = || {
            let mut config = default_project_config(root).config;
            config
                .workspace_changed_since
                .insert("packages/web".to_owned(), "main".to_owned());
            config
        };

        let mut disabled = with_map();
        apply_env_overrides_from(
            &mut disabled,
            &lookup_from(&[("FALLOW_PACKAGE_BASELINES", " Off ")]),
        );
        assert!(disabled.workspace_changed_since.is_empty());

        for value in ["true", "1", "maybe", ""] {
            let mut kept = with_map();
            apply_env_overrides_from(
                &mut kept,
                &lookup_from(&[("FALLOW_PACKAGE_BASELINES", value)]),
            );
            assert_eq!(kept.workspace_changed_since.len(), 1, "{value:?}");
        }
    }
}
