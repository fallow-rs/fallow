//! Analysis sessions and result types for the language server.

use fallow_engine::resolved_run::SessionAdjustmentsFlags;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::{discover::DiscoveredFile, extract::ModuleInfo};

use fallow_engine::change_scope::{ChangeScope, ChangeScopeRequest};
use fallow_engine::package_baselines::PackageBaselineError;

/// Editor-boundary alias for the full duplication report.
pub type EditorDuplicationReport = fallow_types::duplication::DuplicationReport;
/// Classification of a changed-file git failure for editor integrations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangedFilesError {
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
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::InvalidRef(err) => format!("invalid git ref: {err}"),
            Self::GitMissing(err) => format!("failed to run git: {err}"),
            Self::NotARepository => "not a git repository".to_owned(),
            Self::GitFailed(stderr) => {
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
                    stderr.clone()
                }
            }
        }
    }
}

impl From<fallow_engine::changed_files::ChangedFilesError> for ChangedFilesError {
    fn from(error: fallow_engine::changed_files::ChangedFilesError) -> Self {
        match error {
            fallow_engine::changed_files::ChangedFilesError::InvalidRef(err) => {
                Self::InvalidRef(err)
            }
            fallow_engine::changed_files::ChangedFilesError::GitMissing(err) => {
                Self::GitMissing(err)
            }
            fallow_engine::changed_files::ChangedFilesError::NotARepository => Self::NotARepository,
            fallow_engine::changed_files::ChangedFilesError::GitFailed(stderr) => {
                Self::GitFailed(stderr)
            }
        }
    }
}

/// Resolve the canonical git toplevel for `cwd`.
///
/// # Errors
///
/// Returns [`ChangedFilesError`] when git cannot inspect the
/// repository.
pub(crate) fn resolve_git_toplevel(cwd: &Path) -> Result<PathBuf, ChangedFilesError> {
    fallow_engine::changed_files::resolve_git_toplevel(cwd).map_err(ChangedFilesError::from)
}

/// Get changed files and the git toplevel used to resolve them.
///
/// # Errors
///
/// Returns [`ChangedFilesError`] when git cannot resolve the ref or
/// repository state.
pub(crate) fn try_get_changed_files_with_toplevel(
    cwd: &Path,
    toplevel: &Path,
    git_ref: &str,
) -> Result<FxHashSet<PathBuf>, ChangedFilesError> {
    fallow_engine::changed_files::try_get_changed_files_with_toplevel(cwd, toplevel, git_ref)
        .map_err(ChangedFilesError::from)
}

/// Per-module extraction facts re-exported for editor adapters that inspect
/// retained parse artifacts.
pub mod editor_extract {
    pub use fallow_types::extract::{
        AngularComponentSelector, AngularInputMember, AngularOutputMember,
        AngularTemplateMemberAccessFact, AngularThisSpreadFact, CalleeUse, ClassHeritageInfo,
        ComplexityContribution, ComplexityContributionKind, ComplexityMetric, ComponentEmit,
        ComponentFunction, ComponentFunctionKind, ComponentProp, CssAnalytics, CssDeclarationBlock,
        CssRuleMetric, DiFramework, DiKeySite, DiRole, DispatchedEvent,
        DynamicCustomElementRenderFact, DynamicImportInfo, DynamicImportPattern, ExportInfo,
        ExportName, FactoryCallMemberAccessFact, FactoryFnMemberAccessFact, FactoryReturnExport,
        FlagUse, FlagUseKind, FluentChainMemberAccessFact, FluentChainNewMemberAccessFact,
        ForwardAttr, FunctionComplexity, HookUse, HookUseKind, ImportInfo, ImportedName,
        InstanceExportBindingFact, LoadReturnKey, LocalTypeDeclaration, MemberAccess, MemberInfo,
        MemberKind, MisplacedDirectiveSite, ModuleInfo, NamespaceObjectAlias, PUBLIC_ENV_EXACT,
        PUBLIC_ENV_METADATA_TOKENS, PUBLIC_ENV_PREFIXES, ParseResult, PlaywrightFixtureAliasFact,
        PlaywrightFixtureDefinitionFact, PlaywrightFixtureTypeFact, PlaywrightFixtureUseFact,
        PublicSignatureTypeReference, ReExportInfo, RegisteredCustomElement, RenderEdge,
        RequireCallInfo, SECRET_ENV_TOKENS, SanitizedSinkArg, SanitizerScope, SecurityControlKind,
        SecurityControlSite, SecurityUrlShape, SemanticFact, SemanticFactView, SinkArgKind,
        SinkLiteralValue, SinkObjectProperty, SinkShape, SinkSite,
        SkippedSecurityCalleeExpressionKind, SkippedSecurityCalleeReason,
        SkippedSecurityCalleeSite, TaintedBinding, VisibilityTag,
    };
}

