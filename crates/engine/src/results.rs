//! Internal analysis result contracts re-exported through typed engine modules.

#![allow(
    unused_imports,
    reason = "private result contract aggregation re-exports types consumed through typed engine modules"
)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fallow_config::ResolvedConfig;
use fallow_output::{HealthGrouping, HealthReport, HealthTimings};
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::ModuleInfo;
use fallow_types::source_fingerprint::SourceFingerprint;
use fallow_types::workspace::WorkspaceDiagnostic;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{duplication, module_graph, trace};

pub use crate::security::{
    derive_security_severity, enable_security_rules, resolve_security_finding_severity,
    security_catalogue_title, security_rule_id, security_rules_can_error,
};
pub use fallow_types::output_dead_code::{
    AbsentComponentPropFinding, BoundaryCallViolationFinding, BoundaryCoverageViolationFinding,
    BoundaryViolationFinding, CircularDependencyFinding, DuplicateExportFinding,
    DuplicatePropShapeFinding, DynamicSegmentNameConflictFinding, EmptyCatalogGroupFinding,
    InvalidClientExportFinding, MisconfiguredDependencyOverrideFinding, MisplacedDirectiveFinding,
    MixedClientServerBarrelFinding, NamespaceEscapeFinding, PackageCycleFinding,
    PolicyViolationFinding, PrivateTypeLeakFinding, PropDrillingChainFinding, ReExportCycleFinding,
    RouteCollisionFinding, TestOnlyDependencyFinding, ThinWrapperFinding,
    TypeOnlyDependencyFinding, UnlistedDependencyFinding, UnprovidedInjectFinding,
    UnrenderedComponentFinding, UnresolvedCatalogReferenceFinding, UnresolvedImportFinding,
    UnusedCatalogEntryFinding, UnusedClassMemberFinding, UnusedComponentEmitFinding,
    UnusedComponentInputFinding, UnusedComponentOutputFinding, UnusedComponentPropFinding,
    UnusedDependencyFinding, UnusedDependencyOverrideFinding, UnusedDevDependencyFinding,
    UnusedEnumMemberFinding, UnusedExportFinding, UnusedFileFinding, UnusedLoadDataKeyFinding,
    UnusedNamespaceMemberFinding, UnusedOptionalDependencyFinding,
    UnusedProtectedClassMemberFinding, UnusedServerActionFinding, UnusedStoreMemberFinding,
    UnusedSvelteEventFinding, UnusedTypeFinding, WriteOutsideTransactionFinding,
};
pub use fallow_types::output_dead_code::{
    UnproducedCatchTagFinding, UnusedEffectLayerFinding, UnusedTaggedErrorFinding,
};
pub use fallow_types::results::{
    AbsentComponentListener, AbsentComponentListenerFinding, AbsentComponentSlot,
    AbsentComponentSlotFinding, ArgumentField, CandidateArgument, ComponentSlotOutletSite,
    ConstantParameter, ConstantParameterCallSite, ConstantParameterCandidates,
    ConstantParameterEvidence, ConstantParameterFinding, ConstantParameterReason,
    ConstantParameterValue, ConstantParameterValueKind, MethodClassCandidate, UnusedArgumentKey,
    UnusedArgumentKeyFinding, UnusedDefaultCandidate, UnusedReturnKey, UnusedReturnKeyFinding,
    constant_parameter_explanation,
};
pub use fallow_types::results::{
    AbsentComponentProp, ActiveSuppression, AnalysisResults, BoundaryCallViolation,
    BoundaryCoverageViolation, BoundaryViolation, CircularDependency, CircularDependencyEdge,
    ComponentPropCallSite, DependencyLocation, DependencyOverrideMisconfigReason,
    DependencyOverrideSource, DuplicateExport, DuplicateLocation, DuplicatePropShape,
    DuplicatePropShapeMember, DynamicSegmentNameConflict, EmptyCatalogGroup, EntryPointSummary,
    ExportUsage, FeatureFlag, FlagConfidence, FlagKind, ImportSite, InvalidClientExport,
    MisconfiguredDependencyOverride, MisplacedDirective, MixedClientServerBarrel, PackageCycle,
    PackageCycleEdge, PolicyRuleKind, PolicyViolation, PolicyViolationSeverity, PrivateTypeLeak,
    PropDrillHop, PropDrillingChain, ReExportCycle, ReExportCycleKind, ReactComponentIntel,
    ReactHookSummary, ReactPropDrill, ReactPropIntel, ReferenceLocation, RenderFanInComponent,
    RenderFanInMetric, RouteCollision, SecurityAttackSurfaceEntry, SecurityCandidate,
    SecurityCandidateBoundary, SecurityCandidateSink, SecurityDeadCodeContext,
    SecurityDeadCodeKind, SecurityDefensiveBoundary, SecurityDefensiveControl, SecurityFinding,
    SecurityFindingKind, SecurityNetworkContext, SecurityReachability, SecurityRuntimeContext,
    SecurityRuntimeState, SecuritySeverity, SecurityTaintFlow, SecurityUnresolvedCalleeDiagnostic,
    SecurityZoneCrossing, StaleSuppression, StaleSuppressionEvidence, SuppressedSemanticCandidate,
    SuppressedSemanticGroup, SuppressionOrigin, TaintConfidence, TaintEndpoint, TaintPath,
    TestOnlyDependency, ThinWrapper, TraceHop, TraceHopRole, TypeOnlyDependency,
    UnlistedDependency, UnprovidedInject, UnrenderedComponent, UnresolvedCatalogReference,
    UnresolvedImport, UnusedCatalogEntry, UnusedComponentEmit, UnusedComponentInput,
    UnusedComponentOutput, UnusedComponentProp, UnusedDependency, UnusedDependencyOverride,
    UnusedExport, UnusedFile, UnusedLoadDataKey, UnusedMember, UnusedServerAction,
    UnusedSvelteEvent, WriteOutsideTransaction,
};
pub use fallow_types::results::{
    EffectCatchSite, EffectLayerKind, UnproducedCatchTag, UnusedEffectLayer, UnusedTaggedError,
};

