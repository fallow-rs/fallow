use std::collections::BTreeMap;

use fallow_types::security_rules::{
    all_v4_security_rule_names, is_security_sink_code, is_server_leak_code,
    is_v4_security_rule_name,
};
use fallow_types::suppress::IssueKind;
use serde::{Deserialize, Serialize};

/// Severity level for a rule.
///
/// Controls whether findings of an issue type fail the run with a non-zero
/// exit code (`error`), are reported without failing the run (`warn`), or are
/// disabled (`off`). Passing `--fail-on-issues` promotes `warn` to `error`.
/// The GitHub Action's dead-code count gate also counts `warn` findings unless
/// its `fail-on-issues` input is `false`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Report findings and exit with a non-zero code.
    #[default]
    Error,
    /// Report findings without changing the exit code.
    Warn,
    /// Disable detection and reporting.
    Off,
}

impl Severity {
    /// Default value for fields that should default to `Warn` instead of `Error`.
    const fn default_warn() -> Self {
        Self::Warn
    }

    /// Default value for fields that should default to `Off`.
    const fn default_off() -> Self {
        Self::Off
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error => write!(f, "error"),
            Self::Warn => write!(f, "warn"),
            Self::Off => write!(f, "off"),
        }
    }
}

impl std::str::FromStr for Severity {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "off" | "none" => Ok(Self::Off),
            other => Err(format!(
                "unknown severity: '{other}' (expected error, warn, or off)"
            )),
        }
    }
}

