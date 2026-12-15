//! The audit backend of the CLI: the runners of the head side and the base
//! side of `fallow audit`.

use super::*;
use crate::audit::AuditAnalysisSelectionFlags;
use crate::audit::AuditFlags;
use fallow_engine::diff_risk::policy_witness::{PolicyEvaluator, RunPolicyEvaluator};

impl AuditBackend for CliAuditBackend<'_> {
    type Analyses = HeadAnalyses;
    type Checkout = BaseWorktree;
    type CacheKey = AuditBaseSnapshotCacheKey;
    type Error = ExitCode;

    fn explicit_config_file(&self) -> Option<&Path> {
        self.opts.config_path.as_deref()
    }

    fn policy_evaluator(&self) -> Option<Box<dyn PolicyEvaluator + '_>> {
        Some(Box::new(RunPolicyEvaluator::new(
            self.head,
            Some(self.opts.cache_dir),
        )))
    }

    fn prepare(&self) {
        // Sweep only once audit does real changed-code work. A clean tree
        // never creates or reuses a base worktree, so the no-change path stays
        // free of worktree-listing IO.
        sweep_reusable_caches_for_audit(
            self.host_root,
            self.opts.config_path.as_ref(),
            self.opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
            self.opts.flags.contains(AuditFlags::QUIET),
        );
    }

    fn run_head(&self, changed_files: &FxHashSet<PathBuf>) -> Result<HeadAnalyses, ExitCode> {
        run_audit_head_analyses(
            self.opts,
            self.head,
            self.type_aware,
            Some(self.base_ref),
            changed_files,
        )
    }

    fn create_base_checkout(
        &self,
        base_ref: &str,
        base_sha: Option<&str>,
    ) -> Result<BaseWorktree, ExitCode> {
        BaseWorktree::create(
            self.host_root,
            base_ref,
            base_sha,
            self.config_workspace_patterns(),
        )
        .ok_or_else(|| {
            use std::fmt::Write as _;
            let mut message =
                format!("could not create a temporary worktree for base ref '{base_ref}'");
            if let Some(hint) = git_env_hint::ambient_git_env_hint() {
                let _ = write!(message, "\n  hint: {hint}");
            }
            emit_input_error(&message, self.opts.output)
        })
    }

    fn run_base(
        &self,
        base_root: &Path,
        focus: Option<&FxHashSet<PathBuf>>,
    ) -> Result<HeadAnalyses, ExitCode> {
        run_audit_base_analyses(
            self.opts,
            self.base_run(),
            self.head,
            self.type_aware,
            BaseAnalysisRoots {
                host: self.host_root,
                base: base_root,
                base_ref: Some(self.base_ref),
            },
            focus,
        )
    }

    fn base_cache_key(
        &self,
        base_ref: &str,
        focus: &FxHashSet<PathBuf>,
    ) -> Result<Option<AuditBaseSnapshotCacheKey>, ExitCode> {
        audit_base_snapshot_cache_key(&self.base_key_request(base_ref, focus))
    }

    fn cached_base_sha<'k>(&self, key: &'k AuditBaseSnapshotCacheKey) -> Option<&'k str> {
        Some(key.base_sha.as_str())
    }

    fn load_cached_base(&self, key: &AuditBaseSnapshotCacheKey) -> Option<AuditKeySnapshot> {
        // A run with `--type-aware` computes its base afresh.
        if self.type_aware.cli_enabled() {
            return None;
        }
        load_cached_base_snapshot(self.opts, self.host_root, key)
    }

    fn save_cached_base(&self, key: &AuditBaseSnapshotCacheKey, snapshot: &AuditKeySnapshot) {
        if !self.type_aware.cli_enabled() {
            save_cached_base_snapshot(self.opts, self.host_root, key, snapshot);
        }
    }

    fn workspace_patterns(&self) -> Vec<String> {
        self.config_workspace_patterns().to_vec()
    }

    fn ignore_workspaces(&self) -> fallow_config::IgnoreWorkspacesMatcher {
        super::audit_ignore_workspaces(self.opts)
    }

    fn workspace_scope(
        &self,
        workspaces: &[fallow_config::WorkspaceInfo],
        ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
    ) -> Option<fallow_engine::workspace_scope::WorkspaceScope> {
        manifest_deltas::selected_workspaces(self.opts, workspaces, ignore_workspaces)
    }

    fn shared_diff(&self) -> Option<SharedDiff<'_>> {
        shared_diff()
    }
    fn early_diff_risk_rules(&self) -> Option<fallow_engine::diff_risk::DiffRiskRules<'_>> {
        if let Some(dead_code) = runs::sub_analysis(
            self.head,
            PlannedAnalysis::DeadCode,
            self.opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::DEAD_CODE),
        ) {
            return Some(fallow_engine::diff_risk::DiffRiskRules::Config(
                dead_code.config(),
            ));
        }
        if let Some(health) = runs::sub_analysis(
            self.head,
            PlannedAnalysis::Health,
            self.opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::HEALTH),
        ) {
            return Some(fallow_engine::diff_risk::DiffRiskRules::Config(
                health.config(),
            ));
        }
        if let Some(duplication) = runs::sub_analysis(
            self.head,
            PlannedAnalysis::Duplication,
            self.opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::DUPLICATION),
        ) {
            return Some(fallow_engine::diff_risk::DiffRiskRules::Config(
                duplication.config(),
            ));
        }
        None
    }

    fn run_head_with_in_memory_base(
        &self,
        input: &AuditRunInput<'_>,
    ) -> fallow_engine::audit::audit_run::InMemoryBaseResult<Self::Analyses, Self::CacheKey, ExitCode>
    {
        in_memory_base::run_head_with_in_memory_base(self, input)
    }
}