/// Typed dead-code analysis result.
#[derive(Debug)]
pub struct DeadCodeAnalysis {
    /// Findings across all dead-code categories.
    pub results: AnalysisResults,
}

/// Typed dead-code analysis result with per-file source hashes.
#[derive(Debug)]
pub struct DeadCodeAnalysisWithHashes {
    /// Findings across all dead-code categories.
    pub results: AnalysisResults,
    /// Per-file source content hashes for cache invalidation.
    pub file_hashes: FxHashMap<PathBuf, u64>,
}

/// Typed dead-code analysis result with retained parser artifacts.
#[derive(Debug)]
pub struct DeadCodeAnalysisOutput {
    /// Findings across all dead-code categories.
    pub results: AnalysisResults,
    /// Parsed modules retained for reuse, when the caller asked for them.
    pub modules: Option<Vec<ModuleInfo>>,
    /// Discovered files retained for reuse, when the caller asked for them.
    pub files: Option<Vec<DiscoveredFile>>,
}

/// Typed dead-code analysis result with all reusable pipeline artifacts.
#[derive(Debug)]
pub struct DeadCodeAnalysisArtifacts {
    /// Findings across all dead-code categories.
    pub results: AnalysisResults,
    /// Per-phase pipeline timings, when the run measured them.
    pub timings: Option<trace::PipelineTimings>,
    /// Retained module graph for downstream passes (health, trace, impact).
    pub graph: Option<module_graph::RetainedModuleGraph>,
    /// Parsed modules retained for reuse, when the caller asked for them.
    pub modules: Option<Vec<ModuleInfo>>,
    /// Discovered files retained for reuse, when the caller asked for them.
    pub files: Option<Vec<DiscoveredFile>>,
    /// Package names referenced from package.json scripts, which keeps those
    /// dependencies from being reported unused.
    pub script_used_packages: FxHashSet<String>,
    /// Which configs name which files and dependency names, for the trace
    /// output. Populated when traces are retained (`GraphChoice::WithTrace`).
    pub trace_provenance: trace::TraceProvenance,
    /// The content hash of each parsed file. Populated when the module graph
    /// is retained, or when the caller asked for the hashes.
    pub file_hashes: FxHashMap<PathBuf, u64>,
}

