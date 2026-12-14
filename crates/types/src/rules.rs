//! Rule identities, selectors and host bindings. Table order determines bit
//! positions and schema indices. Only rule numbers are permanent identifiers.

pub use crate::host_capabilities::{HostCapabilities, HostCapability};
use crate::suppress::IssueKind;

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
    /// Permanent number. Never renumber a rule or reuse a retired number.
    pub number: u16,
    /// Canonical issue code.
    pub code: &'static str,
    /// Accepted names for config, suppression or migration compatibility.
    pub aliases: &'static [&'static str],
    /// User-facing label for editors and capability lists.
    pub label: &'static str,
    /// Selection group, including inventory and baseline-only groups.
    pub selector: Option<Selector>,
    /// Canonical key in the rules section of the config.
    pub config_key: Option<&'static str>,
    /// Inline suppression syntax, if the rule accepts it.
    pub suppress: Option<SuppressToken>,
    /// Selection and diagnostic support for each host.
    pub hosts: HostCapabilities,
    /// Category for documentation and generated manifests.
    pub docs_category: &'static str,
}

impl RuleDescriptor {
    /// Internal filter key, including architecture selectors.
    pub const fn filter_flag(&self) -> Option<&'static str> {
        match self.selector {
            Some(selector) => selector.filter_flag(),
            None => None,
        }
    }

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
    /// Registry flag without the leading dashes, or the baseline issue code.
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
        registered { $($variant:ident $field:ident $flag:literal $napi:literal $opt:literal $help:literal,)* }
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
                    $(Self::$variant => HostCapability::Supported($napi),)*
                    Self::$inventory => HostCapability::Unavailable("architecture-inventory"),
                    $(Self::$local)|* => HostCapability::Unavailable("baseline-only"),
                }
            }
        }

        /// All selectors in bit order.
        pub const SELECTORS: [SelectorDescriptor; Selector::COUNT] = [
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

        /// Pass the selector fields to a CLI, API or Node adapter.
        #[macro_export]
        macro_rules! dead_code_filter_fields {
            ($adapter:ident) => {
                $adapter! {
                    registered { $($variant $field $flag,)* }
                    inventory { $inventory $inventory_field $inventory_code }
                    baseline { $($local $local_field $code,)* }
                }
            };
        }
    };
}

