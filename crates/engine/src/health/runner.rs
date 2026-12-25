//! Health preparation and ungrouped health runs.

use std::time::Instant;
use std::{path::PathBuf, sync::Arc};

use fallow_config::WorkspaceInfo;
use rustc_hash::FxHashSet;

use crate::{
    duplication::DuplicationReport, resolved_run::Runnable, results::DeadCodeAnalysisArtifacts,
    session::AnalysisSession,
};

use super::pipeline::HealthPipelineRunInputs;
use super::{
    HealthAnalysisResult, HealthError, HealthExecutionOptions, HealthScopeInputs, HealthSeams,
    NoGroupResolver, validate_health_churn_file,
};

/// A loaded project session for a health run without a presentation grouping
/// resolver.
///
/// The runner owns config loading, discovery, parser-cache use, parsing, and
/// command-neutral health execution for API and NAPI callers. CLI-only concerns
/// still stay outside this path: runtime coverage sidecar execution, grouping
/// resolver construction, process-global telemetry, and error rendering.
///
/// The load and the run are two steps, so that a caller can resolve its
/// workspace scope from the discovered workspaces. These workspaces include
/// the `workspaces.patterns` of the loaded config.
pub struct UngroupedHealthSession {
    session: AnalysisSession,
    config_ms: f64,
}

impl UngroupedHealthSession {
    /// Open the analysis session of the health analysis of a resolved run.
    ///
    /// # Errors
    ///
    /// Returns the health command exit code for invalid inputs.
    pub fn load(
        options: &HealthExecutionOptions<'_>,
        health: &Runnable<'_>,
    ) -> Result<Self, HealthError> {
        validate_health_churn_file(options)?;

        let start = Instant::now();
        let session = health.open_session();
        let config_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok(Self { session, config_ms })
    }

    /// The workspaces that the session discovered.
    #[must_use]
    pub fn workspaces(&self) -> &[WorkspaceInfo] {
        self.session.workspaces()
    }

    /// The source files that the session discovered.
    #[must_use]
    pub(crate) fn files(&self) -> &[fallow_types::discover::DiscoveredFile] {
        self.session.files()
    }

    /// Run the health analysis on the loaded session.
    ///
    /// # Errors
    ///
    /// Returns the health command exit code for analysis failures.
    pub fn run(
        self,
        options: &HealthExecutionOptions<'_>,
        ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    ) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
        let Self { session, config_ms } = self;
        run_ungrouped_health_on_session(
            options,
            ws_roots,
            &session,
            config_ms,
            Some(&crate::programmatic::extensions::ExtensionCoverageProvider),
        )
    }

    /// Run the health analysis on the loaded session with a host-selected provider.
    pub(crate) fn run_with_scope_and_provider(
        &self,
        options: &HealthExecutionOptions<'_>,
        ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
        provider: &dyn super::RuntimeCoverageProvider,
    ) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
        run_ungrouped_health_on_session(
            options,
            ws_roots,
            &self.session,
            self.config_ms,
            Some(provider),
        )
    }

    /// Run health with the provider selected by the command host.
    pub fn run_with_provider(
        self,
        options: &HealthExecutionOptions<'_>,
        provider: &dyn super::RuntimeCoverageProvider,
    ) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
        run_ungrouped_health_on_session(
            options,
            None,
            &self.session,
            self.config_ms,
            Some(provider),
        )
    }
}

/// A scoped detector must form its own clone groups after the scope resolves.
fn share_duplication_parse(
    options: &HealthExecutionOptions<'_>,
    config: &fallow_config::ResolvedConfig,
) -> bool {
    super::derived_sections::health_needs_duplication(options, config)
        && options.changed_since.is_none()
        && options.changed_files.is_none()
        && options.workspace.is_none()
        && options.changed_workspaces.is_none()
        && options.scope.is_none()
        && config.health.ignore.is_empty()
}

