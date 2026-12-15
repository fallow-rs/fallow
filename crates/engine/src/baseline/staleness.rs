//! Staleness of a saved baseline.

use super::*;

/// The `baseline_staleness.format` value of a legacy baseline.
const LEGACY_BASELINE_FORMAT: &str = "legacy";

/// What a run learned when it loaded one baseline file, beyond the counts of
/// [`BaselineStaleness`].
#[derive(Clone, Copy, Debug)]
pub struct LoadedBaselineFacts {
    /// Which channels stop this run from judging the file.
    pub scope_reasons: fallow_output::BaselineScopeReasons,
    /// True when another command saved the file.
    pub unrecognised_format: bool,
    /// The known command that saved the file, when it is not the command that
    /// read it.
    pub saved_by: Option<BaselineKind>,
    /// True when the file uses a legacy key form.
    pub legacy_keys: bool,
    /// Where the path of the file came from.
    pub source: Option<fallow_output::BaselineSource>,
}

/// One run's view of a loaded baseline: everything needed to decide whether the
/// baseline still describes the project.
///
/// Every command that accepts `--baseline` builds one of these and asks it the
/// same two questions, so `dead-code`, `duplication` and `health` cannot answer
/// "is this baseline stale enough to say something" three different ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaselineStaleness {
    /// Entries saved in the baseline file.
    pub entries: usize,
    /// Baseline entries that matched something in this run.
    pub matched: usize,
    /// Findings this run produced before the baseline filtered them. Zero means
    /// there was nothing to compare, either because the project is clean or the
    /// scope was empty, so staleness cannot be judged.
    pub current_findings: usize,
    /// True when this run cannot judge the loaded baseline, because its scope
    /// differs from the scope of the file. The baseline then matches less for
    /// reasons that are not rot.
    pub change_scoped: bool,
    /// True when this type-aware run is less complete than the run that saved
    /// the file. The run can miss findings that the file holds, for example a
    /// stale suppression of a type-aware kind, so it cannot judge staleness.
    pub less_complete: bool,
}

/// Whether the `--fail-on-stale-baseline` gate fires for a health baseline,
/// where either an unmatched entry or a tightenable higher-severity slot trips
/// the gate.
#[must_use]
pub const fn health_stale_baseline_gate_trips(
    entries: usize,
    matched: usize,
    tightenable: usize,
    change_scoped: bool,
) -> bool {
    !change_scoped && entries > 0 && (matched < entries || tightenable > 0)
}

impl BaselineStaleness {
    /// Entries that matched no current finding on this run.
    #[must_use]
    pub const fn stale_entries(&self) -> usize {
        self.entries.saturating_sub(self.matched)
    }

    /// The advisory warning this run prints on stderr by default.
    ///
    /// Silent for a run narrowed to part of the project, because such a run
    /// legitimately sees only a slice of a whole-project baseline and re-saving
    /// from it would drop every entry the run never looked at. Silent as well
    /// when the run produced no findings: a cleaned project and a rotted
    /// baseline look identical from here, and the re-save advice is wrong when
    /// the right move is deleting the file.
    /// Silent too for a type-aware run that is less complete than the run
    /// that saved the file, because that run can miss findings the file holds.
    #[must_use]
    pub const fn warning(&self) -> BaselineStalenessWarning {
        if self.change_scoped
            || self.less_complete
            || self.entries == 0
            || self.current_findings == 0
        {
            return BaselineStalenessWarning::None;
        }
        if self.matched == 0 {
            return BaselineStalenessWarning::ZeroOverlap;
        }
        if stale_share_warrants_warning(self.entries, self.stale_entries()) {
            return BaselineStalenessWarning::Partial;
        }
        BaselineStalenessWarning::None
    }