/// Typed analysis-result and finding contracts re-exported for editor
/// adapters.
pub mod editor_results {
    pub use fallow_types::output_dead_code::DuplicateExportAliasFinding;
    pub use fallow_types::output_dead_code::{
        AbsentComponentPropFinding, BoundaryCallViolationFinding, BoundaryCoverageViolationFinding,
        BoundaryViolationFinding, CircularDependencyFinding, DeprecatedExportInUseFinding,
        DevDependencyInProductionFinding, DuplicateExportFinding, DuplicatePropShapeFinding,
        DynamicSegmentNameConflictFinding, EmptyCatalogGroupFinding, InvalidClientExportFinding,
        LowSignalTestFinding, MisconfiguredDependencyOverrideFinding, MisplacedDirectiveFinding,
        MissingPackageTargetFinding, MissingUniqueConstraintFinding,
        MixedClientServerBarrelFinding, NamespaceEscapeFinding, PackageCycleFinding,
        PolicyViolationFinding, PrivateTypeLeakFinding, PropDrillingChainFinding,
        ReExportCycleFinding, RouteCollisionFinding, TestOnlyDependencyFinding,
        TestOnlyExportFinding, TestOnlyFileFinding, ThinWrapperFinding, TypeOnlyDependencyFinding,
        UnconsumedWorkspaceExportFinding, UnlistedDependencyFinding, UnprovidedInjectFinding,
        UnrenderedComponentFinding, UnresolvedCatalogReferenceFinding, UnresolvedImportFinding,
        UnusedCatalogEntryFinding, UnusedClassMemberFinding, UnusedComponentEmitFinding,
        UnusedComponentInputFinding, UnusedComponentOutputFinding, UnusedComponentPropFinding,
        UnusedDependencyFinding, UnusedDependencyOverrideFinding, UnusedDevDependencyFinding,
        UnusedEnumMemberFinding, UnusedExportFinding, UnusedFileFinding,
        UnusedFrozenObjectMemberFinding, UnusedLoadDataKeyFinding, UnusedNamespaceMemberFinding,
        UnusedOptionalDependencyFinding, UnusedPackageImportFinding,
        UnusedProtectedClassMemberFinding, UnusedServerActionFinding, UnusedStoreMemberFinding,
        UnusedSvelteEventFinding, UnusedTypeFinding, WriteOutsideTransactionFinding,
    };
    pub use fallow_types::output_dead_code::{
        UnproducedCatchTagFinding, UnusedEffectLayerFinding, UnusedTaggedErrorFinding,
    };
    pub use fallow_types::results::{
        AbsentComponentListener, AbsentComponentListenerFinding, AbsentComponentSlot,
        AbsentComponentSlotFinding, ArgumentField, ConstantParameter, ConstantParameterCallSite,
        ConstantParameterFinding, ConstantParameterReason, ConstantParameterValue,
        ConstantParameterValueKind, UnusedArgumentKey, UnusedArgumentKeyFinding, UnusedReturnKey,
        UnusedReturnKeyFinding,
    };
    pub use fallow_types::results::{
        AbsentComponentProp, ActiveSuppression, AnalysisResults, BoundaryCallViolation,
        BoundaryCoverageViolation, BoundaryViolation, CircularDependency, CircularDependencyEdge,
        ComponentPropCallSite, DependencyLocation, DependencyOverrideMisconfigReason,
        DependencyOverrideSource, DeprecatedConsumerKind, DeprecatedExportConsumer,
        DeprecatedExportInUse, DevDependencyInProduction, DuplicateExport, DuplicateLocation,
        DuplicatePropShape, DuplicatePropShapeMember, DynamicSegmentNameConflict,
        EmptyCatalogGroup, EntryPointSummary, ExportUsage, FeatureFlag, FlagConfidence, FlagKind,
        ImportSite, InvalidClientExport, LowSignalTest, LowSignalTestCategory,
        MisconfiguredDependencyOverride, MisplacedDirective, MissingPackageTarget,
        MissingUniqueConstraint, MixedClientServerBarrel, NamespaceEscape, NamespaceEscapeReason,
        PackageCycle, PackageCycleEdge, PolicyRuleKind, PolicyViolation, PolicyViolationSeverity,
        PrivateTypeLeak, PropDrillHop, PropDrillingChain, ReExportCycle, ReExportCycleKind,
        ReactComponentIntel, ReactHookSummary, ReactPropDrill, ReactPropIntel, ReferenceLocation,
        RenderFanInComponent, RenderFanInMetric, RouteCollision, SecurityAttackSurfaceEntry,
        SecurityCandidate, SecurityCandidateBoundary, SecurityCandidateSink,
        SecurityDeadCodeContext, SecurityDeadCodeKind, SecurityDefensiveBoundary,
        SecurityDefensiveControl, SecurityFinding, SecurityFindingKind, SecurityNetworkContext,
        SecurityReachability, SecurityRuntimeContext, SecurityRuntimeState, SecuritySeverity,
        SecurityTaintFlow, SecurityUnresolvedCalleeDiagnostic, SecurityZoneCrossing,
        StaleSuppression, SuppressionOrigin, TaintConfidence, TaintEndpoint, TaintPath,
        TestOnlyDependency, TestOnlyExport, TestOnlyFile, ThinWrapper, TraceHop, TraceHopRole,
        TypeOnlyDependency, UnconsumedWorkspaceExport, UnlistedDependency, UnprovidedInject,
        UnrenderedComponent, UnresolvedCatalogReference, UnresolvedImport, UnusedCatalogEntry,
        UnusedComponentEmit, UnusedComponentInput, UnusedComponentOutput, UnusedComponentProp,
        UnusedDependency, UnusedDependencyOverride, UnusedExport, UnusedFile, UnusedLoadDataKey,
        UnusedMember, UnusedPackageImport, UnusedServerAction, UnusedSvelteEvent,
        WriteOutsideTransaction,
    };
    pub use fallow_types::results::{DuplicateExportAlias, DuplicateExportAliasLocation};
    pub use fallow_types::results::{
        EffectCatchSite, EffectLayerKind, UnproducedCatchTag, UnusedEffectLayer, UnusedTaggedError,
    };
}

