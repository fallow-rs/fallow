//! Inline suppression comment types and issue kind definitions.

pub use crate::issue_meta::{DEAD_CODE_FILTER_FLAGS, KNOWN_ISSUE_KIND_NAMES};

/// Issue kind for suppression matching.
///
/// # Examples
///
/// ```
/// use fallow_types::suppress::IssueKind;
///
/// let kind = IssueKind::parse("unused-export");
/// assert_eq!(kind, Some(IssueKind::UnusedExport));
///
/// // Round-trip through discriminant
/// let d = IssueKind::UnusedFile.to_discriminant();
/// assert_eq!(IssueKind::from_discriminant(d), Some(IssueKind::UnusedFile));
///
/// // Unknown strings return None
/// assert_eq!(IssueKind::parse("not-a-kind"), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    /// An unused file.
    UnusedFile,
    /// An unused export.
    UnusedExport,
    /// An unused type export.
    UnusedType,
    /// An exported signature that references a same-file private type.
    PrivateTypeLeak,
    /// An unused dependency.
    UnusedDependency,
    /// An unused dev dependency.
    UnusedDevDependency,
    /// An unused enum member.
    UnusedEnumMember,
    /// An unused class member.
    UnusedClassMember,
    /// An unresolved import.
    UnresolvedImport,
    /// An unlisted dependency.
    UnlistedDependency,
    /// A binary that a script or a process call runs, but that no installed
    /// or listed package provides.
    UnlistedBinary,
    /// A duplicate export name across modules.
    DuplicateExport,
    /// Code duplication.
    CodeDuplication,
    /// A circular dependency chain.
    CircularDependency,
    /// A cycle or self-loop in the re-export edge subgraph (barrel files
    /// re-exporting from each other in a loop). Structurally always a bug:
    /// chain propagation through the cycle is a no-op.
    ReExportCycle,
    /// A production dependency only imported via type-only imports.
    TypeOnlyDependency,
    /// A production dependency only imported by test files.
    TestOnlyDependency,
    /// An import that crosses an architecture boundary.
    BoundaryViolation,
    /// A runtime file or export with no test dependency path.
    CoverageGaps,
    /// A detected feature flag pattern.
    FeatureFlag,
    /// A function exceeding complexity thresholds (health command).
    Complexity,
    /// A suppression comment or JSDoc tag that no longer matches any issue.
    StaleSuppression,
    /// A pnpm catalog entry in pnpm-workspace.yaml not referenced by any workspace package.
    PnpmCatalogEntry,
    /// A named pnpm catalog group in pnpm-workspace.yaml with no entries.
    EmptyCatalogGroup,
    /// A workspace package.json reference (`catalog:` / `catalog:<name>`) pointing at
    /// a catalog that does not declare the consumed package.
    UnresolvedCatalogReference,
    /// A package-manager override whose target package is not declared in any
    /// workspace `package.json`.
    UnusedDependencyOverride,
    /// A package-manager override whose key or value cannot be parsed in its
    /// declaration source's grammar.
    MisconfiguredDependencyOverride,
    /// A `"use client"` file that transitively imports a module reading a
    /// non-public `process.env` secret (security candidate).
    SecurityClientServerLeak,
    /// A syntactic tainted-sink candidate matched against the data-driven
    /// security matcher catalogue (`security_matchers.toml`). ONE suppression
    /// token covers all catalogue categories.
    SecuritySink,
    /// A banned call or banned import matched by a declarative rule pack
    /// (`rulePacks` config). The bare token covers every pack rule; scoped
    /// tokens can target one `<pack>/<rule-id>` identity.
    PolicyViolation,
    /// A `"use client"` file that exports a Next.js server-only /
    /// route-segment config name (e.g. `metadata`, `revalidate`, `GET`).
    InvalidClientExport,
    /// A barrel file that re-exports both a `"use client"` origin module and a
    /// server-only origin module (Next.js App Router footgun: one import drags
    /// the other's directive context across the boundary).
    MixedClientServerBarrel,
    /// A `"use client"` / `"use server"` directive string written as an
    /// expression statement after a non-directive statement (an import, a
    /// const). It is no longer in the leading prologue, so the RSC bundler
    /// parses it as an ordinary string and silently ignores it.
    MisplacedDirective,
    /// A store member (Pinia `state` / `getters` / `actions` key, or a
    /// setup-store returned key) declared but never accessed by any consumer
    /// project-wide. Cross-graph: the store binding is imported (the module is
    /// reachable) yet a specific member is dead.
    UnusedStoreMember,
    /// A Vue `inject(KEY)` or Svelte `getContext(KEY)` whose symbol KEY is
    /// `provide`/`setContext`'d nowhere in the analyzed project. Cross-graph
    /// dead-half DI link: at runtime the inject returns `undefined`.
    UnprovidedInject,
    /// Two or more Next.js App Router route files that resolve to the same URL
    /// within one app-root (a guaranteed `next build` failure).
    RouteCollision,
    /// Sibling Next.js dynamic route segments at one tree position using
    /// different param spellings (`[id]` vs `[slug]`; a dev / runtime error
    /// that `next build` does NOT catch).
    DynamicSegmentNameConflict,
    /// A component defined in the project that is exported but never rendered
    /// (no JSX usage) anywhere across the analyzed project.
    UnrenderedComponent,
    /// A Vue `<script setup>` `defineProps`, Svelte 5 `$props()`, or React
    /// declared prop that is referenced NOWHERE inside its own component.
    /// Single-component dead-input direction.
    UnusedComponentProp,
    /// Used optional input absent from inspected reachable callers.
    AbsentComponentProp,
    /// A Vue `<script setup>` `defineEmits` declared event that is EMITTED
    /// nowhere inside its own single-file component (no `emit('<name>')` call).
    /// Single-file dead-input direction.
    UnusedComponentEmit,
    /// An Angular `@Input()` / signal `input()` / `model()` declared input that
    /// is read NOWHERE inside its own component (neither the inline/external
    /// template nor the class body). Single-file dead-input direction; the
    /// Angular analogue of `unused-component-prop`.
    UnusedComponentInput,
    /// An Angular `@Output()` / signal `output()` declared output that is
    /// EMITTED nowhere inside its own component (no `this.<output>.emit(...)`).
    /// Single-file dead-output direction; the Angular analogue of
    /// `unused-component-emit`.
    UnusedComponentOutput,
    /// A Next.js Server Action (an export of a `"use server"` file) that no code
    /// in the project references (no import-and-call, no `action={fn}` binding,
    /// no `<form action={fn}>`). Cross-graph dead-export direction, reclassified
    /// from `unused-export` for `"use server"` files.
    UnusedServerAction,
    /// A SvelteKit `+page.{ts,server.ts,js,server.js}` `load()` return-object key
    /// that no consumer reads: not off the sibling `+page.svelte`'s `data.<key>`,
    /// nor project-wide via `page.data.<key>` / `$page.data.<key>`. A dead load
    /// key runs a real server/DB fetch cost for data nothing renders.
    UnusedLoadDataKey,
    /// A React/Preact prop forwarded unchanged through `>= N` intermediate
    /// pass-through components until a component that substantively consumes it.
    /// Health signal, rule defaults to `off` (opt-in). Cross-graph: the chain
    /// spans multiple components / files.
    PropDrilling,
    /// A React/Preact component whose entire body is `return <Child {...props}/>`
    /// (a single spread-forwarded child render, no own value-add): pure
    /// structural indirection, a candidate for inlining. Health signal, rule
    /// defaults to `off` (opt-in).
    ThinWrapper,
    /// Three or more React/Preact components across two or more files whose
    /// statically-harvested prop NAME set is identical after stripping ubiquitous
    /// DOM / passthrough names (a missing shared `Props` type). Health signal,
    /// rule defaults to `off` (opt-in). Cross-graph: the group spans multiple
    /// components / files.
    DuplicatePropShape,
    /// A Svelte component dispatching a custom event via
    /// `createEventDispatcher()` whose event name is listened to NOWHERE in the
    /// analyzed project. Cross-file dead-output direction: the component fires an
    /// event nothing handles.
    UnusedSvelteEvent,
    /// A CSS / CSS-in-JS design-token DRIFT candidate surfaced in `fallow audit`
    /// as an advisory styling finding: a hardcoded value where a design token
    /// exists (a Tailwind arbitrary value like `w-[13px]`, or a near-duplicate
    /// token). Styling-domain finding produced by the health-time css pass (not
    /// dead-code); the rule defaults to `warn` and is verdict-neutral.
    CssTokenDrift,
    /// A CSS / CSS-in-JS DUPLICATE declaration block: a copy-pasted rule body
    /// repeated across selectors, a consolidation candidate. Styling-domain
    /// advisory (rule defaults to `warn`, verdict-neutral); the audit copy of
    /// this is changed-file-local.
    CssDuplicateBlock,
    /// A CSS selector / nesting / important-density complexity finding surfaced
    /// as advisory styling feedback. Styling-domain finding produced by the
    /// health-time css pass; defaults to `warn` and is verdict-neutral.
    CssSelectorComplexity,
    /// A CSS dead-surface finding, such as unused scoped SFC classes. Styling-
    /// domain advisory surfaced in `fallow audit`; defaults to `warn` and is
    /// verdict-neutral.
    CssDeadSurface,
    /// A CSS broken-reference finding, such as a class or keyframes reference
    /// that resolves to no stylesheet definition. Styling-domain advisory
    /// surfaced by deep CSS audit mode; defaults to `warn` and is
    /// verdict-neutral.
    CssBrokenReference,
    /// A `devDependencies` package imported by production (non-test, non-config)
    /// source code via a runtime/value import. It should be promoted to
    /// `dependencies` because a production-only install (`pnpm install --prod`)
    /// would omit it and break at runtime. The promote-side mirror of
    /// `test-only-dependency` / `type-only-dependency`.
    DevDependencyInProduction,
    /// An export whose leading JSDoc carries `@deprecated` and that still has
    /// at least one reachable reference. Reported at the export site with the
    /// consumer count and a capped consumer sample.
    DeprecatedExportInUse,
    /// A dependency cycle between workspace packages, built from resolved
    /// cross-package imports. Reported even when no file-level cycle exists.
    PackageCycle,
    /// An Effect layer whose every reference sits inside other layers that
    /// nothing uses. A layer with zero references stays an `unused-export` or
    /// an `unused-class-member`.
    UnusedEffectLayer,
    /// An Effect tagged error class that type positions or `catchTag` handlers
    /// reference, but that no code constructs, fails with, or reads as a value.
    UnusedTaggedError,
    /// A `catchTag("X")` / `catchTags({ X })` handler whose project tag `X` no
    /// code produces, when no `unused-tagged-error` finding already covers it.
    UnproducedCatchTag,
    /// An audit diff that weakens tests: a new skip or focus marker, removed
    /// test cases, fewer assertions, or a lowered coverage threshold.
    /// Audit-only, computed from the base and head text of changed files.
    WeakenedTests,
    /// An audit diff that adds a lint, type-check, coverage or Fallow
    /// suppression comment. Audit-only.
    AddedSuppression,
    /// An audit diff that adds a test-environment branch, such as
    /// `process.env.NODE_ENV === 'test'`, to a non-test source file.
    /// Audit-only.
    TestOnlyBranch,
    /// An audit diff that edits one instance of a base clone group so that it
    /// no longer matches its siblings, while no sibling changed. Audit-only.
    DivergedCloneSibling,
    /// An audit diff that adds a dependency to a `package.json`. Audit-only
    /// and off by default.
    AddedDependency,
    /// One module exports one binding under two or more names, for example
    /// `export const a = 1; export default a;`.
    DuplicateExportAlias,
    /// An exported member of an exported TypeScript namespace that no code
    /// reads (`export namespace N { export const a = 1 }`).
    UnusedNamespaceMember,
    /// Optional shared-state inventory sites, consumed outside core detectors.
    SharedState,
    /// A parameter that each visible call of its function passes in one way.
    ConstantParameter,
    /// A `protected` class member that neither its class nor a subclass reads.
    UnusedProtectedClassMember,
    /// A namespace binding that the code uses as a whole value, so every
    /// export of its target module gets credit and stays unchecked.
    NamespaceEscape,
    /// An export that only test-side files use: test, story, fixture
    /// and bench files, `production.ignore` files, and test helpers.
    TestOnlyExport,
    /// A test case that provides weak or noisy verification signal.
    LowSignalTest,
}

