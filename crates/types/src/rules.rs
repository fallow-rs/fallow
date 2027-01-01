//! Rule identities, selectors and host bindings. Table order determines bit
//! positions and schema indices. Only rule numbers are permanent identifiers.

pub use crate::host_capabilities::{HostCapabilities, HostCapability};

/// The token and scope of an inline suppression comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressToken {
    /// Use `fallow-ignore-file`.
    File(&'static str),
    /// Use `fallow-ignore-next-line`.
    Line(&'static str),
}

/// Shared contract facts for a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleDescriptor {
    /// Dense identity in this build.
    pub rule: Rule,
    /// Inventory rows have no report finding.
    pub inventory: bool,
    /// Permanent number. Never renumber a rule or reuse a retired number.
    pub number: u16,
    /// Canonical rule.
    pub code: &'static str,
    /// User-facing label for editors and capability lists.
    pub label: &'static str,
    /// Selection group, including inventory and baseline-only groups.
    pub selector: Option<Selector>,
    /// Inline suppression syntax, if the rule accepts it.
    pub suppress: Option<SuppressToken>,
    /// Selection and diagnostic support for each host.
    pub hosts: HostCapabilities,
    /// Category for documentation and generated manifests.
    pub docs_category: &'static str,
}

impl RuleDescriptor {
    /// The token to emit in a suppression comment.
    pub const fn suppress_token(&self) -> Option<&'static str> {
        match self.suppress {
            Some(SuppressToken::File(token) | SuppressToken::Line(token)) => Some(token),
            None => None,
        }
    }

    /// Whether a suppression covers the file.
    pub const fn suppress_file_level(&self) -> bool {
        matches!(self.suppress, Some(SuppressToken::File(_)))
    }
}

/// Where a caller can select a group of rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectorSurface {
    /// The API and Node accept this selector. The CLI groups architecture
    /// selectors under the architecture command.
    Registered,
    /// The architecture command and Rust API request this inventory separately.
    ArchitectureInventory,
    /// Only the CLI can replay this family from a saved baseline.
    CliBaseline,
}

/// A named group of rules that a host can select together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectorDescriptor {
    /// Clap argument ID or adapter field name.
    pub id: &'static str,
    /// Registry flag without the leading dashes, or the baseline rule.
    pub flag: &'static str,
    /// Dense identity in this build.
    pub selector: Selector,
    /// Which adapters accept the selection.
    pub surface: SelectorSurface,
    /// Explicit selection raises the rule severity from off to warn.
    pub opt_in: bool,
    /// Short description for the selector.
    pub help: &'static str,
}

macro_rules! selectors {
    (
        registered { $($variant:ident $field:ident $flag:literal $opt:literal $help:literal,)* }
        inventory { $inventory:ident $inventory_field:ident $inventory_code:literal $inventory_help:literal }
        baseline { $($local:ident $local_field:ident $code:literal $local_help:literal,)* }
    ) => {
        /// One bit per selection group, even when several rules share it.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Selector {
            $(#[doc = $help] $variant,)*
            #[doc = $inventory_help]
            $inventory,
            $(#[doc = $local_help] $local,)*
        }

        impl Selector {
            /// Selectors in bit order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)* Self::$inventory, $(Self::$local,)*];
            /// Number of selector rows.
            pub const COUNT: usize = Self::ALL.len();

            /// Internal filter key. Inventory and baseline rows have no filter flag.
            pub const fn filter_flag(self) -> Option<&'static str> {
                match self {
                    $(Self::$variant => Some(concat!("--", $flag)),)*
                    Self::$inventory $(| Self::$local)* => None,
                }
            }

            const fn node_binding(self) -> HostCapability {
                match self {
                    $(Self::$variant => HostCapability::Supported($flag),)*
                    Self::$inventory => HostCapability::Unavailable("architecture-inventory"),
                    $(Self::$local)|* => HostCapability::Unavailable("baseline-only"),
                }
            }
        }

        /// Adapter names for legacy flags, inventories and saved baselines.
        /// Public rule selection uses the report codes in `RULES` and `RULE_GROUPS`.
        pub const LEGACY_SELECTORS: [SelectorDescriptor; Selector::COUNT] = [
            $(SelectorDescriptor {
                selector: Selector::$variant, id: stringify!($field), flag: $flag,
                surface: SelectorSurface::Registered, opt_in: $opt, help: $help,
            },)*
            SelectorDescriptor {
                selector: Selector::$inventory, id: stringify!($inventory_field), flag: $inventory_code,
                surface: SelectorSurface::ArchitectureInventory, opt_in: false, help: $inventory_help,
            },
            $(SelectorDescriptor {
                selector: Selector::$local, id: stringify!($local_field), flag: $code,
                surface: SelectorSurface::CliBaseline, opt_in: false, help: $local_help,
            },)*
        ];

    };
}

