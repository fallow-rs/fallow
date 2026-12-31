//! The unused code of the base side under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::PlannedAnalysis;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use crate::audit::audit_run::{
    OwnConfigKeys, OwnConfigPasses, own_config_type_aware_compatible, own_config_unused_code_keys,
};
use crate::programmatic::AuditOptions;
use crate::programmatic::{AnalysisOptions, TypeAwareOptions, run};
use crate::resolved_run::{
    BaseConfig, BaseSide, OwnConfigBaseRun, ResolvedRun, resolve_base_own_config_run,
};

/// The inputs of one base pass under the config of the base commit.
pub(super) struct BaseOwnConfigInput<'a> {
    pub(super) options: &'a AuditOptions,
    /// The analysis options of the base pass with the head config.
    pub(super) base_analysis: &'a AnalysisOptions,
    /// The head run, for the base copy of its config file.
    pub(super) head_run: &'a ResolvedRun,
    pub(super) base_root: &'a Path,
    /// The changed files, spelled under `base_root`.
    pub(super) focus: Option<&'a FxHashSet<PathBuf>>,
    /// The dead-code results of the base pass with the head config.
    pub(super) base_results: &'a AnalysisResults,
    /// Type-aware metadata of the base pass with the head config.
    pub(super) base_type_aware: Option<&'a fallow_types::envelope::TypeAwareMeta>,
}

/// The keys of the unused code of the base under the config of the base
/// commit (see
/// [`crate::audit::audit_run::AuditKeySnapshot::own_config_unused_code`]).
///
/// This second dead-code pass runs only when the base commit has another
/// config than the head run, as in `fallow audit`. It returns `None` when the
/// configs are equal, and when the base config does not load or the
/// pass fails. Then the base pass with the head config is the only evidence. A
/// finding of that pass in code that the base config ignores also counts as
/// unused under the base config (see
/// [`crate::audit::audit_run::own_config_unused_code_keys`]).
pub(super) fn base_own_config_unused_code(input: &BaseOwnConfigInput<'_>) -> Option<OwnConfigKeys> {
    let own = own_config_run(input)?;
    if !crate::audit::audit_run::change_touches_config(input.head_run, &own.run, input.base_root) {
        return None;
    }
    let own_config = run::runnable(&own.run, PlannedAnalysis::DeadCode)
        .ok()?
        .config();
    let syntactic = TypeAwareOptions {
        enabled: Some(false),
        ..TypeAwareOptions::default()
    };
    let own_type_aware = if input
        .base_type_aware
        .and_then(|meta| meta.identity.as_ref())
        .is_some()
    {
        TypeAwareOptions {
            require: fallow_config::TypeAwareRequire::BestEffort,
            ..input.base_analysis.type_aware.clone()
        }
    } else {
        syntactic.clone()
    };
    let run_pass = |run: &ResolvedRun, type_aware: TypeAwareOptions| {
        let analysis = AnalysisOptions {
            config_path: own.run.config_file().value().clone(),
            type_aware,
            ..input.base_analysis.clone()
        };
        let options = AuditOptions {
            analysis: analysis.clone(),
            dead_code: Some(true),
            health: Some(false),
            duplication: Some(false),
            coverage: None,
            coverage_root: None,
            ..input.options.clone()
        };
        let resolved = super::audit_section_context(&analysis).ok()?;
        let files = super::AuditFiles::Base(input.focus);
        let pass = super::AuditPass::new(&options, run, files, false);
        let subanalyses =
            super::run_audit_subanalyses_in_context(&options, &analysis, &resolved, pass).ok()?;
        let compared = resolved.compared_dead_code.into_inner().unwrap_or_default();
        Some((
            subanalyses.dead_code?,
            compared.syntactic_keys,
            compared.other_workspace_moves,
        ))
    };
    let (dead_code, syntactic_keys, other_workspace_moves) = run_pass(&own.run, own_type_aware)?;
    let (unused_code, _, _) = run_pass(&own.unused_code_run, syntactic)?;
    let own_is_type_aware = own_config_type_aware_compatible(
        input.base_type_aware,
        dead_code
            .output
            .meta
            .as_ref()
            .and_then(|meta| meta.type_aware.as_ref()),
    );
    let mut keys = own_config_unused_code_keys(
        &OwnConfigPasses {
            findings: &dead_code.output.results,
            syntactic_findings: syntactic_keys.as_ref(),
            unused_code: &unused_code.output.results,
            config: own_config,
            used_class_members: &own.base_used_class_members,
            type_aware: own_is_type_aware,
        },
        input.base_results,
        &input.head_run.config().used_class_members,
        &dead_code.root,
    );
    if !own_is_type_aware {
        keys.findings
            .extend(other_workspace_moves.into_iter().flatten());
    }
    Some(keys)
}

/// The base run of [`resolve_base_own_config_run`] in the base checkout.
/// `None` when the base config does not resolve.
fn own_config_run(input: &BaseOwnConfigInput<'_>) -> Option<OwnConfigBaseRun> {
    resolve_base_own_config_run(
        input.head_run,
        BaseSide {
            root: fallow_types::sourced::Given {
                value: input.base_root.to_path_buf(),
                origin: fallow_types::sourced::Origin::ApiOption("audit.base"),
            },
            config: BaseConfig::BaseUsage,
            cache_dir: None,
            snapshot: fallow_config::AnalysisSnapshot::Base,
        },
        true,
    )
    .ok()
}
