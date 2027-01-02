//! Comparison policy for typed reports and hosts that retain analysis artifacts.

use super::*;
use crate::audit::audit_run::{
    AuditKeySnapshot, BaseCheckout, BaseReuseOptions, InMemoryBaseResult, SharedDiff,
};
use crate::resolved_run::{BaseSide, ResolveError, resolve_base_run_with_head_decisions};

/// Changed paths spelled under the checkout that owns them. Every head
/// has a change set. A base can need a full pass if remapping fails.
#[derive(Clone, Copy)]
pub enum AuditFiles<'a> {
    /// Files changed in the working tree or staged checkout.
    Head(&'a FxHashSet<PathBuf>),
    /// Focus for a base checkout, including pre-rename paths.
    Base(Option<&'a FxHashSet<PathBuf>>),
}

impl<'a> AuditFiles<'a> {
    /// Paths for detectors that can focus on the change.
    #[must_use]
    pub const fn focus(self) -> Option<&'a FxHashSet<PathBuf>> {
        match self {
            Self::Head(files) => Some(files),
            Self::Base(files) => files,
        }
    }

    /// The revision used for config diagnostics.
    #[must_use]
    pub const fn snapshot(self) -> fallow_config::AnalysisSnapshot {
        match self {
            Self::Head(_) => fallow_config::AnalysisSnapshot::Current,
            Self::Base(_) => fallow_config::AnalysisSnapshot::Base,
        }
    }
}

/// The analysis plan for one checkout. Both sides use the head selection.
#[derive(Clone, Copy)]
pub struct AuditPass<'a> {
    /// Resolved configuration for this checkout.
    pub run: &'a ResolvedRun,
    /// Revision and file selection.
    pub files: AuditFiles<'a>,
    /// Compatible passes can reuse the same file walk and parse.
    pub plan: crate::programmatic::CombinedPlan,
}

impl<'a> AuditPass<'a> {
    /// Compute the schedule from the effective options and production modes.
    #[must_use]
    pub fn new(
        options: &AuditOptions,
        run: &'a ResolvedRun,
        files: AuditFiles<'a>,
        retain_modules: bool,
    ) -> Self {
        Self {
            run,
            files,
            plan: crate::programmatic::CombinedPlan::audit_side(
                run.production_modes(),
                options.dead_code != Some(false),
                options.duplication != Some(false),
                retain_modules || options.health != Some(false),
                files.snapshot(),
            ),
        }
    }
}

/// Storage and artifact needs of the host. Selection, base resolution,
/// comparison, scope and policy evaluation belong to the engine.
pub trait AuditHost: Sync {
    /// Reports or retained artifacts used to construct comparison keys.
    type Analyses: AuditAnalyses + Send;
    /// Keeps the base directory alive during analysis.
    type Checkout: BaseCheckout + Send;
    /// Identity of a reusable base snapshot.
    type CacheKey: Send + Sync;
    /// Failure reported by this host.
    type Error: Send;

    /// Run the scheduled passes and retain the host's report data.
    ///
    /// # Errors
    ///
    /// Returns the first analysis failure.
    fn analyze(&self, pass: AuditPass<'_>) -> Result<Self::Analyses, Self::Error>;

    /// Root and cache location inside the base checkout.
    fn base_side(&self, root: &Path) -> BaseSide;

    /// Translate a resolution failure into the host's diagnostics.
    fn resolve_error(&self, error: &ResolveError) -> Self::Error;

    /// Materialize a checkout on a cache miss.
    ///
    /// # Errors
    ///
    /// Returns an error when the checkout cannot be created.
    fn create_base_checkout(
        &self,
        base_ref: &str,
        sha: Option<&str>,
    ) -> Result<Self::Checkout, Self::Error>;

    /// Sweep stale caches only for comparisons that need a base.
    fn prepare(&self) {}

    /// Identify a stored comparison, if this host has a snapshot cache.
    ///
    /// # Errors
    ///
    /// Returns an error when a cache input cannot be read.
    fn base_cache_key(
        &self,
        _base_ref: &str,
        _focus: &FxHashSet<PathBuf>,
    ) -> Result<Option<Self::CacheKey>, Self::Error> {
        Ok(None)
    }
    /// Full commit ID for a cached revision.
    fn cached_base_sha<'k>(&self, _key: &'k Self::CacheKey) -> Option<&'k str> {
        None
    }
    /// Read a stored snapshot.
    fn load_cached_base(&self, _key: &Self::CacheKey) -> Option<AuditKeySnapshot> {
        None
    }
    /// Store the keys for a completed base pass.
    fn save_cached_base(&self, _key: &Self::CacheKey, _snapshot: &AuditKeySnapshot) {}
    /// Diff shared with other reports in the same process.
    fn shared_diff(&self) -> Option<SharedDiff<'_>> {
        None
    }
    /// Diff that narrows the inherited dead-code findings.
    fn finding_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.shared_diff().map(|diff| diff.index)
    }
    /// Reuse captured artifacts for an edit-only comparison.
    ///
    /// # Errors
    ///
    /// Returns an error when analysis fails during capture.
    fn run_head_with_in_memory_base(
        &self,
        _input: &AuditRunInput<'_>,
    ) -> InMemoryBaseResult<Self::Analyses, Self::CacheKey, Self::Error> {
        Ok(None)
    }
}