/// Per-issue-type severity settings.
///
/// Sets whether each issue type fails the run (`error`), reports a warning
/// (`warn`), or is disabled (`off`). Most rules default to `error`.
///
/// Rule keys use kebab-case in config files (for example, `"unused-files": "error"`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = super::rule_keys::rules_schema))]
#[serde(rename_all = "kebab-case")]
pub struct RulesConfig {
    /// Files not reachable from any entry point. Defaults to `error`.
    #[serde(default, alias = "unused-file")]
    pub unused_files: Severity,
    /// Exports in reachable files that no other reachable file imports.
    /// Defaults to `error`.
    #[serde(default, alias = "unused-export")]
    pub unused_exports: Severity,
    /// Exported types that no other module uses. Defaults to `error`.
    #[serde(default, alias = "unused-type")]
    pub unused_types: Severity,
    /// Exported signatures that reference a non-exported type from the same
    /// file. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "private-type-leak")]
    pub private_type_leaks: Severity,
    /// Whether the user explicitly configured `private-type-leaks` (rather
    /// than the field taking its `off` default). Populated during config file
    /// loading, not by serde: type-aware hosts default this opt-in rule to
    /// `warn`, and this flag lets an explicit user `off` win over that
    /// default (issue #2170).
    ///
    /// Because the field is `serde(skip)`, any serialize/deserialize
    /// round-trip of [`FallowConfig`](crate::FallowConfig) silently resets it
    /// to `false`, which would re-enable the type-aware `warn` default for a
    /// user who explicitly set the rule to `off`. Do not route configs through
    /// a serde round-trip after [`FallowConfig::load`](crate::FallowConfig::load)
    /// without re-recording this flag.
    #[serde(skip)]
    pub private_type_leaks_configured: bool,
    /// Exports marked `@deprecated` that still have at least one reachable
    /// reference. Opt-in; defaults to `off`.
    ///
    /// Per-file overrides match the file that declares the export, not the
    /// file that imports it.
    #[serde(default = "Severity::default_off", alias = "deprecated-export-in-use")]
    pub deprecated_exports_in_use: Severity,
    /// Packages listed in `dependencies` that no file imports or uses.
    /// Defaults to `error`.
    #[serde(default, alias = "unused-dependency")]
    pub unused_dependencies: Severity,
    /// Packages listed in `devDependencies` that no file or script uses.
    /// Defaults to `warn`; disabled in production mode.
    #[serde(default = "Severity::default_warn", alias = "unused-dev-dependency")]
    pub unused_dev_dependencies: Severity,
    /// Packages listed in `optionalDependencies` that no file uses. Defaults
    /// to `warn`; disabled in production mode.
    #[serde(
        default = "Severity::default_warn",
        alias = "unused-optional-dependency"
    )]
    pub unused_optional_dependencies: Severity,
    /// Enum members never read anywhere in the project. Defaults to `error`.
    #[serde(default, alias = "unused-enum-member")]
    pub unused_enum_members: Severity,
    /// Class members never used anywhere in the project. Configure
    /// `usedClassMembers` or decorators to exempt framework-invoked members.
    /// Defaults to `error`.
    #[serde(default, alias = "unused-class-member")]
    pub unused_class_members: Severity,
    /// Exported members of an exported TypeScript namespace that no code
    /// reads.
    ///
    /// Defaults to `warn` because namespaces often contain generated code.
    /// Findings at `warn` do not change the CLI exit code unless
    /// `--fail-on-issues` is set; the GitHub Action's dead-code count gate
    /// counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-namespace-member")]
    pub unused_namespace_members: Severity,
    /// `protected` class members that neither the declaring class nor any
    /// subclass accesses through `this` or `super`. Classes in a package's
    /// public API are skipped because external callers can subclass them.
    ///
    /// Opt-in; defaults to `off`. Known limitations: bracket access with a
    /// string key (`this["member"]()`) is not recognized as a use, and
    /// constructor parameter properties (`constructor(protected readonly x: X)`)
    /// are not checked.
    #[serde(
        default = "Severity::default_off",
        alias = "unused-protected-class-member"
    )]
    pub unused_protected_class_members: Severity,
    /// Namespace imports (`import * as ns`) used as whole values (for example
    /// in a cast, call argument, spread, computed property access, or
    /// re-export), which marks every export of the target module as used.
    ///
    /// Reported on the namespace import statement. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_namespace_escapes",
        alias = "namespace-escape"
    )]
    pub namespace_escapes: Severity,
    /// Exports used only by test-side files (tests, stories, fixtures,
    /// benchmarks, test helpers, and files matched by `production.ignore`).
    ///
    /// Reported only in default-scope runs. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_test_only_exports",
        alias = "test-only-export"
    )]
    pub test_only_exports: Severity,
    /// Tests with weak or noisy verification signal: smoke tests, mock-call
    /// mirrors, real timer waits, wall-clock performance assertions, and
    /// duplicate `.each` table rows. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_low_signal_tests",
        alias = "low-signal-test"
    )]
    pub low_signal_tests: Severity,
    /// Pinia store members (`state`, `getters`, `actions`, or setup-store
    /// return keys) declared but never accessed anywhere in the project.
    ///
    /// Defaults to `warn` because store plugins, `$onAction`, and dynamic
    /// dispatch can access members without direct references. Findings at
    /// `warn` do not change the CLI exit code unless `--fail-on-issues` is
    /// set; the GitHub Action's dead-code count gate counts them unless
    /// `fail-on-issues` is `false`. Set to `error` to enforce in CI.
    #[serde(default = "Severity::default_warn", alias = "unused-store-member")]
    pub unused_store_members: Severity,
    /// Vue `inject(KEY)` or Svelte `getContext(KEY)` calls whose key has no
    /// matching `provide` or `setContext` call anywhere in the project.
    ///
    /// Defaults to `warn` because plugins or app-level setup can provide keys
    /// outside component trees. Findings at `warn` do not change the CLI exit
    /// code unless `--fail-on-issues` is set; the GitHub Action's dead-code
    /// count gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unprovided-inject")]
    pub unprovided_injects: Severity,
    /// Reachable Vue, Svelte, or Astro single-file components, Angular
    /// components, or Lit elements that are never rendered anywhere in the
    /// project.
    ///
    /// Defaults to `warn` because components can be rendered dynamically (for
    /// example via `<component :is>`). Findings at `warn` do not change the
    /// CLI exit code unless `--fail-on-issues` is set; the GitHub Action's
    /// dead-code count gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unrendered-component")]
    pub unrendered_components: Severity,
    /// Props declared in Vue `<script setup>` (`defineProps`), Svelte 5
    /// (`$props()`), or React components that are never referenced inside the
    /// component.
    ///
    /// Defaults to `warn` because unused props may belong to a stable public
    /// component API. Findings at `warn` do not change the CLI exit code
    /// unless `--fail-on-issues` is set; the GitHub Action's dead-code count
    /// gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-component-prop")]
    pub unused_component_props: Severity,
    /// Optional component props that are read inside the component but never
    /// passed by any inspected caller. Requires manual review. Opt-in;
    /// defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "absent-component-prop")]
    pub absent_component_props: Severity,
    /// Function parameters (and keys of destructured options parameters) that
    /// every visible call site passes the same way. Requires manual review.
    ///
    /// Opt-in; defaults to `off`. When set to `warn`, findings do not change
    /// the CLI exit code unless `--fail-on-issues` is set, and the GitHub
    /// Action's dead-code count gate counts them unless `fail-on-issues` is
    /// `false`.
    #[serde(default = "Severity::default_off", alias = "constant-parameter")]
    pub constant_parameters: Severity,
    /// Events declared with `defineEmits` in Vue `<script setup>` that are
    /// never emitted inside the component (no matching `emit('<name>')` call).
    ///
    /// Defaults to `warn` because an event may be part of a stable public
    /// component API. Findings at `warn` do not change the CLI exit code
    /// unless `--fail-on-issues` is set; the GitHub Action's dead-code count
    /// gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-component-emit")]
    pub unused_component_emits: Severity,
    /// Angular `@Input()`, signal `input()`, or `model()` declarations never
    /// read in the component's template or class body.
    ///
    /// Defaults to `warn` because an input may be part of a stable public
    /// component API. Findings at `warn` do not change the CLI exit code
    /// unless `--fail-on-issues` is set; the GitHub Action's dead-code count
    /// gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-component-input")]
    pub unused_component_inputs: Severity,
    /// Angular `@Output()` or signal `output()` declarations never emitted
    /// inside the component (no `this.<output>.emit(...)` call).
    ///
    /// Defaults to `warn` because an output may be part of a stable public
    /// component API. Findings at `warn` do not change the CLI exit code
    /// unless `--fail-on-issues` is set; the GitHub Action's dead-code count
    /// gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-component-output")]
    pub unused_component_outputs: Severity,
    /// Custom Svelte events dispatched via `createEventDispatcher()` that have
    /// no listener anywhere in the project.
    ///
    /// Defaults to `warn` because a dispatched event may be part of a public
    /// component API or awaited by an external listener. Findings at `warn` do
    /// not change the CLI exit code unless `--fail-on-issues` is set; the
    /// GitHub Action's dead-code count gate counts them unless `fail-on-issues`
    /// is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-svelte-event")]
    pub unused_svelte_events: Severity,
    /// Effect layers composed only into other unused layers. Active only when
    /// the project depends on `effect`.
    ///
    /// Defaults to `warn` because external code may still compose the layer.
    #[serde(default = "Severity::default_warn", alias = "unused-effect-layer")]
    pub unused_effect_layers: Severity,
    /// Effect tagged error classes referenced only in type positions or
    /// `catchTag` handlers, never constructed. Active only when the project
    /// depends on `effect`.
    ///
    /// Defaults to `warn` because external callers may still construct the
    /// error.
    #[serde(default = "Severity::default_warn", alias = "unused-tagged-error")]
    pub unused_tagged_errors: Severity,
    /// `catchTag` handlers for a project error tag that no code produces, when
    /// not already reported as `unused-tagged-errors`. Active only when the
    /// project depends on `effect`. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "unproduced-catch-tag")]
    pub unproduced_catch_tags: Severity,
    /// Next.js Server Actions (exports of `"use server"` files) that are never
    /// imported, called, or bound via `action={fn}` or `<form action={fn}>`.
    /// Replaces `unused-export` for `"use server"` files.
    ///
    /// Defaults to `warn` because dynamic action dispatch can hide callers.
    /// Findings at `warn` do not change the CLI exit code unless
    /// `--fail-on-issues` is set; the GitHub Action's dead-code count gate
    /// counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-server-action")]
    pub unused_server_actions: Severity,
    /// Keys returned by SvelteKit `+page.{ts,server.ts,js,server.js}` `load()`
    /// functions or React Router and Remix `loader`/`clientLoader` functions
    /// that are never read from `+page.svelte` (`data.<key>`), shared Svelte
    /// components (`page.data.<key>` or `$page.data.<key>`), or the route
    /// component (`useLoaderData()`). Files that pass the whole `data` object
    /// are skipped.
    ///
    /// Defaults to `warn` because a `load()` fetch can have side effects that
    /// require manual review before removal. Findings at `warn` do not change
    /// the CLI exit code unless `--fail-on-issues` is set; the GitHub Action's
    /// dead-code count gate counts them unless `fail-on-issues` is `false`.
    #[serde(default = "Severity::default_warn", alias = "unused-load-data-key")]
    pub unused_load_data_keys: Severity,
    /// React or Preact props forwarded unchanged through `N` or more
    /// intermediate pass-through components before reaching a component that
    /// uses them.
    ///
    /// Opt-in; defaults to `off` (no chains are reported and no health score
    /// penalty applies until enabled). Set to `error` to fail CI; `warn`
    /// reports findings without failing even under strict flags. Per-file
    /// overrides match the source component and can enable this rule even when
    /// it is `off` at the top level.
    #[serde(default = "Severity::default_off", alias = "prop-drilling")]
    pub prop_drilling: Severity,
    /// React or Preact components whose entire body forwards props straight to
    /// a single child (`return <Child {...props} />`), making them candidates
    /// for inlining. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "thin-wrapper")]
    pub thin_wrapper: Severity,
    /// Three or more React or Preact components across two or more files that
    /// declare the exact same set of prop names after stripping common DOM and
    /// passthrough props, suggesting a missing shared `Props` type or base
    /// component. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "duplicate-prop-shape")]
    pub duplicate_prop_shape: Severity,
    /// Hardcoded CSS or CSS-in-JS values where a design token exists (for
    /// example a Tailwind arbitrary value). Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// fail CI on token drift, or `off` to disable.
    #[serde(default = "Severity::default_warn", alias = "css-token-drift")]
    pub css_token_drift: Severity,
    /// Duplicate CSS or CSS-in-JS declaration blocks (repeated rule bodies).
    /// Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on duplicates, or `off` to disable.
    #[serde(default = "Severity::default_warn", alias = "css-duplicate-block")]
    pub css_duplicate_block: Severity,
    /// Overly complex CSS selectors, deep nesting, or heavy `!important` use.
    /// Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on selector complexity, or `off` to disable.
    #[serde(default = "Severity::default_warn", alias = "css-selector-complexity")]
    pub css_selector_complexity: Severity,
    /// Unused CSS selectors, such as unused scoped classes in single-file
    /// components. Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on unused styles, or `off` to disable.
    #[serde(default = "Severity::default_warn", alias = "css-dead-surface")]
    pub css_dead_surface: Severity,
    /// Broken CSS references, such as missing class names or keyframes.
    /// Reported in deep CSS audit mode.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on broken references, or `off` to disable.
    #[serde(default = "Severity::default_warn", alias = "css-broken-reference")]
    pub css_broken_reference: Severity,
    /// Functions that exceed the cyclomatic complexity threshold
    /// (`health.maxCyclomatic` or a `thresholdOverrides` entry).
    ///
    /// The threshold controls whether a finding is produced; this rule controls
    /// its severity (`error` fails the run, `warn` reports without failing, and
    /// `off` hides it). If a function exceeds multiple ceilings, the highest
    /// severity among those rules applies. Evaluated before the
    /// `health --min-severity` filter.
    ///
    /// After setting a complexity rule to `off`, re-save your health baseline
    /// so entries for hidden findings are removed. Defaults to `error`.
    #[serde(default, alias = "high-cyclomatic-complexity")]
    pub complexity_cyclomatic: Severity,
    /// Functions that exceed the cognitive complexity threshold
    /// (`health.maxCognitive` or a `thresholdOverrides` entry). The threshold
    /// controls whether a finding is produced; this rule controls its severity.
    /// Defaults to `error`.
    #[serde(default, alias = "high-cognitive-complexity")]
    pub complexity_cognitive: Severity,
    /// Functions that exceed the CRAP score threshold (`health.maxCrap` or a
    /// `thresholdOverrides` entry). The threshold controls whether a finding is
    /// produced; this rule controls its severity.
    ///
    /// Setting this rule to `off` hides findings only; set `health.maxCrap` to
    /// `0` to also disable threshold-relative file-score signals. Defaults to
    /// `error`.
    #[serde(default, alias = "high-crap-score")]
    pub complexity_crap: Severity,
    /// Files that exceed the line-count threshold (`health.maxFileLines` or a
    /// `thresholdOverrides` entry). The threshold is unset by default; once
    /// configured, this rule controls its severity. Defaults to `error`.
    #[serde(default, alias = "long-file")]
    pub complexity_file_lines: Severity,
    /// Import specifiers that do not resolve to any file or package. Defaults
    /// to `error`.
    #[serde(default, alias = "unresolved-import")]
    pub unresolved_imports: Severity,
    /// Imported packages not declared in any relevant `package.json`. Defaults
    /// to `error`.
    #[serde(default, alias = "unlisted-dependency")]
    pub unlisted_dependencies: Severity,
    /// Binaries invoked by `package.json` scripts or child-process calls that
    /// no installed or declared package provides. Shell builtins and common OS
    /// tools are skipped automatically; use `ignoreBinaries` to exclude more.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "unlisted-binary")]
    pub unlisted_binaries: Severity,
    /// Identical export names defined across multiple modules. Use
    /// `ignoreExports` to exclude intentional barrel file re-exports. Defaults
    /// to `error`.
    #[serde(default, alias = "duplicate-export")]
    pub duplicate_exports: Severity,
    /// A single module exporting the same binding under two or more names (for
    /// example `export const a = 1; export default a;`). Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "duplicate-export-alias")]
    pub duplicate_export_aliases: Severity,
    /// Packages in `dependencies` that are imported only via type-only imports
    /// and can move to `devDependencies`. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "type-only-dependency")]
    pub type_only_dependencies: Severity,
    /// Packages in `dependencies` that are imported only by test files.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "test-only-dependency")]
    pub test_only_dependencies: Severity,
    /// Packages in `devDependencies` imported by production code, which would
    /// be missing in a production-only install and fail at runtime. Defaults
    /// to `warn`.
    #[serde(
        default = "Severity::default_warn",
        alias = "dev-dependency-in-production"
    )]
    pub dev_dependencies_in_production: Severity,
    /// Circular import chains between modules. Defaults to `error`.
    #[serde(default, alias = "circular-dependency")]
    pub circular_dependencies: Severity,
    /// Cycles or self-loops in re-exports (barrel files re-exporting from each
    /// other in a loop). Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        alias = "re-export-cycles",
        alias = "reexport-cycle",
        alias = "reexport-cycles"
    )]
    pub re_export_cycle: Severity,
    /// Dependency cycles between workspace packages based on resolved
    /// cross-package imports. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "package-cycles")]
    pub package_cycle: Severity,
    /// Imports that cross a forbidden architecture boundary configured under
    /// `boundaries`. Defaults to `error`.
    #[serde(default, alias = "boundary-violations")]
    pub boundary_violation: Severity,
    /// Runtime files or exports not imported (directly or transitively) by any
    /// test file. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "coverage-gap")]
    pub coverage_gaps: Severity,
    /// Feature-flag patterns detected in source files (configured under
    /// `flags`). Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "feature-flag")]
    pub feature_flags: Severity,
    /// `fallow-ignore` comments or `@expected-unused` tags that do not match
    /// any finding. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "stale-suppression")]
    pub stale_suppressions: Severity,
    /// Require every `fallow-ignore-*` comment and `@expected-unused` tag to
    /// include a `-- <reason>` explanation. Opt-in; defaults to `off`.
    #[serde(
        default = "Severity::default_off",
        alias = "suppression-reason",
        alias = "missing-suppression-reason"
    )]
    pub require_suppression_reason: Severity,
    /// Entries in a `pnpm-workspace.yaml` or Bun root `package.json` catalog
    /// not referenced by any workspace package. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "unused-catalog-entry")]
    pub unused_catalog_entries: Severity,
    /// Named pnpm or Bun catalog groups that declare no entries. Defaults to
    /// `warn`.
    #[serde(default = "Severity::default_warn", alias = "empty-catalog-group")]
    pub empty_catalog_groups: Severity,
    /// Workspace `package.json` `catalog:` or `catalog:<name>` references that
    /// point to a catalog where the package is not declared.
    ///
    /// Defaults to `error`. Can be suppressed only via
    /// `ignoreCatalogReferences`.
    #[serde(default, alias = "unresolved-catalog-reference")]
    pub unresolved_catalog_references: Severity,
    /// pnpm, npm, or Bun dependency overrides whose target package is neither
    /// declared in any workspace `package.json` nor resolved in the active
    /// lockfile. Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        alias = "unused-dependency-override"
    )]
    pub unused_dependency_overrides: Severity,
    /// pnpm, npm, or Bun dependency overrides (or Bun `resolutions` entries)
    /// whose key or value fails to parse under that package manager's syntax.
    /// Defaults to `error`.
    #[serde(default, alias = "misconfigured-dependency-override")]
    pub misconfigured_dependency_overrides: Severity,
    /// `"use client"` files that transitively import a module reading a
    /// non-public `process.env` or `import.meta.env` variable.
    ///
    /// Opt-in; defaults to `off`. Reported only by `fallow security`, never by
    /// bare `fallow` or `fallow audit`.
    #[serde(default = "Severity::default_off")]
    pub security_client_server_leak: Severity,
    /// Potential tainted-sink candidates matched against the built-in security
    /// matcher catalogue. Controls all catalogue categories with one setting.
    ///
    /// Opt-in; defaults to `off`. Reported only by `fallow security`, never by
    /// bare `fallow` or `fallow audit`.
    #[serde(default = "Severity::default_off")]
    pub security_sink: Severity,
    /// Per-code security severities populated when the config uses v4 security
    /// rule codes or groups (`security-sinks`, `server-leaks`).
    ///
    /// Keyed by canonical security rule code. An explicit `off` stays `off` on
    /// every command, including `fallow security`.
    #[serde(skip)]
    pub security_codes: BTreeMap<String, Severity>,
    /// Whether the config uses v4 security settings (per-code security rules,
    /// `security-sinks` / `server-leaks` groups, or `security.candidates`).
    #[serde(skip)]
    pub security_v4: bool,
    /// Default severity for findings from configured `rulePacks`.
    ///
    /// Defaults to `warn` so enabling a rule pack does not immediately fail CI;
    /// individual pack rules can set `"severity": "error"` to enforce. Setting
    /// this rule to `off` disables all rule-pack evaluation regardless of
    /// per-rule severities.
    #[serde(default = "Severity::default_warn", alias = "policy-violations")]
    pub policy_violation: Severity,
    /// `"use client"` files that export a Next.js server-only or route-segment
    /// config name (for example `metadata`, `revalidate`, or `GET`). Next.js
    /// rejects these at build time. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "invalid-client-exports")]
    pub invalid_client_export: Severity,
    /// Barrel files that re-export both `"use client"` and server-only modules.
    /// Importing one symbol from such a barrel file can pull the other module
    /// across the React Server Components boundary in Next.js App Router.
    /// Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        alias = "mixed-client-server-barrels"
    )]
    pub mixed_client_server_barrel: Severity,
    /// `"use client"` or `"use server"` directives placed after a non-directive
    /// statement (such as an `import` or `const`). Bundlers treat these as
    /// plain string expressions and ignore the directive, so the intended
    /// client or server boundary never takes effect. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "misplaced-directives")]
    pub misplaced_directive: Severity,
    /// Two or more Next.js App Router route files that resolve to the same URL
    /// within one app root, naming every colliding file.
    ///
    /// Defaults to `error` because `next build` rejects duplicate routes
    /// ("You cannot have two parallel pages that resolve to the same path").
    #[serde(default, alias = "route-collisions")]
    pub route_collision: Severity,
    /// Sibling Next.js dynamic route segments at the same tree position with
    /// different parameter names (for example `[id]` and `[slug]`).
    ///
    /// `next build` succeeds, but Next.js throws "You cannot use different slug
    /// names for the same dynamic path" at runtime on the first request.
    /// Defaults to `error`.
    #[serde(default, alias = "dynamic-segment-name-conflicts")]
    pub dynamic_segment_name_conflict: Severity,
    /// Changes that weaken tests or fallow gates: added skip or focus markers,
    /// removed test cases, fewer assertions, lowered coverage thresholds,
    /// weakened fallow rule severities, or broadened ignore entries. Applies to
    /// `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "weakened-test")]
    pub weakened_tests: Severity,
    /// Changes that add a lint, type-check, coverage, or fallow suppression
    /// comment. Applies to `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "added-suppressions")]
    pub added_suppression: Severity,
    /// Changes that add a test-environment conditional branch to a non-test
    /// source file. Applies to `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "test-only-branches")]
    pub test_only_branch: Severity,
    /// Changes that edit one instance of a base clone group so it stops
    /// matching its unchanged siblings. Applies to `fallow audit` only.
    ///
    /// Opt-in; defaults to `off` because instances often diverge intentionally.
    #[serde(default = "Severity::default_off", alias = "diverged-clone-siblings")]
    pub diverged_clone_sibling: Severity,
    /// Changes that add a dependency to a `package.json` file. Applies to
    /// `fallow audit` only. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", alias = "added-dependencies")]
    pub added_dependency: Severity,
    /// Clone groups attributed to the change by `fallow audit`.
    ///
    /// `error` fails the audit verdict, `warn` produces a `warn` verdict, and
    /// `off` excludes clone groups from the verdict. Under `--gate all`, every
    /// clone group in the changed files uses this rule. Per-file overrides
    /// resolve per instance file, and the highest severity applies. Applies to
    /// `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", alias = "introduced-clone-groups")]
    pub introduced_clone_group: Severity,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            unused_files: Severity::Error,
            unused_exports: Severity::Error,
            unused_types: Severity::Error,
            private_type_leaks: Severity::Off,
            private_type_leaks_configured: false,
            deprecated_exports_in_use: Severity::Off,
            unused_dependencies: Severity::Error,
            unused_dev_dependencies: Severity::Warn,
            unused_optional_dependencies: Severity::Warn,
            unused_enum_members: Severity::Error,
            unused_class_members: Severity::Error,
            unused_namespace_members: Severity::Warn,
            unused_protected_class_members: Severity::Off,
            namespace_escapes: Self::NAMESPACE_ESCAPES_DEFAULT,
            test_only_exports: Self::TEST_ONLY_EXPORTS_DEFAULT,
            low_signal_tests: Self::LOW_SIGNAL_TESTS_DEFAULT,
            unused_store_members: Severity::Warn,
            unprovided_injects: Severity::Warn,
            unrendered_components: Severity::Warn,
            unused_component_props: Severity::Warn,
            absent_component_props: Severity::Off,
            constant_parameters: Severity::Off,
            unused_component_emits: Severity::Warn,
            unused_component_inputs: Severity::Warn,
            unused_component_outputs: Severity::Warn,
            unused_svelte_events: Severity::Warn,
            unused_effect_layers: Severity::Warn,
            unused_tagged_errors: Severity::Warn,
            unproduced_catch_tags: Severity::Warn,
            unused_server_actions: Severity::Warn,
            unused_load_data_keys: Severity::Warn,
            prop_drilling: Severity::Off,
            thin_wrapper: Severity::Off,
            duplicate_prop_shape: Severity::Off,
            css_token_drift: Severity::Warn,
            css_duplicate_block: Severity::Warn,
            css_selector_complexity: Severity::Warn,
            css_dead_surface: Severity::Warn,
            css_broken_reference: Severity::Warn,
            complexity_cyclomatic: Severity::Error,
            complexity_cognitive: Severity::Error,
            complexity_crap: Severity::Error,
            complexity_file_lines: Severity::Error,
            unresolved_imports: Severity::Error,
            unlisted_dependencies: Severity::Error,
            unlisted_binaries: Severity::Warn,
            duplicate_exports: Severity::Error,
            duplicate_export_aliases: Severity::Warn,
            type_only_dependencies: Severity::Warn,
            test_only_dependencies: Severity::Warn,
            dev_dependencies_in_production: Severity::Warn,
            circular_dependencies: Severity::Error,
            re_export_cycle: Severity::Warn,
            package_cycle: Severity::Warn,
            boundary_violation: Severity::Error,
            coverage_gaps: Severity::Off,
            feature_flags: Severity::Off,
            stale_suppressions: Severity::Warn,
            require_suppression_reason: Severity::Off,
            unused_catalog_entries: Severity::Warn,
            empty_catalog_groups: Severity::Warn,
            unresolved_catalog_references: Severity::Error,
            unused_dependency_overrides: Severity::Warn,
            misconfigured_dependency_overrides: Severity::Error,
            security_client_server_leak: Severity::Off,
            security_sink: Severity::Off,
            security_codes: BTreeMap::new(),
            security_v4: false,
            policy_violation: Severity::Warn,
            invalid_client_export: Severity::Warn,
            mixed_client_server_barrel: Severity::Warn,
            misplaced_directive: Severity::Warn,
            route_collision: Severity::Error,
            dynamic_segment_name_conflict: Severity::Error,
            weakened_tests: Severity::Warn,
            added_suppression: Severity::Warn,
            test_only_branch: Severity::Warn,
            diverged_clone_sibling: Severity::Off,
            added_dependency: Severity::Off,
            introduced_clone_group: Severity::Warn,
        }
    }
}