/// Inline-suppression contracts re-exported for editor adapters.
pub mod editor_suppress {
    pub use fallow_types::suppress::{Rule, is_suppressed};
}

/// Editor-boundary alias for the typed dead-code analysis results.
pub type EditorAnalysisResults = fallow_types::results::AnalysisResults;

/// Dead-code output retained for editor integrations.
///
/// The editor retains the findings and the parse data it needs for follow-up requests.
#[derive(Debug)]
pub struct EditorDeadCodeAnalysisOutput {
    /// Typed dead-code findings from the analysis.
    pub results: EditorAnalysisResults,
    /// Retained per-module parse artifacts; `None` unless the run was asked
    /// to keep them for follow-up editor features.
    pub modules: Option<Vec<ModuleInfo>>,
    /// Retained discovered-file records matching `modules`.
    pub files: Option<Vec<DiscoveredFile>>,
    /// The content hash of each source file that this analysis parsed, by
    /// path. A finding in a file belongs to the content with this hash.
    /// [`editor_source_hash`] gives the comparable hash of an editor buffer.
    /// A file that the analysis reads without a parse, such as a
    /// `package.json`, has no entry. Only
    /// [`EditorAnalysisSession::analyze_project_with_changed_files`] fills
    /// the map.
    pub source_hashes: FxHashMap<PathBuf, u64>,
    /// Named re-exports and retained imports for unused exports, used to
    /// withhold single-document quick fixes that would break importers.
    pub graph_facts: fallow_engine::fix_plan::GraphFacts,
}

impl EditorDeadCodeAnalysisOutput {
    fn from_engine(output: fallow_engine::dead_code::DeadCodeAnalysisOutput) -> Self {
        Self {
            results: output.results,
            modules: output.modules,
            files: output.files,
            source_hashes: FxHashMap::default(),
            graph_facts: fallow_engine::fix_plan::GraphFacts::default(),
        }
    }
}

