//! The selection and the activation of the issue types that `--<issue-type>`
//! flags request.

use fallow_types::rules::{Selector, SelectorSet};

use super::*;

// Baseline replay needs mutable fields for each category. Architecture selection
// narrows the report after the baseline and does not activate a filter.
macro_rules! define_issue_filters {
    (
        registered { $($variant:ident $field:ident $selector:literal,)* }
        inventory { $inventory:ident $inventory_field:ident $inventory_code:literal }
        baseline { $($local:ident $local_field:ident $code:literal,)* }
    ) => {
        #[derive(Debug, Default, Clone, PartialEq, Eq)]
        pub struct IssueFilters {
            pub $inventory_field: bool,
            $(pub $field: bool,)*
            $(pub $local_field: bool,)*
            pub architecture_selection: ArchitectureSelection,
        }

        impl IssueFilters {
            const fn to_filter_set(&self) -> SelectorSet {
                let mut set = SelectorSet::empty();
                set.insert_if(Selector::$inventory, self.$inventory_field);
                $(set.insert_if(Selector::$variant, self.$field);)*
                $(set.insert_if(Selector::$local, self.$local_field);)*
                set
            }

            pub fn enable_cli_filter_flag(&mut self, flag: &str) -> bool {
                match Selector::from_cli_flag(flag) {
                    $(Some(Selector::$variant) => self.$field = true,)*
                    Some(Selector::$inventory $(| Selector::$local)*) | None => return false,
                }
                true
            }
        }
    };
}

fallow_types::dead_code_filter_fields!(define_issue_filters);

impl IssueFilters {
    pub const fn any_active(&self) -> bool {
        !self.to_filter_set().is_empty()
    }

    /// Whether the report keeps dependency findings: no filter is active, or
    /// `--unused-deps`, `--misplaced-deps` or `--unlisted-deps` is active, and
    /// the run does not report only the architecture findings.
    ///
    /// These are the issue types `ignoreDependencies` controls, so an
    /// unmatched `ignoreDependencies` glob is reported only when this is true.
    pub fn reports_dependency_findings(&self) -> bool {
        self.architecture_selection != ArchitectureSelection::Only
            && (!self.any_active() || self.unused_deps || self.misplaced_deps || self.unlisted_deps)
    }

    /// Enable off-by-default issue types when explicitly requested as filters.
    pub fn activate_explicit_opt_ins(&self, rules: &mut RulesConfig) {
        if self.absent_component_props && rules.absent_component_props == Severity::Off {
            rules.absent_component_props = Severity::Warn;
        }
        if self.constant_parameters && rules.constant_parameters == Severity::Off {
            rules.constant_parameters = Severity::Warn;
        }
        if self.private_type_leaks && rules.private_type_leaks == Severity::Off {
            rules.private_type_leaks = Severity::Warn;
        }
        if self.deprecated_exports_in_use && rules.deprecated_exports_in_use == Severity::Off {
            rules.deprecated_exports_in_use = Severity::Warn;
        }
        if self.unused_protected_class_members
            && rules.unused_protected_class_members == Severity::Off
        {
            rules.unused_protected_class_members = Severity::Warn;
        }
        if self.namespace_escapes && rules.namespace_escapes == Severity::Off {
            rules.namespace_escapes = Severity::Warn;
        }
        if self.test_only_exports && rules.test_only_exports == Severity::Off {
            rules.test_only_exports = Severity::Warn;
        }
        if self.low_signal_tests && rules.low_signal_tests == Severity::Off {
            rules.low_signal_tests = Severity::Warn;
        }
    }

    /// When any filter is active, clear issue types that were NOT requested.
    pub fn apply(&self, results: &mut fallow_types::results::AnalysisResults) {
        let selected = self.to_filter_set();
        if selected.is_empty() {
            return;
        }
        fallow_types::issue_filter_set::Selection::Only(selected).apply(results);
    }
}

#[test]
fn dispatch_and_baseline_replay_reach_each_filter() {
    use crate::cli_args::Cli;
    use clap::Parser as _;

    let mut reached =
        crate::dispatch::architecture_issue_filters(false, false, false).to_filter_set();
    for flag in fallow_types::rules::RULES
        .iter()
        .filter_map(|row| row.hosts.cli.binding())
    {
        let cli = Cli::try_parse_from(["fallow", "dead-code", flag]).expect(flag);
        let filters = crate::dispatch::check_issue_filters(&cli.command.expect(flag));
        let filter = Selector::from_cli_flag(flag).expect(flag);
        assert_eq!(
            filters.to_filter_set(),
            SelectorSet::empty().with(filter),
            "{flag}"
        );
        reached.insert(filter);
    }

    for category in [
        "invalid_client_exports",
        "mixed_client_server_barrels",
        "misplaced_directives",
        "route_collisions",
        "dynamic_segment_name_conflicts",
    ] {
        let filters = IssueFilters::for_saved_categories(&[category.to_owned()]).expect(category);
        reached = reached.union(filters.to_filter_set());
    }
    let inventory = IssueFilters {
        shared_state: true,
        ..IssueFilters::default()
    };
    reached = reached.union(inventory.to_filter_set());
    assert!(reached.iter().eq(Selector::ALL.iter().copied()));
}
