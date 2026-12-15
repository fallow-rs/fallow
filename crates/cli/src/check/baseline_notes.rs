//! Notes about a loaded dead-code baseline that no report states by itself.
//!
//! Each note prints regardless of `--quiet`: it explains findings that the
//! report shows as new, and `--ci` implies `--quiet`.

use fallow_config::ResolvedConfig;
use fallow_output::{BaselineScopeReasons, ScopeReason};
use fallow_types::workspace::WorkspaceDiagnostic;

use super::{BaselineIo, CheckOptions, IssueFilters};
use crate::baseline_gate::LoadedBaselineStaleness;

impl IssueFilters {
    /// Whether an active filter keeps the findings of one dead-code baseline
    /// field. Mirrors [`Self::apply`]. A field with no mapping here reads as not
    /// reported, so a new field keeps the run inert on a file that holds it.
    pub fn reports_baseline_category(&self, category: &str) -> bool {
        if let Some(kept) = crate::rule_selection::category_kept(&self.rule_selection, category) {
            return kept;
        }
        self.clone()
            .category_flag(category)
            .is_some_and(|flag| *flag)
    }

    /// The filters that report exactly the non-empty categories of a file that
    /// a filtered save wrote. `None` when the list is empty or holds a category
    /// that no filter reports, because no filtered run reproduces that file.
    pub fn for_saved_categories(categories: &[String]) -> Option<Self> {
        if categories.is_empty() {
            return None;
        }
        let mut filters = Self::default();
        for category in categories {
            *filters.category_flag(category)? = true;
        }
        Some(filters)
    }

    /// The filter flag that keeps one dead-code baseline field.
    fn category_flag(&mut self, category: &str) -> Option<&mut bool> {
        Some(match category {
            "unused_files" => &mut self.unused_files,
            "unused_exports" => &mut self.unused_exports,
            "unused_types" => &mut self.unused_types,
            "private_type_leaks" => &mut self.private_type_leaks,
            "deprecated_exports_in_use" => &mut self.deprecated_exports_in_use,
            "unused_dependencies"
            | "unused_dev_dependencies"
            | "unused_optional_dependencies"
            | "type_only_dependencies"
            | "test_only_dependencies"
            | "dev_dependencies_in_production" => &mut self.unused_deps,
            "unused_enum_members" => &mut self.unused_enum_members,
            "unused_class_members" => &mut self.unused_class_members,
            "unused_namespace_members" => &mut self.unused_namespace_members,
            "unused_protected_class_members" => &mut self.unused_protected_class_members,
            "namespace_escapes" => &mut self.namespace_escapes,
            "test_only_exports" => &mut self.test_only_exports,
            "low_signal_tests" => &mut self.low_signal_tests,
            "unused_store_members" => &mut self.unused_store_members,
            "unlisted_dependencies" => &mut self.unlisted_deps,
            "unlisted_binaries" => &mut self.unlisted_binaries,
            "unprovided_injects" => &mut self.unprovided_injects,
            "unrendered_components" => &mut self.unrendered_components,
            "absent_component_props" => &mut self.absent_component_props,
            "constant_parameters" => &mut self.constant_parameters,
            "unused_component_props" => &mut self.unused_component_props,
            "unused_component_emits" => &mut self.unused_component_emits,
            "unused_component_inputs" => &mut self.unused_component_inputs,
            "unused_component_outputs" => &mut self.unused_component_outputs,
            "unused_svelte_events" => &mut self.unused_svelte_events,
            "unused_effect_layers" => &mut self.unused_effect_layers,
            "unused_tagged_errors" => &mut self.unused_tagged_errors,
            "unproduced_catch_tags" => &mut self.unproduced_catch_tags,
            "unused_server_actions" => &mut self.unused_server_actions,
            "unused_load_data_keys" => &mut self.unused_load_data_keys,
            "unresolved_imports" => &mut self.unresolved_imports,
            "invalid_client_exports" => &mut self.invalid_client_exports,
            "mixed_client_server_barrels" => &mut self.mixed_client_server_barrels,
            "misplaced_directives" => &mut self.misplaced_directives,
            "route_collisions" => &mut self.route_collisions,
            "dynamic_segment_name_conflicts" => &mut self.dynamic_segment_name_conflicts,
            "duplicate_exports" => &mut self.duplicate_exports,
            "duplicate_export_aliases" => &mut self.duplicate_export_aliases,
            "circular_dependencies" => &mut self.circular_deps,
            "re_export_cycles" => &mut self.re_export_cycles,
            "package_cycles" => &mut self.package_cycles,
            "boundary_violations" | "boundary_coverage_violations" | "boundary_call_violations" => {
                &mut self.boundary_violations
            }
            "policy_violations" => &mut self.policy_violations,
            "stale_suppressions" => &mut self.stale_suppressions,
            "unused_catalog_entries" => &mut self.unused_catalog_entries,
            "empty_catalog_groups" => &mut self.empty_catalog_groups,
            "unresolved_catalog_references" => &mut self.unresolved_catalog_references,
            "unused_dependency_overrides" => &mut self.unused_dependency_overrides,
            "misconfigured_dependency_overrides" => &mut self.misconfigured_dependency_overrides,
            _ => return None,
        })
    }
}