macro_rules! apply_partial_rules {
    ($target:expr, $partial:expr, [$($field:ident),+ $(,)?]) => {
        $(
            if let Some(severity) = $partial.$field {
                $target.$field = severity;
            }
        )+
    };
}

impl RulesConfig {
    /// Default severity of the `namespace-escapes` rule.
    pub const NAMESPACE_ESCAPES_DEFAULT: Severity = Severity::Off;

    const fn default_namespace_escapes() -> Severity {
        Self::NAMESPACE_ESCAPES_DEFAULT
    }

    /// Default severity of the `test-only-exports` rule.
    pub const TEST_ONLY_EXPORTS_DEFAULT: Severity = Severity::Off;

    const fn default_test_only_exports() -> Severity {
        Self::TEST_ONLY_EXPORTS_DEFAULT
    }

    /// Default severity of the `low-signal-tests` rule.
    pub const LOW_SIGNAL_TESTS_DEFAULT: Severity = Severity::Off;

    const fn default_low_signal_tests() -> Severity {
        Self::LOW_SIGNAL_TESTS_DEFAULT
    }

    /// Map an [`IssueKind`] to its configured [`Severity`] in this config.
    ///
    /// Single source of truth for the kind-to-severity mapping, shared by core
    /// suppression gating (`severity_for_kind`) and the agent capability
    /// manifest (`fallow schema`'s per-rule `default_severity`). Exhaustive by
    /// design: a new `IssueKind` variant is a compile error here, forcing the
    /// implementer to decide which `RulesConfig` field (if any) gates emission.
    /// Kinds with no matching field (`Complexity`, `CodeDuplication`, gated by
    /// their own command rather than a rule) return the non-`Off`
    /// `Severity::Error`; in core these short-circuit earlier via
    /// `NON_CORE_KINDS` so the value is unobservable there.
    #[must_use]
    pub const fn severity_for_kind(&self, kind: IssueKind) -> Severity {
        match kind {
            IssueKind::SharedState => Severity::Off,
            IssueKind::UnusedFile => self.unused_files,
            IssueKind::UnusedExport => self.unused_exports,
            IssueKind::UnusedType => self.unused_types,
            IssueKind::PrivateTypeLeak => self.private_type_leaks,
            IssueKind::DeprecatedExportInUse => self.deprecated_exports_in_use,
            IssueKind::UnusedDependency => self.unused_dependencies,
            IssueKind::UnusedDevDependency => self.unused_dev_dependencies,
            IssueKind::UnusedEnumMember => self.unused_enum_members,
            IssueKind::UnusedClassMember => self.unused_class_members,
            IssueKind::UnusedNamespaceMember => self.unused_namespace_members,
            IssueKind::UnusedProtectedClassMember => self.unused_protected_class_members,
            IssueKind::NamespaceEscape => self.namespace_escapes,
            IssueKind::TestOnlyExport => self.test_only_exports,
            IssueKind::LowSignalTest => self.low_signal_tests,
            IssueKind::UnusedStoreMember => self.unused_store_members,
            IssueKind::UnprovidedInject => self.unprovided_injects,
            IssueKind::UnresolvedImport => self.unresolved_imports,
            IssueKind::UnlistedDependency => self.unlisted_dependencies,
            IssueKind::UnlistedBinary => self.unlisted_binaries,
            IssueKind::DuplicateExport => self.duplicate_exports,
            IssueKind::DuplicateExportAlias => self.duplicate_export_aliases,
            IssueKind::CircularDependency => self.circular_dependencies,
            IssueKind::ReExportCycle => self.re_export_cycle,
            IssueKind::PackageCycle => self.package_cycle,
            IssueKind::TypeOnlyDependency => self.type_only_dependencies,
            IssueKind::TestOnlyDependency => self.test_only_dependencies,
            IssueKind::DevDependencyInProduction => self.dev_dependencies_in_production,
            IssueKind::BoundaryViolation => self.boundary_violation,
            IssueKind::CoverageGaps => self.coverage_gaps,
            IssueKind::FeatureFlag => self.feature_flags,
            IssueKind::StaleSuppression => self.stale_suppressions,
            IssueKind::PnpmCatalogEntry => self.unused_catalog_entries,
            IssueKind::EmptyCatalogGroup => self.empty_catalog_groups,
            IssueKind::UnresolvedCatalogReference => self.unresolved_catalog_references,
            IssueKind::UnusedDependencyOverride => self.unused_dependency_overrides,
            IssueKind::MisconfiguredDependencyOverride => self.misconfigured_dependency_overrides,
            IssueKind::SecurityClientServerLeak => self.security_client_server_leak,
            IssueKind::SecuritySink => self.security_sink,
            IssueKind::PolicyViolation => self.policy_violation,
            IssueKind::InvalidClientExport => self.invalid_client_export,
            IssueKind::MixedClientServerBarrel => self.mixed_client_server_barrel,
            IssueKind::MisplacedDirective => self.misplaced_directive,
            IssueKind::RouteCollision => self.route_collision,
            IssueKind::DynamicSegmentNameConflict => self.dynamic_segment_name_conflict,
            IssueKind::UnrenderedComponent => self.unrendered_components,
            IssueKind::UnusedComponentProp => self.unused_component_props,
            IssueKind::AbsentComponentProp => self.absent_component_props,
            IssueKind::ConstantParameter => self.constant_parameters,
            IssueKind::UnusedComponentEmit => self.unused_component_emits,
            IssueKind::UnusedComponentInput => self.unused_component_inputs,
            IssueKind::UnusedComponentOutput => self.unused_component_outputs,
            IssueKind::UnusedSvelteEvent => self.unused_svelte_events,
            IssueKind::UnusedEffectLayer => self.unused_effect_layers,
            IssueKind::UnusedTaggedError => self.unused_tagged_errors,
            IssueKind::UnproducedCatchTag => self.unproduced_catch_tags,
            IssueKind::UnusedServerAction => self.unused_server_actions,
            IssueKind::UnusedLoadDataKey => self.unused_load_data_keys,
            IssueKind::PropDrilling => self.prop_drilling,
            IssueKind::ThinWrapper => self.thin_wrapper,
            IssueKind::DuplicatePropShape => self.duplicate_prop_shape,
            IssueKind::CssTokenDrift => self.css_token_drift,
            IssueKind::CssDuplicateBlock => self.css_duplicate_block,
            IssueKind::CssSelectorComplexity => self.css_selector_complexity,
            IssueKind::CssDeadSurface => self.css_dead_surface,
            IssueKind::CssBrokenReference => self.css_broken_reference,
            IssueKind::WeakenedTests => self.weakened_tests,
            IssueKind::AddedSuppression => self.added_suppression,
            IssueKind::TestOnlyBranch => self.test_only_branch,
            IssueKind::DivergedCloneSibling => self.diverged_clone_sibling,
            IssueKind::AddedDependency => self.added_dependency,
            IssueKind::Complexity | IssueKind::CodeDuplication => Severity::Error,
        }
    }