impl IssueKind {
    /// Stable inventory of all issue kinds.
    pub const ALL: &'static [Self] = &[
        Self::UnusedFile,
        Self::UnusedExport,
        Self::UnusedType,
        Self::PrivateTypeLeak,
        Self::UnusedDependency,
        Self::UnusedDevDependency,
        Self::UnusedEnumMember,
        Self::UnusedClassMember,
        Self::UnresolvedImport,
        Self::UnlistedDependency,
        Self::UnlistedBinary,
        Self::DuplicateExport,
        Self::CodeDuplication,
        Self::CircularDependency,
        Self::ReExportCycle,
        Self::TypeOnlyDependency,
        Self::TestOnlyDependency,
        Self::BoundaryViolation,
        Self::CoverageGaps,
        Self::FeatureFlag,
        Self::Complexity,
        Self::StaleSuppression,
        Self::PnpmCatalogEntry,
        Self::EmptyCatalogGroup,
        Self::UnresolvedCatalogReference,
        Self::UnusedDependencyOverride,
        Self::MisconfiguredDependencyOverride,
        Self::SecurityClientServerLeak,
        Self::SecuritySink,
        Self::PolicyViolation,
        Self::InvalidClientExport,
        Self::MixedClientServerBarrel,
        Self::MisplacedDirective,
        Self::UnusedStoreMember,
        Self::UnprovidedInject,
        Self::RouteCollision,
        Self::DynamicSegmentNameConflict,
        Self::UnrenderedComponent,
        Self::UnusedComponentProp,
        Self::AbsentComponentProp,
        Self::UnusedComponentEmit,
        Self::UnusedComponentInput,
        Self::UnusedComponentOutput,
        Self::UnusedServerAction,
        Self::UnusedLoadDataKey,
        Self::PropDrilling,
        Self::ThinWrapper,
        Self::DuplicatePropShape,
        Self::UnusedSvelteEvent,
        Self::CssTokenDrift,
        Self::CssDuplicateBlock,
        Self::CssSelectorComplexity,
        Self::CssDeadSurface,
        Self::CssBrokenReference,
        Self::DevDependencyInProduction,
        Self::DeprecatedExportInUse,
        Self::PackageCycle,
        Self::UnusedEffectLayer,
        Self::UnusedTaggedError,
        Self::UnproducedCatchTag,
        Self::WeakenedTests,
        Self::AddedSuppression,
        Self::TestOnlyBranch,
        Self::DivergedCloneSibling,
        Self::AddedDependency,
        Self::DuplicateExportAlias,
        Self::UnusedNamespaceMember,
        Self::SharedState,
        Self::ConstantParameter,
        Self::UnusedProtectedClassMember,
        Self::NamespaceEscape,
        Self::TestOnlyExport,
        Self::LowSignalTest,
    ];

    /// Whether dead-code stale-suppression detection skips this kind.
    ///
    /// Non-core kinds are checked by other commands (`fallow dupes`,
    /// `fallow health`, `fallow flags`, `fallow audit`) or are manifest-level
    /// rules with no file-scoped core detector consuming them via
    /// `SuppressionContext`.
    #[must_use]
    pub fn is_non_core_stale_kind(self) -> bool {
        NON_CORE_KINDS.contains(&self)
    }

    /// Parse an issue kind from the string tokens used in CLI output and suppression comments.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        crate::issue_meta::issue_meta_for_token(s).and_then(|meta| meta.kind)
    }

    /// Convert to a u8 discriminant for compact cache storage.
    #[must_use]
    pub const fn to_discriminant(self) -> u8 {
        match self {
            Self::UnusedFile => 1,
            Self::UnusedExport => 2,
            Self::UnusedType => 3,
            Self::PrivateTypeLeak => 4,
            Self::UnusedDependency => 5,
            Self::UnusedDevDependency => 6,
            Self::UnusedEnumMember => 7,
            Self::UnusedClassMember => 8,
            Self::UnresolvedImport => 9,
            Self::UnlistedDependency => 10,
            Self::DuplicateExport => 11,
            Self::CodeDuplication => 12,
            Self::CircularDependency => 13,
            Self::TypeOnlyDependency => 14,
            Self::TestOnlyDependency => 15,
            Self::BoundaryViolation => 16,
            Self::CoverageGaps => 17,
            Self::FeatureFlag => 18,
            Self::Complexity => 19,
            Self::StaleSuppression => 20,
            Self::PnpmCatalogEntry => 21,
            Self::UnresolvedCatalogReference => 22,
            Self::UnusedDependencyOverride => 23,
            Self::MisconfiguredDependencyOverride => 24,
            Self::EmptyCatalogGroup => 25,
            Self::ReExportCycle => 26,
            Self::SecurityClientServerLeak => 27,
            Self::SecuritySink => 28,
            Self::PolicyViolation => 29,
            Self::InvalidClientExport => 30,
            Self::MixedClientServerBarrel => 31,
            Self::MisplacedDirective => 32,
            Self::UnusedStoreMember => 33,
            Self::UnprovidedInject => 34,
            Self::RouteCollision => 35,
            Self::DynamicSegmentNameConflict => 36,
            Self::UnrenderedComponent => 37,
            Self::UnusedComponentProp => 38,
            Self::UnusedComponentEmit => 39,
            Self::UnusedServerAction => 40,
            Self::UnusedLoadDataKey => 41,
            Self::PropDrilling => 42,
            Self::ThinWrapper => 43,
            Self::DuplicatePropShape => 44,
            Self::UnusedComponentInput => 45,
            Self::UnusedComponentOutput => 46,
            Self::UnusedSvelteEvent => 47,
            Self::CssTokenDrift => 48,
            Self::CssDuplicateBlock => 49,
            Self::CssSelectorComplexity => 50,
            Self::CssDeadSurface => 51,
            Self::CssBrokenReference => 52,
            Self::DevDependencyInProduction => 53,
            Self::DeprecatedExportInUse => 54,
            Self::PackageCycle => 55,
            Self::AbsentComponentProp => 56,
            Self::UnusedEffectLayer => 57,
            Self::UnusedTaggedError => 58,
            Self::UnproducedCatchTag => 59,
            Self::WeakenedTests => 60,
            Self::AddedSuppression => 61,
            Self::TestOnlyBranch => 62,
            Self::DivergedCloneSibling => 63,
            Self::AddedDependency => 64,
            Self::DuplicateExportAlias => 65,
            Self::UnlistedBinary => 66,
            Self::UnusedNamespaceMember => 67,
            Self::SharedState => 68,
            Self::ConstantParameter => 69,
            Self::UnusedProtectedClassMember => 70,
            Self::NamespaceEscape => 71,
            Self::TestOnlyExport => 72,
            Self::LowSignalTest => 73,
        }
    }

    /// Reconstruct from a cache discriminant.
    #[must_use]
    pub const fn from_discriminant(d: u8) -> Option<Self> {
        match d {
            1 => Some(Self::UnusedFile),
            2 => Some(Self::UnusedExport),
            3 => Some(Self::UnusedType),
            4 => Some(Self::PrivateTypeLeak),
            5 => Some(Self::UnusedDependency),
            6 => Some(Self::UnusedDevDependency),
            7 => Some(Self::UnusedEnumMember),
            8 => Some(Self::UnusedClassMember),
            9 => Some(Self::UnresolvedImport),
            10 => Some(Self::UnlistedDependency),
            11 => Some(Self::DuplicateExport),
            12 => Some(Self::CodeDuplication),
            13 => Some(Self::CircularDependency),
            14 => Some(Self::TypeOnlyDependency),
            15 => Some(Self::TestOnlyDependency),
            16 => Some(Self::BoundaryViolation),
            17 => Some(Self::CoverageGaps),
            18 => Some(Self::FeatureFlag),
            19 => Some(Self::Complexity),
            20 => Some(Self::StaleSuppression),
            21 => Some(Self::PnpmCatalogEntry),
            22 => Some(Self::UnresolvedCatalogReference),
            23 => Some(Self::UnusedDependencyOverride),
            24 => Some(Self::MisconfiguredDependencyOverride),
            25 => Some(Self::EmptyCatalogGroup),
            26 => Some(Self::ReExportCycle),
            27 => Some(Self::SecurityClientServerLeak),
            28 => Some(Self::SecuritySink),
            29 => Some(Self::PolicyViolation),
            30 => Some(Self::InvalidClientExport),
            31 => Some(Self::MixedClientServerBarrel),
            32 => Some(Self::MisplacedDirective),
            33 => Some(Self::UnusedStoreMember),
            34 => Some(Self::UnprovidedInject),
            35 => Some(Self::RouteCollision),
            36 => Some(Self::DynamicSegmentNameConflict),
            37 => Some(Self::UnrenderedComponent),
            38 => Some(Self::UnusedComponentProp),
            39 => Some(Self::UnusedComponentEmit),
            40 => Some(Self::UnusedServerAction),
            41 => Some(Self::UnusedLoadDataKey),
            42 => Some(Self::PropDrilling),
            43 => Some(Self::ThinWrapper),
            44 => Some(Self::DuplicatePropShape),
            45 => Some(Self::UnusedComponentInput),
            46 => Some(Self::UnusedComponentOutput),
            47 => Some(Self::UnusedSvelteEvent),
            48 => Some(Self::CssTokenDrift),
            49 => Some(Self::CssDuplicateBlock),
            50 => Some(Self::CssSelectorComplexity),
            51 => Some(Self::CssDeadSurface),
            52 => Some(Self::CssBrokenReference),
            53 => Some(Self::DevDependencyInProduction),
            54 => Some(Self::DeprecatedExportInUse),
            55 => Some(Self::PackageCycle),
            56 => Some(Self::AbsentComponentProp),
            57 => Some(Self::UnusedEffectLayer),
            58 => Some(Self::UnusedTaggedError),
            59 => Some(Self::UnproducedCatchTag),
            60 => Some(Self::WeakenedTests),
            61 => Some(Self::AddedSuppression),
            62 => Some(Self::TestOnlyBranch),
            63 => Some(Self::DivergedCloneSibling),
            64 => Some(Self::AddedDependency),
            65 => Some(Self::DuplicateExportAlias),
            66 => Some(Self::UnlistedBinary),
            67 => Some(Self::UnusedNamespaceMember),
            68 => Some(Self::SharedState),
            69 => Some(Self::ConstantParameter),
            70 => Some(Self::UnusedProtectedClassMember),
            71 => Some(Self::NamespaceEscape),
            72 => Some(Self::TestOnlyExport),
            73 => Some(Self::LowSignalTest),
            _ => None,
        }
    }
}