/// Compare the channels of this run with the file. The rules live in
/// [`fallow_engine::baseline::compare_with_saved_baseline`]; the issue-type
/// filters of this run decide which categories it reports.
pub(super) fn compare_with_saved_baseline(
    content: &str,
    run: BaselineScopeReasons,
    filters: &IssueFilters,
) -> fallow_engine::baseline::SavedBaselineComparison {
    fallow_engine::baseline::compare_with_saved_baseline(content, run, |category| {
        filters.reports_baseline_category(category)
    })
}

/// A baseline saved from a narrowed run holds only part of the findings. A
/// wider run that loads it reports the findings outside the saved scope as
/// new, so the run says why before the report does.
///
/// Printed regardless of `--quiet`, like the note for a baseline of another
/// format: no report states this fact, and `--ci` implies `--quiet`.
pub(super) fn warn_about_a_narrower_saved_baseline(
    content: &str,
    baseline_path: &std::path::Path,
    io: &BaselineIo<'_>,
) {
    let current: Vec<&str> = io
        .scope_reasons
        .iter()
        .map(fallow_output::ScopeReason::as_str)
        .collect();
    let wider: Vec<String> = fallow_engine::baseline::saved_scope_reasons(content)
        .into_iter()
        .filter(|reason| !current.contains(&reason.as_str()))
        .collect();
    if wider.is_empty() {
        return;
    }
    let only_modes = wider.iter().all(|reason| {
        reason == ScopeReason::Production.as_str()
            || reason == ScopeReason::IncludeEntryExports.as_str()
    });
    let remedy = if only_modes {
        " Add the same mode flags to compare with that scope."
    } else if wider.iter().any(|reason| reason == "package-baselines") {
        " Save it again with --no-package-baselines to cover the whole project."
    } else {
        " Save it again from a run without that narrowing to cover the whole project."
    };
    eprintln!(
        "Warning: the baseline {} was saved from a run narrowed by {}, so it lists only part of \
         the findings. This run is wider and can report old findings as new.{remedy}",
        fallow_output::display_path(baseline_path),
        wider.join(", "),
    );
}

/// The file suppresses nothing, so every finding stays in the report and the
/// counts say the baseline carried no entry (issue #2738).
pub(super) fn note_unrecognised_file(
    baseline_path: &std::path::Path,
    saved_by: Option<fallow_engine::baseline::BaselineKind>,
    io: &BaselineIo<'_>,
) {
    if io.bare_run {
        crate::baseline_gate::note_unrecognised_bare_run_baseline(
            Some(baseline_path),
            true,
            saved_by,
        );
    } else {
        crate::baseline_gate::note_unrecognised_baseline(
            Some(baseline_path),
            true,
            saved_by,
            fallow_engine::baseline::BaselineKind::DeadCode,
            io.load_flag,
        );
    }
}

/// A baseline saved with `node_modules` present and compared without it, or
/// the reverse, can report baseline findings as new. Returns the
/// `baseline-install-state-mismatch` diagnostic for the envelope, and prints
/// its message.
///
/// A legacy baseline does not record its install state, so it gives no note.
pub(super) fn warn_about_another_install_state(
    content: &str,
    baseline_path: &std::path::Path,
    io: &BaselineIo<'_>,
) -> Option<WorkspaceDiagnostic> {
    let diagnostic = fallow_engine::baseline::install_state_diagnostic(
        &io.config.root,
        baseline_path,
        content,
        fallow_config::node_modules_state(&io.config.root),
    )?;
    eprintln!("Warning: {}", diagnostic.message);
    Some(diagnostic)
}

