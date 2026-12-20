//! Dead-code selections shared by the CLI, Rust API and Node bindings.

use crate::results::AnalysisResults;
use crate::rules::{RULES, Rule, RuleSet, Selector, SelectorSet};

/// A caller can explicitly supply the default value, including `false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Given<T> {
    /// The caller supplied no value.
    #[default]
    Omitted,
    /// The caller supplied this value.
    Explicit(T),
}

impl<T> Given<T> {
    /// Use the fallback only when the caller supplied no value.
    #[must_use]
    pub fn resolve(self, fallback: T) -> T {
        match self {
            Self::Omitted => fallback,
            Self::Explicit(value) => value,
        }
    }
}

/// A selection before the host applies its defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selection<S> {
    /// Use the host defaults.
    #[default]
    Default,
    /// Select exactly these members. An empty set selects nothing.
    Only(S),
    /// Select all members except these.
    AllExcept(S),
}

impl RuleSet {
    /// A saved suppression array can contain findings from either check.
    pub fn for_result_key(key: &str) -> Option<Self> {
        let rule = crate::finding_meta::rule_for_result_key(key)?;
        Some(if rule == Rule::StaleSuppression {
            Selector::StaleSuppressions.rules()
        } else {
            Self::empty().with(rule)
        })
    }

    /// Whether a rule in a group survives this selection.
    pub const fn includes(self, selector: Selector) -> bool {
        !self.intersection(selector.rules()).is_empty()
    }

    /// These rules report findings controlled by ignoreDependencies.
    pub const fn reports_dependency_findings(self) -> bool {
        self.includes(Selector::UnusedDeps)
            || self.includes(Selector::MisplacedDeps)
            || self.includes(Selector::UnlistedDeps)
    }
}

impl Selection<RuleSet> {
    const ALL: RuleSet = {
        let mut set = RuleSet::empty();
        let mut rules = Rule::ALL;
        while let [rule, rest @ ..] = rules {
            set.insert(*rule);
            rules = rest;
        }
        set
    };

    /// Translate the architecture switches of legacy adapters.
    pub fn from_architecture_flags(cycles: bool, boundaries: bool, policy: bool) -> Self {
        let mut flags = SelectorSet::empty();
        for row in &crate::rules::LEGACY_SELECTORS {
            let enabled = match row.selector.architecture_flag() {
                Some("--cycles") => cycles,
                Some("--boundaries") => boundaries,
                Some("--policy") => policy,
                _ => continue,
            };
            flags.insert_if(row.selector, enabled);
        }
        Self::from_flags(flags)
    }

    /// Convert legacy positive flags. No flags means defaults.
    pub fn from_flags(flags: SelectorSet) -> Self {
        if flags.is_empty() {
            Self::Default
        } else {
            Self::Only(flags.rules())
        }
    }

    /// Only positive requests start opt-in detectors and generate rule-off notes.
    pub const fn explicit(self) -> RuleSet {
        match self {
            Self::Only(set) => set,
            Self::Default | Self::AllExcept(_) => RuleSet::empty(),
        }
    }

    /// Rules whose findings survive the filter.
    pub const fn selected(self) -> RuleSet {
        match self {
            Self::Default => Self::ALL,
            Self::Only(set) => set,
            Self::AllExcept(excluded) => Self::ALL.difference(excluded),
        }
    }

    /// Filter after scope selection and before a baseline or finding ID can
    /// hide additional placement findings.
    pub fn apply(self, results: &mut AnalysisResults) {
        if self == Self::Default {
            return;
        }
        let selected = self.selected();
        if selected.includes(Selector::UnusedDeps) && !selected.includes(Selector::MisplacedDeps) {
            results.misplaced_dependencies_hidden = Some(
                results.type_only_dependencies.len()
                    + results.test_only_dependencies.len()
                    + results.dev_dependencies_in_production.len(),
            );
        }
        self.retain_rules(results);
    }

