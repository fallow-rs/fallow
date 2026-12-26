//! Shared client for Fallow's optional TypeScript semantic companion.
//!
//! This module is the single Rust owner of semantic requests, response
//! validation, reconciliation, binary discovery, and subprocess lifecycle.
//! Protocol adapters may map options and render results, but must not duplicate
//! these responsibilities.

mod client;
use fallow_engine::type_aware_manifest as manifest;
#[cfg(feature = "mutation")]
mod mutant_typecheck;
#[cfg(feature = "mutation")]
pub mod mutation;
mod transport;

use fallow_engine::session::AnalysisSession;
use fallow_types::envelope::TypeAwareMeta;
use fallow_types::results::AnalysisResults;
use fallow_types::semantic::SemanticCompleteness;

use fallow_engine::programmatic::TypeAwareOptions;
use fallow_output::ProgrammaticError;
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{RuleSet, Selector};

pub use client::{
    SemanticCouplingOutcome, SemanticDeadCodeOutcome, SemanticInspectOutcome,
    discard_unverified_semantic_candidates, inspect_symbol, merge_semantic_identity,
    merge_type_aware_meta, refine_dead_code_results, refine_dead_code_results_in_session,
    symbol_impact, trace_symbol, type_coupling,
};
#[cfg(feature = "mutation")]
pub use mutant_typecheck::typecheck_mutants;
pub use transport::{
    TypeAwareError, TypeAwareFileChanges, TypeAwareOutcome, TypeAwareSession, TypeAwareStatus,
    WarmTypeAwarePool, WarmTypeAwarePoolLimits, discover_companion, effective_run_external_code,
    install_session_pool, set_run_external_code, status, terminate_active_type_aware_sidecars,
};

/// Backend family that the companion uses when no selection is set.
pub const DEFAULT_BACKEND_FAMILY: &str = manifest::BACKEND_FAMILY;

/// Refine a programmatic dead-code result through the shared semantic client.
///
/// The shared client always produces a conservative typed result. This
/// compatibility adapter stages that result on a clone so complete-mode errors
/// preserve the caller's pre-existing mutation contract. CLI adapters call the
/// shared result function directly, render the conservative result, and apply
/// their exit policy afterwards.
pub fn refine_programmatic_dead_code(
    options: &TypeAwareOptions,
    filters: &Selection<RuleSet>,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
) -> Result<Option<TypeAwareMeta>, ProgrammaticError> {
    refine_for_report(options, filters, session, results, false)
}

/// Include health coupling in the same checker request as the dead-code queries.
pub fn refine_audit(
    options: &TypeAwareOptions,
    filters: &Selection<RuleSet>,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
) -> Result<Option<TypeAwareMeta>, ProgrammaticError> {
    refine_for_report(options, filters, session, results, true)
}

fn refine_for_report(
    options: &TypeAwareOptions,
    filters: &Selection<RuleSet>,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
    coupling: bool,
) -> Result<Option<TypeAwareMeta>, ProgrammaticError> {
    if !options.requested() {
        return Ok(None);
    }

    let DeadCodeCapabilityScope {
        include_symbol_use,
        include_api_surface,
    } = dead_code_capability_scope(filters, &session.config().rules);
    let entry_points = fallow_engine::list_inventory::collect_entry_points(
        session.config(),
        session.files(),
        session.workspaces(),
        None,
    )
    .into_iter()
    .map(|entry| entry.path)
    .collect::<Vec<_>>();

    if options.require != fallow_config::TypeAwareRequire::Complete {
        let outcome = refine_configured_dead_code_results(
            session.config(),
            results,
            &options.projects,
            &entry_points,
            include_symbol_use,
            include_api_surface,
            coupling,
        )
        .map_err(|error| programmatic_semantic_error(&error))?;
        return Ok(outcome.map(|outcome| {
            let mut meta = outcome.type_aware.meta;
            meta.type_coupling = outcome.type_coupling;
            meta
        }));
    }

    let mut refined_results = results.clone();
    let outcome = match refine_configured_dead_code_results(
        session.config(),
        &mut refined_results,
        &options.projects,
        &entry_points,
        include_symbol_use,
        include_api_surface,
        false,
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            client::discard_unverified_semantic_candidates(results);
            return Err(programmatic_semantic_error(&error));
        }
    };
    let Some(outcome) = outcome else {
        client::discard_unverified_semantic_candidates(results);
        return Ok(None);
    };
    let meta = outcome.type_aware.meta;
    if meta
        .identity
        .as_ref()
        .is_some_and(|identity| identity.completeness != SemanticCompleteness::Complete)
    {
        client::discard_unverified_semantic_candidates(results);
        return Err(programmatic_semantic_error(&TypeAwareError::from(
            "type-aware completeness is required, but the semantic result was incomplete"
                .to_string(),
        )));
    }
    *results = refined_results;
    Ok(Some(meta))
}