selectors! {
    registered {
        UnusedFiles unused_files "unused-files" "unusedFiles" false
            "Only report unused files.",
        UnusedExports unused_exports "unused-exports" "unusedExports" false
            "Only report unused exports.",
        UnusedDeps unused_deps "unused-deps" "unusedDeps" false
            "Report unused production, development and optional dependencies. Add --misplaced-deps for the v3 selection.",
        MisplacedDeps misplaced_deps "misplaced-deps" "misplacedDeps" false
            "Report type-only and test-only dependencies and devDependencies used in production.",
        UnusedTypes unused_types "unused-types" "unusedTypes" false
            "Only report unused type exports.",
        PrivateTypeLeaks private_type_leaks "private-type-leaks" "privateTypeLeaks" true
            "Only report private type leak findings (enables this opt-in rule).",
        DeprecatedExportsInUse deprecated_exports_in_use "deprecated-exports-in-use" "deprecatedExportsInUse" true
            "Only report `@deprecated` exports that are still in use.",
        UnusedEnumMembers unused_enum_members "unused-enum-members" "unusedEnumMembers" false
            "Only report unused enum members.",
        UnusedClassMembers unused_class_members "unused-class-members" "unusedClassMembers" false
            "Only report unused class members.",
        UnusedNamespaceMembers unused_namespace_members "unused-namespace-members" "unusedNamespaceMembers" false
            "Only report unused namespace members.",
        UnusedProtectedClassMembers unused_protected_class_members "unused-protected-class-members" "unusedProtectedClassMembers" true
            "Only report unused protected class members.",
        NamespaceEscapes namespace_escapes "namespace-escapes" "namespaceEscapes" true
            "Only report namespace imports used as a whole value (enables this opt-in rule).",
        TestOnlyExports test_only_exports "test-only-exports" "testOnlyExports" true
            "Only report exports used only by test files (enables this opt-in rule).",
        LowSignalTests low_signal_tests "low-signal-tests" "lowSignalTests" true
            "Only report low-signal tests (enables this opt-in rule).",
        UnusedStoreMembers unused_store_members "unused-store-members" "unusedStoreMembers" false
            "Only report unused store members.",
        UnprovidedInjects unprovided_injects "unprovided-injects" "unprovidedInjects" false
            "Only report unprovided injects.",
        UnrenderedComponents unrendered_components "unrendered-components" "unrenderedComponents" false
            "Only report unrendered components.",
        UnusedComponentProps unused_component_props "unused-component-props" "unusedComponentProps" false
            "Only report unused component props.",
        AbsentComponentProps absent_component_props "absent-component-props" "absentComponentProps" true
            "Only report optional props omitted by all reachable callers (enables this opt-in rule).",
        ConstantParameters constant_parameters "constant-parameters" "constantParameters" true
            "Only report parameters that receive the same value at every visible call site (enables this opt-in rule).",
        UnusedComponentEmits unused_component_emits "unused-component-emits" "unusedComponentEmits" false
            "Only report unused component emits.",
        UnusedComponentInputs unused_component_inputs "unused-component-inputs" "unusedComponentInputs" false
            "Only report unused component inputs.",
        UnusedComponentOutputs unused_component_outputs "unused-component-outputs" "unusedComponentOutputs" false
            "Only report unused component outputs.",
        UnusedSvelteEvents unused_svelte_events "unused-svelte-events" "unusedSvelteEvents" false
            "Only report unused Svelte dispatched events.",
        UnusedEffectLayers unused_effect_layers "unused-effect-layers" "unusedEffectLayers" false
            "Only report Effect layers composed only into unused layers.",
        UnusedTaggedErrors unused_tagged_errors "unused-tagged-errors" "unusedTaggedErrors" false
            "Only report Effect tagged errors that no code creates.",
        UnproducedCatchTags unproduced_catch_tags "unproduced-catch-tags" "unproducedCatchTags" false
            "Only report `catchTag` handlers for tags that no code creates.",
        UnusedServerActions unused_server_actions "unused-server-actions" "unusedServerActions" false
            "Only report unused server actions.",
        UnusedLoadDataKeys unused_load_data_keys "unused-load-data-keys" "unusedLoadDataKeys" false
            "Only report unused route load and loader data keys.",
        UnresolvedImports unresolved_imports "unresolved-imports" "unresolvedImports" false
            "Only report unresolved imports.",
        UnlistedDeps unlisted_deps "unlisted-deps" "unlistedDeps" false
            "Only report unlisted dependencies.",
        UnlistedBinaries unlisted_binaries "unlisted-binaries" "unlistedBinaries" false
            "Only report binaries not provided by any installed package.",
        DuplicateExports duplicate_exports "duplicate-exports" "duplicateExports" false
            "Only report duplicate exports.",
        DuplicateExportAliases duplicate_export_aliases "duplicate-export-aliases" "duplicateExportAliases" false
            "Only report bindings exported under two or more names from the same file.",
        CircularDeps circular_deps "circular-deps" "circularDeps" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        ReExportCycles re_export_cycles "re-export-cycles" "reExportCycles" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        PackageCycles package_cycles "package-cycles" "packageCycles" false
            "Only report import cycles: circular dependencies, re-export cycles, and package cycles.",
        BoundaryViolations boundary_violations "boundary-violations" "boundaryViolations" false
            "Only report boundary violations, boundary coverage, and forbidden calls.",
        PolicyViolations policy_violations "policy-violations" "policyViolations" false
            "Only report rule-pack policy violations.",
        StaleSuppressions stale_suppressions "stale-suppressions" "staleSuppressions" false
            "Only report stale suppression comments.",
        UnusedCatalogEntries unused_catalog_entries "unused-catalog-entries" "unusedCatalogEntries" false
            "Only report unused pnpm or Bun catalog entries.",
        EmptyCatalogGroups empty_catalog_groups "empty-catalog-groups" "emptyCatalogGroups" false
            "Only report empty pnpm or Bun catalog groups.",
        UnresolvedCatalogReferences unresolved_catalog_references "unresolved-catalog-references" "unresolvedCatalogReferences" false
            "Only report unresolved pnpm or Bun catalog references.",
        UnusedDependencyOverrides unused_dependency_overrides "unused-dependency-overrides" "unusedDependencyOverrides" false
            "Only report unused package-manager dependency overrides.",
        MisconfiguredDependencyOverrides misconfigured_dependency_overrides "misconfigured-dependency-overrides" "misconfiguredDependencyOverrides" false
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
        &SELECTORS[self as usize]
    }

    /// Which adapters support this selector.
    pub const fn surface(self) -> SelectorSurface {
        self.descriptor().surface
    }

    /// Look up the bare flag or baseline code.
    pub fn from_flag(flag: &str) -> Option<Self> {
        SELECTORS
            .iter()
            .find(|row| row.flag == flag)
            .map(|row| row.selector)
    }

    /// Look up a Rust field name.
    pub fn from_id(id: &str) -> Option<Self> {
        SELECTORS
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
        let mut rows = SELECTORS.as_slice();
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
        MEMBERS[self as usize]
    }
}