    /// Reapply the filter after semantic analysis without recounting hidden findings.
    pub fn retain_rules(self, results: &mut AnalysisResults) {
        if self == Self::Default {
            return;
        }
        let selected = self.selected();
        for row in &RULES {
            if !selected.contains(row.rule) {
                results.clear_rule(row.rule);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finding_meta::{MCP_RULE_FLAGS, finding_meta_by_code};
    use crate::rules::{LEGACY_SELECTORS, RULES, SelectorSurface};

    #[test]
    fn explicit_false_overrides_an_enabled_default() {
        assert!(Given::Omitted.resolve(true));
        assert!(!Given::Explicit(false).resolve(true));
        assert_ne!(Given::Explicit(false), Given::Omitted);
    }

    #[test]
    fn selections_distinguish_omission_inclusion_and_exclusion() {
        let empty = RuleSet::empty();
        let all = Selection::AllExcept(empty).selected();
        assert!(all.iter().eq(Rule::ALL.iter().copied()));
        assert!(Selection::Only(empty).selected().is_empty());
        assert!(Selection::AllExcept(all).selected().is_empty());
        assert_eq!(Selection::Default.selected(), all);
        let other = empty.with(Rule::UnusedDevDependency);
        assert_eq!(Selection::Only(other).selected(), other);
        for &rule in Rule::ALL {
            assert_eq!(
                Selection::AllExcept(other).selected().contains(rule),
                rule != Rule::UnusedDevDependency
            );
        }
    }

    #[test]
    fn registry_and_adapter_selections_cover_the_same_filters() {
        for row in &LEGACY_SELECTORS {
            assert_eq!(Selector::from_id(row.id), Some(row.selector));
            assert_eq!(Selector::from_flag(row.flag), Some(row.selector));
            let members = RULES
                .iter()
                .filter(|rule| rule.selector == Some(row.selector))
                .map(|rule| rule.rule);
            assert!(row.selector.rules().iter().eq(members), "{}", row.id);
        }

        let mut registered = SelectorSet::empty();
        for &(name, flag) in MCP_RULE_FLAGS.iter() {
            let filter = Selector::from_registry_selector(name).expect(name);
            assert_eq!(Selector::from_cli_flag(flag), Some(filter));
            assert_eq!(filter.surface(), SelectorSurface::Registered);
            assert!(!registered.contains(filter), "{name}");
            registered.insert(filter);
        }

        let mut special = SelectorSet::empty();
        for row in LEGACY_SELECTORS
            .iter()
            .filter(|row| row.surface != SelectorSurface::Registered)
        {
            let (filter, code) = (row.selector, row.flag);
            let meta = finding_meta_by_code(code).expect(code);
            assert_eq!(
                meta.selector.and_then(crate::rules::Selector::filter_flag),
                None
            );
            assert_eq!(meta.hosts.mcp.binding(), None);
            assert_eq!(Selector::from_registry_selector(code), None);
            assert_ne!(filter.surface(), SelectorSurface::Registered);
            special = special.with(filter);
        }
        assert!(
            registered
                .union(special)
                .iter()
                .eq(Selector::ALL.iter().copied())
        );
    }
}

#[test]
fn selection_names_round_trip_each_rule_and_group_without_aliases() {
    use crate::rules::{RuleSurface, resolve_rule_names};
    for surface in [RuleSurface::DeadCode, RuleSurface::Architecture] {
        for (name, rules) in surface.names() {
            assert_eq!(resolve_rule_names([name], surface).unwrap(), rules);
            assert_eq!(rules.selection_names(), [name]);
        }
        let all = surface.rules();
        assert_eq!(
            resolve_rule_names(all.selection_names(), surface).unwrap(),
            all
        );
    }
    for name in [
        "unused-exports",
        "stale-suppressions",
        "boundary-violations",
        "policy",
        "shared-state",
    ] {
        for surface in [RuleSurface::DeadCode, RuleSurface::Architecture] {
            assert!(resolve_rule_names([name], surface).is_err(), "{name}");
        }
    }
}
