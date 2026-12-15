//! The selection and the activation of the issue types that `--<issue-type>`
//! flags request.

use fallow_types::rules::SelectorSet;

use super::*;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IssueFilters {
    pub selected: SelectorSet,
    pub architecture_selection: ArchitectureSelection,
}

impl IssueFilters {
    pub const fn any_active(&self) -> bool {
        !self.selected.is_empty()
    }

    #[cfg(test)]
    pub fn enable_cli_filter_flag(&mut self, flag: &str) -> bool {
        let Some(selector) = Selector::from_cli_flag(flag) else {
            return false;
        };
        self.selected.insert(selector);
        true
    }

    pub fn activate_explicit_opt_ins(&self, rules: &mut RulesConfig) {
        rules.activate_explicit_opt_ins(self.selected);
    }

    pub fn apply(&self, results: &mut AnalysisResults) {
        fallow_types::issue_filter_set::Selection::from_flags(self.selected).apply(results);
    }
}

#[test]
fn dispatch_and_baseline_replay_reach_each_filter() {
    use crate::cli_args::Cli;
    use clap::Parser as _;

    let mut reached = crate::dispatch::architecture_issue_filters(false, false, false).selected;
    for flag in fallow_types::rules::RULES
        .iter()
        .filter_map(|row| row.hosts.cli.binding())
    {
        let cli = Cli::try_parse_from(["fallow", "dead-code", flag]).expect(flag);
        let Some(crate::cli_args::Command::Check(args)) = cli.command else {
            panic!("{flag}");
        };
        let filters = crate::dispatch::check_issue_filters(&args);
        let filter = Selector::from_cli_flag(flag).expect(flag);
        assert_eq!(
            filters.selected,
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
        reached = reached.union(filters.selected);
    }
    let inventory = IssueFilters {
        selected: SelectorSet::empty().with(Selector::SharedState),
        ..IssueFilters::default()
    };
    reached = reached.union(inventory.selected);
    assert!(reached.iter().eq(Selector::ALL.iter().copied()));
}