/// Shared parser artifacts for workspace-internal session consumers.
///
/// This additive contract lets internal callers retain immutable parsed
/// modules without deep-cloning the session cache. Stable owned APIs continue
/// to return [`DeadCodeAnalysisArtifacts`].
#[doc(hidden)]
#[derive(Debug)]
pub struct SharedDeadCodeAnalysisArtifacts {
    pub results: AnalysisResults,
    pub timings: Option<trace::PipelineTimings>,
    pub graph: Option<module_graph::RetainedModuleGraph>,
    pub modules: Option<Arc<[ModuleInfo]>>,
    pub files: Option<Vec<DiscoveredFile>>,
    pub script_used_packages: FxHashSet<String>,
    pub trace_provenance: trace::TraceProvenance,
    pub file_hashes: FxHashMap<PathBuf, u64>,
}

impl SharedDeadCodeAnalysisArtifacts {
    /// Convert shared parser artifacts to the stable owned result contract.
    #[must_use]
    pub fn into_owned(self) -> DeadCodeAnalysisArtifacts {
        let modules = self.modules.map(|modules| {
            let mut owned = modules.to_vec();
            for module in &mut owned {
                module.release_resolution_payload();
            }
            owned
        });
        DeadCodeAnalysisArtifacts {
            results: self.results,
            timings: self.timings,
            graph: self.graph,
            modules,
            files: self.files,
            script_used_packages: self.script_used_packages,
            trace_provenance: self.trace_provenance,
            file_hashes: self.file_hashes,
        }
    }
}

/// Typed project analysis result combining dead-code and duplication outputs.
#[derive(Debug)]
pub struct ProjectAnalysisOutput {
    /// Dead-code findings with optionally retained parser artifacts.
    pub dead_code: DeadCodeAnalysisOutput,
    /// Duplication report for the same file set.
    pub duplication: duplication::DuplicationReport,
}

/// Typed project analysis result with reusable session artifacts.
#[derive(Debug)]
pub struct ProjectAnalysisArtifacts {
    /// Dead-code findings with all reusable pipeline artifacts.
    pub dead_code: DeadCodeAnalysisArtifacts,
    /// Duplication report for the same file set.
    pub duplication: duplication::DuplicationReport,
    /// The clone groups that `duplication.ignoredClones` hid from
    /// `duplication`.
    pub ignored_clone_groups: Vec<duplication::IgnoredCloneGroup>,
    /// Files skipped by each default duplication ignore pattern.
    pub default_ignore_skips: duplication::DefaultIgnoreSkips,
    /// Diff scope the run was limited to, when one was resolved.
    pub changed_files: Option<FxHashSet<PathBuf>>,
    /// Per-file source fingerprints for downstream cache invalidation.
    pub source_fingerprints: Option<FxHashMap<PathBuf, SourceFingerprint>>,
}

impl ProjectAnalysisArtifacts {
    /// Drop retained reuse-only artifacts and return the stable project output.
    #[must_use]
    pub fn into_output(self) -> ProjectAnalysisOutput {
        ProjectAnalysisOutput {
            dead_code: DeadCodeAnalysisOutput {
                results: self.dead_code.results,
                modules: self.dead_code.modules,
                files: self.dead_code.files,
            },
            duplication: self.duplication,
        }
    }
}

/// The source files that a duplication run could not read or fully parse. A
/// clone in one of them can be missing from the report.
#[derive(Debug, Default)]
pub struct DuplicationSourceProblems {
    /// Files that the run could not read.
    pub read_failures: Vec<fallow_types::extract::SourceReadFailure>,
    /// Files that did not parse cleanly.
    pub parse_degradations: Vec<fallow_types::extract::SourceParseDegradation>,
}