/// Only a detector that writes the token cache needs full entries for every script.
pub(super) fn health_token_cache_dir(
    flags: super::HealthExecutionFlags,
    config: &fallow_config::ResolvedConfig,
    file_count: usize,
) -> Option<&std::path::Path> {
    (!flags.contains(super::HealthExecutionFlags::NO_CACHE)
        && file_count >= config.duplication.min_corpus_size_for_token_cache)
        .then_some(config.cache_dir.as_path())
}

/// Collect tokens while each program is live. Release the tokens before the graph build.
fn parse_with_duplication(
    options: &HealthExecutionOptions<'_>,
    session: &AnalysisSession,
) -> (
    crate::session::SharedParsedAnalysisSessionParts,
    Option<Arc<DuplicationReport>>,
) {
    use crate::duplication::{
        SharedParseDuplicationRequest, SharedParseTokens,
        find_duplication_sharing_parse_with_delta, token_cache_corpus_size,
    };

    let config = session.config();
    let cache_dir = health_token_cache_dir(
        options.flags,
        config,
        token_cache_corpus_size(&config.root, session.files(), &config.duplication),
    );
    let tokens = match cache_dir {
        Some(_) => SharedParseTokens::new(&config.root, &config.duplication),
        None => SharedParseTokens::new_compact(&config.root, &config.duplication),
    };
    let parsed = session.parse_modules_sharing_parse(true, None, &tokens);
    let mut parse_ms = parsed.metrics.parse_ms;
    // A cache hit has no live program. Let health read the token cache at its usual stage.
    let report = (parsed.metrics.cache_misses != 0).then(|| {
        let detection_start = Instant::now();
        let duplication =
            find_duplication_sharing_parse_with_delta(&SharedParseDuplicationRequest {
                root: &config.root,
                files: session.files(),
                discovered_symlinks: None,
                config: &config.duplication,
                changed_files: None,
                cache_dir,
                shared_parse: &tokens,
                delta_slot: None,
            });
        parse_ms = detection_start
            .elapsed()
            .as_secs_f64()
            .mul_add(1000.0, parse_ms);
        Arc::new(duplication.report)
    });
    drop(tokens);
    let parts = crate::session::SharedParsedAnalysisSessionParts {
        config: config.clone(),
        files: session.files().to_vec(),
        modules: parsed.modules,
        workspaces: session.workspaces().to_vec(),
        workspace_diagnostics: session.current_workspace_diagnostics(),
        parse_ms,
        parse_cpu_ms: parsed.metrics.parse_cpu_ms,
    };
    (parts, report)
}

/// Prepare the inputs for a standalone health run without a second copy of the modules.
pub fn prepare_uncached_health(
    options: &HealthExecutionOptions<'_>,
    session: &AnalysisSession,
) -> crate::EngineResult<super::HealthPipelineInputs> {
    let (parts, pre_computed_duplication) = if share_duplication_parse(options, session.config()) {
        parse_with_duplication(options, session)
    } else {
        let parts = session.parsed_parts_uncached(true);
        (
            crate::session::SharedParsedAnalysisSessionParts {
                config: parts.config,
                files: parts.files,
                modules: parts.modules.into(),
                workspaces: parts.workspaces,
                workspace_diagnostics: parts.workspace_diagnostics,
                parse_ms: parts.parse_ms,
                parse_cpu_ms: parts.parse_cpu_ms,
            },
            None,
        )
    };
    let pre_computed_analysis =
        super::should_precompute_dead_code_analysis(options, session.config())
            .then(|| session.analyze_dead_code_with_parsed_modules(&parts.modules))
            .transpose()?;
    let workspace_diagnostics = if pre_computed_analysis.is_some() {
        session.current_workspace_diagnostics()
    } else {
        parts.workspace_diagnostics
    };
    Ok(super::HealthPipelineInputs {
        config: parts.config,
        files: parts.files,
        modules: parts.modules,
        config_ms: 0.0,
        discover_ms: 0.0,
        parse_ms: parts.parse_ms,
        parse_cpu_ms: parts.parse_cpu_ms,
        shared_parse: false,
        dead_code_results: None,
        styling_artifacts: None,
        pre_computed_analysis,
        pre_computed_duplication,
        workspaces: parts.workspaces,
        workspace_diagnostics,
    })
}

