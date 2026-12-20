//! Preserve the original request when architecture resolves to a positive filter.

use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{Rule, RuleSet};

use super::{CheckSurface, FindingFilters};

impl CheckSurface {
    pub(super) const fn requested(self, filters: &FindingFilters) -> Selection<RuleSet> {
        match self {
            Self::DeadCode => filters.selection,
            Self::Architecture(request) => request,
        }
    }

    /// Repeated list options preserve the argument boundaries of a replay.
    pub(super) fn replay_selectors(self, filters: &FindingFilters) -> Vec<&'static str> {
        let mut args = Vec::new();
        let request = self.requested(filters);
        if let Selection::Only(rules) | Selection::AllExcept(rules) = request {
            let include = matches!(request, Selection::Only(_));
            if rules.is_empty() {
                args.push(if include {
                    "--only-rules="
                } else {
                    "--skip-rules="
                });
            }
            for name in rules.selection_names() {
                args.extend([
                    if include {
                        "--only-rules"
                    } else {
                        "--skip-rules"
                    },
                    name,
                ]);
            }
        }
        if filters.selection.explicit().contains(Rule::SharedState) {
            args.push("--shared-state");
        }
        args
    }
}