/// The notes that the run adds to `workspace_diagnostics`: the unmatched
/// config patterns, the requested checks whose rule is off, and the
/// install-state note of the loaded baseline.
pub(super) fn run_notes(
    config: &ResolvedConfig,
    opts: &CheckOptions<'_>,
    loaded: Option<&LoadedBaselineStaleness>,
) -> Vec<WorkspaceDiagnostic> {
    // A `--file` run drops dependency findings, so it reports none, like a
    // filter without the dependency issue types.
    let reports_dependencies = opts.filters.reports_dependency_findings() && opts.file.is_empty();
    let mut notes =
        fallow_engine::dead_code::config_pattern_diagnostics(config, reports_dependencies);
    let mut requested = fallow_engine::requested_rule_off::requested_rule_off_diagnostics(
        config,
        &opts.surface.requested_flags(opts.filters),
        reports_dependencies,
    );
    crate::rule_selection::narrow_requested_rule_off(&opts.filters.rule_selection, &mut requested);
    notes.extend(requested);
    notes.extend(loaded.and_then(|loaded| loaded.install_state.clone()));
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(reasons: &[ScopeReason]) -> BaselineScopeReasons {
        reasons
            .iter()
            .fold(BaselineScopeReasons::empty(), |set, reason| {
                set.with(*reason)
            })
    }

    fn file(saved: &[&str], categories: &[&str]) -> String {
        let mut value = serde_json::json!({ "scope_reasons": saved });
        for category in categories {
            value[*category] = serde_json::json!(["entry"]);
        }
        value.to_string()
    }

    fn filter(flag: &str) -> IssueFilters {
        let mut filters = IssueFilters::default();
        assert!(filters.enable_cli_filter_flag(flag), "{flag}");
        filters
    }

    fn reasons(content: &str, run_set: BaselineScopeReasons, filters: &IssueFilters) -> String {
        compare_with_saved_baseline(content, run_set, filters)
            .reasons
            .join()
    }

    #[test]
    fn a_complete_channel_counts_only_when_one_side_uses_it() {
        let none = IssueFilters::default();
        for (reason, name) in [
            (ScopeReason::Production, "production"),
            (ScopeReason::IncludeEntryExports, "include-entry-exports"),
        ] {
            assert_eq!(reasons(&file(&[name], &[]), run(&[reason]), &none), "");
            assert_eq!(reasons(&file(&[], &[]), run(&[]), &none), "");
            assert_eq!(reasons(&file(&[], &[]), run(&[reason]), &none), name);
            assert_eq!(reasons(&file(&[name], &[]), run(&[]), &none), name);
        }
    }

    #[test]
    fn a_channel_with_a_value_always_stays() {
        let none = IssueFilters::default();
        for (reason, name) in [
            (ScopeReason::Diff, "diff"),
            (ScopeReason::ChangedSince, "changed-since"),
            (ScopeReason::PackageBaselines, "package-baselines"),
            (ScopeReason::Workspace, "workspace"),
            (ScopeReason::ChangedWorkspaces, "changed-workspaces"),
            (ScopeReason::Scope, "scope"),
            (ScopeReason::File, "file"),
        ] {
            assert_eq!(reasons(&file(&[name], &[]), run(&[reason]), &none), name);
        }
    }

    #[test]
    fn the_filter_counts_only_when_the_file_holds_another_category() {
        let exports = filter("--unused-exports");
        let filtered = run(&[ScopeReason::IssueTypeFilter]);
        assert_eq!(
            reasons(&file(&[], &["unused_exports"]), filtered, &exports),
            ""
        );
        let comparison = compare_with_saved_baseline(
            &file(&[], &["unused_exports", "unused_files"]),
            filtered,
            &exports,
        );
        assert_eq!(comparison.reasons.join(), "issue-type-filter");
        assert_eq!(comparison.uncovered_categories, ["unused_files"]);
    }

    #[test]
    fn one_filter_flag_can_cover_several_categories() {
        let deps = filter("--unused-deps");
        let filtered = run(&[ScopeReason::IssueTypeFilter]);
        let content = file(
            &[],
            &[
                "unused_dependencies",
                "unused_dev_dependencies",
                "unused_optional_dependencies",
                "type_only_dependencies",
                "test_only_dependencies",
                "dev_dependencies_in_production",
            ],
        );
        assert_eq!(reasons(&content, filtered, &deps), "");
    }

    /// `prop_drilling_chains` has no filter flag, so a filtered run cannot say
    /// that it covers the field.
    #[test]
    fn a_category_with_no_filter_flag_keeps_the_reason() {
        let exports = filter("--unused-exports");
        let filtered = run(&[ScopeReason::IssueTypeFilter]);
        assert_eq!(
            reasons(
                &file(&[], &["unused_exports", "prop_drilling_chains"]),
                filtered,
                &exports
            ),
            "issue-type-filter"
        );
    }
}