fn run_ungrouped_health_on_session(
    options: &HealthExecutionOptions<'_>,
    ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    session: &AnalysisSession,
    config_ms: f64,
    provider: Option<&dyn super::RuntimeCoverageProvider>,
) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
    let changed_files = options
        .changed_since
        .and_then(|git_ref| session.changed_files_since(git_ref).ok());
    let parts = prepare_uncached_health(options, session)
        .map_err(|_| HealthError::message("analysis failed", 2))?;
    let workspace_diagnostics = parts.workspace_diagnostics;

    let changed_files_analyzed = changed_files_analyzed(changed_files.as_ref(), &parts.files);
    run_ungrouped_health_from_parts(
        HealthRunPartsInput {
            options,
            ws_roots,
            config: parts.config,
            files: parts.files,
            modules: parts.modules,
            workspaces: parts.workspaces,
            workspace_diagnostics,
            parse_ms: parts.parse_ms,
            parse_cpu_ms: parts.parse_cpu_ms,
            changed_files,
            config_ms,
            shared_parse: false,
            pre_computed_analysis: parts.pre_computed_analysis,
            pre_computed_duplication: parts.pre_computed_duplication,
            styling_artifacts: None,
        },
        provider,
    )
    .map(|result| HealthAnalysisResult {
        changed_files_analyzed,
        ..result
    })
}

/// Run health analysis from an existing analysis session.
///
/// This lets audit and other compound programmatic surfaces share config,
/// discovery, and parser-cache state across analysis families.
///
/// # Errors
///
/// Returns the health command exit code for invalid inputs or analysis failures.
pub fn run_ungrouped_health_with_session(
    options: &HealthExecutionOptions<'_>,
    ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    session: &AnalysisSession,
    changed_files: Option<Vec<PathBuf>>,
) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
    run_ungrouped_health_with_session_artifacts(
        options,
        ws_roots,
        session,
        changed_files,
        None,
        None,
    )
}

/// Shared inputs for running ungrouped health on an existing [`AnalysisSession`].
pub struct SessionHealthInputs<'a> {
    pub options: &'a HealthExecutionOptions<'a>,
    pub ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    pub session: &'a AnalysisSession,
    pub changed_files: Option<Vec<PathBuf>>,
    pub pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    pub pre_computed_duplication: Option<Arc<DuplicationReport>>,
    pub provider: &'a dyn super::RuntimeCoverageProvider,
}

/// Run health analysis from an existing analysis session and retained
/// dead-code artifacts.
///
/// # Errors
///
/// Returns the health command exit code for invalid inputs or analysis failures.
pub fn run_ungrouped_health_with_session_artifacts(
    options: &HealthExecutionOptions<'_>,
    ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    session: &AnalysisSession,
    changed_files: Option<Vec<PathBuf>>,
    pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    pre_computed_duplication: Option<Arc<DuplicationReport>>,
) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
    run_ungrouped_health_with_session_artifacts_and_provider(SessionHealthInputs {
        options,
        ws_roots,
        session,
        changed_files,
        pre_computed_analysis,
        pre_computed_duplication,
        provider: &crate::programmatic::extensions::ExtensionCoverageProvider,
    })
}

