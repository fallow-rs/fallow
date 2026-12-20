//! The rules requested by a standalone command or a saved baseline.

use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::RuleSet;

use super::*;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FindingFilters {
    pub selection: Selection<RuleSet>,
    pub architecture_selection: ArchitectureSelection,
}

impl FindingFilters {
    pub const fn any_active(&self) -> bool {
        match self.selection {
            Selection::Default => false,
            Selection::Only(_) => true,
            Selection::AllExcept(set) => !set.is_empty(),
        }
    }

    #[cfg(test)]
    pub fn enable(&mut self, selector: Selector) {
        self.selection = Selection::Only(self.selection.explicit().union(selector.rules()));
    }

    #[cfg(test)]
    pub fn from_names(names: &[&str]) -> Self {
        use fallow_types::rules::{RuleSurface, resolve_rule_names};
        let rules = resolve_rule_names(names.iter().copied(), RuleSurface::DeadCode).unwrap();
        Self {
            selection: Selection::Only(rules),
            ..Self::default()
        }
    }

    pub fn activate_explicit_opt_ins(&self, rules: &mut RulesConfig) {
        rules.activate_explicit_opt_ins(self.selection.explicit());
    }

    pub fn apply(&self, results: &mut AnalysisResults) {
        self.selection.apply(results);
    }
}