/// One scoped rule-pack policy suppression target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PolicyRuleSuppression {
    /// Rule-pack name.
    pub pack: String,
    /// Rule id within the pack.
    pub rule_id: String,
}

impl PolicyRuleSuppression {
    /// Build a scoped policy suppression target.
    #[must_use]
    pub fn new(pack: impl Into<String>, rule_id: impl Into<String>) -> Self {
        Self {
            pack: pack.into(),
            rule_id: rule_id.into(),
        }
    }

    /// Canonical suppression token.
    #[must_use]
    pub fn token(&self) -> String {
        format!("policy-violation:{}/{}", self.pack, self.rule_id)
    }
}

/// A specific suppression target parsed from a comment token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuppressionTarget {
    /// A regular issue-kind token such as `unused-export` or bare
    /// `policy-violation`.
    Issue(IssueKind),
    /// A scoped rule-pack policy token such as
    /// `policy-violation:team-policy/no-child-process`.
    PolicyRule(PolicyRuleSuppression),
    /// A specific security rule code such as `sql-injection`,
    /// `hardcoded-secret`, `client-server-leak`, or `server-only-import`.
    SecurityCode(&'static str),
}

impl SuppressionTarget {
    /// Return the regular issue kind when this target is a bare issue-kind
    /// token.
    #[must_use]
    pub const fn issue_kind(&self) -> Option<IssueKind> {
        match self {
            Self::Issue(kind) => Some(*kind),
            Self::PolicyRule(_) | Self::SecurityCode(_) => None,
        }
    }