/// The hash that [`EditorDeadCodeAnalysisOutput::source_hashes`] has for a
/// file with the content `text`. The leading byte order mark does not count,
/// because an editor buffer usually has none.
#[must_use]
pub fn editor_source_hash(text: &str) -> u64 {
    fallow_engine::source::source_content_hash(text)
}

/// Editor-facing inline complexity signal for code lens and similar surfaces.
///
/// The session extracts the signal from the parse data it keeps for each module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorInlineComplexityFinding {
    /// Absolute path of the file declaring the function.
    pub path: PathBuf,
    /// Function name as extracted from the source.
    pub name: String,
    /// One-based line of the function declaration.
    pub line: u32,
    /// Zero-based column of the function declaration.
    pub col: u32,
    /// Measured cyclomatic complexity.
    pub cyclomatic: u16,
    /// Measured cognitive complexity.
    pub cognitive: u16,
    /// Which configured threshold(s) the function exceeded.
    pub exceeded: EditorInlineComplexityExceeded,
}

/// Which health complexity threshold(s) a function exceeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorInlineComplexityExceeded {
    /// Only the cyclomatic threshold was exceeded.
    Cyclomatic,
    /// Only the cognitive threshold was exceeded.
    Cognitive,
    /// Both thresholds were exceeded.
    CyclomaticAndCognitive,
}

/// Collect inline complexity findings from retained editor analysis artifacts.
///
/// The rule is `fallow_engine::health::inline_complexity`, the one that the
/// health findings use, so the code lens and `fallow health` flag the same
/// functions, also under `health.thresholdOverrides`.
#[must_use]
pub(crate) fn collect_inline_complexity(
    config: &fallow_config::ResolvedConfig,
    output: &EditorDeadCodeAnalysisOutput,
) -> Vec<EditorInlineComplexityFinding> {
    let (Some(modules), Some(files)) = (output.modules.as_ref(), output.files.as_ref()) else {
        return Vec::new();
    };
    fallow_engine::health::inline_complexity(config, modules, files)
        .into_iter()
        .map(|finding| EditorInlineComplexityFinding {
            exceeded: match (finding.exceeds_cyclomatic, finding.exceeds_cognitive) {
                (true, true) => EditorInlineComplexityExceeded::CyclomaticAndCognitive,
                (true, false) => EditorInlineComplexityExceeded::Cyclomatic,
                (false, _) => EditorInlineComplexityExceeded::Cognitive,
            },
            path: finding.path,
            name: finding.name,
            line: finding.line,
            col: finding.col,
            cyclomatic: finding.cyclomatic,
            cognitive: finding.cognitive,
        })
        .collect()
}

/// Filter inline complexity findings to the changed-file set.
pub(crate) fn filter_inline_complexity_by_changed_files(
    findings: &mut Vec<EditorInlineComplexityFinding>,
    changed_files: &FxHashSet<PathBuf>,
) {
    findings.retain(|finding| changed_files.contains(&finding.path));
}

/// Retain the inline complexity findings in a resolved change scope.
pub(crate) fn filter_inline_complexity_by_change_scope(
    findings: &mut Vec<EditorInlineComplexityFinding>,
    scope: &ChangeScope,
) {
    findings.retain(|finding| scope.contains(&finding.path));
}

/// The parse work of an editor session. See
/// [`fallow_engine::programmatic::SessionParseCounts`].
pub type EditorSessionParseCounts = fallow_engine::programmatic::SessionParseCounts;

/// An analysis session that the language server can reuse.
#[derive(Debug)]
pub struct EditorAnalysisSession {
    inner: fallow_engine::programmatic::AnalysisSession,
    /// Whether a project analysis of the session runs duplication.
    runs_duplication: bool,
}