/// Refine a programmatic result through an explicitly owned semantic session.
pub fn refine_programmatic_dead_code_in_session(
    semantic_session: &mut TypeAwareSession,
    changes: Option<&TypeAwareFileChanges>,
    options: &TypeAwareOptions,
    filters: &Selection<RuleSet>,
    session: &AnalysisSession,
    results: &mut AnalysisResults,
) -> Result<Option<TypeAwareMeta>, ProgrammaticError> {
    if !options.requested() {
        return Ok(None);
    }
    let DeadCodeCapabilityScope {
        include_symbol_use,
        include_api_surface,
    } = dead_code_capability_scope(filters, &session.config().rules);
    let entry_points = fallow_engine::list_inventory::collect_entry_points(
        session.config(),
        session.files(),
        session.workspaces(),
        None,
    )
    .into_iter()
    .map(|entry| entry.path)
    .collect::<Vec<_>>();
    let mut refined_results = results.clone();
    let outcome = match refine_configured_dead_code_results_in_session(
        semantic_session,
        changes,
        session.config(),
        &mut refined_results,
        &options.projects,
        &entry_points,
        include_symbol_use,
        include_api_surface,
        false,
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            client::discard_unverified_semantic_candidates(results);
            return Err(programmatic_semantic_error(&error));
        }
    };
    let Some(outcome) = outcome else {
        client::discard_unverified_semantic_candidates(results);
        return Ok(None);
    };
    let meta = outcome.type_aware.meta;
    if options.require == fallow_config::TypeAwareRequire::Complete
        && meta
            .identity
            .as_ref()
            .is_some_and(|identity| identity.completeness != SemanticCompleteness::Complete)
    {
        client::discard_unverified_semantic_candidates(results);
        return Err(programmatic_semantic_error(&TypeAwareError::from(
            "type-aware completeness is required, but the semantic result was incomplete"
                .to_string(),
        )));
    }
    *results = refined_results;
    Ok(Some(meta))
}

/// Refine dead-code results and reapply project finding exclusions after the
/// semantic stage has finished adding or updating findings.
#[expect(
    clippy::too_many_arguments,
    reason = "semantic refinement keeps requested capability families explicit"
)]
pub fn refine_configured_dead_code_results(
    config: &fallow_config::ResolvedConfig,
    results: &mut AnalysisResults,
    projects: &[std::path::PathBuf],
    entry_points: &[std::path::PathBuf],
    include_symbol_use: bool,
    include_private_type_leaks: bool,
    include_type_coupling: bool,
) -> Result<Option<SemanticDeadCodeOutcome>, TypeAwareError> {
    refine_configured_dead_code_results_with_signatures(
        config,
        results,
        projects,
        entry_points,
        include_symbol_use,
        include_private_type_leaks,
        include_type_coupling,
        None,
    )
}

/// [`refine_configured_dead_code_results`] that, with
/// `public_signature_entry_points`, also asks the same batch for the
/// signature fingerprint of each export of those entry points, for the review
/// brief.
#[expect(
    clippy::too_many_arguments,
    reason = "semantic refinement keeps requested capability families explicit"
)]
pub fn refine_configured_dead_code_results_with_signatures(
    config: &fallow_config::ResolvedConfig,
    results: &mut AnalysisResults,
    projects: &[std::path::PathBuf],
    entry_points: &[std::path::PathBuf],
    include_symbol_use: bool,
    include_private_type_leaks: bool,
    include_type_coupling: bool,
    public_signature_entry_points: Option<&[std::path::PathBuf]>,
) -> Result<Option<SemanticDeadCodeOutcome>, TypeAwareError> {
    let coupling_entry_points = include_type_coupling
        .then(|| fallow_engine::project_analysis::configured_api_entry_paths(config))
        .flatten();
    let outcome = refine_dead_code_results(
        &config.root,
        results,
        projects,
        entry_points,
        include_symbol_use,
        include_private_type_leaks,
        include_type_coupling.then(|| coupling_entry_points.as_deref().unwrap_or(entry_points)),
        public_signature_entry_points,
        config.production(),
        config.type_aware.unresolved_types,
    )?;
    fallow_engine::dead_code::stamp_missing_finding_ids(results, &config.root);
    fallow_engine::dead_code::filter_configured_ignored_findings(results, config);
    Ok(outcome)
}