    /// Return the specific security rule code when this target names one.
    #[must_use]
    pub const fn security_code(&self) -> Option<&'static str> {
        match self {
            Self::SecurityCode(code) => Some(*code),
            Self::Issue(_) | Self::PolicyRule(_) => None,
        }
    }

    /// Canonical suppression token for output and active-suppression capture.
    #[must_use]
    pub fn token(&self) -> String {
        match self {
            Self::Issue(kind) => issue_kind_to_kebab(*kind).to_owned(),
            Self::PolicyRule(rule) => rule.token(),
            Self::SecurityCode(code) => (*code).to_owned(),
        }
    }
}

/// Issue kinds whose staleness dead-code analysis does not check.
///
/// Covers kinds checked outside dead-code detection (`fallow dupes`,
/// `fallow health`, `fallow flags`, `fallow audit`) and manifest-level rules
/// with no file-scoped core detector. Both core stale-suppression filtering
/// and `fallow suppressions` inventory reporting read this list so they stay
/// in sync.
pub const NON_CORE_KINDS: &[IssueKind] = &[
    IssueKind::SharedState,
    IssueKind::Complexity,
    IssueKind::CoverageGaps,
    IssueKind::FeatureFlag,
    IssueKind::CodeDuplication,
    IssueKind::CssTokenDrift,
    IssueKind::CssDuplicateBlock,
    IssueKind::CssSelectorComplexity,
    IssueKind::CssDeadSurface,
    IssueKind::CssBrokenReference,
    IssueKind::UnusedDependency,
    IssueKind::UnusedDevDependency,
    IssueKind::UnlistedDependency,
    IssueKind::UnlistedBinary,
    IssueKind::TypeOnlyDependency,
    IssueKind::TestOnlyDependency,
    IssueKind::DevDependencyInProduction,
    IssueKind::PnpmCatalogEntry,
    IssueKind::EmptyCatalogGroup,
    IssueKind::UnresolvedCatalogReference,
    IssueKind::UnusedDependencyOverride,
    IssueKind::MisconfiguredDependencyOverride,
    IssueKind::StaleSuppression,
    // Diff-risk rules: `fallow audit` consumes these tokens from the head
    // text of changed files, so no core detector checks them.
    IssueKind::WeakenedTests,
    IssueKind::AddedSuppression,
    IssueKind::TestOnlyBranch,
    IssueKind::DivergedCloneSibling,
    IssueKind::AddedDependency,
];

/// Convert an [`IssueKind`] to its canonical suppression token.
#[must_use]
pub fn issue_kind_to_kebab(kind: IssueKind) -> &'static str {
    let Some(meta) = crate::issue_meta::issue_meta_by_kind(kind) else {
        unreachable!("IssueKind {kind:?} has no metadata row");
    };
    meta.suppress_token.unwrap_or(meta.code)
}

/// Parse a suppression token into a structured target.
#[must_use]
pub fn parse_suppression_target(token: &str) -> Option<SuppressionTarget> {
    parse_policy_rule_suppression_token(token)
        .map(SuppressionTarget::PolicyRule)
        .or_else(|| IssueKind::parse(token).map(SuppressionTarget::Issue))
        .or_else(|| {
            crate::security_rules::canonical_security_rule_code(token)
                .map(SuppressionTarget::SecurityCode)
        })
}

/// Reserved policy pack name for top-level `bannedDependencies` config rules.
pub const BANNED_DEPENDENCIES_PACK: &str = "banned-dependencies";

/// Parse canonical scoped policy suppression tokens.
///
/// The plural prefix is accepted for consistency with the bare legacy alias,
/// but output always uses singular `policy-violation:`.
#[must_use]
pub fn parse_policy_rule_suppression_token(token: &str) -> Option<PolicyRuleSuppression> {
    let identity = token
        .strip_prefix("policy-violation:")
        .or_else(|| token.strip_prefix("policy-violations:"))?;
    let (pack, rule_id) = identity.split_once('/')?;
    if !is_valid_policy_identifier(pack) {
        return None;
    }
    if pack == BANNED_DEPENDENCIES_PACK {
        if !is_valid_banned_dependency_pattern(rule_id) {
            return None;
        }
        return Some(PolicyRuleSuppression::new(pack, rule_id));
    }
    if rule_id.contains('/') || !is_valid_policy_identifier(rule_id) {
        return None;
    }
    Some(PolicyRuleSuppression::new(pack, rule_id))
}