impl EditorAnalysisSession {
    /// Open the session of the dead-code analysis of a resolved run. The
    /// project analyses of the session run duplication only when the run
    /// plans it.
    ///
    /// The session config holds the type-aware decision of the run (the
    /// given input, then the variables that the surface reads, then
    /// `typeAware.enabled`) and the rule defaults of a type-aware run, as the
    /// CLI applies them. [`Self::type_aware_options`] gives the options of
    /// the refinement.
    ///
    /// # Errors
    ///
    /// Returns an error when the run skips the dead-code analysis, or when a
    /// type-aware variable that the surface reads has a value that the run
    /// cannot use.
    pub fn open(
        run: &fallow_engine::programmatic::run::ResolvedRun,
    ) -> Result<Self, fallow_output::ProgrammaticError> {
        use fallow_config::PlannedAnalysis;
        use fallow_engine::programmatic::run::AnalysisSlot;
        let AnalysisSlot::Runs(dead_code) = run.analysis(PlannedAnalysis::DeadCode) else {
            return Err(fallow_output::ProgrammaticError::new(
                "an editor session needs a run that plans the dead-code analysis",
                2,
            ));
        };
        let type_aware = run
            .type_aware()
            .map_err(|err| fallow_output::ProgrammaticError::new(err.message(), 2))?;
        let inner =
            dead_code.open_session_adjusted(fallow_engine::programmatic::run::SessionAdjustments {
                flags: SessionAdjustmentsFlags::APPLY_TYPE_AWARE_DEFAULTS,
                type_aware: Some(fallow_config::TypeAwareConfig {
                    enabled: *type_aware.enabled.value(),
                    projects: type_aware
                        .projects
                        .value()
                        .iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                    require: *type_aware.require.value(),
                    require_explicit: dead_code.config().type_aware.require_explicit,
                    unresolved_types: dead_code.config().type_aware.unresolved_types,
                    api_entry_points: dead_code.config().type_aware.api_entry_points.clone(),
                }),
                ..Default::default()
            });
        Ok(Self {
            inner,
            runs_duplication: matches!(
                run.analysis(PlannedAnalysis::Duplication),
                AnalysisSlot::Runs(_)
            ),
        })
    }

    /// The options of the type-aware refinement of the session, or `None`
    /// when the session runs no type-aware analysis.
    #[must_use]
    pub fn type_aware_options(&self) -> Option<fallow_engine::programmatic::TypeAwareOptions> {
        let section = &self.inner.config().type_aware;
        section
            .enabled
            .then(|| fallow_engine::programmatic::TypeAwareOptions {
                enabled: Some(true),
                projects: section.projects.iter().map(PathBuf::from).collect(),
                require: section.require,
            })
    }

    /// Load config and discover files for an editor project root.
    ///
    /// # Errors
    ///
    /// Returns an engine error when project config loading fails.
    #[cfg(any(test, feature = "testing"))]
    pub fn load(root: &Path, config_path: Option<&Path>) -> fallow_engine::EngineResult<Self> {
        fallow_engine::programmatic::AnalysisSession::load(root, config_path).map(Self::from_engine)
    }

    /// Load config with an explicit inheritance trust policy and the editor
    /// production override, apply one editor-specific adjustment, then
    /// discover files. The override decides the production mode before
    /// resolution, so the rules of production mode match the CLI
    /// `--production` flag. `None` leaves the project config in force.
    ///
    /// # Errors
    ///
    /// Returns an engine error when project config loading fails.
    #[cfg(test)]
    fn load_with_production(
        root: &Path,
        config_path: Option<&Path>,
        load_options: fallow_config::ConfigLoadOptions,
        production_override: Option<bool>,
        configure: impl FnOnce(&mut fallow_config::ResolvedConfig),
    ) -> fallow_engine::EngineResult<Self> {
        let mut project = fallow_engine::project_config::config_for_project_with_production(
            root,
            config_path,
            load_options,
            fallow_engine::project_config::ProductionFlags {
                global: production_override,
                ..fallow_engine::project_config::ProductionFlags::default()
            },
        )?;
        configure(&mut project.config);
        Ok(Self::from_engine(
            fallow_engine::programmatic::AnalysisSession::from_config(
                project.without_workspace_metadata(),
            ),
        ))
    }