    /// The gate severity of a complexity finding from the kinds that exceeded
    /// their threshold.
    ///
    /// The most severe rule of the contributing kinds wins. The result is
    /// `Off` only when every contributing kind is `off`, and the finding is
    /// then dropped. A kind that did not contribute has no effect.
    #[must_use]
    pub fn complexity_severity(&self, cyclomatic: bool, cognitive: bool, crap: bool) -> Severity {
        [
            (cyclomatic, self.complexity_cyclomatic),
            (cognitive, self.complexity_cognitive),
            (crap, self.complexity_crap),
        ]
        .into_iter()
        .filter_map(|(contributed, severity)| contributed.then_some(severity))
        .max_by_key(|severity| match severity {
            Severity::Error => 2,
            Severity::Warn => 1,
            Severity::Off => 0,
        })
        .unwrap_or(Severity::Off)
    }

    /// Resolve the severity of a specific security rule code (`sql-injection`,
    /// `hardcoded-secret`, `client-server-leak`, `server-only-import`, and so
    /// on).
    ///
    /// In v4 security mode, explicit per-code entries (expanded from groups and
    /// individual codes) decide the severity and unset rules default to `off`.
    /// In legacy v3 mode, sink codes read `security_sink` and server-leak codes
    /// read `security_client_server_leak`.
    #[must_use]
    pub fn security_code_severity(&self, code: &str) -> Severity {
        if self.security_v4 {
            return self
                .security_codes
                .get(code)
                .copied()
                .unwrap_or(Severity::Off);
        }
        if is_server_leak_code(code) {
            self.security_client_server_leak
        } else {
            self.security_sink
        }
    }