// One rule owns the MCP name of a shared selector. Other rules still use
// the same CLI, API and Node bindings.
const fn hosts(
    selector: Option<Selector>,
    code: &'static str,
    diagnostic: bool,
    shared: bool,
) -> HostCapabilities {
    use HostCapability::{Supported, Unavailable};
    let lsp = if diagnostic {
        Supported(code)
    } else {
        Unavailable("no-diagnostic")
    };
    let Some(selector) = selector else {
        let missing = Unavailable("no-filter");
        return HostCapabilities {
            cli: missing,
            api: missing,
            mcp: missing,
            lsp,
            napi: missing,
        };
    };
    let row = selector.descriptor();
    let napi = selector.node_binding();
    let Some(flag) = selector.filter_flag() else {
        let api = match row.surface {
            SelectorSurface::ArchitectureInventory => Supported(row.id),
            _ => napi,
        };
        return HostCapabilities {
            cli: napi,
            api,
            mcp: napi,
            lsp,
            napi,
        };
    };
    HostCapabilities {
        cli: if selector.architecture_flag().is_some() {
            Unavailable("architecture")
        } else {
            Supported(flag)
        },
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
    (@kind $kind:ident) => { Some(IssueKind::$kind) };
    (@kind) => { None };
    (@suppress None, $code:literal) => { None };
    (@suppress $scope:ident, $code:literal) => { Some(SuppressToken::$scope($code)) };
    (@suppress $scope:ident $token:literal, $code:literal) => { Some(SuppressToken::$scope($token)) };
    ($(
        $variant:ident = $number:literal, $code:literal, $label:literal, $category:literal {
            aliases: $aliases:expr, config_key: $key:expr,
            selector: $selector:expr, shared_mcp: $shared:literal, lsp: $lsp:literal,
            $(kind: $kind:ident,)? $(shares_kind: $other:ident,)? suppress: $scope:ident $($token:literal)?,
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
            /// Number of rules in the registry.
            pub const COUNT: usize = Self::ALL.len();

            /// Suppression kind, including secondary rules that share a kind.
            pub const fn issue_kind(self) -> Option<IssueKind> {
                match self {
                    $(Self::$variant => rules!(@kind $($kind)? $($other)?),)*
                }
            }
        }

        impl From<IssueKind> for Rule {
            fn from(kind: IssueKind) -> Self {
                match kind {
                    $($(IssueKind::$kind => Self::$variant,)?)*
                }
            }
        }

        /// All rule descriptors in schema order.
        pub const RULES: [RuleDescriptor; Rule::COUNT] = [
            $(RuleDescriptor {
                rule: Rule::$variant, number: $number, code: $code, label: $label,
                aliases: $aliases, docs_category: $category, config_key: $key,
                selector: $selector, suppress: rules!(@suppress $scope $($token)?, $code),
                hosts: hosts($selector, $code, $lsp, $shared),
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
    CodeDuplication = 300, "code-duplication", "Code Duplication", "dupes" {
        aliases: &[], config_key: None,
        selector: None, shared_mcp: false, lsp: true,
        kind: CodeDuplication, suppress: Line,
    }
    UnusedFile = 100, "unused-file", "Unused Files", "source" {
        aliases: &[], config_key: Some("unused-files"),
        selector: Some(Selector::UnusedFiles), shared_mcp: false, lsp: true,
        kind: UnusedFile, suppress: File,
    }
    UnusedExport = 101, "unused-export", "Unused Exports", "source" {
        aliases: &[], config_key: Some("unused-exports"),
        selector: Some(Selector::UnusedExports), shared_mcp: false, lsp: true,
        kind: UnusedExport, suppress: Line,
    }
    UnusedType = 102, "unused-type", "Unused Types", "source" {
        aliases: &[], config_key: Some("unused-types"),
        selector: Some(Selector::UnusedTypes), shared_mcp: false, lsp: true,
        kind: UnusedType, suppress: Line,
    }
    PrivateTypeLeak = 103, "private-type-leak", "Private Type Leaks", "source" {
        aliases: &[], config_key: Some("private-type-leaks"),
        selector: Some(Selector::PrivateTypeLeaks), shared_mcp: false, lsp: true,
        kind: PrivateTypeLeak, suppress: Line,
    }
    DeprecatedExportInUse = 104, "deprecated-export-in-use", "Deprecated Exports in Use", "source" {
        aliases: &[], config_key: Some("deprecated-exports-in-use"),
        selector: Some(Selector::DeprecatedExportsInUse), shared_mcp: false, lsp: false,
        kind: DeprecatedExportInUse, suppress: Line,
    }
    UnusedDependency = 105, "unused-dependency", "Unused Dependencies", "dependency" {
        aliases: &[], config_key: Some("unused-dependencies"),
        selector: Some(Selector::UnusedDeps), shared_mcp: false, lsp: true,
        kind: UnusedDependency, suppress: None,
    }
    UnusedDevDependency = 106, "unused-dev-dependency", "Unused Dev Dependencies", "dependency" {
        aliases: &["unused-dev-deps", "unused-dev-dependencies"], config_key: Some("unused-dev-dependencies"),
        selector: Some(Selector::UnusedDeps), shared_mcp: true, lsp: true,
        kind: UnusedDevDependency, suppress: None,
    }
    UnusedOptionalDependency = 107, "unused-optional-dependency", "Unused Optional Dependencies", "dependency" {
        aliases: &["unused-optional-deps", "unused-optional-dependencies"], config_key: Some("unused-optional-dependencies"),
        selector: Some(Selector::UnusedDeps), shared_mcp: true, lsp: true,
        suppress: None,
    }
    UnusedEnumMember = 108, "unused-enum-member", "Unused Enum Members", "source" {
        aliases: &[], config_key: Some("unused-enum-members"),
        selector: Some(Selector::UnusedEnumMembers), shared_mcp: false, lsp: true,
        kind: UnusedEnumMember, suppress: Line,
    }
    UnusedClassMember = 109, "unused-class-member", "Unused Class Members", "source" {
        aliases: &[], config_key: Some("unused-class-members"),
        selector: Some(Selector::UnusedClassMembers), shared_mcp: false, lsp: true,
        kind: UnusedClassMember, suppress: Line,
    }
    UnusedProtectedClassMember = 110, "unused-protected-class-member", "Unused Protected Class Members", "source" {
        aliases: &["unused-protected-class-members"], config_key: Some("unused-protected-class-members"),
        selector: Some(Selector::UnusedProtectedClassMembers), shared_mcp: false, lsp: true,
        kind: UnusedProtectedClassMember, suppress: Line,
    }
    NamespaceEscape = 111, "namespace-escape", "Namespace Escapes", "source" {
        aliases: &["namespace-escapes"], config_key: Some("namespace-escapes"),
        selector: Some(Selector::NamespaceEscapes), shared_mcp: false, lsp: true,
        kind: NamespaceEscape, suppress: Line,
    }
    TestOnlyExport = 112, "test-only-export", "Test-Only Exports", "source" {
        aliases: &["test-only-exports"], config_key: Some("test-only-exports"),
        selector: Some(Selector::TestOnlyExports), shared_mcp: false, lsp: true,
        kind: TestOnlyExport, suppress: Line,
    }
    LowSignalTest = 113, "low-signal-test", "Low-Signal Tests", "source" {
        aliases: &["low-signal-tests"], config_key: Some("low-signal-tests"),
        selector: Some(Selector::LowSignalTests), shared_mcp: false, lsp: true,
        kind: LowSignalTest, suppress: Line,
    }
    UnusedNamespaceMember = 114, "unused-namespace-member", "Unused Namespace Members", "source" {
        aliases: &["unused-namespace-members"], config_key: Some("unused-namespace-members"),
        selector: Some(Selector::UnusedNamespaceMembers), shared_mcp: false, lsp: true,
        kind: UnusedNamespaceMember, suppress: Line,
    }
    UnusedStoreMember = 115, "unused-store-member", "Unused Store Members", "framework" {
        aliases: &["unused-store-members"], config_key: Some("unused-store-members"),
        selector: Some(Selector::UnusedStoreMembers), shared_mcp: false, lsp: true,
        kind: UnusedStoreMember, suppress: Line,
    }
    UnresolvedImport = 116, "unresolved-import", "Unresolved Imports", "dependency" {
        aliases: &[], config_key: Some("unresolved-imports"),
        selector: Some(Selector::UnresolvedImports), shared_mcp: false, lsp: true,
        kind: UnresolvedImport, suppress: Line,
    }
    UnlistedDependency = 117, "unlisted-dependency", "Unlisted Dependencies", "dependency" {
        aliases: &[], config_key: Some("unlisted-dependencies"),
        selector: Some(Selector::UnlistedDeps), shared_mcp: false, lsp: true,
        kind: UnlistedDependency, suppress: None,
    }
    UnlistedBinary = 118, "unlisted-binary", "Unlisted Binaries", "dependency" {
        aliases: &[], config_key: Some("unlisted-binaries"),
        selector: Some(Selector::UnlistedBinaries), shared_mcp: false, lsp: true,
        kind: UnlistedBinary, suppress: None,
    }
    DuplicateExport = 119, "duplicate-export", "Duplicate Exports", "source" {
        aliases: &[], config_key: Some("duplicate-exports"),
        selector: Some(Selector::DuplicateExports), shared_mcp: false, lsp: true,
        kind: DuplicateExport, suppress: File,
    }
    DuplicateExportAlias = 120, "duplicate-export-alias", "Duplicate Export Aliases", "source" {
        aliases: &["duplicate-export-aliases"], config_key: Some("duplicate-export-aliases"),
        selector: Some(Selector::DuplicateExportAliases), shared_mcp: false, lsp: true,
        kind: DuplicateExportAlias, suppress: File,
    }
    TypeOnlyDependency = 121, "type-only-dependency", "Type-Only Dependencies", "dependency" {
        aliases: &[], config_key: Some("type-only-dependencies"),
        selector: Some(Selector::MisplacedDeps), shared_mcp: false, lsp: true,
        kind: TypeOnlyDependency, suppress: None,
    }
    TestOnlyDependency = 122, "test-only-dependency", "Test-Only Dependencies", "dependency" {
        aliases: &[], config_key: Some("test-only-dependencies"),
        selector: Some(Selector::MisplacedDeps), shared_mcp: true, lsp: true,
        kind: TestOnlyDependency, suppress: None,
    }
    DevDependencyInProduction = 123, "dev-dependency-in-production", "Dev Dependencies Used in Production", "dependency" {
        aliases: &[], config_key: Some("dev-dependencies-in-production"),
        selector: Some(Selector::MisplacedDeps), shared_mcp: true, lsp: true,
        kind: DevDependencyInProduction, suppress: None,
    }
    CircularDependency = 200, "circular-dependency", "Circular Dependencies", "architecture" {
        aliases: &["circular-dependencies"], config_key: Some("circular-dependencies"),
        selector: Some(Selector::CircularDeps), shared_mcp: false, lsp: true,
        kind: CircularDependency, suppress: Line,
    }
    ReExportCycle = 201, "re-export-cycle", "Re-Export Cycles", "architecture" {
        aliases: &["re-export-cycles", "reexport-cycle", "reexport-cycles"], config_key: Some("re-export-cycle"),
        selector: Some(Selector::ReExportCycles), shared_mcp: false, lsp: true,
        kind: ReExportCycle, suppress: File,
    }
    PackageCycle = 202, "package-cycle", "Package Cycles", "architecture" {
        aliases: &["package-cycles"], config_key: Some("package-cycle"),
        selector: Some(Selector::PackageCycles), shared_mcp: false, lsp: true,
        kind: PackageCycle, suppress: Line,
    }
    BoundaryViolation = 203, "boundary-violation", "Boundary Violations", "architecture" {
        aliases: &[], config_key: Some("boundary-violation"),
        selector: Some(Selector::BoundaryViolations), shared_mcp: false, lsp: true,
        kind: BoundaryViolation, suppress: Line,
    }
    BoundaryCoverage = 204, "boundary-coverage", "Boundary Coverage", "architecture" {
        aliases: &["boundary-coverage-violations"], config_key: Some("boundary-violation"),
        selector: Some(Selector::BoundaryViolations), shared_mcp: true, lsp: false,
        suppress: File "boundary-violation",
    }
    BoundaryCallViolation = 205, "boundary-call-violation", "Boundary Call Violations", "architecture" {
        aliases: &["boundary-calls", "boundary-call-violations"], config_key: Some("boundary-violation"),
        selector: Some(Selector::BoundaryViolations), shared_mcp: true, lsp: false,
        shares_kind: BoundaryViolation, suppress: Line,
    }
    PolicyViolation = 206, "policy-violation", "Policy Violations", "architecture" {
        aliases: &["policy-violations"], config_key: Some("policy-violation"),
        selector: Some(Selector::PolicyViolations), shared_mcp: false, lsp: true,
        kind: PolicyViolation, suppress: Line,
    }
    InvalidClientExport = 124, "invalid-client-export", "Invalid Client Exports", "framework" {
        aliases: &["invalid-client-exports"], config_key: Some("invalid-client-export"),
        selector: Some(Selector::InvalidClientExports), shared_mcp: false, lsp: true,
        kind: InvalidClientExport, suppress: Line,
    }
    MixedClientServerBarrel = 125, "mixed-client-server-barrel", "Mixed Client/Server Barrels", "framework" {
        aliases: &["mixed-client-server-barrels"], config_key: Some("mixed-client-server-barrel"),
        selector: Some(Selector::MixedClientServerBarrels), shared_mcp: false, lsp: true,
        kind: MixedClientServerBarrel, suppress: Line,
    }
    MisplacedDirective = 126, "misplaced-directive", "Misplaced Directives", "framework" {
        aliases: &["misplaced-directives"], config_key: Some("misplaced-directive"),
        selector: Some(Selector::MisplacedDirectives), shared_mcp: false, lsp: true,
        kind: MisplacedDirective, suppress: Line,
    }
    UnprovidedInject = 127, "unprovided-inject", "Unprovided Injects", "framework" {
        aliases: &["unprovided-injects"], config_key: Some("unprovided-injects"),
        selector: Some(Selector::UnprovidedInjects), shared_mcp: false, lsp: true,
        kind: UnprovidedInject, suppress: Line,
    }
    UnrenderedComponent = 128, "unrendered-component", "Unrendered Components", "framework" {
        aliases: &["unrendered-components"], config_key: Some("unrendered-components"),
        selector: Some(Selector::UnrenderedComponents), shared_mcp: false, lsp: true,
        kind: UnrenderedComponent, suppress: Line,
    }
    UnusedComponentProp = 129, "unused-component-prop", "Unused Component Props", "framework" {
        aliases: &["unused-component-props"], config_key: Some("unused-component-props"),
        selector: Some(Selector::UnusedComponentProps), shared_mcp: false, lsp: true,
        kind: UnusedComponentProp, suppress: Line,
    }
    AbsentComponentProp = 130, "absent-component-prop", "Absent Optional Component Props", "framework" {
        aliases: &["absent-component-props"], config_key: Some("absent-component-props"),
        selector: Some(Selector::AbsentComponentProps), shared_mcp: false, lsp: true,
        kind: AbsentComponentProp, suppress: Line,
    }
    ConstantParameter = 131, "constant-parameter", "Constant Parameters", "source" {
        aliases: &["constant-parameters"], config_key: Some("constant-parameters"),
        selector: Some(Selector::ConstantParameters), shared_mcp: false, lsp: true,
        kind: ConstantParameter, suppress: Line,
    }
    UnusedComponentEmit = 132, "unused-component-emit", "Unused Component Emits", "framework" {
        aliases: &["unused-component-emits"], config_key: Some("unused-component-emits"),
        selector: Some(Selector::UnusedComponentEmits), shared_mcp: false, lsp: true,
        kind: UnusedComponentEmit, suppress: Line,
    }
    UnusedComponentInput = 133, "unused-component-input", "Unused Component Inputs", "framework" {
        aliases: &["unused-component-inputs"], config_key: Some("unused-component-inputs"),
        selector: Some(Selector::UnusedComponentInputs), shared_mcp: false, lsp: true,
        kind: UnusedComponentInput, suppress: Line,
    }
    UnusedComponentOutput = 134, "unused-component-output", "Unused Component Outputs", "framework" {
        aliases: &["unused-component-outputs"], config_key: Some("unused-component-outputs"),
        selector: Some(Selector::UnusedComponentOutputs), shared_mcp: false, lsp: true,
        kind: UnusedComponentOutput, suppress: Line,
    }
    UnusedSvelteEvent = 135, "unused-svelte-event", "Unused Svelte Events", "framework" {
        aliases: &["unused-svelte-events"], config_key: Some("unused-svelte-events"),
        selector: Some(Selector::UnusedSvelteEvents), shared_mcp: false, lsp: true,
        kind: UnusedSvelteEvent, suppress: Line,
    }
    UnusedServerAction = 136, "unused-server-action", "Unused Server Actions", "framework" {
        aliases: &["unused-server-actions"], config_key: Some("unused-server-actions"),
        selector: Some(Selector::UnusedServerActions), shared_mcp: false, lsp: true,
        kind: UnusedServerAction, suppress: Line,
    }
    UnusedLoadDataKey = 137, "unused-load-data-key", "Unused Load Data Keys", "framework" {
        aliases: &["unused-load-data-keys"], config_key: Some("unused-load-data-keys"),
        selector: Some(Selector::UnusedLoadDataKeys), shared_mcp: false, lsp: true,
        kind: UnusedLoadDataKey, suppress: Line,
    }
    UnusedEffectLayer = 138, "unused-effect-layer", "Unused Effect Layers", "framework" {
        aliases: &["unused-effect-layers"], config_key: Some("unused-effect-layers"),
        selector: Some(Selector::UnusedEffectLayers), shared_mcp: false, lsp: true,
        kind: UnusedEffectLayer, suppress: Line,
    }
    UnusedTaggedError = 139, "unused-tagged-error", "Unused Tagged Errors", "framework" {
        aliases: &["unused-tagged-errors"], config_key: Some("unused-tagged-errors"),
        selector: Some(Selector::UnusedTaggedErrors), shared_mcp: false, lsp: true,
        kind: UnusedTaggedError, suppress: Line,
    }
    UnproducedCatchTag = 140, "unproduced-catch-tag", "Unproduced Catch Tags", "framework" {
        aliases: &["unproduced-catch-tags"], config_key: Some("unproduced-catch-tags"),
        selector: Some(Selector::UnproducedCatchTags), shared_mcp: false, lsp: true,
        kind: UnproducedCatchTag, suppress: Line,
    }
    RouteCollision = 141, "route-collision", "Route Collisions", "framework" {
        aliases: &["route-collisions"], config_key: Some("route-collision"),
        selector: Some(Selector::RouteCollisions), shared_mcp: false, lsp: true,
        kind: RouteCollision, suppress: File,
    }
    DynamicSegmentNameConflict = 142, "dynamic-segment-name-conflict", "Dynamic Segment Conflicts", "framework" {
        aliases: &["dynamic-segment-name-conflicts"], config_key: Some("dynamic-segment-name-conflict"),
        selector: Some(Selector::DynamicSegmentNameConflicts), shared_mcp: false, lsp: true,
        kind: DynamicSegmentNameConflict, suppress: File,
    }
    StaleSuppression = 143, "stale-suppression", "Stale Suppressions", "source" {
        aliases: &[], config_key: Some("stale-suppressions"),
        selector: Some(Selector::StaleSuppressions), shared_mcp: false, lsp: true,
        kind: StaleSuppression, suppress: None,
    }
    MissingSuppressionReason = 144, "missing-suppression-reason", "Missing Suppression Reasons", "source" {
        aliases: &["missing-suppression-reasons"], config_key: Some("require-suppression-reason"),
        selector: Some(Selector::StaleSuppressions), shared_mcp: true, lsp: false,
        shares_kind: StaleSuppression, suppress: None,
    }
    UnusedCatalogEntry = 145, "unused-catalog-entry", "Unused Catalog Entries", "dependency" {
        aliases: &["catalog", "unused-catalog-entries"], config_key: Some("unused-catalog-entries"),
        selector: Some(Selector::UnusedCatalogEntries), shared_mcp: false, lsp: true,
        kind: PnpmCatalogEntry, suppress: Line,
    }
    EmptyCatalogGroup = 146, "empty-catalog-group", "Empty Catalog Groups", "dependency" {
        aliases: &["empty-catalog", "empty-catalog-groups"], config_key: Some("empty-catalog-groups"),
        selector: Some(Selector::EmptyCatalogGroups), shared_mcp: false, lsp: true,
        kind: EmptyCatalogGroup, suppress: None,
    }
    UnresolvedCatalogReference = 147, "unresolved-catalog-reference", "Unresolved Catalog References", "dependency" {
        aliases: &["unresolved-catalog", "unresolved-catalog-references"], config_key: Some("unresolved-catalog-references"),
        selector: Some(Selector::UnresolvedCatalogReferences), shared_mcp: false, lsp: true,
        kind: UnresolvedCatalogReference, suppress: None,
    }
    UnusedDependencyOverride = 148, "unused-dependency-override", "Unused Dependency Overrides", "dependency" {
        aliases: &["unused-dependency-overrides", "unused-override", "unused-overrides"], config_key: Some("unused-dependency-overrides"),
        selector: Some(Selector::UnusedDependencyOverrides), shared_mcp: false, lsp: true,
        kind: UnusedDependencyOverride, suppress: None,
    }
    MisconfiguredDependencyOverride = 149, "misconfigured-dependency-override", "Misconfigured Dependency Overrides", "dependency" {
        aliases: &["misconfigured-dependency-overrides", "misconfigured-override", "misconfigured-overrides"], config_key: Some("misconfigured-dependency-overrides"),
        selector: Some(Selector::MisconfiguredDependencyOverrides), shared_mcp: false, lsp: true,
        kind: MisconfiguredDependencyOverride, suppress: None,
    }
    SecuritySink = 500, "security-sink", "Security Sink Candidates", "security" {
        aliases: &[], config_key: Some("security-sink"),
        selector: None, shared_mcp: false, lsp: true,
        kind: SecuritySink, suppress: Line,
    }
    SecurityClientServerLeak = 501, "security-client-server-leak", "Security Client-Server Leaks", "security" {
        aliases: &[], config_key: Some("security-client-server-leak"),
        selector: None, shared_mcp: false, lsp: true,
        kind: SecurityClientServerLeak, suppress: File,
    }
    CoverageGaps = 301, "coverage-gaps", "Coverage Gaps", "health" {
        aliases: &[], config_key: Some("coverage-gaps"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CoverageGaps, suppress: File,
    }
    FeatureFlag = 400, "feature-flag", "Feature Flags", "flags" {
        aliases: &[], config_key: Some("feature-flags"),
        selector: None, shared_mcp: false, lsp: false,
        kind: FeatureFlag, suppress: Line,
    }
    Complexity = 302, "complexity", "Complexity", "health" {
        aliases: &[], config_key: None,
        selector: None, shared_mcp: false, lsp: false,
        kind: Complexity, suppress: Line,
    }
    PropDrilling = 150, "prop-drilling", "Prop Drilling", "source" {
        aliases: &[], config_key: Some("prop-drilling"),
        selector: None, shared_mcp: false, lsp: true,
        kind: PropDrilling, suppress: Line,
    }
    ThinWrapper = 151, "thin-wrapper", "Thin Wrappers", "source" {
        aliases: &["thin-wrappers"], config_key: Some("thin-wrapper"),
        selector: None, shared_mcp: false, lsp: true,
        kind: ThinWrapper, suppress: Line,
    }
    DuplicatePropShape = 152, "duplicate-prop-shape", "Duplicate Prop Shapes", "source" {
        aliases: &["duplicate-prop-shapes"], config_key: Some("duplicate-prop-shape"),
        selector: None, shared_mcp: false, lsp: true,
        kind: DuplicatePropShape, suppress: Line,
    }
    CssTokenDrift = 303, "css-token-drift", "CSS Token Drift", "health" {
        aliases: &[], config_key: Some("css-token-drift"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CssTokenDrift, suppress: Line,
    }
    CssDuplicateBlock = 304, "css-duplicate-block", "CSS Duplicate Block", "health" {
        aliases: &[], config_key: Some("css-duplicate-block"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CssDuplicateBlock, suppress: Line,
    }
    CssSelectorComplexity = 305, "css-selector-complexity", "CSS Selector Complexity", "health" {
        aliases: &[], config_key: Some("css-selector-complexity"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CssSelectorComplexity, suppress: Line,
    }
    CssDeadSurface = 306, "css-dead-surface", "CSS Dead Surface", "health" {
        aliases: &[], config_key: Some("css-dead-surface"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CssDeadSurface, suppress: Line,
    }
    CssBrokenReference = 307, "css-broken-reference", "CSS Broken Reference", "health" {
        aliases: &[], config_key: Some("css-broken-reference"),
        selector: None, shared_mcp: false, lsp: false,
        kind: CssBrokenReference, suppress: Line,
    }
    WeakenedTests = 600, "weakened-tests", "Weakened Tests", "audit" {
        aliases: &[], config_key: Some("weakened-tests"),
        selector: None, shared_mcp: false, lsp: false,
        kind: WeakenedTests, suppress: Line,
    }
    AddedSuppression = 601, "added-suppression", "Added Suppressions", "audit" {
        aliases: &[], config_key: Some("added-suppression"),
        selector: None, shared_mcp: false, lsp: false,
        kind: AddedSuppression, suppress: Line,
    }
    TestOnlyBranch = 602, "test-only-branch", "Test-Only Branches", "audit" {
        aliases: &[], config_key: Some("test-only-branch"),
        selector: None, shared_mcp: false, lsp: false,
        kind: TestOnlyBranch, suppress: Line,
    }
    DivergedCloneSibling = 603, "diverged-clone-sibling", "Diverged Clone Siblings", "audit" {
        aliases: &[], config_key: Some("diverged-clone-sibling"),
        selector: None, shared_mcp: false, lsp: false,
        kind: DivergedCloneSibling, suppress: Line,
    }
    AddedDependency = 604, "added-dependency", "Added Dependencies", "audit" {
        aliases: &[], config_key: Some("added-dependency"),
        selector: None, shared_mcp: false, lsp: false,
        kind: AddedDependency, suppress: None,
    }
    SharedState = 207, "shared-state", "Shared-state inventory", "architecture" {
        aliases: &[], config_key: None,
        selector: Some(Selector::SharedState), shared_mcp: false, lsp: false,
        kind: SharedState, suppress: Line,
    }
}

impl Rule {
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

    /// Resolve a canonical code or an accepted alias.
    pub fn from_token(token: &str) -> Option<Self> {
        RULES
            .iter()
            .find(|row| row.code == token || row.aliases.contains(&token))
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
    ($set:ident, $item:ident) => {
        /// A set of dense registry indices in declaration order.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $set([u64; 2]);

        const _: () = assert!(size_of::<$set>() == 16 && $item::COUNT <= 128);

        impl $set {
            /// Create an empty set.
            pub const fn empty() -> Self {
                Self([0; 2])
            }

            /// Return true if the set has no members.
            pub const fn is_empty(self) -> bool {
                self.0[0] | self.0[1] == 0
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
                Self([self.0[0] | other.0[0], self.0[1] | other.0[1]])
            }

            /// Visit each member once in bit order.
            pub fn iter(self) -> impl Iterator<Item = $item> {
                let mut words = self.0;
                std::iter::from_fn(move || {
                    let word = usize::from(words[0] == 0);
                    let bits = words[word];
                    if bits == 0 {
                        return None;
                    }
                    words[word] &= bits - 1;
                    Some($item::ALL[word * 64 + bits.trailing_zeros() as usize])
                })
            }
        }
    };
}

bitset!(RuleSet, Rule);
bitset!(SelectorSet, Selector);

impl SelectorSet {
    pub(crate) const fn difference(self, excluded: Self) -> Self {
        Self([self.0[0] & !excluded.0[0], self.0[1] & !excluded.0[1]])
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

const _: () = validate_rules(&RULES, &SELECTORS);