pub fn run_ungrouped_health_with_session_artifacts_and_provider(
    input: SessionHealthInputs<'_>,
) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
    let SessionHealthInputs {
        options,
        ws_roots,
        session,
        changed_files,
        pre_computed_analysis,
        pre_computed_duplication,
        provider,
    } = input;
    validate_health_churn_file(options)?;

    let changed_files = changed_files.map(FxHashSet::from_iter).or_else(|| {
        options
            .changed_since
            .and_then(|git_ref| session.changed_files_since(git_ref).ok())
    });
    let parts = session.shared_parsed_parts(true);
    let shared_parse = parts.parse_ms == 0.0;
    let workspace_diagnostics = if pre_computed_analysis.is_some() {
        session.current_workspace_diagnostics()
    } else {
        parts.workspace_diagnostics
    };

    let styling_artifacts = options
        .flags
        .contains(crate::health::HealthExecutionFlags::CSS)
        .then(|| session.styling_analysis_artifacts());
    let changed_files_analyzed = changed_files_analyzed(changed_files.as_ref(), &parts.files);
    run_ungrouped_health_from_parts(
        HealthRunPartsInput {
            options,
            ws_roots,
            config: parts.config,
            files: parts.files,
            modules: parts.modules,
            workspaces: parts.workspaces,
            workspace_diagnostics,
            parse_ms: parts.parse_ms,
            parse_cpu_ms: parts.parse_cpu_ms,
            changed_files,
            config_ms: 0.0,
            shared_parse,
            pre_computed_analysis,
            pre_computed_duplication,
            styling_artifacts,
        },
        Some(provider),
    )
    .map(|result| HealthAnalysisResult {
        changed_files_analyzed,
        ..result
    })
}

/// The files of the changed set that discovery kept, or `None` when no changed
/// set narrowed the run.
fn changed_files_analyzed(
    changed_files: Option<&FxHashSet<PathBuf>>,
    files: &[fallow_types::discover::DiscoveredFile],
) -> Option<Vec<PathBuf>> {
    let changed = changed_files?;
    Some(
        files
            .iter()
            .filter(|file| changed.contains(&file.path))
            .map(|file| file.path.clone())
            .collect(),
    )
}

struct HealthRunPartsInput<'a, M> {
    options: &'a HealthExecutionOptions<'a>,
    ws_roots: Option<crate::workspace_scope::WorkspaceScope>,
    config: fallow_config::ResolvedConfig,
    files: Vec<fallow_types::discover::DiscoveredFile>,
    modules: M,
    workspaces: Vec<fallow_config::WorkspaceInfo>,
    workspace_diagnostics: Vec<fallow_types::workspace::WorkspaceDiagnostic>,
    parse_ms: f64,
    parse_cpu_ms: f64,
    changed_files: Option<FxHashSet<PathBuf>>,
    config_ms: f64,
    shared_parse: bool,
    pre_computed_analysis: Option<DeadCodeAnalysisArtifacts>,
    pre_computed_duplication: Option<Arc<DuplicationReport>>,
    styling_artifacts: Option<Arc<super::StylingAnalysisArtifacts>>,
}

fn run_ungrouped_health_from_parts<M: AsRef<[fallow_types::extract::ModuleInfo]>>(
    input: HealthRunPartsInput<'_, M>,
    provider: Option<&dyn super::RuntimeCoverageProvider>,
) -> Result<HealthAnalysisResult<NoGroupResolver>, HealthError> {
    let HealthRunPartsInput {
        options,
        ws_roots,
        config,
        files,
        modules,
        workspaces,
        workspace_diagnostics,
        parse_ms,
        parse_cpu_ms,
        changed_files,
        config_ms,
        shared_parse,
        pre_computed_analysis,
        pre_computed_duplication,
        styling_artifacts,
    } = input;
    let scope_inputs = HealthScopeInputs::<NoGroupResolver> {
        changed_files,
        diff_index: options.diff_index,
        ws_roots,
        group_resolver: None,
    };
    let seams = HealthSeams {
        runtime_coverage_provider: provider,
        note_graph_structure: &|_module_count, _edge_count| {},
    };

    super::execute::execute_health_inner_shared(
        options,
        HealthPipelineRunInputs {
            config,
            files,
            modules,
            config_ms,
            discover_ms: 0.0,
            parse_ms,
            parse_cpu_ms,
            shared_parse,
            pre_computed_analysis,
            dead_code_results: None,
            styling_artifacts,
            pre_computed_duplication,
            workspaces,
            workspace_diagnostics,
        },
        scope_inputs,
        &seams,
    )
}