    /// Whether any tainted-sink or hardcoded-secret security rule is enabled.
    #[must_use]
    pub fn any_security_sink_enabled(&self) -> bool {
        if self.security_v4 {
            self.security_codes
                .iter()
                .any(|(code, &severity)| is_security_sink_code(code) && severity != Severity::Off)
        } else {
            self.security_sink != Severity::Off
        }
    }

    /// Whether any client-server leak security rule is enabled.
    #[must_use]
    pub fn any_server_leak_enabled(&self) -> bool {
        if self.security_v4 {
            self.security_codes
                .iter()
                .any(|(code, &severity)| is_server_leak_code(code) && severity != Severity::Off)
        } else {
            self.security_client_server_leak != Severity::Off
        }
    }

    /// Whether any security rule (sink or server-leak) is enabled.
    #[must_use]
    pub fn any_security_rule_enabled(&self) -> bool {
        self.any_security_sink_enabled() || self.any_server_leak_enabled()
    }

    /// Apply a partial rules config on top. Only `Some` fields override.
    pub fn apply_partial(&mut self, partial: &PartialRulesConfig) {
        apply_partial_rules!(
            self,
            partial,
            [
                unused_files,
                unused_exports,
                unused_types,
                private_type_leaks,
                deprecated_exports_in_use,
                unused_dependencies,
                unused_dev_dependencies,
                unused_optional_dependencies,
            ]
        );
        apply_partial_rules!(
            self,
            partial,
            [
                unused_enum_members,
                unused_class_members,
                unused_namespace_members,
                unused_protected_class_members,
                namespace_escapes,
                test_only_exports,
                low_signal_tests,
                unused_store_members,
                unprovided_injects,
                unrendered_components,
                unused_component_props,
                absent_component_props,
                constant_parameters,
                unused_component_emits,
                unused_component_inputs,
                unused_component_outputs,
                unused_svelte_events,
                unused_effect_layers,
                unused_tagged_errors,
                unproduced_catch_tags,
                unused_server_actions,
                unused_load_data_keys,
                prop_drilling,
                thin_wrapper,
                duplicate_prop_shape,
                css_token_drift,
                css_duplicate_block,
                css_selector_complexity,
                css_dead_surface,
                css_broken_reference,
                complexity_cyclomatic,
                complexity_cognitive,
                complexity_crap,
                complexity_file_lines,
            ]
        );
        apply_partial_rules!(
            self,
            partial,
            [
                unresolved_imports,
                unlisted_dependencies,
                unlisted_binaries,
                duplicate_exports,
                duplicate_export_aliases,
                type_only_dependencies,
                test_only_dependencies,
                dev_dependencies_in_production,
                circular_dependencies,
                re_export_cycle,
                package_cycle,
                boundary_violation,
                coverage_gaps,
                feature_flags,
                stale_suppressions,
                require_suppression_reason,
                unused_catalog_entries,
                empty_catalog_groups,
                unresolved_catalog_references,
                unused_dependency_overrides,
                misconfigured_dependency_overrides,
            ]
        );
        self.apply_partial_security_and_audit(partial);
        for (code, &severity) in &partial.security_codes {
            self.security_codes.insert(code.clone(), severity);
        }
    }

    const fn apply_partial_security_and_audit(&mut self, partial: &PartialRulesConfig) {
        apply_partial_rules!(
            self,
            partial,
            [
                security_client_server_leak,
                security_sink,
                policy_violation,
                invalid_client_export,
                mixed_client_server_barrel,
                misplaced_directive,
                route_collision,
                dynamic_segment_name_conflict,
                weakened_tests,
                added_suppression,
                test_only_branch,
                diverged_clone_sibling,
                added_dependency,
                introduced_clone_group,
            ]
        );
    }
}

