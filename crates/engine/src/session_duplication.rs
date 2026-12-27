//! Duplication runs of an [`AnalysisSession`].
//!
//! Duplication analyzes the files of its own production mode, as `fallow
//! duplication` does. A config can give dead code and duplication different modes,
//! for example `{"production": {"deadCode": true, "duplication": false}}`. The
//! session config then holds the dead-code mode, and the session walks the
//! files of the duplication mode on the first duplication call.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_config::{DuplicationConfig, ResolvedConfig};
use fallow_types::discover::{DiscoveredFile, DiscoveredSymlinks};

use super::AnalysisSession;
use crate::project_analysis::{
    ProjectAnalysisArtifactOptions, ProjectAnalysisArtifacts, ProjectAnalysisOutput,
};
use crate::project_config::{DuplicationScope, resolve_with_env_from};
use crate::results::DuplicationAnalysis;
use crate::{EngineResult, duplication};

/// The files that duplication analyzes for one session.
#[derive(Debug)]
pub(super) struct DuplicationFiles {
    scope: DuplicationScope,
    /// The resolved config of [`DuplicationScope::Own`]. A discovery refresh
    /// keeps it, because the config file did not change.
    config: OnceLock<ResolvedConfig>,
    /// The walked files and symlink facts of [`DuplicationScope::Own`].
    files: OnceLock<(Vec<DiscoveredFile>, DiscoveredSymlinks)>,
}

impl DuplicationFiles {
    pub(super) const fn new(scope: DuplicationScope) -> Self {
        Self {
            scope,
            config: OnceLock::new(),
            files: OnceLock::new(),
        }
    }

    /// Drop the walked files, so that the next duplication call walks the
    /// project again.
    pub(super) fn forget_files(&mut self) {
        self.files.take();
    }
}

impl AnalysisSession {
    /// The resolved config of the duplication mode, when it differs from the
    /// mode of the session config.
    pub(crate) fn own_duplication_config(&self) -> Option<&ResolvedConfig> {
        let DuplicationScope::Own {
            config,
            options,
            env,
            given,
        } = &self.duplication.scope
        else {
            return None;
        };
        Some(self.duplication.config.get_or_init(|| {
            let mut resolved =
                resolve_with_env_from((**config).clone(), &self.config.root, *options, env);
            given.apply(&mut resolved);
            crate::core_backend::configure_markdown_sources(&mut resolved, &self.workspaces);
            // The walk of this config is a stage of the same run.
            resolved.diagnostics = self.config.diagnostics.clone();
            resolved
        }))
    }

    /// The files and discovery symlink facts of the production mode of duplication.
    fn duplication_files_and_symlinks(&self) -> (&[DiscoveredFile], &DiscoveredSymlinks) {
        let Some(resolved) = self.own_duplication_config() else {
            return (self.files(), self.discovery().symlinks());
        };
        let (files, symlinks) = self.duplication.files.get_or_init(|| {
            crate::discover::prepare_analysis_discovery_with_workspaces(
                resolved,
                &self.workspaces,
                0.0,
            )
            .into_files_and_symlinks()
        });
        (files, symlinks)
    }

    /// Run dead-code and duplication analysis for this session.
    ///
    /// When `retain_complexity_artifacts` is true, the dead-code result keeps
    /// parser artifacts needed by editor overlays such as inline complexity.
    ///
    /// # Errors
    ///
    /// Returns an error if dead-code parsing or analysis fails.
    pub fn analyze_project_with(
        &self,
        duplication_config: &DuplicationConfig,
        retain_complexity_artifacts: bool,
    ) -> EngineResult<ProjectAnalysisOutput> {
        self.analyze_project_with_artifacts(
            duplication_config,
            ProjectAnalysisArtifactOptions {
                retain_complexity_artifacts,
                ..ProjectAnalysisArtifactOptions::default()
            },
        )
        .map(ProjectAnalysisArtifacts::into_output)
    }

    /// Run dead-code and duplication analysis with retained session reuse data.
    ///
    /// This is the engine-owned project artifact boundary for callers that need
    /// to hand one analysis result across audit, decision, editor, or follow-up
    /// analysis surfaces without rediscovering session metadata.
    ///
    /// # Errors
    ///
    /// Returns an error if dead-code parsing or analysis fails.
    pub fn analyze_project_with_artifacts(
        &self,
        duplication_config: &DuplicationConfig,
        options: ProjectAnalysisArtifactOptions,
    ) -> EngineResult<ProjectAnalysisArtifacts> {
        self.ensure_not_cancelled("duplication detection")?;
        let cache_dir = (!self.config.no_cache()).then_some(self.config.cache_dir.as_path());
        let duplication =
            crate::programmatic::run_duplication(crate::programmatic::PreparedDuplication {
                source: crate::programmatic::DuplicationSource::Session(self),
                config: duplication_config,
                changed_files: options.changed_files.as_ref(),
                cache_dir,
            });
        // Duplication detection is infallible, so a token set while it ran can
        // only be reported here, before its report is handed on as a complete
        // one.
        self.ensure_not_cancelled("the dead-code half of project analysis")?;
        let source_fingerprints = options
            .collect_source_fingerprints
            .then(|| self.source_fingerprints());
        Ok(ProjectAnalysisArtifacts {
            dead_code: self.project_dead_code(&options)?,
            duplication: duplication.report,
            ignored_clone_groups: duplication.ignored_clone_groups,
            default_ignore_skips: duplication.default_ignore_skips,
            changed_files: options.changed_files,
            source_fingerprints,
        })
    }

    /// Run duplication detection and return report sidecar metadata.
    #[must_use]
    pub fn find_duplication_with_defaults(
        &self,
        config: &DuplicationConfig,
        cache_dir: Option<&Path>,
    ) -> DuplicationAnalysis {
        #[cfg(any(test, feature = "testing"))]
        crate::resolved_run::testing::duplication_runs::record(&self.config.root);
        let (files, symlinks) = self.duplication_files_and_symlinks();
        let mut analysis = duplication::find_duplication_with_defaults_and_symlinks(
            &self.config.root,
            files,
            Some(symlinks),
            &duplication::with_stale_marker_check(
                config,
                self.own_duplication_config().unwrap_or(&self.config),
            ),
            cache_dir,
        );
        duplication::apply_duplication_marker_severities(&mut analysis.report, &self.config, false);
        analysis
    }

    /// Run focused duplication detection for a changed-file set.
    #[must_use]
    pub(crate) fn find_duplication_touching_files_with_defaults(
        &self,
        config: &DuplicationConfig,
        changed_files: &[PathBuf],
        cache_dir: Option<&Path>,
    ) -> DuplicationAnalysis {
        #[cfg(any(test, feature = "testing"))]
        crate::resolved_run::testing::duplication_runs::record(&self.config.root);
        let (files, symlinks) = self.duplication_files_and_symlinks();
        let mut analysis = duplication::find_duplication_touching_files_with_defaults(
            &self.config.root,
            files,
            Some(symlinks),
            &duplication::with_stale_marker_check(
                config,
                self.own_duplication_config().unwrap_or(&self.config),
            ),
            changed_files,
            cache_dir,
        );
        duplication::apply_duplication_marker_severities(&mut analysis.report, &self.config, false);
        analysis
    }
}