impl DuplicationSourceProblems {
    /// Print the diagnostics of these files to stderr and return them for
    /// `workspace_diagnostics[]`.
    #[must_use]
    pub fn report(
        &self,
        config: &fallow_config::ResolvedConfig,
    ) -> Vec<fallow_config::WorkspaceDiagnostic> {
        fallow_config::report_duplication_source_problems(
            config,
            &self.read_failures,
            &self.parse_degradations,
        )
    }
}

/// Typed duplication analysis result.
#[derive(Debug)]
pub struct DuplicationAnalysis {
    /// The clone groups after every filter, with statistics.
    pub report: duplication::DuplicationReport,
    /// Files that the built-in duplication ignores skipped, per pattern.
    pub default_ignore_skips: duplication::DefaultIgnoreSkips,
    /// The clone groups that `duplication.ignoredClones` hid from `report`.
    pub ignored_clone_groups: Vec<duplication::IgnoredCloneGroup>,
    /// The files that the run could not read or fully parse. A run that shares
    /// the parse of the dead-code analysis can leave some out, because the
    /// dead-code section states them.
    pub source_problems: DuplicationSourceProblems,
}

/// Count blocking findings before `--top` and section selection limit the lists.
///
/// Complexity counts use the same rules as `split_thresholds` after the
/// baseline filter. Invalid comments count once per finding. All views
/// report the same gate verdict and `observed` count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HealthFindingsGate {
    moderate: usize,
    high: usize,
    critical: usize,
    /// Invalid threshold comments at error level. They have no complexity band.
    pub invalid_threshold_overrides: usize,
}

/// Split a complexity violation into its per-rule `(ExceededThreshold, EffectiveSeverity)`
/// entries, omitting any dimension whose resolved rule is `Severity::Off`.
///
/// Both [`HealthFindingsGate::from_violations`] and report threshold splitting
/// call this single derivation so the pre-`--top` gate count and the post-split
/// report rows always agree, including for `Severity::Off` rules and
/// `overrides[].rules`.
pub fn for_each_split_dimension(
    violation: &fallow_output::ComplexityViolation,
    config: &ResolvedConfig,
    fail_on_findings: bool,
    mut visit: impl FnMut(
        fallow_output::ExceededThreshold,
        fallow_types::output_dead_code::EffectiveSeverity,
    ),
) {
    use fallow_config::Severity;
    use fallow_output::ExceededThreshold as Limit;
    use fallow_types::output_dead_code::EffectiveSeverity;

    let to_effective = |level: Severity| match level {
        Severity::Error => Some(EffectiveSeverity::Error),
        Severity::Warn if fail_on_findings => Some(EffectiveSeverity::Error),
        Severity::Warn => Some(EffectiveSeverity::Warn),
        Severity::Off => None,
    };

    let limit = violation.exceeded;
    let rules = config.resolve_rules_for_path(&violation.path);
    if limit.is_file_lines() {
        if let Some(effective) = to_effective(rules.complexity_file_lines) {
            visit(Limit::FileLines, effective);
        }
        return;
    }
    for (included, exceeded, level) in [
        (
            limit.includes_cyclomatic(),
            Limit::Cyclomatic,
            rules.complexity_cyclomatic,
        ),
        (
            limit.includes_cognitive(),
            Limit::Cognitive,
            rules.complexity_cognitive,
        ),
        (limit.includes_crap(), Limit::Crap, rules.complexity_crap),
    ] {
        if included && let Some(effective) = to_effective(level) {
            visit(exceeded, effective);
        }
    }
}