/// Whether a rule-pack name or rule id can be used inside
/// `policy-violation:<pack>/<rule-id>` without escaping.
#[must_use]
pub fn is_valid_policy_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validate a `bannedDependencies` package pattern.
///
/// Accepts unscoped packages (`moment`), scoped packages (`@aws-sdk/client-s3`),
/// scope wildcards (`@legacy/*`), and exact subpath patterns (`lodash/fp`,
/// `@org/ui/internal`). Returns a static reason string when rejected.
#[must_use]
pub fn banned_dependency_pattern_error(value: &str) -> Option<&'static str> {
    if let Some(err) = validate_pattern_chars_and_segments(value) {
        return Some(err);
    }
    if let Some(scoped) = value.strip_prefix('@') {
        return validate_scoped_pattern(scoped);
    }
    validate_unscoped_pattern(value)
}

fn validate_pattern_chars_and_segments(value: &str) -> Option<&'static str> {
    if value.is_empty() || value != value.trim() {
        return Some("must be a non-empty package name without leading or trailing whitespace");
    }
    if value
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Some("must not contain whitespace or control characters");
    }
    if value.contains(':') {
        return Some("must not contain `:`; list the bare package name without a protocol prefix");
    }
    if value.contains(',') {
        return Some("must not contain `,`; list one package pattern per entry");
    }
    if value.contains('\\') {
        return Some("must use `/` as the separator, not `\\`");
    }
    if value.starts_with('/') || value.ends_with('/') || value.contains("//") {
        return Some("must not start or end with `/` or contain empty path segments");
    }
    if value.starts_with("./") || value.starts_with("../") || value == "." || value == ".." {
        return Some("must be a package name, not a relative file path");
    }
    if value
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Some("must not contain `.` or `..` path segments");
    }
    None
}

fn validate_scoped_pattern(scoped: &str) -> Option<&'static str> {
    let Some((scope, rest)) = scoped.split_once('/') else {
        return Some("scoped package pattern must have the form `@scope/package` or `@scope/*`");
    };
    if scope.is_empty() || scope.contains('@') || scope.contains('*') {
        return Some("scope segment must be non-empty and contain no `@` or `*`");
    }
    if rest == "*" {
        return None;
    }
    validate_unscoped_pattern(rest)
}

fn validate_unscoped_pattern(segment: &str) -> Option<&'static str> {
    if segment.contains('*') {
        return Some("only the scope wildcard form `@scope/*` may contain `*`");
    }
    if segment.contains('@') {
        return Some("must not specify a version range; list the package name only");
    }
    None
}

/// Whether `value` is a valid `bannedDependencies` package pattern.
#[must_use]
pub fn is_valid_banned_dependency_pattern(value: &str) -> bool {
    banned_dependency_pattern_error(value).is_none()
}

/// A suppression directive parsed from a source comment.
///
/// # Examples
///
/// ```
/// use fallow_types::suppress::{Suppression, IssueKind};
///
/// // File-wide suppression (line 0, no specific kind)
/// let file_wide = Suppression::all(0, 1);
/// assert_eq!(file_wide.line, 0);
///
/// // Line-specific suppression for unused exports
/// let line_suppress = Suppression::issue(42, 41, IssueKind::UnusedExport);
/// assert_eq!(line_suppress.issue_kind_target(), Some(IssueKind::UnusedExport));
/// ```
#[derive(Debug, Clone)]
pub struct Suppression {
    /// 1-based line this suppression applies to. 0 = file-wide suppression.
    /// For a range, the first line inside the range.
    pub line: u32,
    /// 1-based line where the suppression comment itself appears.
    /// For `fallow-ignore-next-line`, this is `line - 1`.
    /// For `fallow-ignore-file`, this is the actual line of the comment in the source.
    pub comment_line: u32,
    /// None = suppress all issue kinds on this line or file.
    pub target: Option<SuppressionTarget>,
    /// Human-authored reason after `--`, when present.
    pub reason: Option<String>,
    /// What the suppression covers: the file, one line, or a range of lines.
    pub scope: SuppressionScope,
}

/// What one suppression covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressionScope {
    /// A `fallow-ignore-file` marker. [`Suppression::line`] is 0.
    File,
    /// A `fallow-ignore-next-line` marker for [`Suppression::line`].
    Line,
    /// A `fallow-ignore-start` / `fallow-ignore-end` pair. The range covers
    /// the lines from [`Suppression::line`] up to, but not including,
    /// `end_line`. Only clone detection applies a range: the line and file
    /// predicates of [`Suppression`] never match a range entry.
    Range {
        /// 1-based line of the `fallow-ignore-end` comment.
        end_line: u32,
    },
}

impl SuppressionScope {
    /// The file or line scope that a plain marker for `line` has.
    #[must_use]
    pub const fn for_line(line: u32) -> Self {
        if line == 0 { Self::File } else { Self::Line }
    }
}

impl Suppression {
    /// Build a blanket suppression.
    #[must_use]
    pub const fn all(line: u32, comment_line: u32) -> Self {
        Self {
            line,
            comment_line,
            target: None,
            reason: None,
            scope: SuppressionScope::for_line(line),
        }
    }

    /// Build a regular issue-kind suppression.
    #[must_use]
    pub const fn issue(line: u32, comment_line: u32, kind: IssueKind) -> Self {
        Self {
            line,
            comment_line,
            target: Some(SuppressionTarget::Issue(kind)),
            reason: None,
            scope: SuppressionScope::for_line(line),
        }
    }

    /// Build a range suppression for one issue kind.
    ///
    /// `first_line` is the first line inside the range, `comment_line` the
    /// line of the `fallow-ignore-start` comment, and `end_line` the line of
    /// the `fallow-ignore-end` comment.
    #[must_use]
    pub const fn range(first_line: u32, comment_line: u32, end_line: u32, kind: IssueKind) -> Self {
        Self {
            line: first_line,
            comment_line,
            target: Some(SuppressionTarget::Issue(kind)),
            reason: None,
            scope: SuppressionScope::Range { end_line },
        }
    }

    /// The `fallow-ignore-end` line when this suppression is a range.
    #[must_use]
    pub const fn range_end_line(&self) -> Option<u32> {
        match self.scope {
            SuppressionScope::Range { end_line } => Some(end_line),
            SuppressionScope::File | SuppressionScope::Line => None,
        }
    }

    /// Whether this suppression is a range that covers `line`.
    #[must_use]
    pub const fn range_covers_line(&self, line: u32) -> bool {
        match self.scope {
            SuppressionScope::Range { end_line } => line >= self.line && line < end_line,
            SuppressionScope::File | SuppressionScope::Line => false,
        }
    }

    /// Build a scoped rule-pack policy suppression.
    #[must_use]
    pub fn policy_rule(
        line: u32,
        comment_line: u32,
        pack: impl Into<String>,
        rule_id: impl Into<String>,
    ) -> Self {
        Self {
            line,
            comment_line,
            target: Some(SuppressionTarget::PolicyRule(PolicyRuleSuppression::new(
                pack, rule_id,
            ))),
            reason: None,
            scope: SuppressionScope::for_line(line),
        }
    }

