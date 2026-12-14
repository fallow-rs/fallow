//! Dead-code selections shared by the CLI, Rust API and Node bindings.

use crate::rules::{Selector, SelectorSet};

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
    /// Apply the dependency and framework filters for all hosts.
    pub fn apply_shared_filters(self, results: &mut crate::results::AnalysisResults) {
        if self.is_empty() {
            return;
        }
        self.apply_dependency_filters(results);
        // No selector includes the React design rules.
        results.prop_drilling_chains.clear();
        results.thin_wrappers.clear();
        results.duplicate_prop_shapes.clear();
        // A saved CLI baseline can select these framework rules.
        if !self.contains(Selector::InvalidClientExports) {
            results.invalid_client_exports.clear();
        }
        if !self.contains(Selector::MixedClientServerBarrels) {
            results.mixed_client_server_barrels.clear();
        }
        if !self.contains(Selector::MisplacedDirectives) {
            results.misplaced_directives.clear();
        }
        if !self.contains(Selector::RouteCollisions) {
            results.route_collisions.clear();
        }
        if !self.contains(Selector::DynamicSegmentNameConflicts) {
            results.dynamic_segment_name_conflicts.clear();
        }
    }

    /// Narrow the two dependency families after scope selection. The detectors
    /// skip disabled placement rules. Count their findings before a baseline
    /// or a finding ID query can hide additional results.
    fn apply_dependency_filters(self, results: &mut crate::results::AnalysisResults) {
        let unused = self.contains(Selector::UnusedDeps);
        if !unused {
            results.unused_dependencies.clear();
            results.unused_dev_dependencies.clear();
            results.unused_optional_dependencies.clear();
        }
        if !self.contains(Selector::MisplacedDeps) {
            if unused {
                results.misplaced_dependencies_hidden = Some(
                    results.type_only_dependencies.len()
                        + results.test_only_dependencies.len()
                        + results.dev_dependencies_in_production.len(),
                );
            }
            results.type_only_dependencies.clear();
            results.test_only_dependencies.clear();
            results.dev_dependencies_in_production.clear();
        }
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

    /// Resolve the selection over all known filters. The result represents literal
    /// membership. The v3 adapters interpret an empty filter set as unrestricted.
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