/// Refine dead-code results through a persistent semantic session and reapply
/// project finding exclusions after reconciliation.
#[expect(
    clippy::too_many_arguments,
    reason = "semantic refinement keeps requested capability families explicit"
)]
pub fn refine_configured_dead_code_results_in_session(
    semantic_session: &mut TypeAwareSession,
    changes: Option<&TypeAwareFileChanges>,
    config: &fallow_config::ResolvedConfig,
    results: &mut AnalysisResults,
    projects: &[std::path::PathBuf],
    entry_points: &[std::path::PathBuf],
    include_symbol_use: bool,
    include_private_type_leaks: bool,
    include_type_coupling: bool,
) -> Result<Option<SemanticDeadCodeOutcome>, TypeAwareError> {
    let coupling_entry_points = include_type_coupling
        .then(|| fallow_engine::project_analysis::configured_api_entry_paths(config))
        .flatten();
    let outcome = refine_dead_code_results_in_session(
        semantic_session,
        changes,
        &config.root,
        results,
        projects,
        entry_points,
        include_symbol_use,
        include_private_type_leaks,
        include_type_coupling.then(|| coupling_entry_points.as_deref().unwrap_or(entry_points)),
        config.production(),
        config.type_aware.unresolved_types,
    )?;
    fallow_engine::dead_code::stamp_missing_finding_ids(results, &config.root);
    fallow_engine::dead_code::filter_configured_ignored_findings(results, config);
    Ok(outcome)
}

/// Analyze type coupling with the API entry points of `config`.
///
/// # Errors
///
/// Returns an error when the type-coupling query fails, also when
/// `typeAware.apiEntryPoints` selects more files than one query accepts.
pub fn configured_type_coupling(
    root: &std::path::Path,
    config: &fallow_config::ResolvedConfig,
    projects: &[std::path::PathBuf],
) -> Result<SemanticCouplingOutcome, TypeAwareError> {
    let entry_points =
        fallow_engine::project_analysis::configured_api_entry_paths(config).unwrap_or_default();
    type_coupling(
        root,
        projects,
        &entry_points,
        config.type_aware.unresolved_types,
    )
}

fn programmatic_semantic_error(error: &TypeAwareError) -> ProgrammaticError {
    ProgrammaticError::new(error.to_string(), 2)
        .with_code(if error.is_sidecar_not_found() {
            fallow_engine::programmatic::gates::semantic::SIDECAR_NOT_FOUND
        } else {
            "FALLOW_TYPE_AWARE_FAILED"
        })
        .with_context("analysis.typeAware")
}

/// Semantic capability families a programmatic dead-code refinement requests.
struct DeadCodeCapabilityScope {
    include_symbol_use: bool,
    include_api_surface: bool,
}

/// Derive the capability families a refinement request needs.
///
/// With no filters active, `ApiSurface` follows the resolved
/// `private-type-leaks` severity so a disabled rule never triggers sidecar
/// API-surface work (issue #2218). With filters active, only the explicitly
/// requested families are included; an explicit `private_type_leaks` filter
/// requests `ApiSurface` regardless of severity because hosts activate the
/// opt-in rule for that filter.
fn dead_code_capability_scope(
    filters: &Selection<RuleSet>,
    rules: &fallow_config::RulesConfig,
) -> DeadCodeCapabilityScope {
    let selected = filters.selected();
    DeadCodeCapabilityScope {
        include_symbol_use: [
            Selector::UnusedExports,
            Selector::UnusedTypes,
            Selector::UnusedClassMembers,
            Selector::TestOnlyExports,
            Selector::StaleSuppressions,
        ]
        .into_iter()
        .any(|selector| selected.includes(selector)),
        include_api_surface: selected.includes(Selector::PrivateTypeLeaks)
            && (matches!(filters, Selection::Only(_))
                || rules.private_type_leaks != fallow_config::Severity::Off),
    }
}