selectors! {
    registered {
        UnusedFiles unused_files "unused-files" false
            "Only report unused files.",
        UnusedExports unused_exports "unused-exports" false
            "Only report unused exports.",
        UnusedDeps unused_deps "unused-deps" false
            "Report unused production, development and optional dependencies. Use --only-rules unused-deps,misplaced-deps for the v3 selection.",
        MisplacedDeps misplaced_deps "misplaced-deps" false
            "Report type-only and test-only dependencies and devDependencies used in production.",
        UnusedTypes unused_types "unused-types" false
            "Only report unused type exports.",
        PrivateTypeLeaks private_type_leaks "private-type-leaks" true
            "Only report private type leak findings (enables this opt-in rule).",
        DeprecatedExportsInUse deprecated_exports_in_use "deprecated-exports-in-use" true
            "Only report `@deprecated` exports that are still in use.",
        UnusedEnumMembers unused_enum_members "unused-enum-members" false
            "Only report unused enum members.",
        UnusedClassMembers unused_class_members "unused-class-members" false
            "Only report unused class members.",
        UnusedStoreMembers unused_store_members "unused-store-members" false
            "Only report unused store members.",
        UnusedNamespaceMembers unused_namespace_members "unused-namespace-members" false
            "Only report unused namespace members.",
        UnusedProtectedClassMembers unused_protected_class_members "unused-protected-class-members" true
            "Only report unused protected class members.",
        UnusedFrozenObjectMembers unused_frozen_object_members "unused-frozen-object-members" true
            "Only report unread static keys of internal Object.freeze literal maps (enables this opt-in rule).",
        NamespaceEscapes namespace_escapes "namespace-escapes" true
            "Only report namespace imports used as a whole value (enables this opt-in rule).",
        TestOnlyExports test_only_exports "test-only-exports" true
            "Only report exports used only by test files (enables this opt-in rule).",
        TestOnlyFiles test_only_files "test-only-files" true
            "Only report non-test source files reachable only from test files (enables this opt-in rule).",
        UnconsumedWorkspaceExports unconsumed_workspace_exports "unconsumed-workspace-exports" true
            "Only report concrete package.json#exports subpaths of private workspaces that no other workspace imports (enables this opt-in rule).",
        UnusedPackageImports unused_package_imports "unused-package-imports" true
            "Only report unused package.json#imports keys (enables this opt-in rule).",
        MissingPackageTargets missing_package_targets "missing-package-targets" true
            "Only report missing target files referenced by package.json#imports or package.json#exports (enables this opt-in rule).",
        LowSignalTests low_signal_tests "low-signal-tests" true
            "Only report low-signal tests (enables this opt-in rule).",
        MissingUniqueConstraints missing_unique_constraints "missing-unique-constraints" false
            "Only report creates that check for an existing row without a unique constraint in the Prisma or Drizzle schema.",
        UnprovidedInjects unprovided_injects "unprovided-injects" false
            "Only report unprovided injects.",
        WritesOutsideTransaction writes_outside_transaction "writes-outside-transaction" false
            "Only report writes that run outside their transaction.",
        UnrenderedComponents unrendered_components "unrendered-components" false
            "Only report unrendered components.",
        UnusedComponentProps unused_component_props "unused-component-props" false
            "Only report unused component props.",
        AbsentComponentProps absent_component_props "absent-component-props" true
            "Only report optional props omitted by all reachable callers (enables this opt-in rule).",
        ConstantParameters constant_parameters "constant-parameters" true
            "Only report parameters that receive the same value at every visible call site (enables this opt-in rule).",
        UnusedReturnKeys unused_return_keys "unused-return-keys" true
            "Only report keys of returned objects that no caller reads (enables this opt-in rule).",
        UnusedArgumentKeys unused_argument_keys "unused-argument-keys" true
            "Only report keys of object arguments that the called function never reads (enables this opt-in rule).",
        AbsentComponentSlots absent_component_slots "absent-component-slots" true
            "Only report named Vue slots that no reachable caller fills (enables this opt-in rule).",
        AbsentComponentListeners absent_component_listeners "absent-component-listeners" true
            "Only report emitted Vue events that no reachable caller listens to (enables this opt-in rule).",
        UnusedComponentEmits unused_component_emits "unused-component-emits" false
            "Only report unused component emits.",
        UnusedComponentInputs unused_component_inputs "unused-component-inputs" false
            "Only report unused component inputs.",
        UnusedComponentOutputs unused_component_outputs "unused-component-outputs" false
            "Only report unused component outputs.",
        UnusedSvelteEvents unused_svelte_events "unused-svelte-events" false
            "Only report unused Svelte dispatched events.",
        UnusedEffectLayers unused_effect_layers "unused-effect-layers" false
            "Only report Effect layers composed only into unused layers.",
        UnusedTaggedErrors unused_tagged_errors "unused-tagged-errors" false
            "Only report Effect tagged errors that no code creates.",
        UnproducedCatchTags unproduced_catch_tags "unproduced-catch-tags" false
            "Only report `catchTag` handlers for tags that no code creates.",
        UnusedServerActions unused_server_actions "unused-server-actions" false
            "Only report unused server actions.",
        UnusedLoadDataKeys unused_load_data_keys "unused-load-data-keys" false
            "Only report unused route load and loader data keys.",
        UnresolvedImports unresolved_imports "unresolved-imports" false
            "Only report unresolved imports.",
        UnlistedDeps unlisted_deps "unlisted-deps" false
            "Only report unlisted dependencies.",
        UnlistedBinaries unlisted_binaries "unlisted-binaries" false
            "Only report binaries not provided by any installed package.",
        DuplicateExports duplicate_exports "duplicate-exports" false
            "Only report duplicate exports.",
        DuplicateExportAliases duplicate_export_aliases "duplicate-export-aliases" false
            "Only report bindings exported under two or more names from the same file.",
        CircularDeps circular_deps "circular-deps" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        ReExportCycles re_export_cycles "re-export-cycles" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        PackageCycles package_cycles "package-cycles" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        BoundaryViolations boundary_violations "boundary-violations" false
            "Only report boundary violations, boundary coverage, and forbidden calls.",
        PolicyViolations policy_violations "policy-violations" false
            "Only report rule-pack policy violations.",
        StaleSuppressions stale_suppressions "stale-suppressions" false
            "Only report stale suppression comments.",
        UnusedCatalogEntries unused_catalog_entries "unused-catalog-entries" false
            "Only report unused pnpm or Bun catalog entries.",
        EmptyCatalogGroups empty_catalog_groups "empty-catalog-groups" false
            "Only report empty pnpm or Bun catalog groups.",
        UnresolvedCatalogReferences unresolved_catalog_references "unresolved-catalog-references" false
            "Only report unresolved pnpm or Bun catalog references.",
        UnusedDependencyOverrides unused_dependency_overrides "unused-dependency-overrides" false
            "Only report unused package-manager dependency overrides.",
        MisconfiguredDependencyOverrides misconfigured_dependency_overrides "misconfigured-dependency-overrides" false
            "Only report misconfigured package-manager dependency overrides.",
    }
    inventory {
        SharedState shared_state "shared-state" "List direct writes to imported bindings and custom global accesses."
    }
    baseline {
        InvalidClientExports invalid_client_exports "invalid-client-export" "Invalid Client Exports",
        MixedClientServerBarrels mixed_client_server_barrels "mixed-client-server-barrel" "Mixed Client/Server Barrels",
        MisplacedDirectives misplaced_directives "misplaced-directive" "Misplaced Directives",
        RouteCollisions route_collisions "route-collision" "Route Collisions",
        DynamicSegmentNameConflicts dynamic_segment_name_conflicts "dynamic-segment-name-conflict" "Dynamic Segment Conflicts",
    }
}

