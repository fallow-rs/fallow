//! The inputs that the base pass of `fallow audit` and its cache key share.

use crate::audit::AuditFlags;
use std::path::{Path, PathBuf};

use fallow_config::AuditGate;
use rustc_hash::FxHashSet;

use super::cache::BaseKeyRequest;
use super::{AuditArtifacts, AuditOptions};

/// The inputs of the base pass that do not depend on the base worktree. The
/// cache key is computed before the worktree exists, so the base pass and the
/// key both read this value.
pub(super) struct BaseRunInputs {
    /// The config file of the head run. The base pass loads the same file.
    pub(super) config_path: Option<PathBuf>,
    /// The coverage inputs of the base pass.
    pub(super) coverage: fallow_engine::audit::audit_run::BaseCoverageInputs,
}

impl BaseRunInputs {
    pub(super) fn resolve(opts: &AuditOptions<'_>) -> Self {
        Self {
            config_path: opts
                .config_path
                .clone()
                .or_else(|| fallow_engine::project_config::find_config_file(opts.root)),
            coverage: fallow_engine::audit::audit_run::base_coverage_inputs(
                opts.root,
                opts.coverage,
                opts.coverage_root,
            ),
        }
    }

    /// Build the `AuditOptions` of a base pass at `base_root`.
    #[expect(
        clippy::ref_option,
        reason = "AuditOptions.config_path is &Option<PathBuf>; the borrow is stored into the returned struct"
    )]
    pub(super) fn options<'a>(
        &'a self,
        opts: &AuditOptions<'a>,
        base_root: &'a Path,
        config_path: &'a Option<PathBuf>,
        base_cache_dir: &'a Path,
    ) -> AuditOptions<'a> {
        AuditOptions {
            root: base_root,
            config_path,
            cache_dir: base_cache_dir,
            output: opts.output,
            json_style: opts.json_style,
            flags: fallow_types::flag_set!(AuditFlags {
                NO_CACHE: opts.flags.contains(AuditFlags::NO_CACHE),
                QUIET: true,
                ALLOW_REMOTE_EXTENDS: opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
                PRODUCTION: opts.flags.contains(AuditFlags::PRODUCTION),
                FILE_LINES_CHECK: opts.flags.contains(AuditFlags::FILE_LINES_CHECK),
                INCLUDE_ENTRY_EXPORTS: opts.flags.contains(AuditFlags::INCLUDE_ENTRY_EXPORTS),
                SHOW_CASCADE: opts.flags.contains(AuditFlags::SHOW_CASCADE),
                // Base styling keys keep opt-in `rules.css-* = error` gated on
                // introduced findings only; the base snapshot is cached.
                CSS: opts.flags.contains(AuditFlags::CSS),
                CSS_DEEP: opts.flags.contains(AuditFlags::CSS_DEEP),
            }),
            threads: opts.threads,
            changed_since: None,
            production_dead_code: opts.production_dead_code,
            production_health: opts.production_health,
            production_duplication: opts.production_duplication,
            workspace: opts.workspace,
            changed_workspaces: None,
            group_by: opts.group_by,
            dead_code_baseline: None,
            health_baseline: None,
            duplication_baseline: None,
            health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
            max_crap: opts.max_crap,
            coverage: self.coverage.coverage.as_deref(),
            coverage_root: self.coverage.coverage_root.as_deref(),
            gate: AuditGate::All,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: super::FailOnFindings::Off,
            fail_on_weakening: super::WeakeningGate::default(),
            analyses: opts.analyses,
            runtime_coverage: None,
            min_invocations_hot: opts.min_invocations_hot,
            mutation_report: None,
            max_decisions: 4,
            mark_viewed: &[],
            walkthrough_file: None,
            critical_entries: &[],
            config_approvals: &[],
            // Deliberately unscoped: the base pass runs in another worktree whose
            // path spelling differs, so a head-root scope would narrow the base
            // focus to empty and misattribute everything as introduced. The head
            // pass is already scope-narrowed; a full base snapshot joins correctly
            // against it.
            scope: None,
        }
    }
}

impl AuditArtifacts<'_> {
    /// The cache key inputs of the base pass for `base_ref` and the changed
    /// files `focus`.
    pub(super) fn base_key_request<'b>(
        &'b self,
        base_ref: &'b str,
        focus: &'b FxHashSet<PathBuf>,
    ) -> BaseKeyRequest<'b> {
        BaseKeyRequest {
            opts: self.opts,
            host_root: self.host_root,
            base_run: self.base_run(),
            base_ref,
            changed_files: focus,
            workspace_patterns: self.config_workspace_patterns(),
            head: self.head,
            type_aware: self.type_aware,
        }
    }
}

#[cfg(test)]
#[path = "audit_base_run_tests.rs"]
pub(super) mod tests;
