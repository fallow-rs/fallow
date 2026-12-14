//! Stable numeric rule identities.

use crate::issue_meta::{ISSUE_KIND_META, IssueKindMeta, issue_meta_by_code};

macro_rules! define_rules {
    ($($variant:ident = $number:literal => $code:literal,)*) => {
        /// Stable rule numbers. Allocate a new number within the domain.
        /// Never renumber a rule or reuse a retired number.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum RuleId {
            $(#[doc = $code]
            $variant = $number,)*
        }

        /// All rule identities in domain order, independent of the order of the metadata.
        pub const ALL_RULES: &[RuleId] = &[$(RuleId::$variant,)*];

        impl RuleId {
            /// Return the unique registry row for this rule.
            #[must_use]
            pub const fn meta(self) -> &'static IssueKindMeta {
                match self {
                    $(Self::$variant => const { metadata_for(RuleId::$variant) },)*
                }
            }
        }

        #[cfg(test)]
        #[test]
        fn canonical_codes_keep_their_rule_identity() {
            $(assert_eq!(RuleId::from_code($code), Some(RuleId::$variant));)*
        }
    };
}

define_rules! {
    // Dead code
    UnusedFile = 100 => "unused-file",
    UnusedExport = 101 => "unused-export",
    UnusedType = 102 => "unused-type",
    PrivateTypeLeak = 103 => "private-type-leak",
    DeprecatedExportInUse = 104 => "deprecated-export-in-use",
    UnusedDependency = 105 => "unused-dependency",
    UnusedDevDependency = 106 => "unused-dev-dependency",
    UnusedOptionalDependency = 107 => "unused-optional-dependency",
    UnusedEnumMember = 108 => "unused-enum-member",
    UnusedClassMember = 109 => "unused-class-member",
    UnusedProtectedClassMember = 110 => "unused-protected-class-member",
    NamespaceEscape = 111 => "namespace-escape",
    TestOnlyExport = 112 => "test-only-export",
    LowSignalTest = 113 => "low-signal-test",
    UnusedNamespaceMember = 114 => "unused-namespace-member",
    UnusedStoreMember = 115 => "unused-store-member",
    UnresolvedImport = 116 => "unresolved-import",
    UnlistedDependency = 117 => "unlisted-dependency",
    UnlistedBinary = 118 => "unlisted-binary",
    DuplicateExport = 119 => "duplicate-export",
    DuplicateExportAlias = 120 => "duplicate-export-alias",
    TypeOnlyDependency = 121 => "type-only-dependency",
    TestOnlyDependency = 122 => "test-only-dependency",
    DevDependencyInProduction = 123 => "dev-dependency-in-production",
    InvalidClientExport = 124 => "invalid-client-export",
    MixedClientServerBarrel = 125 => "mixed-client-server-barrel",
    MisplacedDirective = 126 => "misplaced-directive",
    UnprovidedInject = 127 => "unprovided-inject",
    UnrenderedComponent = 128 => "unrendered-component",
    UnusedComponentProp = 129 => "unused-component-prop",
    AbsentComponentProp = 130 => "absent-component-prop",
    ConstantParameter = 131 => "constant-parameter",
    UnusedComponentEmit = 132 => "unused-component-emit",
    UnusedComponentInput = 133 => "unused-component-input",
    UnusedComponentOutput = 134 => "unused-component-output",
    UnusedSvelteEvent = 135 => "unused-svelte-event",
    UnusedServerAction = 136 => "unused-server-action",
    UnusedLoadDataKey = 137 => "unused-load-data-key",
    UnusedEffectLayer = 138 => "unused-effect-layer",
    UnusedTaggedError = 139 => "unused-tagged-error",
    UnproducedCatchTag = 140 => "unproduced-catch-tag",
    RouteCollision = 141 => "route-collision",
    DynamicSegmentNameConflict = 142 => "dynamic-segment-name-conflict",
    StaleSuppression = 143 => "stale-suppression",
    MissingSuppressionReason = 144 => "missing-suppression-reason",
    UnusedCatalogEntry = 145 => "unused-catalog-entry",
    EmptyCatalogGroup = 146 => "empty-catalog-group",
    UnresolvedCatalogReference = 147 => "unresolved-catalog-reference",
    UnusedDependencyOverride = 148 => "unused-dependency-override",
    MisconfiguredDependencyOverride = 149 => "misconfigured-dependency-override",
    PropDrilling = 150 => "prop-drilling",
    ThinWrapper = 151 => "thin-wrapper",
    DuplicatePropShape = 152 => "duplicate-prop-shape",
    // Architecture
    CircularDependency = 200 => "circular-dependency",
    ReExportCycle = 201 => "re-export-cycle",
    PackageCycle = 202 => "package-cycle",
    BoundaryViolation = 203 => "boundary-violation",
    BoundaryCoverage = 204 => "boundary-coverage",
    BoundaryCallViolation = 205 => "boundary-call-violation",
    PolicyViolation = 206 => "policy-violation",
    SharedState = 207 => "shared-state",
    // Duplication and health
    CodeDuplication = 300 => "code-duplication",
    CoverageGaps = 301 => "coverage-gaps",
    Complexity = 302 => "complexity",
    CssTokenDrift = 303 => "css-token-drift",
    CssDuplicateBlock = 304 => "css-duplicate-block",
    CssSelectorComplexity = 305 => "css-selector-complexity",
    CssDeadSurface = 306 => "css-dead-surface",
    CssBrokenReference = 307 => "css-broken-reference",
    // Feature flags
    FeatureFlag = 400 => "feature-flag",
    // Security
    SecuritySink = 500 => "security-sink",
    SecurityClientServerLeak = 501 => "security-client-server-leak",
    // Audit
    WeakenedTests = 600 => "weakened-tests",
    AddedSuppression = 601 => "added-suppression",
    TestOnlyBranch = 602 => "test-only-branch",
    DivergedCloneSibling = 603 => "diverged-clone-sibling",
    AddedDependency = 604 => "added-dependency",
}

impl RuleId {
    /// Return the permanent number of this rule.
    #[must_use]
    pub const fn code_number(self) -> u16 {
        self as u16
    }

    /// Resolve a canonical issue code. Aliases belong to the v3 token lookup.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        issue_meta_by_code(code).map(|row| row.rule_id)
    }
}

// Rust rejects duplicate discriminants. The compiler resolves each variant
// to a row. Equal lengths then exclude duplicate rows.
const _: () = assert!(ALL_RULES.len() == ISSUE_KIND_META.len());

const fn metadata_for(rule: RuleId) -> &'static IssueKindMeta {
    let mut rows = ISSUE_KIND_META;
    while let [row, rest @ ..] = rows {
        if row.rule_id.code_number() == rule.code_number() {
            return row;
        }
        rows = rest;
    }
    panic!("rule has no metadata")
}