    /// Return a copy with a parsed suppression reason attached.
    #[must_use]
    pub fn with_reason(mut self, reason: Option<String>) -> Self {
        self.reason = reason;
        self
    }

    /// The bare issue kind if this suppression targets one.
    #[must_use]
    pub const fn issue_kind_target(&self) -> Option<IssueKind> {
        match &self.target {
            Some(SuppressionTarget::Issue(kind)) => Some(*kind),
            Some(SuppressionTarget::PolicyRule(_) | SuppressionTarget::SecurityCode(_)) | None => {
                None
            }
        }
    }

    /// The scoped policy target if this suppression targets one rule-pack rule.
    #[must_use]
    pub const fn policy_rule_target(&self) -> Option<&PolicyRuleSuppression> {
        match &self.target {
            Some(SuppressionTarget::PolicyRule(rule)) => Some(rule),
            Some(SuppressionTarget::Issue(_) | SuppressionTarget::SecurityCode(_)) | None => None,
        }
    }

    /// The specific security rule code if this suppression targets one.
    #[must_use]
    pub const fn security_code_target(&self) -> Option<&'static str> {
        match &self.target {
            Some(SuppressionTarget::SecurityCode(code)) => Some(*code),
            Some(SuppressionTarget::Issue(_) | SuppressionTarget::PolicyRule(_)) | None => None,
        }
    }

    /// Canonical token for this suppression, or `None` for blanket comments.
    #[must_use]
    pub fn target_token(&self) -> Option<String> {
        self.target.as_ref().map(SuppressionTarget::token)
    }

    /// Whether the comment applies to `line`. A range never applies here.
    #[must_use]
    pub const fn applies_to_line(&self, line: u32) -> bool {
        match self.scope {
            SuppressionScope::File => true,
            SuppressionScope::Line => self.line == line,
            SuppressionScope::Range { .. } => false,
        }
    }

    /// Whether this suppression covers a regular issue kind on a line.
    ///
    /// Scoped policy-rule targets intentionally do not match this generic
    /// predicate. Policy detection uses [`Self::matches_policy_rule`] so the
    /// exact pack and rule id are available.
    #[must_use]
    pub fn matches_issue_kind(&self, line: u32, kind: IssueKind) -> bool {
        self.applies_to_line(line)
            && match &self.target {
                None => true,
                Some(SuppressionTarget::Issue(target_kind)) => *target_kind == kind,
                Some(SuppressionTarget::PolicyRule(_) | SuppressionTarget::SecurityCode(_)) => {
                    false
                }
            }
    }

    /// Whether this suppression covers a security finding of `group_kind` and
    /// specific rule `code` on `line`.
    #[must_use]
    pub fn matches_security_rule(&self, line: u32, group_kind: IssueKind, code: &str) -> bool {
        self.applies_to_line(line)
            && match &self.target {
                None => true,
                Some(SuppressionTarget::Issue(target_kind)) => *target_kind == group_kind,
                Some(SuppressionTarget::SecurityCode(target_code)) => *target_code == code,
                Some(SuppressionTarget::PolicyRule(_)) => false,
            }
    }

    /// Whether this file-level suppression covers a security finding of
    /// `group_kind` and specific rule `code`.
    #[must_use]
    pub fn matches_security_file(&self, group_kind: IssueKind, code: &str) -> bool {
        self.scope == SuppressionScope::File
            && match &self.target {
                None => true,
                Some(SuppressionTarget::Issue(target_kind)) => *target_kind == group_kind,
                Some(SuppressionTarget::SecurityCode(target_code)) => *target_code == code,
                Some(SuppressionTarget::PolicyRule(_)) => false,
            }
    }

    /// Whether this suppression hides a stale-suppression finding for the
    /// suppression comment on `comment_line`.
    ///
    /// Only an explicit `stale-suppression` comment hides such a finding. A
    /// marker with no kind does not, so a chain of markers cannot hide each
    /// other. A `stale-suppression` comment is never stale itself.
    #[must_use]
    pub fn hides_stale_finding_on(&self, comment_line: u32) -> bool {
        matches!(self.issue_kind_target(), Some(IssueKind::StaleSuppression))
            && self.applies_to_line(comment_line)
    }

    /// Whether this suppression covers a policy finding on a line.
    #[must_use]
    pub fn matches_policy_rule(&self, line: u32, pack: &str, rule_id: &str) -> bool {
        self.applies_to_line(line)
            && match &self.target {
                None | Some(SuppressionTarget::Issue(IssueKind::PolicyViolation)) => true,
                Some(SuppressionTarget::Issue(_) | SuppressionTarget::SecurityCode(_)) => false,
                Some(SuppressionTarget::PolicyRule(target)) => {
                    target.pack == pack && target.rule_id == rule_id
                }
            }
    }
}

/// Check if a specific issue at a given line should be suppressed.
#[must_use]
pub fn is_suppressed(suppressions: &[Suppression], line: u32, kind: IssueKind) -> bool {
    suppressions
        .iter()
        .any(|suppression| suppression.matches_issue_kind(line, kind))
}

/// Check if the entire file is suppressed for issue types that do not have line numbers.
#[must_use]
pub fn is_file_suppressed(suppressions: &[Suppression], kind: IssueKind) -> bool {
    suppressions.iter().any(|suppression| {
        suppression.scope == SuppressionScope::File && suppression.matches_issue_kind(0, kind)
    })
}

/// What is wrong with one `fallow-ignore-start` or `fallow-ignore-end`
/// marker. A marker with a problem has no effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RangeMarkerProblemKind {
    /// A `fallow-ignore-start` with no `fallow-ignore-end` after it.
    UnclosedStart,
    /// A `fallow-ignore-end` with no open `fallow-ignore-start`.
    UnmatchedEnd,
    /// A `fallow-ignore-start` inside an open range. The outer range applies.
    NestedStart,
    /// A range marker without an issue kind. A range needs
    /// `code-duplication`.
    MissingKind,
    /// A range marker names an issue kind other than `code-duplication`.
    /// The `code-duplication` part of the same marker still applies.
    UnsupportedKind,
    /// A range marker shares its line with code. A range marker must be on
    /// its own line.
    NotOwnLine,
}

impl RangeMarkerProblemKind {
    /// Stable one-byte code for cache storage.
    #[must_use]
    pub const fn to_code(self) -> u8 {
        match self {
            Self::UnclosedStart => 1,
            Self::UnmatchedEnd => 2,
            Self::NestedStart => 3,
            Self::MissingKind => 4,
            Self::UnsupportedKind => 5,
            Self::NotOwnLine => 6,
        }
    }

    /// Read a code that [`Self::to_code`] wrote.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::UnclosedStart),
            2 => Some(Self::UnmatchedEnd),
            3 => Some(Self::NestedStart),
            4 => Some(Self::MissingKind),
            5 => Some(Self::UnsupportedKind),
            6 => Some(Self::NotOwnLine),
            _ => None,
        }
    }

    /// One-sentence description for human output.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::UnclosedStart => {
                "fallow-ignore-start has no fallow-ignore-end, so it suppresses nothing"
            }
            Self::UnmatchedEnd => {
                "fallow-ignore-end has no fallow-ignore-start before it (each range marker must be on its own line)"
            }
            Self::NestedStart => {
                "fallow-ignore-start is inside an open range; the outer range applies"
            }
            Self::MissingKind => {
                "range markers need the code-duplication kind; this marker suppresses nothing"
            }
            Self::UnsupportedKind => {
                "range markers support only code-duplication; this kind is not suppressed"
            }
            Self::NotOwnLine => {
                "range marker shares its line with code, so it suppresses nothing; put it on its own line"
            }
        }
    }
}