/// An audit with resolved options and a host that needs comparison artifacts.
pub struct PreparedAudit<'a, H> {
    /// Options after applying config defaults.
    pub options: &'a AuditOptions,
    /// The resolved head run, including the production modes.
    pub head: &'a ResolvedRun,
    /// Storage and report adapter.
    pub host: &'a H,
    /// Analysis root, which can differ from the host checkout for staged files.
    pub root: &'a Path,
    /// Cache excluded from changed-file comparison.
    pub cache_dir: &'a Path,
    /// The commit that the run compares with.
    pub base_ref: &'a str,
    /// Additional inherited revisions.
    pub inherited_base_refs: &'a [String],
    /// Scope after applying host path restrictions.
    pub changed_files: FxHashSet<PathBuf>,
    /// The changed files before the path restriction, when there is one.
    pub unscoped_changed_files: Option<FxHashSet<PathBuf>>,
    /// Keep modules for additional reports even when health is disabled.
    pub retain_modules: bool,
    /// Include the merge base SHA in the rendered report.
    pub include_base_sha: bool,
    /// The changes that block the reuse of the head run as the base. See
    /// [`compares_markdown_css`] for the Markdown check.
    pub base_reuse: BaseReuseOptions,
}

/// Whether the base comparison must read each changed `.md` file as a source
/// of CSS class names, when the project has a stylesheet.
#[must_use]
pub fn compares_markdown_css<'p>(
    css_enabled: bool,
    changed_files: impl IntoIterator<Item = &'p PathBuf>,
) -> bool {
    css_enabled
        && changed_files
            .into_iter()
            .any(|path| has_extension(path, &["md"]))
}

/// Whether the health run discovers a file that can hold CSS classes. This
/// walks the project.
#[must_use]
pub fn has_stylesheet(head: &ResolvedRun) -> bool {
    matches!(head.analysis(PlannedAnalysis::Health), AnalysisSlot::Runs(run)
    if run.walk_files().files().iter().any(|file| {
        has_extension(
            &file.path,
            &["css", "scss", "sass", "less", "vue", "svelte", "astro"],
        )
    }))
}

fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| wanted.contains(&extension))
}

impl<H: AuditHost> AuditRequest for PreparedAudit<'_, H> {
    type Output = Result<AuditComparisonRun<H::Analyses>, H::Error>;

    fn execute(mut self) -> Self::Output {
        let root = self.root;
        let base = self.base_ref;
        let input = AuditRunInput {
            root,
            base_ref: base,
            cache_dir: Some(self.cache_dir),
            gate: self.options.gate.unwrap_or_default(),
            worsened: self.options.worsened.unwrap_or_default(),
            fail_on_findings: self.options.fail_on_findings.unwrap_or(false),
            gate_test_files: self.options.gate_test_files.unwrap_or(false),
            changed_files: std::mem::take(&mut self.changed_files),
            unscoped_changed_files: self.unscoped_changed_files.take(),
            inherited_base_refs: self.inherited_base_refs,
            base_reuse: self.base_reuse,
        };
        std::thread::scope(|scope| {
            let head = scope.spawn(|| repo_refs::short_head_sha(root));
            let merge_base = self
                .include_base_sha
                .then(|| scope.spawn(|| repo_refs::short_merge_base(root, base)));
            let comparison = crate::audit::audit_run::run(&self, input);
            let head_sha = head.join().unwrap_or(None);
            let base_sha = merge_base.and_then(|worker| worker.join().unwrap_or(None));
            Ok(AuditComparisonRun {
                comparison: comparison?,
                head_sha,
                base_sha,
            })
        })
    }
}