/// The default [`Severity`] for an [`IssueKind`] under zero config.
///
/// Equivalent to `RulesConfig::default().severity_for_kind(kind)`, exposed as a
/// free function so the agent capability manifest (`fallow schema`) can publish
/// each rule's out-of-the-box severity without threading a config through. There
/// is exactly ONE kind-to-severity table (`RulesConfig::severity_for_kind`); this
/// reuses it rather than duplicating the mapping.
#[must_use]
pub fn default_severity_for_kind(kind: IssueKind) -> Severity {
    RulesConfig::default().severity_for_kind(kind)
}

/// Whether a rule is opt-in: its default severity is `Off`, so it detects and
/// reports nothing until a user explicitly enables it.
///
/// This is the single most load-bearing manifest signal for agents: enabling an
/// opt-in rule blindly (`private-type-leak`, `security-*`) is the most common way
/// to flood a repo with findings, so the manifest exposes it as a first-class bool.
#[must_use]
pub fn is_opt_in_kind(kind: IssueKind) -> bool {
    matches!(default_severity_for_kind(kind), Severity::Off)
}

/// The finding kinds that the symbol-use query of the type-aware pass can
/// disprove: the query removes a syntactic finding of these kinds when the
/// checker finds a use. For a `test-only-export` finding, only a use in a
/// reachable file that is not test-side counts.
pub const SYMBOL_USE_REFINABLE_KINDS: [IssueKind; 4] = [
    IssueKind::UnusedExport,
    IssueKind::UnusedType,
    IssueKind::UnusedClassMember,
    IssueKind::TestOnlyExport,
];

/// The finding kinds that the type-aware pass can disprove.
///
/// The symbol-use kinds of [`SYMBOL_USE_REFINABLE_KINDS`], plus private-type
/// leaks: the API-surface query keeps only the leak candidates that the
/// checker confirms. A run without the pass reports a superset of these
/// findings.
pub const SEMANTIC_REFINABLE_KINDS: [IssueKind; 5] = [
    SYMBOL_USE_REFINABLE_KINDS[0],
    SYMBOL_USE_REFINABLE_KINDS[1],
    SYMBOL_USE_REFINABLE_KINDS[2],
    SYMBOL_USE_REFINABLE_KINDS[3],
    IssueKind::PrivateTypeLeak,
];

/// Whether `rules` reports at least one kind of
/// [`SYMBOL_USE_REFINABLE_KINDS`], so a type-aware run needs the symbol-use
/// query.
#[must_use]
pub fn any_symbol_use_rule_active(rules: &RulesConfig) -> bool {
    SYMBOL_USE_REFINABLE_KINDS
        .iter()
        .any(|kind| rules.severity_for_kind(*kind) != Severity::Off)
}

const fn cap_at_warn(severity: Severity) -> Severity {
    match severity {
        Severity::Error => Severity::Warn,
        other => other,
    }
}

impl RulesConfig {
    /// Lower every `error` rule of [`SEMANTIC_REFINABLE_KINDS`] to `warn`.
    pub fn cap_semantic_refinable_at_warn(&mut self) {
        for kind in SEMANTIC_REFINABLE_KINDS {
            let severity = match kind {
                IssueKind::UnusedExport => &mut self.unused_exports,
                IssueKind::UnusedType => &mut self.unused_types,
                IssueKind::UnusedClassMember => &mut self.unused_class_members,
                IssueKind::TestOnlyExport => &mut self.test_only_exports,
                IssueKind::PrivateTypeLeak => &mut self.private_type_leaks,
                _ => continue,
            };
            *severity = cap_at_warn(*severity);
        }
    }
}

impl PartialRulesConfig {
    /// Lower every `error` override of [`SEMANTIC_REFINABLE_KINDS`] to `warn`.
    pub fn cap_semantic_refinable_at_warn(&mut self) {
        for kind in SEMANTIC_REFINABLE_KINDS {
            let severity = match kind {
                IssueKind::UnusedExport => &mut self.unused_exports,
                IssueKind::UnusedType => &mut self.unused_types,
                IssueKind::UnusedClassMember => &mut self.unused_class_members,
                IssueKind::TestOnlyExport => &mut self.test_only_exports,
                IssueKind::PrivateTypeLeak => &mut self.private_type_leaks,
                _ => continue,
            };
            *severity = severity.map(cap_at_warn);
        }
    }

    /// Whether this override enables any tainted-sink or hardcoded-secret rule.
    #[must_use]
    pub fn any_security_sink_enabled(&self) -> bool {
        self.security_sink.is_some_and(|s| s != Severity::Off)
            || self
                .security_codes
                .iter()
                .any(|(code, &severity)| is_security_sink_code(code) && severity != Severity::Off)
    }

    /// Whether this override enables any client-server leak rule.
    #[must_use]
    pub fn any_server_leak_enabled(&self) -> bool {
        self.security_client_server_leak
            .is_some_and(|s| s != Severity::Off)
            || self
                .security_codes
                .iter()
                .any(|(code, &severity)| is_server_leak_code(code) && severity != Severity::Off)
    }

    /// Whether this override enables any security rule.
    #[must_use]
    pub fn any_security_rule_enabled(&self) -> bool {
        self.any_security_sink_enabled() || self.any_server_leak_enabled()
    }
}