/// One range marker with a problem, at a line of one file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RangeMarkerProblem {
    /// 1-based line of the marker comment.
    pub line: u32,
    /// What is wrong with the marker.
    #[serde(rename = "problem")]
    pub kind: RangeMarkerProblemKind,
    /// The kind token that the range does not support. Present only for
    /// `unsupported_kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// A suppression token that did not parse to any known `IssueKind`.
///
/// Emitted alongside `Suppression` when a `// fallow-ignore-*` marker contains
/// a typo or an obsolete issue-kind name. The known tokens on the same marker
/// are recorded as normal `Suppression` entries; this struct preserves the
/// unknown token so the downstream `find_stale` pass can surface it as a
/// `StaleSuppression` finding with `kind_known: false`. Without this, the
/// entire suppression line would be discarded silently. See issue #449.
#[derive(Debug, Clone)]
pub struct UnknownSuppressionKind {
    /// 1-based line where the suppression comment itself appears.
    pub comment_line: u32,
    /// Whether the marker was `fallow-ignore-file` (`true`) or
    /// `fallow-ignore-next-line` (`false`).
    pub is_file_level: bool,
    /// The verbatim token from the marker that did not parse.
    pub token: String,
    /// Human-authored reason after `--`, when present.
    pub reason: Option<String>,
}

/// Find the closest known issue-kind name to `input` when it is plausibly a typo.
///
/// Applies the policy of [`crate::levenshtein::closest_match`].
#[must_use]
pub fn closest_known_kind_name(input: &str) -> Option<&'static str> {
    crate::levenshtein::closest_match(
        input,
        KNOWN_ISSUE_KIND_NAMES
            .iter()
            .copied()
            .chain(crate::security_rules::all_security_rule_codes()),
    )
}