    /// Whether the opt-in `--fail-on-stale-baseline` gate fires.
    ///
    /// Deliberately stricter than [`Self::warning`]: any stale entry counts.
    /// The quarter threshold exists to keep an unasked-for line from training
    /// people to ignore it, and the empty-run silence exists because an
    /// advisory cannot tell rot from success; a repository that passes the flag
    /// has asked for both. Change-scope and a less complete run stay the
    /// shared suppressions, because neither run can judge the whole file.
    #[must_use]
    pub const fn trips_gate(&self) -> bool {
        !self.less_complete
            && stale_baseline_gate_trips(self.entries, self.matched, self.change_scoped)
    }
    /// This run's machine-readable view of the baseline, for the JSON envelope.
    ///
    /// Every member is derived here rather than in a consumer, so the advisory
    /// threshold and the gate rule have exactly one implementation. Only
    /// `health` can follow a file move; the commands that match entries by
    /// fingerprint pass `0`.
    ///
    /// `scope_reasons` and `unrecognised_format` come from the caller because
    /// only the command knows which channels it read and which format it read
    /// the file as; this struct carries the counts the analysis needs and
    /// nothing more. `change_scoped` and `scope_reasons` must agree, which is
    /// why every caller derives the boolean from the same reason set it passes
    /// here.
    ///
    /// `unrecognised_format` widens `gate_trips` here, at the single site that
    /// builds it, so the opt-in gate, the exit code, every CI surface that reads
    /// the boolean and the MCP sentences move together: a file this command
    /// cannot read as its own suppresses nothing, which no count can express.
    /// Unlike the count rule it is not suppressed by `change_scoped`, because
    /// telling a foreign file from this command's own needs no project-wide run.
    #[must_use]
    pub(crate) fn to_envelope(
        self,
        moved_entries: usize,
        scope_reasons: fallow_output::BaselineScopeReasons,
        unrecognised_format: bool,
    ) -> fallow_output::BaselineStaleness {
        debug_assert_eq!(
            self.change_scoped,
            !scope_reasons.is_empty(),
            "change_scoped and scope_reasons must be derived from the same predicate"
        );
        let warning = self.warning();
        fallow_output::BaselineStaleness {
            baseline_entries: self.entries,
            matched_entries: self.matched,
            stale_entries: self.stale_entries(),
            tightenable_entries: None,
            current_findings: self.current_findings,
            remaining_findings: None,
            change_scoped: self.change_scoped,
            stale: warning != BaselineStalenessWarning::None,
            warning: match warning {
                BaselineStalenessWarning::None => fallow_output::BaselineStalenessAdvisory::None,
                BaselineStalenessWarning::ZeroOverlap => {
                    fallow_output::BaselineStalenessAdvisory::ZeroOverlap
                }
                BaselineStalenessWarning::Partial => {
                    fallow_output::BaselineStalenessAdvisory::Partial
                }
            },
            gate_trips: self.trips_gate() || unrecognised_format,
            moved_entries,
            unrecognised_format,
            saved_by: None,
            format: None,
            scope_reasons,
            source: None,
        }
    }

    /// This run's view of a loaded baseline, for the JSON envelope, with the
    /// facts of the load that the counts do not carry.
    #[must_use]
    pub fn to_loaded_envelope(
        &self,
        moved_entries: usize,
        facts: LoadedBaselineFacts,
    ) -> fallow_output::BaselineStaleness {
        let mut envelope = self.to_envelope(
            moved_entries,
            facts.scope_reasons,
            facts.unrecognised_format,
        );
        envelope.saved_by = facts
            .saved_by
            .filter(|_| facts.unrecognised_format)
            .map(BaselineKind::as_str);
        envelope.format = facts.legacy_keys.then_some(LEGACY_BASELINE_FORMAT);
        envelope.source = facts.source;
        envelope
    }
}

impl super::BaselineData {
    pub(super) const fn count_entries(&self) -> usize {
        self.unused_files.len()
            + self.unused_exports.len()
            + self.unused_types.len()
            + self.private_type_leaks.len()
            + self.deprecated_exports_in_use.len()
            + self.unused_dependencies.len()
            + self.unused_dev_dependencies.len()
            + self.circular_dependencies.len()
            + self.re_export_cycles.len()
            + self.package_cycles.len()
            + self.unused_optional_dependencies.len()
            + self.unused_enum_members.len()
            + self.unused_class_members.len()
            + self.unused_store_members.len()
            + self.unused_namespace_members.len()
            + self.unused_protected_class_members.len()
            + self.namespace_escapes.len()
            + self.test_only_exports.len()
            + self.low_signal_tests.len()
            + self.unprovided_injects.len()
            + self.unrendered_components.len()
            + self.unused_component_props.len()
            + self.absent_component_props.len()
            + self.constant_parameters.len()
            + self.unused_component_emits.len()
            + self.unused_component_inputs.len()
            + self.unused_component_outputs.len()
            + self.unused_svelte_events.len()
            + self.unused_effect_layers.len()
            + self.unused_tagged_errors.len()
            + self.unproduced_catch_tags.len()
            + self.unused_server_actions.len()
            + self.unused_load_data_keys.len()
            + self.unresolved_imports.len()
            + self.unlisted_dependencies.len()
            + self.unlisted_binaries.len()
            + self.duplicate_exports.len()
            + self.duplicate_export_aliases.len()
            + self.type_only_dependencies.len()
            + self.test_only_dependencies.len()
            + self.dev_dependencies_in_production.len()
            + self.boundary_violations.len()
            + self.boundary_coverage_violations.len()
            + self.boundary_call_violations.len()
            + self.policy_violations.len()
            + self.stale_suppressions.len()
            + self.unused_catalog_entries.len()
            + self.empty_catalog_groups.len()
            + self.unresolved_catalog_references.len()
            + self.unused_dependency_overrides.len()
            + self.misconfigured_dependency_overrides.len()
            + self.invalid_client_exports.len()
            + self.mixed_client_server_barrels.len()
            + self.misplaced_directives.len()
            + self.route_collisions.len()
            + self.dynamic_segment_name_conflicts.len()
            + self.prop_drilling_chains.len()
            + self.thin_wrappers.len()
            + self.duplicate_prop_shapes.len()
    }
}
