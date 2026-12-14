//! Dead-code selections shared by the CLI, Rust API and Node bindings.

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

/// Pass each filter to an adapter with its Rust field and registry name.
/// The groups determine which fields each adapter must supply.
#[macro_export]
macro_rules! dead_code_filter_fields {
    ($adapter:ident) => {
        $adapter! {
            registered {
                UnusedFiles unused_files b"unused-files",
                UnusedExports unused_exports b"unused-exports",
                UnusedDeps unused_deps b"unused-deps",
                MisplacedDeps misplaced_deps b"misplaced-deps",
                UnusedTypes unused_types b"unused-types",
                PrivateTypeLeaks private_type_leaks b"private-type-leaks",
                DeprecatedExportsInUse deprecated_exports_in_use b"deprecated-exports-in-use",
                UnusedEnumMembers unused_enum_members b"unused-enum-members",
                UnusedClassMembers unused_class_members b"unused-class-members",
                UnusedNamespaceMembers unused_namespace_members b"unused-namespace-members",
                UnusedProtectedClassMembers unused_protected_class_members b"unused-protected-class-members",
                NamespaceEscapes namespace_escapes b"namespace-escapes",
                TestOnlyExports test_only_exports b"test-only-exports",
                LowSignalTests low_signal_tests b"low-signal-tests",
                UnusedStoreMembers unused_store_members b"unused-store-members",
                UnprovidedInjects unprovided_injects b"unprovided-injects",
                UnrenderedComponents unrendered_components b"unrendered-components",
                UnusedComponentProps unused_component_props b"unused-component-props",
                AbsentComponentProps absent_component_props b"absent-component-props",
                ConstantParameters constant_parameters b"constant-parameters",
                UnusedComponentEmits unused_component_emits b"unused-component-emits",
                UnusedComponentInputs unused_component_inputs b"unused-component-inputs",
                UnusedComponentOutputs unused_component_outputs b"unused-component-outputs",
                UnusedSvelteEvents unused_svelte_events b"unused-svelte-events",
                UnusedEffectLayers unused_effect_layers b"unused-effect-layers",
                UnusedTaggedErrors unused_tagged_errors b"unused-tagged-errors",
                UnproducedCatchTags unproduced_catch_tags b"unproduced-catch-tags",
                UnusedServerActions unused_server_actions b"unused-server-actions",
                UnusedLoadDataKeys unused_load_data_keys b"unused-load-data-keys",
                UnresolvedImports unresolved_imports b"unresolved-imports",
                UnlistedDeps unlisted_deps b"unlisted-deps",
                UnlistedBinaries unlisted_binaries b"unlisted-binaries",
                DuplicateExports duplicate_exports b"duplicate-exports",
                DuplicateExportAliases duplicate_export_aliases b"duplicate-export-aliases",
                CircularDeps circular_deps b"circular-deps",
                ReExportCycles re_export_cycles b"re-export-cycles",
                PackageCycles package_cycles b"package-cycles",
                BoundaryViolations boundary_violations b"boundary-violations",
                PolicyViolations policy_violations b"policy-violations",
                StaleSuppressions stale_suppressions b"stale-suppressions",
                UnusedCatalogEntries unused_catalog_entries b"unused-catalog-entries",
                EmptyCatalogGroups empty_catalog_groups b"empty-catalog-groups",
                UnresolvedCatalogReferences unresolved_catalog_references b"unresolved-catalog-references",
                UnusedDependencyOverrides unused_dependency_overrides b"unused-dependency-overrides",
                MisconfiguredDependencyOverrides misconfigured_dependency_overrides b"misconfigured-dependency-overrides",
            }
            inventory { SharedState shared_state "shared-state" }
            baseline {
                InvalidClientExports invalid_client_exports "invalid-client-export",
                MixedClientServerBarrels mixed_client_server_barrels "mixed-client-server-barrel",
                MisplacedDirectives misplaced_directives "misplaced-directive",
                RouteCollisions route_collisions "route-collision",
                DynamicSegmentNameConflicts dynamic_segment_name_conflicts "dynamic-segment-name-conflict",
            }
        }
    };
}

/// Where a caller can select a family in v3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadCodeFilterSurface {
    /// The CLI, Rust API and Node bindings all accept this registry selector.
    Registered,
    /// The architecture command and Rust API request this inventory separately.
    /// The Node options have no inventory switch.
    ArchitectureInventory,
    /// Only the CLI can replay this family from a saved baseline.
    /// No public selector exists for the CLI, Rust API or Node bindings.
    CliBaseline,
}