impl Selector {
    /// Metadata for this selection group.
    pub const fn descriptor(self) -> &'static SelectorDescriptor {
        &LEGACY_SELECTORS[self as usize]
    }

    /// Which adapters support this selector.
    pub const fn surface(self) -> SelectorSurface {
        self.descriptor().surface
    }

    /// Look up the bare flag or baseline code.
    pub fn from_flag(flag: &str) -> Option<Self> {
        LEGACY_SELECTORS
            .iter()
            .find(|row| row.flag == flag)
            .map(|row| row.selector)
    }

    /// Look up a Rust field name.
    pub fn from_id(id: &str) -> Option<Self> {
        LEGACY_SELECTORS
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.selector)
    }

    /// Resolve a filter key with the CLI prefix. Inventory uses a separate command.
    pub const fn from_cli_flag(flag: &str) -> Option<Self> {
        match flag.as_bytes() {
            [b'-', b'-', name @ ..] => Self::registered(name),
            _ => None,
        }
    }

    /// Resolve a registered name without the CLI prefix.
    pub const fn from_registry_selector(name: &str) -> Option<Self> {
        Self::registered(name.as_bytes())
    }

    const fn registered(name: &[u8]) -> Option<Self> {
        let mut rows = LEGACY_SELECTORS.as_slice();
        while let [row, rest @ ..] = rows {
            if matches!(row.surface, SelectorSurface::Registered)
                && equal(name, row.flag.as_bytes())
            {
                return Some(row.selector);
            }
            rows = rest;
        }
        None
    }

    /// The public flag on the architecture command for a registered selector.
    pub const fn architecture_flag(self) -> Option<&'static str> {
        match self {
            Self::CircularDeps | Self::ReExportCycles | Self::PackageCycles => Some("--cycles"),
            Self::BoundaryViolations => Some("--boundaries"),
            Self::PolicyViolations => Some("--policy"),
            _ => None,
        }
    }

    /// Rules selected together by this group.
    pub const fn rules(self) -> RuleSet {
        const MEMBERS: [RuleSet; Selector::COUNT] = {
            let mut sets = [RuleSet::empty(); Selector::COUNT];
            let mut rows = RULES.as_slice();
            while let [row, rest @ ..] = rows {
                if let Some(selector) = row.selector {
                    sets[selector as usize].insert(row.rule);
                }
                rows = rest;
            }
            sets
        };
        let rules = MEMBERS[self as usize];
        match self {
            Self::UnusedDeps
            | Self::MisplacedDeps
            | Self::BoundaryViolations
            | Self::StaleSuppressions => rules.as_group(),
            _ => rules,
        }
    }
}

// Only one rule owns each shared selector in the legacy MCP mapping.
const fn hosts(
    rule: Rule,
    selector: Option<Selector>,
    code: &'static str,
    category: &str,
    diagnostic: bool,
    shared: bool,
) -> HostCapabilities {
    use HostCapability::{Supported, Unavailable};
    let cli = if rule_surface(rule, selector, category).is_some() {
        Supported(code)
    } else {
        Unavailable("no-filter")
    };
    let lsp = if diagnostic {
        Supported(code)
    } else {
        Unavailable("no-diagnostic")
    };
    let Some(selector) = selector else {
        let missing = Unavailable("no-filter");
        return HostCapabilities {
            cli,
            api: missing,
            mcp: missing,
            lsp,
            napi: missing,
        };
    };
    let row = selector.descriptor();
    let napi = selector.node_binding();
    if selector.filter_flag().is_none() {
        let api = match row.surface {
            SelectorSurface::ArchitectureInventory => Supported(row.id),
            _ => napi,
        };
        return HostCapabilities {
            cli,
            api,
            mcp: napi,
            lsp,
            napi,
        };
    }
    HostCapabilities {
        cli,
        api: Supported(row.id),
        mcp: if shared {
            Unavailable("shared-filter")
        } else {
            Supported(row.flag)
        },
        lsp,
        napi,
    }
}

macro_rules! rules {
    (@suppress None, $code:literal) => { None };
    (@suppress $scope:ident, $code:literal) => { Some(SuppressToken::$scope($code)) };
    ($(
        $variant:ident = $number:literal, $code:literal, $label:literal, $category:literal {
            selector: $selector:expr, shared_mcp: $shared:literal, lsp: $lsp:literal,
            suppress: $scope:ident,
        }
    )*) => {
        /// Dense index into the rule table. Use [`Rule::number`] for stable identity.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Rule {
            $(#[doc = $code] $variant,)*
        }

        impl Rule {
            /// Rules in table order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];
            /// The public SARIF and CodeClimate identifier.
            pub const fn report_id(self) -> &'static str {
                match self { $(Self::$variant => concat!("fallow/", $code),)* }
            }
            /// Number of rules in the registry.
            pub const COUNT: usize = Self::ALL.len();

        }

        /// All rule descriptors in schema order.
        pub const RULES: [RuleDescriptor; Rule::COUNT] = [
            $(RuleDescriptor {
                rule: Rule::$variant, inventory: matches!(Rule::$variant, Rule::SharedState | Rule::FeatureFlag), number: $number, code: $code, label: $label,
                docs_category: $category,
                selector: $selector, suppress: rules!(@suppress $scope, $code),
                hosts: hosts(Rule::$variant, $selector, $code, $category, $lsp, $shared),
            },)*
        ];

        #[cfg(test)]
        #[test]
        fn canonical_codes_keep_their_rule_identity() {
            $(assert_eq!(Rule::from_code($code), Some(Rule::$variant));)*
        }
    };
}