    /// Build a session from built-in defaults, ignoring project config files.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn load_default(root: &Path) -> Self {
        Self::from_engine(fallow_engine::programmatic::AnalysisSession::load_default(
            root,
        ))
    }

    /// Replace the cancellation token of a session that serves several runs.
    pub(crate) fn set_cancellation(
        &mut self,
        cancellation: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        self.inner.set_cancellation(cancellation);
    }

    /// Walk the project again before a run of a long-lived session. The
    /// parsed modules stay when the file set did not change. Returns whether
    /// the file set changed. See
    /// [`fallow_engine::programmatic::AnalysisSession::refresh_discovery`].
    pub(crate) fn refresh_discovery(&mut self) -> bool {
        self.inner.refresh_discovery()
    }

    /// The estimated heap memory of the parsed modules that the session
    /// keeps between runs. Zero before the first parse.
    #[must_use]
    pub(crate) fn retained_bytes_estimate(&self) -> u64 {
        self.inner.retained_bytes_estimate()
    }

    /// Write the modules of incremental parses to the persisted parse cache.
    /// Call it before the session is dropped.
    pub(crate) fn flush_parse_cache(&self) {
        self.inner.flush_parse_cache();
    }

    /// Parse the project files into the session without analysis, so the
    /// first run starts from warm modules.
    ///
    /// # Errors
    ///
    /// Returns a cancelled engine error when the token of the session is set.
    pub(crate) fn prewarm(
        &self,
        retain_complexity_artifacts: bool,
    ) -> fallow_engine::EngineResult<()> {
        fallow_engine::programmatic::prewarm_session(&self.inner, retain_complexity_artifacts)
    }

    /// The parse work of this session since it was created.
    #[must_use]
    pub(crate) fn parse_counts(&self) -> EditorSessionParseCounts {
        self.inner.parse_counts()
    }

    /// Resolved project config.
    #[must_use]
    pub fn config(&self) -> &fallow_config::ResolvedConfig {
        self.inner.config()
    }

    /// Resolve the change scope of this project with the engine rule that
    /// the CLI and the programmatic API use.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the package map names an invalid or unknown
    /// workspace root, or a Git ref that does not resolve.
    pub(crate) fn change_scope(
        &self,
        request: ChangeScopeRequest<'_>,
    ) -> Result<ChangeScope, PackageBaselineError> {
        ChangeScope::resolve(request, self.inner.config(), self.inner.workspaces())
    }

    /// `workspace_diagnostics[]` entries for the config patterns
    /// (`ignoreFindings`, `ignoreDependencies`) that matched nothing in the
    /// latest analysis of this session. The CLI and the programmatic API
    /// build the same entries with the same engine function.
    #[must_use]
    pub(crate) fn unmatched_config_patterns(&self) -> Vec<fallow_config::WorkspaceDiagnostic> {
        fallow_engine::dead_code::config_pattern_diagnostics(self.inner.config(), true)
    }

    /// Config file path when one was loaded.
    #[must_use]
    pub(crate) fn config_path(&self) -> Option<&Path> {
        self.inner.config_path()
    }

    /// Refine editor findings through a root-bound persistent semantic session.
    pub fn refine_type_aware_dead_code_in_session(
        &self,
        semantic_session: &mut fallow_type_aware::TypeAwareSession,
        changes: Option<&fallow_type_aware::TypeAwareFileChanges>,
        options: &fallow_engine::programmatic::TypeAwareOptions,
        filters: &fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
        output: &mut EditorDeadCodeAnalysisOutput,
    ) -> Result<Option<fallow_types::envelope::TypeAwareMeta>, fallow_output::ProgrammaticError>
    {
        let meta = fallow_type_aware::refine_programmatic_dead_code_in_session(
            semantic_session,
            changes,
            options,
            filters,
            &self.inner,
            &mut output.results,
        )?;
        fallow_engine::dead_code::apply_rule_severities(&mut output.results, self.inner.config());
        Ok(meta)
    }

    /// Run dead-code and duplication analysis for this editor session.
    ///
    /// # Errors
    ///
    /// Returns an engine error when dead-code parsing or analysis fails.
    pub fn analyze_project_with(
        &self,
        duplication_config: &fallow_config::DuplicationConfig,
        retain_complexity_artifacts: bool,
    ) -> fallow_engine::EngineResult<EditorProjectAnalysisOutput> {
        self.run_project(Some(duplication_config), retain_complexity_artifacts, None)
    }

    /// Run dead-code and duplication analysis, optionally focusing duplication
    /// to files the editor already resolved as changed.
    ///
    /// Dead-code retains full graph context and semantic evidence scope.
    /// After type-aware refinement, call [`Self::apply_change_scope`] to narrow
    /// the findings and clone groups of this project.
    ///
    /// # Errors
    ///
    /// Returns an engine error when dead-code parsing or analysis fails.
    pub fn analyze_project_with_changed_files(
        &self,
        duplication_config: &fallow_config::DuplicationConfig,
        retain_complexity_artifacts: bool,
        changed_files: Option<&FxHashSet<PathBuf>>,
    ) -> fallow_engine::EngineResult<EditorProjectAnalysisOutput> {
        self.run_project(
            self.runs_duplication.then_some(duplication_config),
            retain_complexity_artifacts,
            changed_files,
        )
    }

    fn run_project(
        &self,
        duplication: Option<&fallow_config::DuplicationConfig>,
        retain_complexity_artifacts: bool,
        changed_files: Option<&FxHashSet<PathBuf>>,
    ) -> fallow_engine::EngineResult<EditorProjectAnalysisOutput> {
        let mut artifacts = fallow_engine::programmatic::run_combined(
            fallow_engine::programmatic::SessionProject {
                session: &self.inner,
                duplication,
                artifacts: fallow_engine::programmatic::ProjectAnalysisArtifactOptions {
                    retain_complexity_artifacts,
                    retain_graph: true,
                    changed_files: changed_files.cloned(),
                    source_hashes: fallow_engine::programmatic::SourceHashes::Always,
                    ..Default::default()
                },
            },
        )?;
        let source_hashes = std::mem::take(&mut artifacts.dead_code.file_hashes);
        let graph_facts = artifacts.dead_code.graph.as_ref().map_or_else(
            fallow_engine::fix_plan::GraphFacts::default,
            |graph| {
                fallow_engine::fix_plan::GraphFacts::from_graph(graph, &artifacts.dead_code.results)
            },
        );
        let mut output = EditorProjectAnalysisOutput::from_engine(artifacts.into_output());
        output.dead_code.source_hashes = source_hashes;
        output.dead_code.graph_facts = graph_facts;
        Ok(self.with_resolved_rule_severities(output))
    }

    /// Narrow the dead-code findings and clone groups of this project to a
    /// resolved change scope, with the engine functions that the CLI, MCP and
    /// Node API use.
    ///
    /// Apply scope after type-aware refinement so added findings are scoped
    /// too. Each project in a multi-root editor session has its own
    /// `ignoreFindings`, so apply scope per project before merging.
    pub fn apply_change_scope(
        &self,
        output: &mut EditorProjectAnalysisOutput,
        scope: &ChangeScope,
    ) {
        fallow_engine::dead_code::apply_scope(
            &mut output.dead_code.results,
            &fallow_engine::dead_code::DeadCodeScope {
                workspace_roots: None,
                changes: Some(scope),
                diff: None,
                files: None,
            },
            self.inner.config(),
        );
        fallow_engine::duplication::apply_scope(
            &mut output.duplication,
            &fallow_engine::duplication::DuplicationScope {
                changes: Some(scope),
                diff: None,
                workspace_roots: None,
            },
            &self.inner.config().root,
        );
    }

    /// Resolve configured rule severities, including per-path
    /// `overrides[].rules`, against a freshly analyzed project slice.
    ///
    /// Each project root is filtered with its own config before a multi-root
    /// editor session merges the outputs, so an override only ever applies to
    /// the project that declares it.
    fn with_resolved_rule_severities(
        &self,
        mut output: EditorProjectAnalysisOutput,
    ) -> EditorProjectAnalysisOutput {
        fallow_engine::dead_code::apply_rule_severities(
            &mut output.dead_code.results,
            self.inner.config(),
        );
        fallow_engine::duplication::apply_clone_severities(
            &mut output.duplication,
            self.inner.config(),
            fallow_config::CommandKind::Duplication,
        );
        output
    }

    /// A session of a constructor without a resolved run. No editor action
    /// names the duplication analysis, so `duplication.enabled: false` leaves
    /// the editor without clone groups, as it leaves the bare `fallow` run.
    #[cfg(any(test, feature = "testing"))]
    fn from_engine(inner: fallow_engine::programmatic::AnalysisSession) -> Self {
        Self {
            runs_duplication: inner.config().duplication.runs_by_default(),
            inner,
        }
    }
}