impl HealthFindingsGate {
    /// Count already-split blocking findings from a rendered list (used by
    /// `audit` after it adjusts gate severities, and by unit tests).
    #[must_use]
    pub fn from_findings<'a>(
        findings: impl IntoIterator<Item = &'a fallow_output::HealthFinding>,
    ) -> Self {
        let mut gate = Self::default();
        for finding in findings {
            if finding.blocks() {
                gate.record(finding.severity);
            }
        }
        gate
    }

    /// Count blocking findings from pre-split violations using the shared
    /// per-dimension rule derivation used by report threshold splitting.
    #[must_use]
    pub fn from_violations<'a>(
        violations: impl IntoIterator<Item = &'a fallow_output::ComplexityViolation>,
        config: &ResolvedConfig,
        fail_on_findings: bool,
    ) -> Self {
        use fallow_types::output_dead_code::EffectiveSeverity;

        let mut gate = Self::default();
        for violation in violations {
            for_each_split_dimension(
                violation,
                config,
                fail_on_findings,
                |_exceeded, effective| {
                    if effective == EffectiveSeverity::Error {
                        gate.record(violation.severity);
                    }
                },
            );
        }
        gate
    }

    /// Blocking complexity findings and invalid comments for the default gate.
    #[must_use]
    pub const fn blocking(&self) -> usize {
        self.moderate + self.high + self.critical + self.invalid_threshold_overrides
    }

    /// Blocking complexity findings at or above `floor`.
    #[must_use]
    pub const fn blocking_at_or_above(&self, floor: fallow_output::FindingSeverity) -> usize {
        use fallow_output::FindingSeverity::{Critical, High, Moderate};
        match floor {
            Moderate => self.moderate + self.high + self.critical,
            High => self.high + self.critical,
            Critical => self.critical,
        }
    }

    const fn record(&mut self, severity: fallow_output::FindingSeverity) {
        use fallow_output::FindingSeverity::{Critical, High, Moderate};
        match severity {
            Moderate => self.moderate += 1,
            High => self.high += 1,
            Critical => self.critical += 1,
        }
    }
}

/// Typed health analysis result shared by CLI, API, NAPI, and future embedders.
///
/// The result contract belongs at the engine boundary so downstream callers can
/// depend on a command-neutral shape.
#[derive(Debug)]
pub struct HealthAnalysisResult<GroupResolver = ()> {
    /// The assembled health report for the active run scope.
    pub report: HealthReport,
    /// Optional TypeScript semantic metadata for advisory health overlays.
    pub type_aware_meta: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Per-file branching totals, keyed by absolute path.
    ///
    /// Threshold-blind and suppression-blind, unlike `report`, which holds only
    /// units that breached a threshold. The audit compares this map across the
    /// base and head revisions; nothing else reads it, and it is not
    /// serialized, so it carries no schema version.
    pub branching_by_file: crate::health::BranchingByFile,
    /// Split facts of the changed files and of the files with a complexity
    /// finding, keyed by absolute path. The audit compares this map across
    /// the base and head revisions. It is not serialized.
    pub split_facts_by_file: crate::health::SplitFactsByFile,
    /// Per-group health output when grouping is active.
    ///
    /// `None` for the default run; `Some` for any grouped invocation. The
    /// top-level report reflects the active run scope; consumers that want
    /// per-group metrics read from `grouping.groups`.
    pub grouping: Option<HealthGrouping>,
    /// Optional grouping resolver retained by callers that need to tag findings
    /// after analysis without rediscovering ownership or package metadata.
    pub group_resolver: Option<GroupResolver>,
    /// Resolved config the run executed under.
    pub config: ResolvedConfig,
    /// Diagnostics from workspace discovery (undeclared or invalid members).
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Total wall time of the health run.
    pub elapsed: Duration,
    /// Per-phase timings, when the run measured them.
    pub timings: Option<HealthTimings>,
    /// True when the coverage gaps section produced findings.
    pub coverage_gaps_has_findings: bool,
    /// True when a coverage gap resolves to `error` for its path, with
    /// `overrides[].rules` applied. The coverage gap gate fails on this.
    pub coverage_gaps_has_error_findings: bool,
    /// True when coverage gap findings should fail the run (the gate is
    /// enforced rather than advisory).
    pub should_fail_on_coverage_gaps: bool,
    /// The changed files the run analyzed, when a changed-file set narrowed
    /// it: the files of that set that discovery kept. `None` when the run was
    /// not narrowed by changed files. Callers size a `changed-since` scope
    /// from it.
    pub changed_files_analyzed: Option<Vec<std::path::PathBuf>>,
    /// The `thresholdOverrides` rows of a run that judged every configured
    /// entry, also when `--score` leaves the rows out of `report`. `None` when
    /// the `stale-threshold-override` gate is off, and when the run analyzed
    /// only part of the project (a changed-file set, a workspace, a diff, or
    /// production mode). There an entry can match nothing only because its
    /// file was not analyzed. The gate reads this field.
    pub judged_threshold_overrides: Option<Vec<fallow_output::ThresholdOverrideState>>,
    /// Blocking findings before `--top` and section selection limit the lists.
    pub findings_gate: HealthFindingsGate,
    /// Maximum score points that unmeasured penalties can still subtract.
    pub unmeasured_score_points: f64,
}