rules! {
    CodeDuplication = 300, "code-duplication", "Code Duplication", "duplication" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedFile = 100, "unused-file", "Unused Files", "source" {
        selector: Some(Selector::UnusedFiles), shared_mcp: false, lsp: true,
        suppress: File,
    }
    UnusedExport = 101, "unused-export", "Unused Exports", "source" {
        selector: Some(Selector::UnusedExports), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedType = 102, "unused-type", "Unused Types", "source" {
        selector: Some(Selector::UnusedTypes), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    PrivateTypeLeak = 103, "private-type-leak", "Private Type Leaks", "source" {
        selector: Some(Selector::PrivateTypeLeaks), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DeprecatedExportInUse = 104, "deprecated-export-in-use", "Deprecated Exports in Use", "source" {
        selector: Some(Selector::DeprecatedExportsInUse), shared_mcp: false, lsp: false,
        suppress: Line,
    }
    UnusedDependency = 105, "unused-dependency", "Unused Dependencies", "dependency" {
        selector: Some(Selector::UnusedDeps), shared_mcp: false, lsp: true,
        suppress: None,
    }
    UnusedDevDependency = 106, "unused-dev-dependency", "Unused Dev Dependencies", "dependency" {
        selector: Some(Selector::UnusedDeps), shared_mcp: true, lsp: true,
        suppress: None,
    }
    UnusedOptionalDependency = 107, "unused-optional-dependency", "Unused Optional Dependencies", "dependency" {
        selector: Some(Selector::UnusedDeps), shared_mcp: true, lsp: true,
        suppress: None,
    }
    UnusedEnumMember = 108, "unused-enum-member", "Unused Enum Members", "source" {
        selector: Some(Selector::UnusedEnumMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedClassMember = 109, "unused-class-member", "Unused Class Members", "source" {
        selector: Some(Selector::UnusedClassMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedProtectedClassMember = 110, "unused-protected-class-member", "Unused Protected Class Members", "source" {
        selector: Some(Selector::UnusedProtectedClassMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    NamespaceEscape = 111, "namespace-escape", "Namespace Escapes", "source" {
        selector: Some(Selector::NamespaceEscapes), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    TestOnlyExport = 112, "test-only-export", "Test-Only Exports", "source" {
        selector: Some(Selector::TestOnlyExports), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    TestOnlyFile = 153, "test-only-file", "Test-Only Files", "source" {
        selector: Some(Selector::TestOnlyFiles), shared_mcp: false, lsp: true,
        suppress: File,
    }
    UnconsumedWorkspaceExport = 154, "unconsumed-workspace-export", "Unconsumed Workspace Exports", "dependency" {
        selector: Some(Selector::UnconsumedWorkspaceExports), shared_mcp: false, lsp: true,
        suppress: None,
    }
    UnusedPackageImport = 155, "unused-package-import", "Unused Package Imports", "dependency" {
        selector: Some(Selector::UnusedPackageImports), shared_mcp: false, lsp: true,
        suppress: None,
    }
    MissingPackageTarget = 156, "missing-package-target", "Missing Package Targets", "dependency" {
        selector: Some(Selector::MissingPackageTargets), shared_mcp: false, lsp: true,
        suppress: None,
    }
    LowSignalTest = 113, "low-signal-test", "Low-Signal Tests", "source" {
        selector: Some(Selector::LowSignalTests), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    MissingUniqueConstraint = 158, "missing-unique-constraint", "Missing Unique Constraints", "framework" {
        selector: Some(Selector::MissingUniqueConstraints), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedNamespaceMember = 114, "unused-namespace-member", "Unused Namespace Members", "source" {
        selector: Some(Selector::UnusedNamespaceMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedStoreMember = 115, "unused-store-member", "Unused Store Members", "framework" {
        selector: Some(Selector::UnusedStoreMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnresolvedImport = 116, "unresolved-import", "Unresolved Imports", "dependency" {
        selector: Some(Selector::UnresolvedImports), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnlistedDependency = 117, "unlisted-dependency", "Unlisted Dependencies", "dependency" {
        selector: Some(Selector::UnlistedDeps), shared_mcp: false, lsp: true,
        suppress: None,
    }
    UnlistedBinary = 118, "unlisted-binary", "Unlisted Binaries", "dependency" {
        selector: Some(Selector::UnlistedBinaries), shared_mcp: false, lsp: true,
        suppress: None,
    }
    DuplicateExport = 119, "duplicate-export", "Duplicate Exports", "source" {
        selector: Some(Selector::DuplicateExports), shared_mcp: false, lsp: true,
        suppress: File,
    }
    DuplicateExportAlias = 120, "duplicate-export-alias", "Duplicate Export Aliases", "source" {
        selector: Some(Selector::DuplicateExportAliases), shared_mcp: false, lsp: true,
        suppress: File,
    }
    TypeOnlyDependency = 121, "type-only-dependency", "Type-Only Dependencies", "dependency" {
        selector: Some(Selector::MisplacedDeps), shared_mcp: false, lsp: true,
        suppress: None,
    }
    TestOnlyDependency = 122, "test-only-dependency", "Test-Only Dependencies", "dependency" {
        selector: Some(Selector::MisplacedDeps), shared_mcp: true, lsp: true,
        suppress: None,
    }
    DevDependencyInProduction = 123, "dev-dependency-in-production", "Dev Dependencies Used in Production", "dependency" {
        selector: Some(Selector::MisplacedDeps), shared_mcp: true, lsp: true,
        suppress: None,
    }
    CircularDependency = 200, "circular-dependency", "Circular Dependencies", "architecture" {
        selector: Some(Selector::CircularDeps), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ReExportCycle = 201, "re-export-cycle", "Re-Export Cycles", "architecture" {
        selector: Some(Selector::ReExportCycles), shared_mcp: false, lsp: true,
        suppress: File,
    }
    PackageCycle = 202, "package-cycle", "Package Cycles", "architecture" {
        selector: Some(Selector::PackageCycles), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    BoundaryViolation = 203, "boundary-violation", "Boundary Violations", "architecture" {
        selector: Some(Selector::BoundaryViolations), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    BoundaryCoverage = 204, "boundary-coverage", "Boundary Coverage", "architecture" {
        selector: Some(Selector::BoundaryViolations), shared_mcp: true, lsp: true,
        suppress: File,
    }
    BoundaryCallViolation = 205, "boundary-call-violation", "Boundary Call Violations", "architecture" {
        selector: Some(Selector::BoundaryViolations), shared_mcp: true, lsp: true,
        suppress: Line,
    }
    PolicyViolation = 206, "policy-violation", "Policy Violations", "architecture" {
        selector: Some(Selector::PolicyViolations), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    InvalidClientExport = 124, "invalid-client-export", "Invalid Client Exports", "framework" {
        selector: Some(Selector::InvalidClientExports), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    MixedClientServerBarrel = 125, "mixed-client-server-barrel", "Mixed Client/Server Barrels", "framework" {
        selector: Some(Selector::MixedClientServerBarrels), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    MisplacedDirective = 126, "misplaced-directive", "Misplaced Directives", "framework" {
        selector: Some(Selector::MisplacedDirectives), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnprovidedInject = 127, "unprovided-inject", "Unprovided Injects", "framework" {
        selector: Some(Selector::UnprovidedInjects), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    WriteOutsideTransaction = 157, "write-outside-transaction", "Writes Outside a Transaction", "source" {
        selector: Some(Selector::WritesOutsideTransaction), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnrenderedComponent = 128, "unrendered-component", "Unrendered Components", "framework" {
        selector: Some(Selector::UnrenderedComponents), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedComponentProp = 129, "unused-component-prop", "Unused Component Props", "framework" {
        selector: Some(Selector::UnusedComponentProps), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    AbsentComponentProp = 130, "absent-component-prop", "Absent Optional Component Props", "framework" {
        selector: Some(Selector::AbsentComponentProps), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ConstantParameter = 131, "constant-parameter", "Constant Parameters", "source" {
        selector: Some(Selector::ConstantParameters), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedReturnKey = 159, "unused-return-key", "Unused Return Keys", "source" {
        selector: Some(Selector::UnusedReturnKeys), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedFrozenObjectMember = 160, "unused-frozen-object-member", "Unused Frozen Object Members", "source" {
        selector: Some(Selector::UnusedFrozenObjectMembers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedArgumentKey = 161, "unused-argument-key", "Unused Argument Keys", "source" {
        selector: Some(Selector::UnusedArgumentKeys), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    AbsentComponentSlot = 162, "absent-component-slot", "Absent Component Slots", "framework" {
        selector: Some(Selector::AbsentComponentSlots), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    AbsentComponentListener = 163, "absent-component-listener", "Absent Component Listeners", "framework" {
        selector: Some(Selector::AbsentComponentListeners), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedComponentEmit = 132, "unused-component-emit", "Unused Component Emits", "framework" {
        selector: Some(Selector::UnusedComponentEmits), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedComponentInput = 133, "unused-component-input", "Unused Component Inputs", "framework" {
        selector: Some(Selector::UnusedComponentInputs), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedComponentOutput = 134, "unused-component-output", "Unused Component Outputs", "framework" {
        selector: Some(Selector::UnusedComponentOutputs), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedSvelteEvent = 135, "unused-svelte-event", "Unused Svelte Events", "framework" {
        selector: Some(Selector::UnusedSvelteEvents), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedServerAction = 136, "unused-server-action", "Unused Server Actions", "framework" {
        selector: Some(Selector::UnusedServerActions), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedLoadDataKey = 137, "unused-load-data-key", "Unused Load Data Keys", "framework" {
        selector: Some(Selector::UnusedLoadDataKeys), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedEffectLayer = 138, "unused-effect-layer", "Unused Effect Layers", "framework" {
        selector: Some(Selector::UnusedEffectLayers), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnusedTaggedError = 139, "unused-tagged-error", "Unused Tagged Errors", "framework" {
        selector: Some(Selector::UnusedTaggedErrors), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnproducedCatchTag = 140, "unproduced-catch-tag", "Unproduced Catch Tags", "framework" {
        selector: Some(Selector::UnproducedCatchTags), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    RouteCollision = 141, "route-collision", "Route Collisions", "framework" {
        selector: Some(Selector::RouteCollisions), shared_mcp: false, lsp: true,
        suppress: File,
    }
    DynamicSegmentNameConflict = 142, "dynamic-segment-name-conflict", "Dynamic Segment Conflicts", "framework" {
        selector: Some(Selector::DynamicSegmentNameConflicts), shared_mcp: false, lsp: true,
        suppress: File,
    }
    StaleSuppression = 143, "stale-suppression", "Stale Suppressions", "source" {
        selector: Some(Selector::StaleSuppressions), shared_mcp: false, lsp: true,
        suppress: None,
    }
    MissingSuppressionReason = 144, "missing-suppression-reason", "Missing Suppression Reasons", "source" {
        selector: Some(Selector::StaleSuppressions), shared_mcp: true, lsp: false,
        suppress: None,
    }
    UnusedCatalogEntry = 145, "unused-catalog-entry", "Unused Catalog Entries", "dependency" {
        selector: Some(Selector::UnusedCatalogEntries), shared_mcp: false, lsp: true,
        suppress: Line,
    }
    EmptyCatalogGroup = 146, "empty-catalog-group", "Empty Catalog Groups", "dependency" {
        selector: Some(Selector::EmptyCatalogGroups), shared_mcp: false, lsp: true,
        suppress: None,
    }
    UnresolvedCatalogReference = 147, "unresolved-catalog-reference", "Unresolved Catalog References", "dependency" {
        selector: Some(Selector::UnresolvedCatalogReferences), shared_mcp: false, lsp: true,
        suppress: None,
    }
    UnusedDependencyOverride = 148, "unused-dependency-override", "Unused Dependency Overrides", "dependency" {
        selector: Some(Selector::UnusedDependencyOverrides), shared_mcp: false, lsp: true,
        suppress: None,
    }
    MisconfiguredDependencyOverride = 149, "misconfigured-dependency-override", "Misconfigured Dependency Overrides", "dependency" {
        selector: Some(Selector::MisconfiguredDependencyOverrides), shared_mcp: false, lsp: true,
        suppress: None,
    }
    ClientServerLeak = 502, "client-server-leak", "Client code may read a server secret", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: File,
    }
    ServerOnlyImport = 503, "server-only-import", "Client code imports a server-only module", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: File,
    }
    AngularTrustedHtml = 504, "angular-trusted-html", "Angular bypassSecurityTrust sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    CleartextTransport = 505, "cleartext-transport", "Cleartext transport URL", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    CodeInjection = 506, "code-injection", "Code injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    CommandInjection = 507, "command-injection", "OS command injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DangerousHtml = 508, "dangerous-html", "Dangerous HTML sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DeprecatedCipher = 509, "deprecated-cipher", "Deprecated cipher constructor", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DomDocumentWrite = 510, "dom-document-write", "DOM document.write sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DynamicModuleLoad = 511, "dynamic-module-load", "Dynamic module load sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DynamicRegex = 512, "dynamic-regex", "Dynamic regular expression sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ElectronUnsafeWebpreferences = 513, "electron-unsafe-webpreferences", "Unsafe Electron BrowserWindow preferences", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    HardcodedSecret = 514, "hardcoded-secret", "Hardcoded secret candidate", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    HeaderInjection = 515, "header-injection", "HTTP response header injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    InsecureCookie = 516, "insecure-cookie", "Insecure cookie options", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    InsecureRandomness = 517, "insecure-randomness", "Insecure randomness sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    InsecureTempFile = 518, "insecure-temp-file", "Predictable temporary file path", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    JqueryHtml = 519, "jquery-html", "jQuery .html() sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    JwtAlgNone = 520, "jwt-alg-none", "JWT alg none", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    JwtVerifyMissingAlgorithms = 521, "jwt-verify-missing-algorithms", "JWT verify missing algorithms allowlist", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    LlmCallInjection = 522, "llm-call-injection", "Untrusted input reaches an LLM call", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    MassAssignment = 523, "mass-assignment", "Mass assignment sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    MysqlMultipleStatements = 524, "mysql-multiple-statements", "MySQL multiple statements enabled", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    NextjsOpenRedirect = 525, "nextjs-open-redirect", "Next.js open redirect sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    NosqlInjection = 526, "nosql-injection", "NoSQL injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    OpenRedirect = 527, "open-redirect", "Open redirect sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    PathTraversal = 528, "path-traversal", "Path traversal sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    PermissiveCors = 529, "permissive-cors", "Permissive CORS policy", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    PostmessageWildcardOrigin = 530, "postmessage-wildcard-origin", "Wildcard postMessage target origin", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    PrototypePollution = 531, "prototype-pollution", "Prototype pollution sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ReactRouterOpenRedirect = 532, "react-router-open-redirect", "React Router open redirect sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    RedosRegex = 533, "redos-regex", "ReDoS regex sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    RemixOpenRedirect = 534, "remix-open-redirect", "Remix open redirect sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ResourceAmplification = 535, "resource-amplification", "Resource amplification sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    RouteSendFile = 536, "route-send-file", "Route file-send path traversal sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    SecretPiiLog = 537, "secret-pii-log", "Secret or PII logged", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    SecretToNetwork = 538, "secret-to-network", "Secret reaches a network request", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    SqlInjection = 539, "sql-injection", "SQL injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    Ssrf = 540, "ssrf", "Server-side request forgery sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    Ssti = 541, "ssti", "Server-side template injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    TemplateEscapeBypass = 542, "template-escape-bypass", "Template escape bypass sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    TlsValidationDisabled = 543, "tls-validation-disabled", "TLS validation disabled", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnsafeBufferAlloc = 544, "unsafe-buffer-alloc", "Unsafe Buffer allocation sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    UnsafeDeserialization = 545, "unsafe-deserialization", "Unsafe deserialization sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    WeakCrypto = 546, "weak-crypto", "Runtime-selectable crypto algorithm", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    WebviewInjection = 547, "webview-injection", "WebView injected-script sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    WorldWritablePermission = 548, "world-writable-permission", "World-writable chmod mode", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    XpathInjection = 549, "xpath-injection", "XPath injection sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    Xxe = 550, "xxe", "XML external entity (XXE) sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ZipSlip = 551, "zip-slip", "Archive path-traversal (zip-slip) sink", "security" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    HighCyclomaticComplexity = 308, "high-cyclomatic-complexity", "High Cyclomatic Complexity", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    HighCognitiveComplexity = 309, "high-cognitive-complexity", "High Cognitive Complexity", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    HighCrapScore = 310, "high-crap-score", "High CRAP Score", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    LongFile = 311, "long-file", "Long File", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: File,
    }
    UntestedFile = 312, "untested-file", "Untested File", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: File,
    }
    UntestedExport = 313, "untested-export", "Untested Export", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: File,
    }
    FeatureFlag = 400, "feature-flag", "Feature Flags", "flags" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    PropDrilling = 150, "prop-drilling", "Prop Drilling", "source" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    ThinWrapper = 151, "thin-wrapper", "Thin Wrappers", "source" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    DuplicatePropShape = 152, "duplicate-prop-shape", "Duplicate Prop Shapes", "source" {
        selector: None, shared_mcp: false, lsp: true,
        suppress: Line,
    }
    CssTokenDrift = 303, "css-token-drift", "CSS Token Drift", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    CssDuplicateBlock = 304, "css-duplicate-block", "CSS Duplicate Block", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    CssSelectorComplexity = 305, "css-selector-complexity", "CSS Selector Complexity", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    CssDeadSurface = 306, "css-dead-surface", "CSS Dead Surface", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    CssBrokenReference = 307, "css-broken-reference", "CSS Broken Reference", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    WeakenedTest = 600, "weakened-test", "Weakened Tests", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    AddedSuppression = 601, "added-suppression", "Added Suppressions", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    TestOnlyBranch = 602, "test-only-branch", "Test-Only Branches", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    DivergedCloneSibling = 603, "diverged-clone-sibling", "Diverged Clone Siblings", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    AddedDependency = 604, "added-dependency", "Added Dependencies", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: None,
    }
    DroppedMappedColumn = 605, "dropped-mapped-column", "Dropped Mapped Columns", "audit" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: Line,
    }
    InvalidSuppressionMarker = 314, "invalid-suppression-marker", "Invalid Suppression Marker", "duplication" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: None,
    }
    InvalidThresholdOverride = 315, "invalid-threshold-override", "Invalid Threshold Override", "health" {
        selector: None, shared_mcp: false, lsp: false,
        suppress: None,
    }
    SharedState = 207, "shared-state", "Shared-state inventory", "architecture" {
        selector: Some(Selector::SharedState), shared_mcp: false, lsp: false,
        suppress: Line,
    }
}

impl Rule {
    /// Only a positive severity on the individual code can enable these checks.
    pub const fn requires_explicit_enable(self) -> bool {
        matches!(self, Self::HardcodedSecret | Self::SecretToNetwork)
    }

    /// The descriptor at this rule's dense index.
    pub const fn descriptor(self) -> &'static RuleDescriptor {
        &RULES[self as usize]
    }

    /// Permanent rule number, independent of the table order.
    pub const fn number(self) -> u16 {
        self.descriptor().number
    }

    /// Resolve a canonical code without accepting aliases.
    pub fn from_code(code: &str) -> Option<Self> {
        RULES
            .iter()
            .find(|row| row.code == code)
            .map(|row| row.rule)
    }

    /// Resolve a permanent rule number.
    pub fn from_number(number: u16) -> Option<Self> {
        RULES
            .iter()
            .find(|row| row.number == number)
            .map(|row| row.rule)
    }
}

macro_rules! bitset {
    ($vis:vis $set:ident, $item:ident, $words:literal) => {
        /// A set of dense registry indices in declaration order.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        $vis struct $set([u64; $words]);

        const _: () = assert!($item::COUNT <= 64 * $words);

        impl $set {
            /// Create an empty set.
            pub const fn empty() -> Self {
                Self([0; $words])
            }

            /// Return true if the set has no members.
            pub const fn is_empty(self) -> bool {
                let mut i = 0;
                while i < $words {
                    if self.0[i] != 0 {
                        return false;
                    }
                    i += 1;
                }
                true
            }

            /// Check one member.
            pub const fn contains(self, item: $item) -> bool {
                let bit = item as usize;
                self.0[bit / 64] & (1 << (bit % 64)) != 0
            }

            /// Add one member.
            pub const fn insert(&mut self, item: $item) {
                self.insert_if(item, true);
            }

            /// Add a member if enabled. Keep all previous selections.
            pub const fn insert_if(&mut self, item: $item, enabled: bool) {
                let bit = item as usize;
                self.0[bit / 64] |= (enabled as u64) << (bit % 64);
            }

            /// Return the set with one more member.
            #[must_use]
            pub const fn with(mut self, item: $item) -> Self {
                self.insert(item);
                self
            }

            /// Return the members of either set.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                let mut result = self;
                let mut i = 0;
                while i < $words {
                    result.0[i] |= other.0[i];
                    i += 1;
                }
                result
            }

            /// Visit each member once in bit order.
            pub fn iter(self) -> impl Iterator<Item = $item> {
                let mut words = self.0;
                std::iter::from_fn(move || {
                    let word = words.iter().position(|&w| w != 0)?;
                    let bits = words[word];
                    words[word] &= bits - 1;
                    Some($item::ALL[word * 64 + bits.trailing_zeros() as usize])
                })
            }
        }
    };
}

bitset!(RuleBits, Rule, 4);
bitset!(pub SelectorSet, Selector, 2);

impl SelectorSet {
    /// Expand each selected group into its member rules.
    pub fn rules(self) -> RuleSet {
        self.iter().fold(RuleSet::empty(), |set, selector| {
            let members = selector.rules();
            if selector.architecture_flag() == Some("--cycles") {
                set.union(members.as_group())
            } else {
                set.union(members)
            }
        })
    }
}

impl RuleBits {
    /// Rules common to both sets.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        let mut result = self;
        let mut i = 0;
        while i < result.0.len() {
            result.0[i] &= other.0[i];
            i += 1;
        }
        result
    }

    /// Remove the excluded rules.
    #[must_use]
    pub const fn difference(self, excluded: Self) -> Self {
        let mut result = self;
        let mut i = 0;
        while i < result.0.len() {
            result.0[i] &= !excluded.0[i];
            i += 1;
        }
        result
    }
}

/// Selected members and the subset named directly. A group can select
/// findings without activating a detector that is off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuleSet {
    members: RuleBits,
    direct: RuleBits,
}

impl RuleSet {
    /// An empty set.
    pub const fn empty() -> Self {
        Self {
            members: RuleBits::empty(),
            direct: RuleBits::empty(),
        }
    }

    /// Whether the selection contains no rules.
    pub const fn is_empty(self) -> bool {
        self.members.is_empty()
    }

    const fn as_group(self) -> Self {
        Self {
            members: self.members,
            direct: RuleBits::empty(),
        }
    }

    /// Check membership regardless of the spelling used.
    pub const fn contains(self, rule: Rule) -> bool {
        self.members.contains(rule)
    }

    /// Whether a rule was selected by code.
    pub const fn names_code(self, rule: Rule) -> bool {
        self.direct.contains(rule)
    }

    /// Add a code.
    pub const fn insert(&mut self, rule: Rule) {
        self.insert_if(rule, true);
    }

    /// Add a code when the condition holds.
    pub const fn insert_if(&mut self, rule: Rule, enabled: bool) {
        self.members.insert_if(rule, enabled);
        self.direct.insert_if(rule, enabled);
    }

    /// Return the set with one more code.
    #[must_use]
    pub const fn with(self, rule: Rule) -> Self {
        Self {
            members: self.members.with(rule),
            direct: self.direct.with(rule),
        }
    }

    /// A code in either input takes precedence over a group.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            members: self.members.union(other.members),
            direct: self.direct.union(other.direct),
        }
    }

    /// Restrict this selection to the members of another set.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self {
            members: self.members.intersection(other.members),
            direct: self.direct.intersection(other.members),
        }
    }

    /// Remove excluded rules.
    #[must_use]
    pub const fn difference(self, excluded: Self) -> Self {
        Self {
            members: self.members.difference(excluded.members),
            direct: self.direct.difference(excluded.members),
        }
    }

    /// Visit each rule once in registry order.
    pub fn iter(self) -> impl Iterator<Item = Rule> {
        self.members.iter()
    }
}

const fn equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut i = 0;
    while i < left.len() {
        if left[i] != right[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn validate_rules(rules: &[RuleDescriptor], selectors: &[SelectorDescriptor]) {
    let mut rows = rules;
    while let [row, rest @ ..] = rows {
        let mut others = rest;
        while let [other, tail @ ..] = others {
            assert!(row.number != other.number, "duplicate rule number");
            assert!(
                !equal(row.code.as_bytes(), other.code.as_bytes()),
                "duplicate rule code"
            );
            others = tail;
        }
        rows = rest;
    }
    let mut groups = selectors;
    while let [group, rest @ ..] = groups {
        if matches!(group.surface, SelectorSurface::Registered) {
            assert!(
                !group.selector.rules().is_empty(),
                "registered selector has no rules"
            );
        }
        let mut others = rest;
        while let [other, tail @ ..] = others {
            assert!(
                !equal(group.flag.as_bytes(), other.flag.as_bytes()),
                "duplicate selector flag"
            );
            assert!(
                !equal(group.id.as_bytes(), other.id.as_bytes()),
                "duplicate selector id"
            );
            others = tail;
        }
        groups = rest;
    }
}

const _: () = validate_rules(&RULES, &LEGACY_SELECTORS);

/// Commands that accept rule names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleSurface {
    /// Source, framework and dependency rules.
    DeadCode,
    /// Cycles, boundaries and policy rules.
    Architecture,
    /// Clone and suppression findings.
    Duplication,
    /// Health thresholds and coverage gaps.
    Health,
    /// Security candidates.
    Security,
}

/// Rule groups accepted in addition to the individual report codes.
pub const RULE_GROUPS: &[(&str, RuleSet)] = &[
    (
        "complexity",
        RuleSet::empty()
            .with(Rule::HighCyclomaticComplexity)
            .with(Rule::HighCognitiveComplexity)
            .with(Rule::HighCrapScore)
            .with(Rule::LongFile),
    ),
    (
        "coverage-gaps",
        RuleSet::empty()
            .with(Rule::UntestedFile)
            .with(Rule::UntestedExport),
    ),
    (
        "security-sinks",
        RuleSet::empty()
            .with(Rule::AngularTrustedHtml)
            .with(Rule::CleartextTransport)
            .with(Rule::CodeInjection)
            .with(Rule::CommandInjection)
            .with(Rule::DangerousHtml)
            .with(Rule::DeprecatedCipher)
            .with(Rule::DomDocumentWrite)
            .with(Rule::DynamicModuleLoad)
            .with(Rule::DynamicRegex)
            .with(Rule::ElectronUnsafeWebpreferences)
            .with(Rule::HardcodedSecret)
            .with(Rule::HeaderInjection)
            .with(Rule::InsecureCookie)
            .with(Rule::InsecureRandomness)
            .with(Rule::InsecureTempFile)
            .with(Rule::JqueryHtml)
            .with(Rule::JwtAlgNone)
            .with(Rule::JwtVerifyMissingAlgorithms)
            .with(Rule::LlmCallInjection)
            .with(Rule::MassAssignment)
            .with(Rule::MysqlMultipleStatements)
            .with(Rule::NextjsOpenRedirect)
            .with(Rule::NosqlInjection)
            .with(Rule::OpenRedirect)
            .with(Rule::PathTraversal)
            .with(Rule::PermissiveCors)
            .with(Rule::PostmessageWildcardOrigin)
            .with(Rule::PrototypePollution)
            .with(Rule::ReactRouterOpenRedirect)
            .with(Rule::RedosRegex)
            .with(Rule::RemixOpenRedirect)
            .with(Rule::ResourceAmplification)
            .with(Rule::RouteSendFile)
            .with(Rule::SecretPiiLog)
            .with(Rule::SecretToNetwork)
            .with(Rule::SqlInjection)
            .with(Rule::Ssrf)
            .with(Rule::Ssti)
            .with(Rule::TemplateEscapeBypass)
            .with(Rule::TlsValidationDisabled)
            .with(Rule::UnsafeBufferAlloc)
            .with(Rule::UnsafeDeserialization)
            .with(Rule::WeakCrypto)
            .with(Rule::WebviewInjection)
            .with(Rule::WorldWritablePermission)
            .with(Rule::XpathInjection)
            .with(Rule::Xxe)
            .with(Rule::ZipSlip),
    ),
    (
        "server-leaks",
        RuleSet::empty()
            .with(Rule::ClientServerLeak)
            .with(Rule::ServerOnlyImport),
    ),
    ("unused-deps", Selector::UnusedDeps.rules()),
    ("misplaced-deps", Selector::MisplacedDeps.rules()),
    (
        "cycles",
        Selector::CircularDeps
            .rules()
            .union(Selector::ReExportCycles.rules())
            .union(Selector::PackageCycles.rules()),
    ),
    ("boundaries", Selector::BoundaryViolations.rules()),
    (
        "suppressions",
        Selector::StaleSuppressions
            .rules()
            .with(Rule::InvalidSuppressionMarker)
            .with(Rule::InvalidThresholdOverride),
    ),
];

/// Resolve a group token without treating it as an individual code.
pub fn rule_group(name: &str) -> Option<RuleSet> {
    RULE_GROUPS
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, set)| *set)
}

const fn rule_surface(
    rule: Rule,
    selector: Option<Selector>,
    category: &str,
) -> Option<RuleSurface> {
    match selector {
        Some(Selector::SharedState) => None,
        Some(selector) if selector.architecture_flag().is_some() => Some(RuleSurface::Architecture),
        Some(_) => Some(RuleSurface::DeadCode),
        None => match rule {
            Rule::CodeDuplication | Rule::InvalidSuppressionMarker => {
                Some(RuleSurface::Duplication)
            }
            _ if matches!(category.as_bytes(), b"health") => Some(RuleSurface::Health),
            _ if matches!(category.as_bytes(), b"security") => Some(RuleSurface::Security),
            Rule::PropDrilling | Rule::ThinWrapper | Rule::DuplicatePropShape => {
                Some(RuleSurface::DeadCode)
            }
            _ => None,
        },
    }
}

impl RuleDescriptor {
    /// The command that accepts this finding code as a rule name.
    pub const fn surface(&self) -> Option<RuleSurface> {
        rule_surface(self.rule, self.selector, self.docs_category)
    }
}

impl RuleSurface {
    /// Names and their exact membership, in stable suggestion order.
    pub fn names(self) -> impl Iterator<Item = (&'static str, RuleSet)> {
        let available = self.rules();
        let groups = RULE_GROUPS.iter().filter_map(move |&(name, rules)| {
            let members = rules.intersection(available);
            (!members.is_empty()).then_some((name, members))
        });
        let codes = RULES
            .iter()
            .filter(move |row| available.contains(row.rule))
            .map(|row| (row.code, RuleSet::empty().with(row.rule)));
        groups
            .map(|(name, set)| (name, set.as_group()))
            .chain(codes)
    }

    /// The rules reported by this command, without inventory data.
    pub fn rules(self) -> RuleSet {
        RULES
            .iter()
            .filter(|row| {
                row.surface() == Some(self)
                    || (self == Self::Duplication && row.rule == Rule::StaleSuppression)
            })
            .fold(RuleSet::empty(), |set, row| set.with(row.rule))
    }
}

/// Expand rule groups and exact report codes.
///
/// # Errors
/// Returns the nearest command-specific name for an unknown rule.
pub fn resolve_rule_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
    surface: RuleSurface,
) -> Result<RuleSet, String> {
    let mut rules = RuleSet::empty();
    for name in names {
        let name = name.trim();
        if name.is_empty() {
            return Err("Empty rule name. Remove the empty entry from the list.".into());
        }
        if let Some((_, members)) = surface.names().find(|(candidate, _)| *candidate == name) {
            rules = rules.union(members);
            continue;
        }
        if name == "dupes" {
            return Err("Use --only-analyses duplication or --skip-analyses duplication.".into());
        }
        if matches!(
            name,
            "dead-code" | "architecture" | "health" | "duplication"
        ) {
            return Err(format!(
                "'{name}' is an analysis. Use --only-analyses {name} or --skip-analyses {name}."
            ));
        }
        if let Some((_, command)) = [
            (RuleSurface::DeadCode, "dead-code"),
            (RuleSurface::Architecture, "architecture"),
            (RuleSurface::Health, "health"),
            (RuleSurface::Duplication, "duplication"),
            (RuleSurface::Security, "security"),
        ]
        .into_iter()
        .find(|(other, _)| other.names().any(|(candidate, _)| candidate == name))
        {
            return Err(format!(
                "'{name}' belongs to {command}. Use fallow {command} --only-rules {name} or --skip-rules {name}."
            ));
        }
        let nearest = surface
            .names()
            .map(|(candidate, _)| candidate)
            .min_by_key(|candidate| crate::levenshtein::levenshtein(name, candidate))
            .ok_or_else(|| format!("Unknown rule '{name}'."))?;
        return Err(format!("Unknown rule '{name}'. Did you mean '{nearest}'?"));
    }
    Ok(rules)
}

/// Translate a legacy flag for migration errors and host adapters.
/// The selector registry owns the old spellings and group membership.
pub fn legacy_rule_name(flag: &str) -> Option<&'static str> {
    match flag {
        "--cycles" => Some("cycles"),
        "--boundaries" => Some("boundaries"),
        "--policy" => Some(Rule::PolicyViolation.descriptor().code),
        _ => {
            let rules = Selector::from_cli_flag(flag)?.rules();
            let rule = rules.iter().next()?;
            Some(rules.selection_for(rule).0)
        }
    }
}

impl RuleSet {
    /// Name the largest requested group that contains this rule.
    pub fn selection_for(self, rule: Rule) -> (&'static str, Self) {
        let row = rule.descriptor();
        RULE_GROUPS
            .iter()
            .copied()
            .find_map(|(name, set)| {
                let members = set.intersection(self);
                (members.contains(rule) && !self.names_code(rule)).then_some((name, members))
            })
            .unwrap_or_else(|| (row.code, Self::empty().with(rule)))
    }

    /// Keep a separately named code alongside its group when replaying a request.
    pub fn selection_names(self) -> Vec<&'static str> {
        let mut remaining = self;
        let mut names = Vec::new();
        for rule in self.iter() {
            if rule == Rule::SharedState {
                continue;
            }
            if self.names_code(rule) {
                names.push(rule.descriptor().code);
            } else if remaining.contains(rule) {
                let (name, members) = self.selection_for(rule);
                names.push(name);
                remaining = remaining.difference(members);
            }
        }
        names
    }
}