impl<H: AuditHost> AuditBackend for PreparedAudit<'_, H> {
    type Analyses = H::Analyses;
    type Checkout = H::Checkout;
    type CacheKey = H::CacheKey;
    type Error = H::Error;

    fn run_head(&self, changed_files: &FxHashSet<PathBuf>) -> Result<Self::Analyses, Self::Error> {
        self.host.analyze(AuditPass::new(
            self.options,
            self.head,
            AuditFiles::Head(changed_files),
            self.retain_modules,
        ))
    }

    fn run_base(
        &self,
        root: &Path,
        focus: Option<&FxHashSet<PathBuf>>,
    ) -> Result<Self::Analyses, Self::Error> {
        let run = resolve_base_run_with_head_decisions(self.head, self.host.base_side(root))
            .map_err(|error| self.host.resolve_error(&error))?;
        self.host.analyze(AuditPass::new(
            self.options,
            &run,
            AuditFiles::Base(focus),
            self.retain_modules,
        ))
    }

    fn explicit_config_file(&self) -> Option<&Path> {
        self.options.analysis.config_path.as_deref()
    }

    fn policy_evaluator(
        &self,
    ) -> Option<Box<dyn crate::diff_risk::policy_witness::PolicyEvaluator + '_>> {
        Some(Box::new(
            crate::diff_risk::policy_witness::RunPolicyEvaluator::new(
                self.head,
                Some(self.cache_dir),
            ),
        ))
    }

    fn has_changed_markdown_source(&self, changed: &FxHashSet<PathBuf>) -> bool {
        [
            PlannedAnalysis::DeadCode,
            PlannedAnalysis::Duplication,
            PlannedAnalysis::Health,
        ]
        .into_iter()
        .any(|kind| {
            let AnalysisSlot::Runs(run) = self.head.analysis(kind) else {
                return false;
            };
            let pages = &run.config().markdown_sources;
            !pages.is_empty() && changed.iter().any(|path| pages.rule(path).is_some())
        })
    }

    fn has_changed_code_config_glob(&self, changed: &FxHashSet<PathBuf>) -> bool {
        crate::diff_risk::head_code_touched_by(
            self.head.config().code.as_ref(),
            self.head.root().value(),
            changed,
        )
    }

    fn has_stylesheet(&self) -> bool {
        has_stylesheet(self.head)
    }

    fn early_diff_risk_rules(&self) -> Option<crate::diff_risk::DiffRiskRules<'_>> {
        self.config().map(crate::diff_risk::DiffRiskRules::Config)
    }

    fn workspace_patterns(&self) -> Vec<String> {
        self.config()
            .map_or_default(|config| config.workspace_patterns.clone())
    }

    fn ignore_workspaces(&self) -> fallow_config::IgnoreWorkspacesMatcher {
        self.config()
            .map_or_default(|config| config.ignore_workspaces.clone())
    }

    fn workspace_scope(
        &self,
        workspaces: &[fallow_config::WorkspaceInfo],
        ignore: &fallow_config::IgnoreWorkspacesMatcher,
    ) -> Option<crate::workspace_scope::WorkspaceScope> {
        let analysis = &self.options.analysis;
        crate::workspace_scope::resolve_workspace_scope(
            self.root,
            analysis.workspace.as_deref(),
            analysis.changed_workspaces.as_deref(),
            workspaces,
            ignore,
        )
        .ok()
        .flatten()
    }

    fn prepare(&self) {
        self.host.prepare();
    }
    fn create_base_checkout(
        &self,
        base_ref: &str,
        sha: Option<&str>,
    ) -> Result<H::Checkout, H::Error> {
        self.host.create_base_checkout(base_ref, sha)
    }
    fn base_cache_key(
        &self,
        base_ref: &str,
        focus: &FxHashSet<PathBuf>,
    ) -> Result<Option<H::CacheKey>, H::Error> {
        self.host.base_cache_key(base_ref, focus)
    }
    fn cached_base_sha<'k>(&self, key: &'k H::CacheKey) -> Option<&'k str> {
        self.host.cached_base_sha(key)
    }
    fn load_cached_base(&self, key: &H::CacheKey) -> Option<AuditKeySnapshot> {
        self.host.load_cached_base(key)
    }
    fn save_cached_base(&self, key: &H::CacheKey, snapshot: &AuditKeySnapshot) {
        self.host.save_cached_base(key, snapshot);
    }
    fn shared_diff(&self) -> Option<SharedDiff<'_>> {
        self.host.shared_diff()
    }
    fn finding_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.host.finding_diff()
    }
    fn run_head_with_in_memory_base(
        &self,
        input: &AuditRunInput<'_>,
    ) -> InMemoryBaseResult<H::Analyses, H::CacheKey, H::Error> {
        self.host.run_head_with_in_memory_base(input)
    }
    fn config_approvals(&self) -> &[crate::diff_risk::approvals::ScopedConfigApproval] {
        &self.options.config_approvals
    }
}

impl<H> PreparedAudit<'_, H> {
    fn config(&self) -> Option<&ResolvedConfig> {
        [
            (PlannedAnalysis::DeadCode, self.options.dead_code),
            (PlannedAnalysis::Health, self.options.health),
            (PlannedAnalysis::Duplication, self.options.duplication),
        ]
        .into_iter()
        .find_map(|(kind, enabled)| match self.head.analysis(kind) {
            AnalysisSlot::Runs(run) if enabled != Some(false) => Some(run.config()),
            _ => None,
        })
    }
}
