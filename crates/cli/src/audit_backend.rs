//! CLI storage and retained reports for the programmatic audit.
use super::*;
use fallow_engine::audit::audit_run::BaseReuseOptions;
use fallow_engine::programmatic::{self, AuditFiles, AuditHost, AuditPass, PreparedAudit};

impl AuditOptions<'_> {
    pub(super) fn engine_options(&self) -> programmatic::AuditOptions {
        let flags = self.analyses.flags;
        programmatic::AuditOptions {
            analysis: programmatic::AnalysisOptions {
                root: Some(self.root.to_owned()),
                config_path: self.config_path.clone(),
                workspace: self.workspace.map(<[_]>::to_vec),
                changed_workspaces: self.changed_workspaces.map(str::to_owned),
                ..Default::default()
            },
            dead_code: Some(flags.contains(AuditAnalysisSelectionFlags::DEAD_CODE)),
            health: Some(flags.contains(AuditAnalysisSelectionFlags::HEALTH)),
            duplication: Some(flags.contains(AuditAnalysisSelectionFlags::DUPLICATION)),
            gate: Some(self.gate),
            worsened: Some(self.worsened),
            fail_on_findings: Some(self.fail_on_findings.is_on()),
            gate_test_files: Some(self.flags.contains(AuditFlags::GATE_TEST_FILES)),
            config_approvals: self.config_approvals.to_vec(),
            ..Default::default()
        }
    }
}

impl AuditArtifacts<'_> {
    pub(super) fn prepared<'a>(
        &'a self,
        options: &'a programmatic::AuditOptions,
        (changed_files, unscoped_changed_files): (FxHashSet<PathBuf>, Option<FxHashSet<PathBuf>>),
        base_commit: &'a str,
        inherited_base_refs: &'a [String],
    ) -> PreparedAudit<'a, Self> {
        let compare_markdown_css = programmatic::compares_markdown_css(
            self.opts
                .analyses
                .flags
                .contains(AuditAnalysisSelectionFlags::HEALTH)
                && self.opts.flags.contains(AuditFlags::CSS),
            unscoped_changed_files.as_ref().unwrap_or(&changed_files),
        );
        PreparedAudit {
            options,
            head: self.head,
            host: self,
            root: self.opts.root,
            cache_dir: self.opts.cache_dir,
            base_ref: base_commit,
            inherited_base_refs,
            changed_files,
            unscoped_changed_files,
            include_base_sha: true,
            retain_modules: self.opts.flags.contains(AuditFlags::BRIEF),
            base_reuse: BaseReuseOptions {
                compare_line_counts: self.opts.flags.contains(AuditFlags::FILE_LINES_CHECK)
                    || self.opts.health_baseline.is_some(),
                compare_markdown_css,
            },
        }
    }
}

impl AuditHost for AuditArtifacts<'_> {
    type Analyses = HeadAnalyses;
    type Checkout = BaseWorktree;
    type CacheKey = AuditBaseSnapshotCacheKey;
    type Error = ExitCode;

    fn base_side(&self, root: &Path) -> fallow_engine::resolved_run::BaseSide {
        runs::worktree_side(
            root,
            "--base",
            fallow_engine::resolved_run::BaseConfig::HeadOnly,
            self.opts.flags.contains(AuditFlags::NO_CACHE),
        )
    }

    fn resolve_error(&self, error: &fallow_engine::resolved_run::ResolveError) -> ExitCode {
        emit_input_error(
            &crate::cli_production::resolve_error_message(error, self.opts.root, None),
            self.opts.output,
        )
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

    fn analyze(&self, pass: AuditPass<'_>) -> Result<HeadAnalyses, ExitCode> {
        if let AuditFiles::Head(files) = pass.files {
            return run_audit_head_analyses(
                self.opts,
                HeadPass {
                    run: pass.run,
                    plan: pass.plan,
                    changed_files: files,
                },
                self.type_aware,
                Some(self.base_ref),
            );
        }
        let base_root = pass.run.root().value().as_path();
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
            pass,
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
        if self.type_aware.cli_enabled() {
            return;
        }
        let Some(installed) = fallow_engine::installed_reads::installed_context_record() else {
            return;
        };
        save_cached_base_snapshot(self.opts, self.host_root, key, snapshot, installed);
    }

    fn shared_diff(&self) -> Option<SharedDiff<'_>> {
        shared_diff()
    }
    fn run_head_with_in_memory_base(
        &self,
        input: &AuditRunInput<'_>,
    ) -> fallow_engine::audit::audit_run::InMemoryBaseResult<Self::Analyses, Self::CacheKey, ExitCode>
    {
        in_memory_base::run_head_with_in_memory_base(self, input)
    }
}