#[cfg(test)]
mod tests {
    use fallow_config::{RulesConfig, Severity};

    use super::{dead_code_capability_scope, refine_configured_dead_code_results};
    use fallow_types::finding_filter_set::Selection;
    use fallow_types::rules::Selector;

    fn config_with_api_entry_points(
        root: &std::path::Path,
        patterns: &[&str],
    ) -> fallow_config::ResolvedConfig {
        let mut config = fallow_config::FallowConfig::default();
        config.type_aware.api_entry_points = patterns
            .iter()
            .map(|pattern| (*pattern).to_owned())
            .collect();
        config.resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    }

    /// An over-limit `typeAware.apiEntryPoints` list fails the batch before
    /// the companion runs. The failure must still drop the unverified
    /// semantic-only candidates, as every other refinement failure does.
    #[test]
    fn over_limit_api_entry_points_fail_and_drop_unverified_candidates() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("src");
        for index in 0..=256 {
            std::fs::write(dir.path().join(format!("src/m{index}.ts")), "").expect("write");
        }
        let config = config_with_api_entry_points(dir.path(), &["src/*.ts"]);
        let mut member = fallow_types::output_dead_code::UnusedClassMemberFinding::with_actions(
            fallow_types::results::UnusedMember {
                path: dir.path().join("src/m0.ts"),
                parent_name: "Service".to_string(),
                member_name: "run".to_string(),
                kind: fallow_types::extract::MemberKind::ClassMethod,
                line: 1,
                col: 0,
            },
        );
        member.semantic_only_candidate = true;
        let mut results = fallow_types::results::AnalysisResults {
            unused_class_members: vec![member],
            ..fallow_types::results::AnalysisResults::default()
        };

        let Err(error) =
            refine_configured_dead_code_results(&config, &mut results, &[], &[], true, false, true)
        else {
            panic!("an over-limit list must fail the batch");
        };

        assert!(
            error.to_string().contains("has 257 entry points")
                && error.to_string().contains("accepts 256"),
            "{error}"
        );
        assert!(results.unused_class_members.is_empty());
    }

    /// The key is read only when the run requests type coupling, so an
    /// over-limit list never fails a dead-code run.
    #[test]
    fn api_entry_points_do_not_fail_a_run_without_type_coupling() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("src");
        for index in 0..=256 {
            std::fs::write(dir.path().join(format!("src/m{index}.ts")), "").expect("write");
        }
        let config = config_with_api_entry_points(dir.path(), &["src/*.ts"]);
        let mut results = fallow_types::results::AnalysisResults::default();

        let outcome = refine_configured_dead_code_results(
            &config,
            &mut results,
            &[],
            &[],
            false,
            false,
            false,
        )
        .expect("no semantic work");

        assert!(outcome.is_none());
    }

    #[test]
    fn rule_off_without_filters_skips_api_surface() {
        let filters = Selection::Default;
        let rules = RulesConfig::default();
        assert_eq!(rules.private_type_leaks, Severity::Off);

        let scope = dead_code_capability_scope(&filters, &rules);

        assert!(scope.include_symbol_use);
        assert!(!scope.include_api_surface);
    }

    #[test]
    fn active_rule_without_filters_requests_api_surface() {
        let filters = Selection::Default;
        let rules = RulesConfig {
            private_type_leaks: Severity::Warn,
            ..RulesConfig::default()
        };

        let scope = dead_code_capability_scope(&filters, &rules);

        assert!(scope.include_symbol_use);
        assert!(scope.include_api_surface);
    }

    #[test]
    fn explicit_private_type_leaks_filter_requests_api_surface() {
        let filters = Selection::Only(Selector::PrivateTypeLeaks.rules());
        let rules = RulesConfig::default();

        let scope = dead_code_capability_scope(&filters, &rules);

        assert!(scope.include_api_surface);
    }

    #[test]
    fn unrelated_filter_skips_api_surface_even_with_active_rule() {
        let filters = Selection::Only(Selector::UnusedExports.rules());
        let rules = RulesConfig {
            private_type_leaks: Severity::Warn,
            ..RulesConfig::default()
        };

        let scope = dead_code_capability_scope(&filters, &rules);

        assert!(scope.include_symbol_use);
        assert!(!scope.include_api_surface);
    }
}