macro_rules! define_filters {
    (
        registered { $($variant:ident $field:ident $selector:literal,)* }
        inventory { $inventory:ident $inventory_field:ident $inventory_code:literal }
        baseline { $($local:ident $local_field:ident $code:literal,)* }
    ) => {
        /// One selection bit per filter, including filters that cover multiple issue kinds.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum DeadCodeFilter {
            $(#[doc = stringify!($field)] $variant,)*
            #[doc = $inventory_code]
            $inventory,
            $(#[doc = $code] $local,)*
        }

        impl DeadCodeFilter {
            /// All filters in bit order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)* Self::$inventory, $(Self::$local,)*];

            /// Which adapters support this filter.
            pub const fn surface(self) -> DeadCodeFilterSurface {
                match self {
                    $(Self::$variant)|* => DeadCodeFilterSurface::Registered,
                    Self::$inventory => DeadCodeFilterSurface::ArchitectureInventory,
                    $(Self::$local)|* => DeadCodeFilterSurface::CliBaseline,
                }
            }

            const fn from_selector_bytes(selector: &[u8]) -> Option<Self> {
                match selector {
                    $($selector => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }

        #[cfg(test)]
        const WITHOUT_SELECTOR: &[(DeadCodeFilter, &str)] = &[
            (DeadCodeFilter::$inventory, $inventory_code),
            $((DeadCodeFilter::$local, $code),)*
        ];
    };
}

dead_code_filter_fields!(define_filters);

impl DeadCodeFilter {
    /// Resolve a dead-code flag. Architecture inventory has a separate command.
    pub const fn from_cli_flag(flag: &str) -> Option<Self> {
        match flag.as_bytes() {
            [b'-', b'-', name @ ..] => Self::from_selector_bytes(name),
            _ => None,
        }
    }

    /// Resolve a registry name without the CLI prefix.
    pub const fn from_registry_selector(selector: &str) -> Option<Self> {
        Self::from_selector_bytes(selector.as_bytes())
    }
}

/// A selection of dead-code families. An empty set leaves the report unrestricted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeadCodeFilterSet([u64; 2]);

const _: () = assert!(size_of::<DeadCodeFilterSet>() == 16);
const _: () = assert!(DeadCodeFilter::ALL.len() <= 128);

impl DeadCodeFilterSet {
    /// Create a set without explicit filters.
    pub const fn empty() -> Self {
        Self([0; 2])
    }

    /// Resolve one registry selector before insertion.
    pub const fn from_registry_selector(selector: &str) -> Option<DeadCodeFilter> {
        DeadCodeFilter::from_registry_selector(selector)
    }

    /// Return true when the caller selected no filter.
    pub const fn is_empty(self) -> bool {
        self.0[0] | self.0[1] == 0
    }

    /// Check one filter.
    pub const fn contains(self, filter: DeadCodeFilter) -> bool {
        let bit = filter as usize;
        self.0[bit / 64] & (1 << (bit % 64)) != 0
    }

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
        if !self.contains(DeadCodeFilter::InvalidClientExports) {
            results.invalid_client_exports.clear();
        }
        if !self.contains(DeadCodeFilter::MixedClientServerBarrels) {
            results.mixed_client_server_barrels.clear();
        }
        if !self.contains(DeadCodeFilter::MisplacedDirectives) {
            results.misplaced_directives.clear();
        }
        if !self.contains(DeadCodeFilter::RouteCollisions) {
            results.route_collisions.clear();
        }
        if !self.contains(DeadCodeFilter::DynamicSegmentNameConflicts) {
            results.dynamic_segment_name_conflicts.clear();
        }
    }

    /// Narrow the two dependency families after scope selection. The detectors
    /// skip disabled placement rules. Count their findings before a baseline
    /// or a finding ID query can hide additional results.
    fn apply_dependency_filters(self, results: &mut crate::results::AnalysisResults) {
        let unused = self.contains(DeadCodeFilter::UnusedDeps);
        if !unused {
            results.unused_dependencies.clear();
            results.unused_dev_dependencies.clear();
            results.unused_optional_dependencies.clear();
        }
        if !self.contains(DeadCodeFilter::MisplacedDeps) {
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

    /// Select a filter.
    pub const fn insert(&mut self, filter: DeadCodeFilter) {
        self.insert_if(filter, true);
    }

    /// Add a filter when its input flag is true. Keep all previous selections.
    pub const fn insert_if(&mut self, filter: DeadCodeFilter, enabled: bool) {
        let bit = filter as usize;
        self.0[bit / 64] |= (enabled as u64) << (bit % 64);
    }

    /// Return the set with one more filter.
    #[must_use]
    pub const fn with(mut self, filter: DeadCodeFilter) -> Self {
        self.insert(filter);
        self
    }

    /// Return all filters that either set contains.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self([self.0[0] | other.0[0], self.0[1] | other.0[1]])
    }

    /// Visit each selected filter once in bit order.
    pub const fn iter(self) -> impl Iterator<Item = DeadCodeFilter> {
        SelectedFilters(self.0)
    }
}

impl Selection<DeadCodeFilterSet> {
    const ALL: DeadCodeFilterSet = {
        let mut set = DeadCodeFilterSet::empty();
        let mut filters = DeadCodeFilter::ALL;
        while let [filter, rest @ ..] = filters {
            set.insert(*filter);
            filters = rest;
        }
        set
    };

    /// Resolve the selection over all known filters. The result represents literal
    /// membership. The v3 adapters interpret an empty filter set as unrestricted.
    #[must_use]
    pub const fn resolve(self, defaults: DeadCodeFilterSet) -> DeadCodeFilterSet {
        match self {
            Self::Default => defaults,
            Self::Only(set) => set,
            Self::AllExcept(excluded) => DeadCodeFilterSet([
                Self::ALL.0[0] & !excluded.0[0],
                Self::ALL.0[1] & !excluded.0[1],
            ]),
        }
    }

    /// Check membership without a conversion to v3 filter semantics.
    #[must_use]
    pub const fn contains(self, filter: DeadCodeFilter, defaults: DeadCodeFilterSet) -> bool {
        self.resolve(defaults).contains(filter)
    }

    /// Return true if the selection includes no filter.
    #[must_use]
    pub const fn is_empty(self, defaults: DeadCodeFilterSet) -> bool {
        self.resolve(defaults).is_empty()
    }
}

struct SelectedFilters([u64; 2]);

impl Iterator for SelectedFilters {
    type Item = DeadCodeFilter;

    fn next(&mut self) -> Option<Self::Item> {
        let words = &mut self.0;
        let word = usize::from(words[0] == 0);
        let bits = words[word];
        if bits == 0 {
            return None;
        }
        words[word] &= bits - 1;
        Some(DeadCodeFilter::ALL[word * 64 + bits.trailing_zeros() as usize])
    }
}

// Every public flag must select a bit. Several issue kinds can share that bit.
const _: () = {
    let mut flags = DeadCodeFilterSet::empty();
    let mut rows = crate::issue_meta::ISSUE_KIND_META;
    while let [row, rest @ ..] = rows {
        if let Some(flag) = row.filter_flag {
            let Some(filter) = DeadCodeFilter::from_cli_flag(flag) else {
                panic!("missing dead-code filter for registry flag");
            };
            flags.insert(filter);
        }
        rows = rest;
    }
    let mut filters = DeadCodeFilter::ALL;
    while let [filter, rest @ ..] = filters {
        assert!(
            flags.contains(*filter)
                == matches!(filter.surface(), DeadCodeFilterSurface::Registered)
        );
        filters = rest;
    }
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue_meta::{MCP_ISSUE_TYPE_FLAGS, issue_meta_by_code};

    #[test]
    fn explicit_false_overrides_an_enabled_default() {
        assert!(Given::Omitted.resolve(true));
        assert!(!Given::Explicit(false).resolve(true));
        assert_ne!(Given::Explicit(false), Given::Omitted);
    }

    #[test]
    fn selections_distinguish_omission_inclusion_and_exclusion() {
        let empty = DeadCodeFilterSet::empty();
        let defaults = empty.with(DeadCodeFilter::UnusedFiles);
        let all = Selection::AllExcept(empty).resolve(defaults);
        assert!(all.iter().eq(DeadCodeFilter::ALL.iter().copied()));
        assert!(Selection::Only(empty).is_empty(defaults));
        assert!(Selection::AllExcept(all).is_empty(defaults));
        let other = empty.with(DeadCodeFilter::SharedState);
        assert_eq!(Selection::Default.resolve(defaults), defaults);
        assert_eq!(Selection::Only(other).resolve(defaults), other);
        for &filter in DeadCodeFilter::ALL {
            assert_eq!(
                Selection::AllExcept(other).contains(filter, defaults),
                filter != DeadCodeFilter::SharedState
            );
        }
    }

    #[test]
    fn registry_and_adapter_selections_cover_the_same_filters() {
        let mut registered = DeadCodeFilterSet::empty();
        for &(name, flag) in MCP_ISSUE_TYPE_FLAGS.iter() {
            let filter = DeadCodeFilter::from_registry_selector(name).expect(name);
            assert_eq!(DeadCodeFilter::from_cli_flag(flag), Some(filter));
            assert_eq!(filter.surface(), DeadCodeFilterSurface::Registered);
            assert!(!registered.contains(filter), "{name}");
            registered.insert(filter);
        }

        let mut special = DeadCodeFilterSet::empty();
        for &(filter, code) in WITHOUT_SELECTOR {
            let meta = issue_meta_by_code(code).expect(code);
            assert_eq!(meta.filter_flag, None);
            assert_eq!(meta.mcp_issue_type, None);
            assert_eq!(DeadCodeFilter::from_registry_selector(code), None);
            assert_ne!(filter.surface(), DeadCodeFilterSurface::Registered);
            special = special.with(filter);
        }
        assert!(
            registered
                .union(special)
                .iter()
                .eq(DeadCodeFilter::ALL.iter().copied())
        );
    }
}
