//! The unused code of the base side under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::{PlannedAnalysis, ResolvedConfig, Severity};
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use crate::programmatic::AuditOptions;
use crate::programmatic::{AnalysisOptions, TypeAwareOptions, run};

/// The inputs of one base pass under the config of the base commit.
pub(super) struct BaseOwnConfigInput<'a> {
    pub(super) options: &'a AuditOptions,
    /// The analysis options of the base pass with the head config.
    pub(super) base_analysis: &'a AnalysisOptions,
    pub(super) head_root: &'a Path,
    /// The head run, for the base copy of its config file.
    pub(super) head_run: &'a crate::resolved_run::ResolvedRun,
    /// The config of the head run.
    pub(super) head_config: &'a ResolvedConfig,
    /// The config file of the head run.
    pub(super) head_config_path: Option<&'a Path>,
    pub(super) base_root: &'a Path,
    /// The changed files, spelled under `base_root`.
    pub(super) focus: Option<&'a FxHashSet<PathBuf>>,
    /// The dead-code results of the base pass with the head config.
    pub(super) base_results: &'a AnalysisResults,
}

/// The keys of the unused code of the base under the config of the base
/// commit (see
/// [`crate::audit::audit_run::AuditKeySnapshot::own_config_unused_code`]).
///
/// This second dead-code pass runs only when the change touched the config
/// file of the head run, as in `fallow audit`. It returns `None` when the
/// change did not touch it, when the base config does not load or the pass
/// fails, and when the base config turns the `unused-files` or
/// `unused-export` rule off. Then the base pass with the head config is the
/// only evidence. A finding of that pass in code that the base config ignores
/// also counts as unused under the base config (see
/// [`crate::audit::audit_run::own_config_unused_code_keys`]).
pub(super) fn base_own_config_unused_code(
    input: &BaseOwnConfigInput<'_>,
) -> Option<FxHashSet<String>> {
    let focus = input.focus?;
    let config_touched = input
        .head_config_path
        .and_then(|path| crate::audit::audit_run::config_path_under_root(path, input.head_root))
        .is_some_and(|relative| focus.contains(&input.base_root.join(relative)));
    let helper_touched = input.head_run.config().code.as_ref().is_some_and(|code| {
        code.inputs
            .modules
            .iter()
            .chain(code.inputs.files.iter())
            .any(|module| {
                crate::audit::audit_run::config_path_under_root(&module.path, input.head_root)
                    .is_some_and(|relative| focus.contains(&input.base_root.join(relative)))
            })
    });
    if !config_touched && !helper_touched {
        return None;
    }
    let base_config_path = base_copy_run(input)?.config_file().value().clone();
    let own_config = base_config_reporting_unused_code(input, base_config_path.as_deref())?;
    let analysis = AnalysisOptions {
        config_path: base_config_path,
        // A syntactic pass reports at least the unused code of a type-aware
        // pass, so it can only make fewer head findings look introduced.
        type_aware: TypeAwareOptions {
            enabled: Some(false),
            ..TypeAwareOptions::default()
        },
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
    let subanalyses =
        super::run_audit_subanalyses(&options, &analysis, super::AuditFiles::Base(Some(focus)))
            .ok()?;
    let dead_code = subanalyses.dead_code?;
    Some(crate::audit::audit_run::own_config_unused_code_keys(
        &dead_code.output.results,
        &own_config,
        input.base_results,
        input.head_config,
        &dead_code.root,
    ))
}

/// The base run with the base copy of the head config file, by the rule of
/// [`crate::resolved_run::BaseConfig::BaseCopy`]. `None` when the
/// base config does not resolve.
fn base_copy_run(input: &BaseOwnConfigInput<'_>) -> Option<crate::resolved_run::ResolvedRun> {
    crate::resolved_run::resolve_base_run(
        input.head_run,
        crate::resolved_run::BaseSide {
            root: fallow_types::sourced::Given {
                value: input.base_root.to_path_buf(),
                origin: fallow_types::sourced::Origin::ApiOption("audit.base"),
            },
            config: crate::resolved_run::BaseConfig::BaseCopy,
            cache_dir: None,
            snapshot: fallow_config::AnalysisSnapshot::Base,
        },
    )
    .ok()
}

/// The base config, when it loads and keeps both unused-code rules on.
fn base_config_reporting_unused_code(
    input: &BaseOwnConfigInput<'_>,
    base_config_path: Option<&Path>,
) -> Option<ResolvedConfig> {
    let analysis = AnalysisOptions {
        root: Some(input.base_root.to_path_buf()),
        config_path: base_config_path.map(Path::to_path_buf),
        ..input.base_analysis.clone()
    };
    let run = run::resolve_programmatic_run(&analysis, &run::ProgrammaticEntry::DeadCode).ok()?;
    let config = run::runnable(&run, PlannedAnalysis::DeadCode)
        .ok()?
        .config();
    let rules = &config.rules;
    (rules.unused_files != Severity::Off && rules.unused_exports != Severity::Off)
        .then(|| config.clone())
}