impl<GroupResolver> HealthAnalysisResult<GroupResolver> {
    /// Drop presentation-only grouping resolver state while preserving the
    /// command-neutral health analysis payload.
    #[must_use]
    pub(crate) fn without_group_resolver(self) -> HealthAnalysisResult<()> {
        HealthAnalysisResult {
            report: self.report,
            type_aware_meta: self.type_aware_meta,
            branching_by_file: self.branching_by_file,
            split_facts_by_file: self.split_facts_by_file,
            grouping: self.grouping,
            group_resolver: None,
            config: self.config,
            workspace_diagnostics: self.workspace_diagnostics,
            elapsed: self.elapsed,
            timings: self.timings,
            coverage_gaps_has_findings: self.coverage_gaps_has_findings,
            coverage_gaps_has_error_findings: self.coverage_gaps_has_error_findings,
            should_fail_on_coverage_gaps: self.should_fail_on_coverage_gaps,
            changed_files_analyzed: self.changed_files_analyzed,
            judged_threshold_overrides: self.judged_threshold_overrides,
            findings_gate: self.findings_gate,
            unmeasured_score_points: self.unmeasured_score_points,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::project_config::{ProjectConfigOptions, config_for_project_analysis};
    use fallow_config::ProductionAnalysis;
    use fallow_types::output_format::OutputFormat;

    use super::*;

    #[test]
    fn health_analysis_result_drops_presentation_resolver() {
        let project = tempfile::tempdir().expect("temp dir");
        let project_config = config_for_project_analysis(
            project.path(),
            None,
            ProjectConfigOptions {
                output: OutputFormat::Json,
                no_cache: true,
                threads: 1,
                production_override: None,
                quiet: true,
                analysis: ProductionAnalysis::Health,
                allow_remote_extends: false,
            },
        )
        .expect("project config loads");
        let result = HealthAnalysisResult {
            report: HealthReport::default(),
            branching_by_file: crate::health::BranchingByFile::default(),
            split_facts_by_file: crate::health::SplitFactsByFile::default(),
            grouping: None,
            group_resolver: Some("resolver"),
            config: project_config.config,
            workspace_diagnostics: Vec::new(),
            elapsed: Duration::from_millis(7),
            timings: None,
            coverage_gaps_has_findings: true,
            coverage_gaps_has_error_findings: true,
            should_fail_on_coverage_gaps: true,
            type_aware_meta: None,
            changed_files_analyzed: None,
            judged_threshold_overrides: None,
            findings_gate: HealthFindingsGate::default(),
            unmeasured_score_points: 0.0,
        };

        let neutral = result.without_group_resolver();

        assert!(neutral.group_resolver.is_none());
        assert_eq!(neutral.elapsed, Duration::from_millis(7));
        assert!(neutral.coverage_gaps_has_findings);
        assert!(neutral.should_fail_on_coverage_gaps);
    }

    #[test]
    fn engine_result_surface_uses_explicit_reexports() {
        let source = include_str!("results.rs");
        let output_dead_code_wildcard = concat!("pub use fallow_types::output_dead_code::", "*");
        let results_wildcard = concat!("pub use fallow_types::results::", "*");

        assert!(!source.contains(output_dead_code_wildcard));
        assert!(!source.contains(results_wildcard));
    }
}