/// Partial per-issue-type severity overrides. All fields are optional; omitted
/// rules inherit their top-level severity from `rules`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(transform = super::rule_keys::partial_rules_schema))]
#[serde(rename_all = "kebab-case")]
pub struct PartialRulesConfig {
    /// Override severity for `unused-files` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-file",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_files: Option<Severity>,
    /// Override severity for `unused-exports` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-export",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_exports: Option<Severity>,
    /// Override severity for `unused-types` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-type",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_types: Option<Severity>,
    /// Override severity for `private-type-leaks` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "private-type-leak",
        skip_serializing_if = "Option::is_none"
    )]
    pub private_type_leaks: Option<Severity>,
    /// Override severity for `deprecated-exports-in-use` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "deprecated-export-in-use",
        skip_serializing_if = "Option::is_none"
    )]
    pub deprecated_exports_in_use: Option<Severity>,
    /// Override severity for `unused-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_dependencies: Option<Severity>,
    /// Override severity for `unused-dev-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-dev-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_dev_dependencies: Option<Severity>,
    /// Override severity for `unused-optional-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-optional-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_optional_dependencies: Option<Severity>,
    /// Override severity for `unused-enum-members` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-enum-member",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_enum_members: Option<Severity>,
    /// Override severity for `unused-class-members` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-class-member",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_class_members: Option<Severity>,
    /// Override severity for `unused-namespace-members` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-namespace-member",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_namespace_members: Option<Severity>,
    /// Override severity for `unused-protected-class-members` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-protected-class-member",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_protected_class_members: Option<Severity>,
    /// Override severity for `namespace-escapes` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "namespace-escape",
        skip_serializing_if = "Option::is_none"
    )]
    pub namespace_escapes: Option<Severity>,
    /// Override severity for `test-only-exports` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "test-only-export",
        skip_serializing_if = "Option::is_none"
    )]
    pub test_only_exports: Option<Severity>,
    /// Override severity for `low-signal-tests` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "low-signal-test",
        skip_serializing_if = "Option::is_none"
    )]
    pub low_signal_tests: Option<Severity>,
    /// Override severity for `unused-store-members` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-store-member",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_store_members: Option<Severity>,
    /// Override severity for `unprovided-injects` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unprovided-inject",
        skip_serializing_if = "Option::is_none"
    )]
    pub unprovided_injects: Option<Severity>,
    /// Override severity for `unrendered-components` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unrendered-component",
        skip_serializing_if = "Option::is_none"
    )]
    pub unrendered_components: Option<Severity>,
    /// Override severity for `unused-component-props` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-component-prop",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_component_props: Option<Severity>,
    /// Override severity for `absent-component-props` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "absent-component-prop",
        skip_serializing_if = "Option::is_none"
    )]
    pub absent_component_props: Option<Severity>,
    /// Override severity for `constant-parameters` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "constant-parameter",
        skip_serializing_if = "Option::is_none"
    )]
    pub constant_parameters: Option<Severity>,
    /// Override severity for `unused-component-emits` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-component-emit",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_component_emits: Option<Severity>,
    /// Override severity for `unused-component-inputs` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-component-input",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_component_inputs: Option<Severity>,
    /// Override severity for `unused-component-outputs` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-component-output",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_component_outputs: Option<Severity>,
    /// Override severity for `unused-svelte-events` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-svelte-event",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_svelte_events: Option<Severity>,
    /// Override severity for `unused-effect-layers` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-effect-layer",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_effect_layers: Option<Severity>,
    /// Override severity for `unused-tagged-errors` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-tagged-error",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_tagged_errors: Option<Severity>,
    /// Override severity for `unproduced-catch-tags` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unproduced-catch-tag",
        skip_serializing_if = "Option::is_none"
    )]
    pub unproduced_catch_tags: Option<Severity>,
    /// Override severity for `unused-server-actions` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-server-action",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_server_actions: Option<Severity>,
    /// Override severity for `unused-load-data-keys` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-load-data-key",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_load_data_keys: Option<Severity>,
    /// Override severity for `prop-drilling` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "prop-drilling",
        skip_serializing_if = "Option::is_none"
    )]
    pub prop_drilling: Option<Severity>,
    /// Override severity for `thin-wrapper` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "thin-wrapper",
        skip_serializing_if = "Option::is_none"
    )]
    pub thin_wrapper: Option<Severity>,
    /// Override severity for `duplicate-prop-shape` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "duplicate-prop-shape",
        skip_serializing_if = "Option::is_none"
    )]
    pub duplicate_prop_shape: Option<Severity>,
    /// Override severity for `css-token-drift` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "css-token-drift",
        skip_serializing_if = "Option::is_none"
    )]
    pub css_token_drift: Option<Severity>,
    /// Override severity for `css-duplicate-block` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "css-duplicate-block",
        skip_serializing_if = "Option::is_none"
    )]
    pub css_duplicate_block: Option<Severity>,
    /// Override severity for `css-selector-complexity` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "css-selector-complexity",
        skip_serializing_if = "Option::is_none"
    )]
    pub css_selector_complexity: Option<Severity>,
    /// Override severity for `css-dead-surface` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "css-dead-surface",
        skip_serializing_if = "Option::is_none"
    )]
    pub css_dead_surface: Option<Severity>,
    /// Override severity for `css-broken-reference` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "css-broken-reference",
        skip_serializing_if = "Option::is_none"
    )]
    pub css_broken_reference: Option<Severity>,
    /// Override severity for `complexity-cyclomatic` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "high-cyclomatic-complexity",
        skip_serializing_if = "Option::is_none"
    )]
    pub complexity_cyclomatic: Option<Severity>,
    /// Override severity for `complexity-cognitive` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "high-cognitive-complexity",
        skip_serializing_if = "Option::is_none"
    )]
    pub complexity_cognitive: Option<Severity>,
    /// Override severity for `complexity-crap` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "high-crap-score",
        skip_serializing_if = "Option::is_none"
    )]
    pub complexity_crap: Option<Severity>,
    /// Override severity for `complexity-file-lines` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, alias = "long-file", skip_serializing_if = "Option::is_none")]
    pub complexity_file_lines: Option<Severity>,
    /// Override severity for `unresolved-imports` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unresolved-import",
        skip_serializing_if = "Option::is_none"
    )]
    pub unresolved_imports: Option<Severity>,
    /// Override severity for `unlisted-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unlisted-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub unlisted_dependencies: Option<Severity>,
    /// Override severity for `unlisted-binaries` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unlisted-binary",
        skip_serializing_if = "Option::is_none"
    )]
    pub unlisted_binaries: Option<Severity>,
    /// Override severity for `duplicate-exports` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "duplicate-export",
        skip_serializing_if = "Option::is_none"
    )]
    pub duplicate_exports: Option<Severity>,
    /// Override severity for `duplicate-export-aliases` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "duplicate-export-alias",
        skip_serializing_if = "Option::is_none"
    )]
    pub duplicate_export_aliases: Option<Severity>,
    /// Override severity for `type-only-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "type-only-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub type_only_dependencies: Option<Severity>,
    /// Override severity for `test-only-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "test-only-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub test_only_dependencies: Option<Severity>,
    /// Override severity for `dev-dependencies-in-production` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "dev-dependency-in-production",
        skip_serializing_if = "Option::is_none"
    )]
    pub dev_dependencies_in_production: Option<Severity>,
    /// Override severity for `circular-dependencies` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "circular-dependency",
        skip_serializing_if = "Option::is_none"
    )]
    pub circular_dependencies: Option<Severity>,
    /// Override severity for `re-export-cycle` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "re-export-cycles",
        alias = "reexport-cycle",
        alias = "reexport-cycles",
        skip_serializing_if = "Option::is_none"
    )]
    pub re_export_cycle: Option<Severity>,
    /// Override severity for `package-cycle` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "package-cycles",
        skip_serializing_if = "Option::is_none"
    )]
    pub package_cycle: Option<Severity>,
    /// Override severity for `boundary-violation` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "boundary-violations",
        skip_serializing_if = "Option::is_none"
    )]
    pub boundary_violation: Option<Severity>,
    /// Override severity for `coverage-gaps` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "coverage-gap",
        skip_serializing_if = "Option::is_none"
    )]
    pub coverage_gaps: Option<Severity>,
    /// Override severity for `feature-flags` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "feature-flag",
        skip_serializing_if = "Option::is_none"
    )]
    pub feature_flags: Option<Severity>,
    /// Override severity for `stale-suppressions` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "stale-suppression",
        skip_serializing_if = "Option::is_none"
    )]
    pub stale_suppressions: Option<Severity>,
    /// Override severity for `require-suppression-reason` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "suppression-reason",
        alias = "missing-suppression-reason",
        skip_serializing_if = "Option::is_none"
    )]
    pub require_suppression_reason: Option<Severity>,
    /// Override severity for `unused-catalog-entries` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-catalog-entry",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_catalog_entries: Option<Severity>,
    /// Override severity for `empty-catalog-groups` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "empty-catalog-group",
        skip_serializing_if = "Option::is_none"
    )]
    pub empty_catalog_groups: Option<Severity>,
    /// Override severity for `unresolved-catalog-references` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unresolved-catalog-reference",
        skip_serializing_if = "Option::is_none"
    )]
    pub unresolved_catalog_references: Option<Severity>,
    /// Override severity for `unused-dependency-overrides` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "unused-dependency-override",
        skip_serializing_if = "Option::is_none"
    )]
    pub unused_dependency_overrides: Option<Severity>,
    /// Override severity for `misconfigured-dependency-overrides` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "misconfigured-dependency-override",
        skip_serializing_if = "Option::is_none"
    )]
    pub misconfigured_dependency_overrides: Option<Severity>,
    /// Override severity for `security-client-server-leak` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_client_server_leak: Option<Severity>,
    /// Override severity for `security-sink` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_sink: Option<Severity>,
    /// Per-code security severity overrides populated when an override uses v4
    /// security rule codes or groups (`security-sinks`, `server-leaks`).
    #[serde(skip)]
    pub security_codes: BTreeMap<String, Severity>,
    /// Override severity for `policy-violation` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "policy-violations",
        skip_serializing_if = "Option::is_none"
    )]
    pub policy_violation: Option<Severity>,
    /// Override severity for `invalid-client-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "invalid-client-exports",
        skip_serializing_if = "Option::is_none"
    )]
    pub invalid_client_export: Option<Severity>,
    /// Override severity for `mixed-client-server-barrel` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "mixed-client-server-barrels",
        skip_serializing_if = "Option::is_none"
    )]
    pub mixed_client_server_barrel: Option<Severity>,
    /// Override severity for `misplaced-directive` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "misplaced-directives",
        skip_serializing_if = "Option::is_none"
    )]
    pub misplaced_directive: Option<Severity>,
    /// Override severity for `route-collision` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "route-collisions",
        skip_serializing_if = "Option::is_none"
    )]
    pub route_collision: Option<Severity>,
    /// Override severity for `dynamic-segment-name-conflict` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "dynamic-segment-name-conflicts",
        skip_serializing_if = "Option::is_none"
    )]
    pub dynamic_segment_name_conflict: Option<Severity>,
    /// Override severity for `weakened-tests` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "weakened-test",
        skip_serializing_if = "Option::is_none"
    )]
    pub weakened_tests: Option<Severity>,
    /// Override severity for `added-suppression` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "added-suppressions",
        skip_serializing_if = "Option::is_none"
    )]
    pub added_suppression: Option<Severity>,
    /// Override severity for `test-only-branch` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "test-only-branches",
        skip_serializing_if = "Option::is_none"
    )]
    pub test_only_branch: Option<Severity>,
    /// Override severity for `diverged-clone-sibling` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "diverged-clone-siblings",
        skip_serializing_if = "Option::is_none"
    )]
    pub diverged_clone_sibling: Option<Severity>,
    /// Override severity for `added-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "added-dependencies",
        skip_serializing_if = "Option::is_none"
    )]
    pub added_dependency: Option<Severity>,
    /// Override severity for `introduced-clone-group` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        alias = "introduced-clone-groups",
        skip_serializing_if = "Option::is_none"
    )]
    pub introduced_clone_group: Option<Severity>,
}