const _: () = assert!(std::mem::size_of::<IssueKind>() == 1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_kind_parse_accepts_registry_codes_and_aliases() {
        for meta in crate::issue_meta::ISSUE_KIND_META
            .iter()
            .filter(|meta| meta.kind.is_some())
        {
            let expected = meta.kind;
            assert_eq!(
                IssueKind::parse(meta.code),
                expected,
                "canonical registry token {} must parse",
                meta.code
            );
            for alias in meta.aliases {
                assert_eq!(
                    IssueKind::parse(alias),
                    expected,
                    "registry alias {alias} must parse as {}",
                    meta.code
                );
            }
        }
    }

    #[test]
    fn issue_kind_parse_accepts_registry_suppression_tokens() {
        for meta in crate::issue_meta::ISSUE_KIND_META {
            let (Some(kind), Some(token)) = (meta.kind, meta.suppress_token) else {
                continue;
            };
            assert_eq!(
                IssueKind::parse(token),
                Some(kind),
                "registry suppression token {token} must parse as {}",
                meta.code
            );
        }
    }

    #[test]
    fn issue_kind_parse_accepts_diff_risk_tokens() {
        let cases = [
            ("weakened-tests", IssueKind::WeakenedTests),
            ("added-suppression", IssueKind::AddedSuppression),
            ("test-only-branch", IssueKind::TestOnlyBranch),
            ("diverged-clone-sibling", IssueKind::DivergedCloneSibling),
            ("added-dependency", IssueKind::AddedDependency),
        ];
        for (token, kind) in cases {
            assert_eq!(IssueKind::parse(token), Some(kind), "{token}");
            assert_eq!(issue_kind_to_kebab(kind), token);
        }
    }

    #[test]
    fn issue_kind_from_str_unknown() {
        assert_eq!(IssueKind::parse("foo"), None);
        assert_eq!(IssueKind::parse(""), None);
    }

    #[test]
    fn issue_kind_from_str_near_misses() {
        assert_eq!(IssueKind::parse("Unused-File"), None);
        assert_eq!(IssueKind::parse("UNUSED-EXPORT"), None);
        assert_eq!(IssueKind::parse("unused_file"), None);
        assert_eq!(IssueKind::parse("unused-files"), None);
    }

    #[test]
    fn discriminant_out_of_range() {
        // Pin exact discriminants so an inserted or reordered variant that
        // shifts wire values is caught. `ALL` is not discriminant-ordered, so
        // the mapping is spelled out explicitly, and the row count is checked
        // against `ALL` below so a new variant cannot be added without a row.
        let cases: &[(u8, IssueKind)] = &[
            (1, IssueKind::UnusedFile),
            (2, IssueKind::UnusedExport),
            (3, IssueKind::UnusedType),
            (4, IssueKind::PrivateTypeLeak),
            (5, IssueKind::UnusedDependency),
            (6, IssueKind::UnusedDevDependency),
            (7, IssueKind::UnusedEnumMember),
            (8, IssueKind::UnusedClassMember),
            (9, IssueKind::UnresolvedImport),
            (10, IssueKind::UnlistedDependency),
            (11, IssueKind::DuplicateExport),
            (12, IssueKind::CodeDuplication),
            (13, IssueKind::CircularDependency),
            (14, IssueKind::TypeOnlyDependency),
            (15, IssueKind::TestOnlyDependency),
            (16, IssueKind::BoundaryViolation),
            (17, IssueKind::CoverageGaps),
            (18, IssueKind::FeatureFlag),
            (19, IssueKind::Complexity),
            (20, IssueKind::StaleSuppression),
            (21, IssueKind::PnpmCatalogEntry),
            (22, IssueKind::UnresolvedCatalogReference),
            (23, IssueKind::UnusedDependencyOverride),
            (24, IssueKind::MisconfiguredDependencyOverride),
            (25, IssueKind::EmptyCatalogGroup),
            (26, IssueKind::ReExportCycle),
            (27, IssueKind::SecurityClientServerLeak),
            (28, IssueKind::SecuritySink),
            (29, IssueKind::PolicyViolation),
            (30, IssueKind::InvalidClientExport),
            (31, IssueKind::MixedClientServerBarrel),
            (32, IssueKind::MisplacedDirective),
            (33, IssueKind::UnusedStoreMember),
            (34, IssueKind::UnprovidedInject),
            (35, IssueKind::RouteCollision),
            (36, IssueKind::DynamicSegmentNameConflict),
            (37, IssueKind::UnrenderedComponent),
            (38, IssueKind::UnusedComponentProp),
            (39, IssueKind::UnusedComponentEmit),
            (40, IssueKind::UnusedServerAction),
            (41, IssueKind::UnusedLoadDataKey),
            (42, IssueKind::PropDrilling),
            (43, IssueKind::ThinWrapper),
            (44, IssueKind::DuplicatePropShape),
            (45, IssueKind::UnusedComponentInput),
            (46, IssueKind::UnusedComponentOutput),
            (47, IssueKind::UnusedSvelteEvent),
            (48, IssueKind::CssTokenDrift),
            (49, IssueKind::CssDuplicateBlock),
            (50, IssueKind::CssSelectorComplexity),
            (51, IssueKind::CssDeadSurface),
            (52, IssueKind::CssBrokenReference),
            (53, IssueKind::DevDependencyInProduction),
            (54, IssueKind::DeprecatedExportInUse),
            (55, IssueKind::PackageCycle),
            (56, IssueKind::AbsentComponentProp),
            (57, IssueKind::UnusedEffectLayer),
            (58, IssueKind::UnusedTaggedError),
            (59, IssueKind::UnproducedCatchTag),
            (60, IssueKind::WeakenedTests),
            (61, IssueKind::AddedSuppression),
            (62, IssueKind::TestOnlyBranch),
            (63, IssueKind::DivergedCloneSibling),
            (64, IssueKind::AddedDependency),
            (65, IssueKind::DuplicateExportAlias),
            (66, IssueKind::UnlistedBinary),
            (67, IssueKind::UnusedNamespaceMember),
            (69, IssueKind::ConstantParameter),
            (70, IssueKind::UnusedProtectedClassMember),
            (71, IssueKind::NamespaceEscape),
            (72, IssueKind::TestOnlyExport),
            (73, IssueKind::LowSignalTest),
        ];
        for &(discriminant, kind) in cases {
            assert_eq!(kind.to_discriminant(), discriminant, "{kind:?} drifted");
            assert_eq!(IssueKind::from_discriminant(discriminant), Some(kind));
        }
        assert_eq!(IssueKind::from_discriminant(0), None);
        let max_discriminant = IssueKind::ALL
            .iter()
            .map(|kind| kind.to_discriminant())
            .max()
            .expect("IssueKind::ALL should not be empty");
        assert_eq!(IssueKind::from_discriminant(max_discriminant + 1), None);
        assert_eq!(IssueKind::from_discriminant(u8::MAX), None);
    }

    #[test]
    fn discriminant_values_are_unique() {
        let discriminants: Vec<u8> = IssueKind::ALL
            .iter()
            .map(|kind| kind.to_discriminant())
            .collect();
        let mut sorted = discriminants.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            discriminants.len(),
            sorted.len(),
            "discriminant values must be unique"
        );
    }

    #[test]
    fn issue_kind_to_kebab_uses_registry_suppression_token() {
        for &kind in IssueKind::ALL {
            let meta = crate::issue_meta::issue_meta_by_kind(kind)
                .unwrap_or_else(|| panic!("IssueKind {kind:?} has no metadata row"));
            let token = issue_kind_to_kebab(kind);
            assert_eq!(token, meta.suppress_token.unwrap_or(meta.code));
            assert_eq!(IssueKind::parse(token), Some(kind));
        }
    }

    #[test]
    fn suppression_predicates_match_lines_and_file_wide_markers() {
        let suppressions = vec![
            Suppression::issue(42, 41, IssueKind::UnusedExport),
            Suppression::all(0, 1),
        ];

        assert!(is_suppressed(&suppressions, 42, IssueKind::UnusedExport));
        assert!(is_suppressed(&suppressions, 10, IssueKind::UnusedType));
        assert!(is_file_suppressed(&suppressions, IssueKind::UnusedFile));
    }

    #[test]
    fn parses_scoped_policy_suppression_token() {
        let target =
            parse_policy_rule_suppression_token("policy-violation:team-policy/no-child-process")
                .expect("scoped token should parse");
        assert_eq!(target.pack, "team-policy");
        assert_eq!(target.rule_id, "no-child-process");
        assert_eq!(
            target.token(),
            "policy-violation:team-policy/no-child-process"
        );
    }

    #[test]
    fn parses_banned_dependency_scoped_suppression_tokens() {
        for (token, expected_rule) in [
            ("policy-violation:banned-dependencies/moment", "moment"),
            (
                "policy-violation:banned-dependencies/@aws-sdk/client-s3",
                "@aws-sdk/client-s3",
            ),
            (
                "policy-violation:banned-dependencies/@legacy/*",
                "@legacy/*",
            ),
            (
                "policy-violation:banned-dependencies/lodash/fp",
                "lodash/fp",
            ),
            (
                "policy-violation:banned-dependencies/@org/ui/internal",
                "@org/ui/internal",
            ),
        ] {
            let target = parse_policy_rule_suppression_token(token)
                .unwrap_or_else(|| panic!("{token} should parse"));
            assert_eq!(target.pack, BANNED_DEPENDENCIES_PACK);
            assert_eq!(target.rule_id, expected_rule);
            assert_eq!(target.token(), token);
        }
    }

    #[test]
    fn rejects_malformed_scoped_policy_suppression_tokens() {
        for token in [
            "policy-violation:",
            "policy-violation:team-policy",
            "policy-violation:/no-child-process",
            "policy-violation:team-policy/",
            "policy-violation:team-policy/no/child-process",
            "policy-violation:team policy/no-child-process",
            "policy-violation:team-policy/no:child-process",
            "policy-violation:banned-dependencies/",
            "policy-violation:banned-dependencies/@scope",
            "policy-violation:banned-dependencies/moment*",
            "policy-violation:banned-dependencies/@scope/*/sub",
            "policy-violation:banned-dependencies/npm:moment",
            "policy-violation:banned-dependencies/moment@2.0.0",
            "policy-violation:banned-dependencies/./local",
        ] {
            assert!(
                parse_policy_rule_suppression_token(token).is_none(),
                "{token} should be rejected"
            );
        }
    }

    #[test]
    fn scoped_policy_suppression_matches_exact_policy_rule_only() {
        let suppression = Suppression::policy_rule(7, 6, "team-policy", "no-child-process");
        assert!(suppression.matches_policy_rule(7, "team-policy", "no-child-process"));
        assert!(!suppression.matches_policy_rule(7, "team-policy", "no-fs"));
        assert!(!suppression.matches_policy_rule(8, "team-policy", "no-child-process"));
        assert!(!suppression.matches_issue_kind(7, IssueKind::PolicyViolation));
    }

    #[test]
    fn banned_dependency_pattern_rejects_comma() {
        assert!(banned_dependency_pattern_error("a,b").is_some());
        assert!(banned_dependency_pattern_error("@scope/a,b").is_some());
    }

    #[test]
    fn known_issue_kind_names_parses_each_entry() {
        for &name in KNOWN_ISSUE_KIND_NAMES.iter() {
            assert!(
                IssueKind::parse(name).is_some(),
                "KNOWN_ISSUE_KIND_NAMES contains '{name}' but IssueKind::parse rejects it"
            );
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: edit distance over every issue kind in safe code"
    )]
    fn closest_known_kind_name_finds_near_misses() {
        assert_eq!(
            closest_known_kind_name("unused-exports"),
            Some("unused-export")
        );
        assert_eq!(closest_known_kind_name("unused-files"), Some("unused-file"));
        assert_eq!(closest_known_kind_name("complxity"), Some("complexity"));
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: edit distance over every issue kind in safe code"
    )]
    fn closest_known_kind_name_rejects_novel_strings() {
        assert_eq!(closest_known_kind_name("xyzzy"), None);
        assert_eq!(closest_known_kind_name("foo"), None);
        assert_eq!(closest_known_kind_name(""), None);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: edit distance over every issue kind in safe code"
    )]
    fn closest_known_kind_name_skips_exact_match() {
        assert_eq!(closest_known_kind_name("unused-export"), None);
    }
}
