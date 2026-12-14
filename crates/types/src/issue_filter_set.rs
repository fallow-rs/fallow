//! Dead-code selections shared by the CLI, Rust API and Node bindings.

use crate::results::AnalysisResults;
use crate::rules::{RULES, Selector, SelectorSet};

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

impl SelectorSet {
    /// These selectors report the findings that ignoreDependencies controls.
    pub const fn reports_dependency_findings(self) -> bool {
        self.contains(Selector::UnusedDeps)
            || self.contains(Selector::MisplacedDeps)
            || self.contains(Selector::UnlistedDeps)
    }
}

impl Selection<SelectorSet> {
    const ALL: SelectorSet = {
        let mut set = SelectorSet::empty();
        let mut filters = Selector::ALL;
        while let [filter, rest @ ..] = filters {
            set.insert(*filter);
            filters = rest;
        }
        set
    };

    /// Convert a list of positive flags to a selection. No flags means defaults.
    pub const fn from_flags(flags: SelectorSet) -> Self {
        if flags.is_empty() {
            Self::Default
        } else {
            Self::Only(flags)
        }
    }

    /// Only positive requests start opt-in detectors and generate rule-off notes.
    pub const fn explicit(self) -> SelectorSet {
        match self {
            Self::Only(set) => set,
            Self::Default | Self::AllExcept(_) => SelectorSet::empty(),
        }
    }

    /// Selectors whose findings survive the filter.
    pub const fn selected(self) -> SelectorSet {
        self.resolve(Self::ALL)
    }

    /// An exclusion leaves findings without a selector in the report.
    pub const fn reports(self, selector: Option<Selector>) -> bool {
        match selector {
            Some(selector) => self.selected().contains(selector),
            None => !matches!(self, Self::Only(_)),
        }
    }

    /// Filter after scope selection and before a baseline or finding ID can
    /// hide additional placement findings.
    pub fn apply(self, results: &mut AnalysisResults) {
        if self == Self::Default {
            return;
        }
        let selected = self.selected();
        if selected.contains(Selector::UnusedDeps) && !selected.contains(Selector::MisplacedDeps) {
            results.misplaced_dependencies_hidden = Some(
                results.type_only_dependencies.len()
                    + results.test_only_dependencies.len()
                    + results.dev_dependencies_in_production.len(),
            );
        }
        for row in &RULES {
            if !self.reports(row.selector) {
                results.clear_rule(row.rule);
            }
        }
    }

    /// Resolve the selection over all known selectors.
    #[must_use]
    pub const fn resolve(self, defaults: SelectorSet) -> SelectorSet {
        match self {
            Self::Default => defaults,
            Self::Only(set) => set,
            Self::AllExcept(excluded) => Self::ALL.difference(excluded),
        }
    }

    /// Check membership without a conversion to v3 filter semantics.
    #[must_use]
    pub const fn contains(self, filter: Selector, defaults: SelectorSet) -> bool {
        self.resolve(defaults).contains(filter)
    }

    /// Return true if the selection includes no filter.
    #[must_use]
    pub const fn is_empty(self, defaults: SelectorSet) -> bool {
        self.resolve(defaults).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue_meta::{MCP_ISSUE_TYPE_FLAGS, issue_meta_by_code};
    use crate::rules::{RULES, SELECTORS, SelectorSurface};

    #[test]
    fn explicit_false_overrides_an_enabled_default() {
        assert!(Given::Omitted.resolve(true));
        assert!(!Given::Explicit(false).resolve(true));
        assert_ne!(Given::Explicit(false), Given::Omitted);
    }

    #[test]
    fn selections_distinguish_omission_inclusion_and_exclusion() {
        let empty = SelectorSet::empty();
        let defaults = empty.with(Selector::UnusedFiles);
        let all = Selection::AllExcept(empty).resolve(defaults);
        assert!(all.iter().eq(Selector::ALL.iter().copied()));
        assert!(Selection::Only(empty).is_empty(defaults));
        assert!(Selection::AllExcept(all).is_empty(defaults));
        let other = empty.with(Selector::SharedState);
        assert_eq!(Selection::Default.resolve(defaults), defaults);
        assert_eq!(Selection::Only(other).resolve(defaults), other);
        for &filter in Selector::ALL {
            assert_eq!(
                Selection::AllExcept(other).contains(filter, defaults),
                filter != Selector::SharedState
            );
        }
    }

    #[test]
    fn registry_and_adapter_selections_cover_the_same_filters() {
        for row in &SELECTORS {
            assert_eq!(Selector::from_id(row.id), Some(row.selector));
            assert_eq!(Selector::from_flag(row.flag), Some(row.selector));
            let members = RULES
                .iter()
                .filter(|rule| rule.selector == Some(row.selector))
                .map(|rule| rule.rule);
            assert!(row.selector.rules().iter().eq(members), "{}", row.id);
        }

        let mut registered = SelectorSet::empty();
        for &(name, flag) in MCP_ISSUE_TYPE_FLAGS.iter() {
            let filter = Selector::from_registry_selector(name).expect(name);
            assert_eq!(Selector::from_cli_flag(flag), Some(filter));
            assert_eq!(filter.surface(), SelectorSurface::Registered);
            assert!(!registered.contains(filter), "{name}");
            registered.insert(filter);
        }

        let mut special = SelectorSet::empty();
        for row in SELECTORS
            .iter()
            .filter(|row| row.surface != SelectorSurface::Registered)
        {
            let (filter, code) = (row.selector, row.flag);
            let meta = issue_meta_by_code(code).expect(code);
            assert_eq!(meta.filter_flag(), None);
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