/// Every rule name accepted by `RulesConfig` deserialization, in kebab-case.
///
/// Includes both the canonical name produced by `#[serde(rename_all = "kebab-case")]`
/// and every `#[serde(alias = ...)]` value. Used by
/// `find_unknown_rule_keys` to detect typos in user-supplied configs and
/// emit a `tracing::warn!` suggestion at config load time.
///
/// Keep in sync with the `#[serde]` attributes on `RulesConfig` and
/// `PartialRulesConfig`. Nothing enforces that: the only guard here pins the
/// list's length to a literal, so adding a rule to the struct and forgetting
/// this list leaves every test green while the new name warns as an unknown
/// key in user configs. A real pin needs the provenance of each entry, because
/// the list also covers rule names that no `RulesConfig` field produces, so a
/// field-count comparison would not even be correct.
pub const KNOWN_RULE_NAMES: &[&str] = &[
    "unused-files",
    "unused-exports",
    "unused-types",
    "private-type-leaks",
    "deprecated-exports-in-use",
    "unused-dependencies",
    "unused-dev-dependencies",
    "unused-optional-dependencies",
    "unused-enum-members",
    "unused-class-members",
    "unused-namespace-members",
    "unused-protected-class-members",
    "namespace-escapes",
    "test-only-exports",
    "low-signal-tests",
    "unused-store-members",
    "unprovided-injects",
    "unrendered-components",
    "unused-component-props",
    "absent-component-props",
    "constant-parameters",
    "unused-component-emits",
    "unused-component-inputs",
    "unused-component-outputs",
    "unused-svelte-events",
    "unused-effect-layers",
    "unused-tagged-errors",
    "unproduced-catch-tags",
    "unused-server-actions",
    "unused-load-data-keys",
    "prop-drilling",
    "thin-wrapper",
    "duplicate-prop-shape",
    "css-token-drift",
    "css-duplicate-block",
    "css-selector-complexity",
    "css-dead-surface",
    "css-broken-reference",
    "complexity-cyclomatic",
    "complexity-cognitive",
    "complexity-crap",
    "complexity-file-lines",
    "high-cyclomatic-complexity",
    "high-cognitive-complexity",
    "high-crap-score",
    "long-file",
    "unresolved-imports",
    "unlisted-dependencies",
    "unlisted-binaries",
    "duplicate-exports",
    "duplicate-export-aliases",
    "type-only-dependencies",
    "test-only-dependencies",
    "dev-dependencies-in-production",
    "circular-dependencies",
    "re-export-cycle",
    "package-cycle",
    "boundary-violation",
    "coverage-gaps",
    "feature-flags",
    "stale-suppressions",
    "require-suppression-reason",
    "suppression-reason",
    "unused-catalog-entries",
    "empty-catalog-groups",
    "unresolved-catalog-references",
    "unused-dependency-overrides",
    "misconfigured-dependency-overrides",
    "security-client-server-leak",
    "security-sink",
    "policy-violation",
    "policy-violations",
    "invalid-client-export",
    "mixed-client-server-barrel",
    "misplaced-directive",
    "route-collision",
    "dynamic-segment-name-conflict",
    "unused-file",
    "unused-export",
    "unused-type",
    "private-type-leak",
    "deprecated-export-in-use",
    "unused-dependency",
    "unused-dev-dependency",
    "unused-optional-dependency",
    "unused-enum-member",
    "unused-class-member",
    "unused-namespace-member",
    "unused-protected-class-member",
    "namespace-escape",
    "test-only-export",
    "low-signal-test",
    "unused-store-member",
    "unprovided-inject",
    "unrendered-component",
    "unused-component-prop",
    "absent-component-prop",
    "constant-parameter",
    "unused-component-emit",
    "unused-component-input",
    "unused-component-output",
    "unused-svelte-event",
    "unused-effect-layer",
    "unused-tagged-error",
    "unproduced-catch-tag",
    "unused-server-action",
    "unused-load-data-key",
    "unresolved-import",
    "unlisted-dependency",
    "unlisted-binary",
    "duplicate-export",
    "duplicate-export-alias",
    "type-only-dependency",
    "test-only-dependency",
    "dev-dependency-in-production",
    "circular-dependency",
    "re-export-cycles",
    "reexport-cycle",
    "reexport-cycles",
    "package-cycles",
    "boundary-violations",
    "coverage-gap",
    "feature-flag",
    "stale-suppression",
    "unused-catalog-entry",
    "empty-catalog-group",
    "unresolved-catalog-reference",
    "unused-dependency-override",
    "misconfigured-dependency-override",
    "invalid-client-exports",
    "mixed-client-server-barrels",
    "misplaced-directives",
    "route-collisions",
    "dynamic-segment-name-conflicts",
    "weakened-tests",
    "weakened-test",
    "missing-suppression-reason",
    "boundary-coverage",
    "boundary-call-violation",
    "added-suppression",
    "added-suppressions",
    "test-only-branch",
    "test-only-branches",
    "diverged-clone-sibling",
    "diverged-clone-siblings",
    "added-dependency",
    "added-dependencies",
    "introduced-clone-group",
    "introduced-clone-groups",
];

/// Whether `name` is a recognized config rule name: a `RulesConfig` field or
/// alias, a boundary code, or a v4 security rule code or group.
#[must_use]
pub fn is_known_rule_name(name: &str) -> bool {
    if super::rule_keys::V4_ONLY.contains(&name) {
        return true;
    }
    KNOWN_RULE_NAMES.contains(&name) || is_v4_security_rule_name(name)
}

/// Find the closest known rule name to `input` when it is plausibly a typo.
///
/// Thin wrapper over [`crate::levenshtein::closest_match`] that scopes the
/// candidate set to [`KNOWN_RULE_NAMES`] plus v4 security rule codes and
/// groups. The `'static` lifetime comes from those tables, so the suggestion
/// can be embedded in tracing warnings without allocation. `closest_match`
/// lowercases `input` itself.
#[must_use]
pub fn closest_known_rule_name(input: &str) -> Option<&'static str> {
    crate::levenshtein::closest_match(
        input,
        KNOWN_RULE_NAMES
            .iter()
            .copied()
            .chain(all_v4_security_rule_names()),
    )
}

/// An unknown key found inside a `rules` (or `overrides[].rules`) object.
///
/// Surfaced by [`find_unknown_rule_keys`] so the caller (config loader) can
/// emit one `tracing::warn!` per entry without coupling the detection logic
/// to a tracing subscriber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownRuleKey {
    /// Human-readable source label, e.g. `"rules"` or `"overrides[2].rules"`.
    pub context: String,
    /// The unknown key as it appeared in the user's config.
    pub key: String,
    /// Closest known rule name when one is within plausible-typo distance.
    pub suggestion: Option<&'static str>,
}

/// Collect every unknown key from a `rules`-shaped JSON object.
///
/// Returns an empty `Vec` when `value` is not an object or every key is
/// recognized (canonical kebab-case or a documented alias). Called from
/// [`crate::config::parsing`] after `extends` merge and before
/// `serde_json::from_value::<FallowConfig>`, so the warning lists keys from
/// the final merged config rather than per-file partials.
#[must_use]
pub fn find_unknown_rule_keys(value: &serde_json::Value, context: &str) -> Vec<UnknownRuleKey> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };

    map.keys()
        .filter(|key| !is_known_rule_name(key))
        .map(|key| UnknownRuleKey {
            context: context.to_owned(),
            key: key.clone(),
            suggestion: closest_known_rule_name(key),
        })
        .collect()
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