/// Dead-code and duplication results for an editor project.
#[derive(Debug)]
pub struct EditorProjectAnalysisOutput {
    /// Dead-code findings plus optionally retained parse artifacts.
    pub dead_code: EditorDeadCodeAnalysisOutput,
    /// Duplication report for the analyzed project slice.
    pub duplication: EditorDuplicationReport,
}

impl EditorProjectAnalysisOutput {
    fn from_engine(output: fallow_engine::programmatic::ProjectAnalysisOutput) -> Self {
        Self {
            dead_code: EditorDeadCodeAnalysisOutput::from_engine(output.dead_code),
            duplication: output.duplication,
        }
    }
}

/// Dead-code and duplication output shaped for editor integrations.
#[derive(Debug, Default)]
pub struct EditorAnalysisOutput {
    /// Typed dead-code findings.
    pub results: EditorAnalysisResults,
    /// Duplication report.
    pub duplication: EditorDuplicationReport,
    /// Retained re-exports and imports for unused-export quick-fix safety.
    pub graph_facts: fallow_engine::fix_plan::GraphFacts,
}

impl EditorAnalysisOutput {
    /// Pair dead-code results with a duplication report.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn new(
        results: EditorAnalysisResults,
        duplication: EditorDuplicationReport,
    ) -> Self {
        Self {
            results,
            duplication,
            graph_facts: fallow_engine::fix_plan::GraphFacts::default(),
        }
    }

    /// Merge another project analysis output into this accumulated output.
    pub(crate) fn merge_project_output(&mut self, output: EditorProjectAnalysisOutput) {
        self.merge_results(output.dead_code.results);
        self.merge_duplication(output.duplication);
        self.graph_facts
            .re_exports
            .extend(output.dead_code.graph_facts.re_exports);
        self.graph_facts
            .imports
            .extend(output.dead_code.graph_facts.imports);
        self.graph_facts
            .hidden_readers
            .extend(output.dead_code.graph_facts.hidden_readers);
    }

    /// Merge another dead-code results set into this one.
    fn merge_results(&mut self, source: EditorAnalysisResults) {
        self.results.merge_into(source);
    }

    /// Merge another duplication report into this one, summing the aggregate
    /// stats and recomputing the duplication percentage over the union.
    fn merge_duplication(&mut self, source: EditorDuplicationReport) {
        self.duplication.clone_groups.extend(source.clone_groups);
        self.duplication
            .near_clone_groups
            .extend(source.near_clone_groups);
        self.duplication
            .clone_families
            .extend(source.clone_families);
        self.duplication
            .mirrored_directories
            .extend(source.mirrored_directories);
        self.duplication.stats.clone_groups += source.stats.clone_groups;
        self.duplication.stats.clone_families += source.stats.clone_families;
        self.duplication.stats.clone_instances += source.stats.clone_instances;
        self.duplication.stats.total_files += source.stats.total_files;
        self.duplication.stats.files_with_clones += source.stats.files_with_clones;
        self.duplication.stats.total_lines += source.stats.total_lines;
        self.duplication.stats.duplicated_lines += source.stats.duplicated_lines;
        self.duplication.stats.total_tokens += source.stats.total_tokens;
        self.duplication.stats.duplicated_tokens += source.stats.duplicated_tokens;
        self.duplication.stats.clone_groups_below_min_occurrences +=
            source.stats.clone_groups_below_min_occurrences;
        self.duplication.stats.clone_groups_below_test_minimum +=
            source.stats.clone_groups_below_test_minimum;
        self.duplication.stats.clone_groups_ignored += source.stats.clone_groups_ignored;
        self.duplication.stats.near_candidates_skipped += source.stats.near_candidates_skipped;
        self.duplication.stats.duplication_percentage = if self.duplication.stats.total_lines > 0 {
            (self.duplication.stats.duplicated_lines as f64
                / self.duplication.stats.total_lines as f64)
                * 100.0
        } else {
            0.0
        };
    }

    /// Drop findings and clone groups that do not touch any changed file.
    ///
    /// Each project scopes dead-code findings with its own config in
    /// [`EditorAnalysisSession::apply_change_scope`]. This merged-output filter
    /// narrows clone groups and preserves the already scoped findings.
    pub(crate) fn filter_by_changed_files(
        &mut self,
        changed_files: &FxHashSet<PathBuf>,
        root: &Path,
    ) {
        fallow_engine::changed_files::filter_results_by_changed_files(
            &mut self.results,
            changed_files,
        );
        fallow_engine::changed_files::filter_duplication_by_changed_files(
            &mut self.duplication,
            changed_files,
            root,
        );
    }
}

#[cfg(test)]
mod grouping_tests;
#[cfg(test)]
mod tests;
