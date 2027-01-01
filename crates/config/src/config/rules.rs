use fallow_types::rules::{Rule, RuleSet};
use serde::{Deserialize, Serialize};

/// Severity level for a rule.
///
/// Controls whether findings of a rule fail the run with a non-zero
/// exit code (`error`), are reported without failing the run (`warn`), or are
/// disabled (`off`). Passing `--fail-on-findings` promotes `warn` to `error`.
/// The GitHub Action passes this flag when you set `fail-on-findings: true`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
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

impl<'de> Deserialize<'de> for Severity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            "error" => Ok(Self::Error),
            "warn" => Ok(Self::Warn),
            "off" => Ok(Self::Off),
            "warning" | "none" => value.parse().map_err(|message: String| {
                D::Error::custom(crate::parse_error::own_message(message))
            }),
            _ => Err(D::Error::unknown_variant(&value, &["error", "warn", "off"])),
        }
    }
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
            "warn" => Ok(Self::Warn),
            "off" => Ok(Self::Off),
            "warning" => Err("severity 'warning' was removed. Use 'warn'.".into()),
            "none" => Err("severity 'none' was removed. Use 'off'.".into()),
            other => Err(format!(
                "unknown severity: '{other}' (expected error, warn, or off)"
            )),
        }
    }
}

/// Per-rule severity settings.
///
/// Sets whether each rule fails the run (`error`), reports a warning
/// (`warn`), or is disabled (`off`). Most rules default to `warn`.
///
/// Rule keys use kebab-case in config files (for example, `"unused-file": "error"`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(feature="schema",schemars(transform=add_group_properties))]
pub struct RulesConfig {
    /// Rules disabled by a written setting or excluded by a coverage selector.
    #[serde(skip)]
    pub explicitly_disabled: fallow_types::rules::RuleSet,
    /// Files not reachable from any entry point. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unused-file")]
    pub unused_files: Severity,
    /// Exports in reachable files that no other reachable file imports.
    /// Defaults to `error`.
    #[serde(default, rename = "unused-export")]
    pub unused_exports: Severity,
    /// Exported types that no other module uses. Defaults to `error`.
    #[serde(default, rename = "unused-type")]
    pub unused_types: Severity,
    /// Exported signatures that reference a non-exported type from the same
    /// file. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "private-type-leak")]
    pub private_type_leaks: Severity,
    /// Whether the user explicitly configured `private-type-leak` (rather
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
    /// reference. Defaults to `warn`.
    ///
    /// Per-file overrides match the file that declares the export, not the
    /// file that imports it.
    #[serde(
        default = "Severity::default_warn",
        rename = "deprecated-export-in-use"
    )]
    pub deprecated_exports_in_use: Severity,
    /// Packages listed in `dependencies` that no file imports or uses.
    /// Defaults to `error`.
    #[serde(default, rename = "unused-dependency")]
    pub unused_dependencies: Severity,
    /// Packages listed in `devDependencies` that no file or script uses.
    /// Defaults to `warn`; disabled in production mode.
    #[serde(default = "Severity::default_warn", rename = "unused-dev-dependency")]
    pub unused_dev_dependencies: Severity,
    /// Packages listed in `optionalDependencies` that no file uses. Defaults
    /// to `warn`; disabled in production mode.
    #[serde(
        default = "Severity::default_warn",
        rename = "unused-optional-dependency"
    )]
    pub unused_optional_dependencies: Severity,
    /// Enum members never read anywhere in the project. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unused-enum-member")]
    pub unused_enum_members: Severity,
    /// Class members never used anywhere in the project. Configure
    /// `usedClassMembers` or decorators to exempt framework-invoked members.
    /// Defaults to `warn`. With complete type-aware evidence of no static
    /// references and no reachability gaps, the default is `error`.
    #[serde(default = "Severity::default_warn", rename = "unused-class-member")]
    pub unused_class_members: Severity,
    /// An explicit severity takes precedence over type-aware confirmation.
    /// Deserialization of [`FallowConfig`](crate::FallowConfig) sets this flag.
    /// Set it when you assign a class member severity directly.
    #[serde(skip)]
    pub unused_class_members_configured: bool,
    /// Exported members of an exported TypeScript namespace that no code
    /// reads.
    ///
    /// Defaults to `warn` because namespaces often contain generated code.
    #[serde(default = "Severity::default_warn", rename = "unused-namespace-member")]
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
        rename = "unused-protected-class-member"
    )]
    pub unused_protected_class_members: Severity,
    /// Unread static keys of internal `Object.freeze({ ... })` literal maps.
    /// Opt-in; defaults to `off`.
    #[serde(
        default = "Severity::default_off",
        rename = "unused-frozen-object-member"
    )]
    pub unused_frozen_object_members: Severity,
    /// Namespace imports (`import * as ns`) used as whole values (for example
    /// in a cast, call argument, spread, computed property access, or
    /// re-export), which marks every export of the target module as used.
    ///
    /// Reported on the namespace import statement. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_namespace_escapes",
        rename = "namespace-escape"
    )]
    pub namespace_escapes: Severity,
    /// Exports used only by test-side files (tests, stories, fixtures,
    /// benchmarks, test helpers, and files matched by `production.ignore`).
    ///
    /// Reported only in default-scope runs. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_test_only_exports",
        rename = "test-only-export"
    )]
    pub test_only_exports: Severity,
    /// Non-test source files reachable only from test-side files.
    ///
    /// Reported only in default-scope runs. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_test_only_files",
        rename = "test-only-file"
    )]
    pub test_only_files: Severity,
    /// Concrete `package.json#exports` subpaths of private workspace packages
    /// that no other workspace imports. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_unconsumed_workspace_exports",
        rename = "unconsumed-workspace-export"
    )]
    pub unconsumed_workspace_exports: Severity,
    /// Unused `#...` keys in `package.json#imports`. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_unused_package_imports",
        rename = "unused-package-import"
    )]
    pub unused_package_imports: Severity,
    /// Missing local target files referenced by `package.json#imports` or
    /// `package.json#exports`. Opt-in; defaults to `off`.
    #[serde(
        default = "RulesConfig::default_missing_package_targets",
        rename = "missing-package-target"
    )]
    pub missing_package_targets: Severity,
    /// Tests with weak, empty, or noisy verification signal: empty test bodies,
    /// smoke tests, discarded test results, test files reaching zero production
    /// modules, mock-call mirrors, real timer waits, wall-clock performance
    /// assertions, duplicate `.each` table rows, and opt-in unguarded assertion
    /// loops. Defaults to `warn`. When neither `rules` nor an override sets the
    /// rule, only `empty-test-body`, `discarded-test-result` and
    /// `duplicate-table-case` run. `lowSignalTests.categories` selects others.
    #[serde(
        default = "RulesConfig::default_low_signal_tests",
        rename = "low-signal-test"
    )]
    pub low_signal_tests: Severity,
    /// Whether the project or the run asks for `low-signal-test` itself: a
    /// severity in `rules`, in a matching override, or an explicit selection.
    /// Without it, only the categories that are on by default run.
    /// Deserialization of [`FallowConfig`](crate::FallowConfig) sets this flag.
    /// Set it when you assign the severity directly.
    #[serde(skip)]
    pub low_signal_tests_configured: bool,
    /// Creates that check for an existing row, while no unique constraint of
    /// the Prisma or Drizzle schema covers the checked fields. Two requests at
    /// the same time can both find no row and both create it.
    #[serde(
        default = "RulesConfig::default_missing_unique_constraints",
        rename = "missing-unique-constraint"
    )]
    pub missing_unique_constraints: Severity,
    /// Pinia store members (`state`, `getters`, `actions`, or setup-store
    /// return keys) declared but never accessed anywhere in the project.
    ///
    /// Defaults to `warn` because store plugins, `$onAction`, and dynamic
    /// dispatch can access members without direct references.
    #[serde(default = "Severity::default_warn", rename = "unused-store-member")]
    pub unused_store_members: Severity,
    /// Vue `inject(KEY)` or Svelte `getContext(KEY)` calls whose key has no
    /// matching `provide` or `setContext` call anywhere in the project.
    ///
    /// Defaults to `warn` because plugins or app-level setup can provide keys
    /// outside component trees.
    #[serde(default = "Severity::default_warn", rename = "unprovided-inject")]
    pub unprovided_injects: Severity,
    /// Prisma or Drizzle writes in a transaction callback that use the client
    /// which opened the transaction, not the transaction client. Such a write
    /// normally runs on another connection, so a rollback does not undo it.
    ///
    /// Defaults to `warn` because a write can use the outer client on purpose,
    /// for example a record that must stay after a rollback. Set it to `off`
    /// when the project carries the transaction through `AsyncLocalStorage`,
    /// because the outer client is then in the transaction.
    #[serde(
        default = "Severity::default_warn",
        rename = "write-outside-transaction"
    )]
    pub writes_outside_transaction: Severity,
    /// Reachable Vue, Svelte, or Astro single-file components, Angular
    /// components, or Lit elements that are never rendered anywhere in the
    /// project.
    ///
    /// Defaults to `warn` because components can be rendered dynamically (for
    /// example via `<component :is>`).
    #[serde(default = "Severity::default_warn", rename = "unrendered-component")]
    pub unrendered_components: Severity,
    /// Props declared in Vue `<script setup>` (`defineProps`), Svelte 5
    /// (`$props()`), or React components that are never referenced inside the
    /// component.
    ///
    /// Defaults to `warn` because unused props may belong to a stable public
    /// component API.
    #[serde(default = "Severity::default_warn", rename = "unused-component-prop")]
    pub unused_component_props: Severity,
    /// Optional component props that are read inside the component but never
    /// passed by any inspected caller. Requires manual review. Opt-in;
    /// defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "absent-component-prop")]
    pub absent_component_props: Severity,
    /// Function parameters (and option keys of object parameters) that
    /// every visible call site passes the same way. Requires manual review.
    ///
    /// Defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "constant-parameter")]
    pub constant_parameters: Severity,
    /// Keys of returned objects that no caller reads. Defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "unused-return-key")]
    pub unused_return_keys: Severity,
    /// Keys of object arguments that the called function never reads. Defaults
    /// to `off`.
    #[serde(default = "Severity::default_off", rename = "unused-argument-key")]
    pub unused_argument_keys: Severity,
    /// Named slots of internal Vue components that no reachable caller fills. Defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "absent-component-slot")]
    pub absent_component_slots: Severity,
    /// Events that internal Vue components emit and that no reachable caller listens to. Defaults to `off`.
    #[serde(
        default = "Severity::default_off",
        rename = "absent-component-listener"
    )]
    pub absent_component_listeners: Severity,
    /// Events declared with `defineEmits` in Vue `<script setup>` that are
    /// never emitted inside the component (no matching `emit('<name>')` call).
    ///
    /// Defaults to `warn` because an event may be part of a stable public
    /// component API.
    #[serde(default = "Severity::default_warn", rename = "unused-component-emit")]
    pub unused_component_emits: Severity,
    /// Angular `@Input()`, signal `input()`, or `model()` declarations never
    /// read in the component's template or class body.
    ///
    /// Defaults to `warn` because an input may be part of a stable public
    /// component API.
    #[serde(default = "Severity::default_warn", rename = "unused-component-input")]
    pub unused_component_inputs: Severity,
    /// Angular `@Output()` or signal `output()` declarations never emitted
    /// inside the component (no `this.<output>.emit(...)` call).
    ///
    /// Defaults to `warn` because an output may be part of a stable public
    /// component API.
    #[serde(default = "Severity::default_warn", rename = "unused-component-output")]
    pub unused_component_outputs: Severity,
    /// Custom Svelte events dispatched via `createEventDispatcher()` that have
    /// no listener anywhere in the project.
    ///
    /// Defaults to `warn` because a dispatched event may be part of a public
    /// component API or awaited by an external listener.
    #[serde(default = "Severity::default_warn", rename = "unused-svelte-event")]
    pub unused_svelte_events: Severity,
    /// Effect layers composed only into other unused layers. Active only when
    /// the project depends on `effect`.
    ///
    /// Defaults to `warn` because external code may still compose the layer.
    #[serde(default = "Severity::default_warn", rename = "unused-effect-layer")]
    pub unused_effect_layers: Severity,
    /// Effect tagged error classes referenced only in type positions or
    /// `catchTag` handlers, never constructed. Active only when the project
    /// depends on `effect`.
    ///
    /// Defaults to `warn` because external callers may still construct the
    /// error.
    #[serde(default = "Severity::default_warn", rename = "unused-tagged-error")]
    pub unused_tagged_errors: Severity,
    /// `catchTag` handlers for a project error tag that no code produces, when
    /// not already reported as `unused-tagged-error`. Active only when the
    /// project depends on `effect`. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unproduced-catch-tag")]
    pub unproduced_catch_tags: Severity,
    /// Next.js Server Actions (exports of `"use server"` files) that are never
    /// imported, called, or bound via `action={fn}` or `<form action={fn}>`.
    /// Replaces `unused-export` for `"use server"` files.
    ///
    /// Defaults to `warn` because dynamic action dispatch can hide callers.
    #[serde(default = "Severity::default_warn", rename = "unused-server-action")]
    pub unused_server_actions: Severity,
    /// Keys returned by SvelteKit `+page.{ts,server.ts,js,server.js}` `load()`
    /// functions or React Router and Remix `loader`/`clientLoader` functions
    /// that are never read from `+page.svelte` (`data.<key>`), shared Svelte
    /// components (`page.data.<key>` or `$page.data.<key>`), or the route
    /// component (`useLoaderData()`). Files that pass the whole `data` object
    /// are skipped.
    ///
    /// Defaults to `warn` because a `load()` fetch can have side effects that
    /// require manual review before removal.
    #[serde(default = "Severity::default_warn", rename = "unused-load-data-key")]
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
    #[serde(default = "Severity::default_off")]
    pub prop_drilling: Severity,
    /// React or Preact components whose entire body forwards props straight to
    /// a single child (`return <Child {...props} />`), making them candidates
    /// for inlining. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off")]
    pub thin_wrapper: Severity,
    /// Three or more React or Preact components across two or more files that
    /// declare the exact same set of prop names after stripping common DOM and
    /// passthrough props, suggesting a missing shared `Props` type or base
    /// component. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off")]
    pub duplicate_prop_shape: Severity,
    /// Hardcoded CSS or CSS-in-JS values where a design token exists (for
    /// example a Tailwind arbitrary value). Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// fail CI on token drift, or `off` to disable.
    #[serde(default = "Severity::default_warn")]
    pub css_token_drift: Severity,
    /// Duplicate CSS or CSS-in-JS declaration blocks (repeated rule bodies).
    /// Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on duplicates, or `off` to disable.
    #[serde(default = "Severity::default_warn")]
    pub css_duplicate_block: Severity,
    /// Overly complex CSS selectors, deep nesting, or heavy `!important` use.
    /// Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on selector complexity, or `off` to disable.
    #[serde(default = "Severity::default_warn")]
    pub css_selector_complexity: Severity,
    /// Unused CSS selectors, such as unused scoped classes in single-file
    /// components. Reported by `fallow audit`.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on unused styles, or `off` to disable.
    #[serde(default = "Severity::default_warn")]
    pub css_dead_surface: Severity,
    /// Broken CSS references, such as missing class names or keyframes.
    /// Reported in deep CSS audit mode.
    ///
    /// Defaults to `warn` (does not fail the audit verdict). Set to `error` to
    /// gate on broken references, or `off` to disable.
    #[serde(default = "Severity::default_warn")]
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
    /// so entries for hidden findings are removed. Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        rename = "high-cyclomatic-complexity"
    )]
    pub complexity_cyclomatic: Severity,
    /// Functions that exceed the cognitive complexity threshold
    /// (`health.maxCognitive` or a `thresholdOverrides` entry). The threshold
    /// controls whether a finding is produced; this rule controls its severity.
    /// Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        rename = "high-cognitive-complexity"
    )]
    pub complexity_cognitive: Severity,
    /// Functions that exceed the CRAP score threshold (`health.maxCrap` or a
    /// `thresholdOverrides` entry). The threshold controls whether a finding is
    /// produced; this rule controls its severity.
    ///
    /// Setting this rule to `off` hides findings only; set `health.maxCrap` to
    /// `0` to also disable threshold-relative file-score signals. Defaults to
    /// `warn`.
    #[serde(default = "Severity::default_warn", rename = "high-crap-score")]
    pub complexity_crap: Severity,
    /// Files that exceed the line-count threshold (`health.maxFileLines` or a
    /// `thresholdOverrides` entry). The threshold is unset by default; once
    /// configured, this rule controls its severity. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "long-file")]
    pub complexity_file_lines: Severity,
    /// Import specifiers that do not resolve to any file or package. Defaults
    /// to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unresolved-import")]
    pub unresolved_imports: Severity,
    /// Imported packages not declared in any relevant `package.json`. Defaults
    /// to `error`.
    #[serde(default, rename = "unlisted-dependency")]
    pub unlisted_dependencies: Severity,
    /// Binaries invoked by `package.json` scripts or child-process calls that
    /// no installed or declared package provides. Shell builtins and common OS
    /// tools are skipped automatically; use `ignoreBinaries` to exclude more.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unlisted-binary")]
    pub unlisted_binaries: Severity,
    /// Identical export names defined across multiple modules. Use
    /// `ignoreExports` to exclude intentional barrel file re-exports. Defaults
    /// to `warn`.
    #[serde(default = "Severity::default_warn", rename = "duplicate-export")]
    pub duplicate_exports: Severity,
    /// A single module exporting the same binding under two or more names (for
    /// example `export const a = 1; export default a;`). Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "duplicate-export-alias")]
    pub duplicate_export_aliases: Severity,
    /// Packages in `dependencies` that are imported only via type-only imports
    /// and can move to `devDependencies`. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "type-only-dependency")]
    pub type_only_dependencies: Severity,
    /// Packages in `dependencies` that are imported only by test files.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "test-only-dependency")]
    pub test_only_dependencies: Severity,
    /// Packages in `devDependencies` imported by production code, which would
    /// be missing in a production-only install and fail at runtime. Defaults
    /// to `warn`.
    #[serde(
        default = "Severity::default_warn",
        rename = "dev-dependency-in-production"
    )]
    pub dev_dependencies_in_production: Severity,
    /// Circular import chains between modules. Defaults to `error`.
    #[serde(default, rename = "circular-dependency")]
    pub circular_dependencies: Severity,
    /// Cycles or self-loops in re-exports (barrel files re-exporting from each
    /// other in a loop). Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub re_export_cycle: Severity,
    /// Dependency cycles between workspace packages based on resolved
    /// cross-package imports. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub package_cycle: Severity,
    /// Imports that cross a forbidden architecture boundary configured under
    /// `boundaries`. Defaults to `error`.
    #[serde(default)]
    pub boundary_violation: Severity,
    /// Files outside all configured zones. Defaults to `error`.
    #[serde(default)]
    pub boundary_coverage: Severity,
    /// Calls that a zone forbids. Defaults to `error`.
    #[serde(default)]
    pub boundary_call_violation: Severity,
    /// Runtime files or exports not imported (directly or transitively) by any
    /// test file. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "untested-file")]
    pub untested_file: Severity,
    /// Exports without test coverage.
    #[serde(default = "Severity::default_off")]
    pub untested_export: Severity,
    /// Feature-flag patterns detected in source files (configured under
    /// `flags`). Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off", rename = "feature-flag")]
    pub feature_flags: Severity,
    /// `fallow-ignore` comments or `@expected-unused` tags that do not match
    /// any finding. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "stale-suppression")]
    pub stale_suppressions: Severity,
    /// Repeated code. Each group uses the highest severity of its files.
    #[serde(default = "Severity::default_warn")]
    pub code_duplication: Severity,
    /// Invalid range markers for code duplication.
    #[serde(default = "Severity::default_warn")]
    pub invalid_suppression_marker: Severity,
    /// Invalid inline health threshold overrides. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub invalid_threshold_override: Severity,
    /// Require every `fallow-ignore-*` comment and `@expected-unused` tag to
    /// include a `-- <reason>` explanation. Opt-in; defaults to `off`.
    #[serde(
        default = "Severity::default_off",
        rename = "missing-suppression-reason"
    )]
    pub require_suppression_reason: Severity,
    /// Entries in a `pnpm-workspace.yaml` or Bun root `package.json` catalog
    /// not referenced by any workspace package. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "unused-catalog-entry")]
    pub unused_catalog_entries: Severity,
    /// Named pnpm or Bun catalog groups that declare no entries. Defaults to
    /// `warn`.
    #[serde(default = "Severity::default_warn", rename = "empty-catalog-group")]
    pub empty_catalog_groups: Severity,
    /// Workspace `package.json` `catalog:` or `catalog:<name>` references that
    /// point to a catalog where the package is not declared.
    ///
    /// Defaults to `warn`. Can be suppressed only via
    /// `ignoreCatalogReferences`.
    #[serde(
        default = "Severity::default_warn",
        rename = "unresolved-catalog-reference"
    )]
    pub unresolved_catalog_references: Severity,
    /// pnpm, npm, or Bun dependency overrides whose target package is neither
    /// declared in any workspace `package.json` nor resolved in the active
    /// lockfile. Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        rename = "unused-dependency-override"
    )]
    pub unused_dependency_overrides: Severity,
    /// pnpm, npm, or Bun dependency overrides (or Bun `resolutions` entries)
    /// whose key or value fails to parse under that package manager's syntax.
    /// Defaults to `warn`.
    #[serde(
        default = "Severity::default_warn",
        rename = "misconfigured-dependency-override"
    )]
    pub misconfigured_dependency_overrides: Severity,
    /// Security levels set explicitly by code or group.
    #[serde(flatten)]
    pub security: super::SecurityLevels,
    /// Default severity for findings from configured `rulePacks`.
    ///
    /// Defaults to `warn` so enabling a rule pack does not immediately fail CI;
    /// individual pack rules can set `"severity": "error"` to enforce. Setting
    /// this rule to `off` disables all rule-pack evaluation regardless of
    /// per-rule severities.
    #[serde(default = "Severity::default_warn")]
    pub policy_violation: Severity,
    /// `"use client"` files that export a Next.js server-only or route-segment
    /// config name (for example `metadata`, `revalidate`, or `GET`). Next.js
    /// rejects these at build time. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub invalid_client_export: Severity,
    /// Barrel files that re-export both `"use client"` and server-only modules.
    /// Importing one symbol from such a barrel file can pull the other module
    /// across the React Server Components boundary in Next.js App Router.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub mixed_client_server_barrel: Severity,
    /// `"use client"` or `"use server"` directives placed after a non-directive
    /// statement (such as an `import` or `const`). Bundlers treat these as
    /// plain string expressions and ignore the directive, so the intended
    /// client or server boundary never takes effect. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub misplaced_directive: Severity,
    /// Two or more Next.js App Router route files that resolve to the same URL
    /// within one app root, naming every colliding file.
    ///
    /// Defaults to `warn`. Set this rule to `error` to block duplicate routes before `next build`.
    #[serde(default = "Severity::default_warn")]
    pub route_collision: Severity,
    /// Sibling Next.js dynamic route segments at the same tree position with
    /// different parameter names (for example `[id]` and `[slug]`).
    ///
    /// `next build` succeeds, but Next.js throws "You cannot use different slug
    /// names for the same dynamic path" at runtime on the first request.
    /// Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub dynamic_segment_name_conflict: Severity,
    /// Changes that weaken tests or fallow gates: added skip or focus markers,
    /// removed test cases, fewer assertions, lowered coverage thresholds,
    /// weakened fallow rule severities, or broadened ignore entries. Applies to
    /// `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn", rename = "weakened-test")]
    pub weakened_tests: Severity,
    /// Changes that add a lint, type-check, coverage, or fallow suppression
    /// comment. Applies to `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub added_suppression: Severity,
    /// Changes that add a test-environment conditional branch to a non-test
    /// source file. Applies to `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub test_only_branch: Severity,
    /// Changes that edit one instance of a base clone group so it stops
    /// matching its unchanged siblings. Applies to `fallow audit` only.
    ///
    /// Opt-in; defaults to `off` because instances often diverge intentionally.
    #[serde(default = "Severity::default_off")]
    pub diverged_clone_sibling: Severity,
    /// Changes that add a dependency to a `package.json` file. Applies to
    /// `fallow audit` only. Opt-in; defaults to `off`.
    #[serde(default = "Severity::default_off")]
    pub added_dependency: Severity,
    /// SQL migrations added by the change that drop or rename a column or a
    /// table that the Prisma or Drizzle schema at the merge base still maps.
    /// During a rolling deploy, the previous version still selects it.
    /// Applies to `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub dropped_mapped_column: Severity,
    /// Clone groups attributed to the change by `fallow audit`.
    ///
    /// `error` fails the audit verdict, `warn` produces a `warn` verdict, and
    /// `off` excludes clone groups from the verdict. Under `--gate all`, every
    /// clone group in the changed files uses this rule. Per-file overrides
    /// resolve per instance file, and the highest severity applies. Applies to
    /// `fallow audit` only. Defaults to `warn`.
    #[serde(default = "Severity::default_warn")]
    pub introduced_clone_group: Severity,
}

#[cfg(feature = "schema")]
fn add_group_properties(schema: &mut schemars::Schema) {
    let Some(properties) = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    for &(name, members) in fallow_types::rules::RULE_GROUPS {
        let codes = members
            .iter()
            .map(|rule| rule.descriptor().code)
            .collect::<Vec<_>>()
            .join(", ");
        properties.insert(name.to_owned(),serde_json::json!({"enum":["off","warn","error"],"description":format!("Group of {codes}. Individual codes in the same object take precedence. A group never enables an opt-in security rule.")}));
    }
}

/// Expand each object before inheritance. An explicit member wins in either order.
pub(super) fn expand_groups(value: &mut serde_json::Value) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    for &(name, members) in fallow_types::rules::RULE_GROUPS {
        let Some(level) = map.remove(name) else {
            continue;
        };
        for rule in members.iter() {
            if rule.requires_explicit_enable() && level != "off" {
                continue;
            }
            map.entry(rule.descriptor().code)
                .or_insert_with(|| level.clone());
        }
    }
}

fn map_tracked_rule_error<E: serde::de::Error>(
    (key, err): (Option<String>, serde_json::Error),
) -> E {
    let reason = crate::parse_error::describe_json(&err);
    match key {
        Some(key) => E::custom(crate::parse_error::own_message(format!(".{key}: {reason}"))),
        None => E::custom(crate::parse_error::own_message(reason)),
    }
}

pub(super) fn deserialize_override_rules<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PartialRulesConfig, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    let sinks = value
        .get("security-sinks")
        .map(Deserialize::deserialize)
        .transpose()
        .map_err(|err| map_tracked_rule_error((Some("security-sinks".to_owned()), err)))?;
    expand_groups(&mut value);
    let mut partial: PartialRulesConfig =
        super::tracked_deserializer::deserialize_with_path(&value)
            .map_err(map_tracked_rule_error)?;
    partial.sink_group = sinks;
    Ok(partial)
}

/// Record written settings after inheritance and before serde supplies defaults.
pub(super) fn deserialize_project_rules<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RulesConfig, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    expand_groups(&mut value);
    let explicitly_disabled = value
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, level)| *level == "off")
        .filter_map(|(code, _)| Rule::from_code(code))
        .fold(RuleSet::empty(), RuleSet::with);
    let private_type_leaks_configured = value.get("private-type-leak").is_some();
    let configured = value.get("unused-class-member").is_some();
    let low_signal_tests_configured = value.get("low-signal-test").is_some();
    let mut rules: RulesConfig = super::tracked_deserializer::deserialize_with_path(&value)
        .map_err(map_tracked_rule_error)?;
    rules.explicitly_disabled = explicitly_disabled;
    rules.private_type_leaks_configured = private_type_leaks_configured;
    rules.unused_class_members_configured = configured;
    rules.low_signal_tests_configured = low_signal_tests_configured;
    Ok(rules)
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            unused_files: Severity::Warn,
            unused_exports: Severity::Error,
            unused_types: Severity::Error,
            private_type_leaks: Severity::Off,
            private_type_leaks_configured: false,
            deprecated_exports_in_use: Severity::Warn,
            unused_dependencies: Severity::Error,
            unused_dev_dependencies: Severity::Warn,
            unused_optional_dependencies: Severity::Warn,
            unused_enum_members: Severity::Warn,
            unused_class_members: Severity::Warn,
            unused_class_members_configured: false,
            unused_namespace_members: Severity::Warn,
            unused_protected_class_members: Severity::Off,
            unused_frozen_object_members: Severity::Off,
            namespace_escapes: Self::NAMESPACE_ESCAPES_DEFAULT,
            test_only_exports: Self::TEST_ONLY_EXPORTS_DEFAULT,
            test_only_files: Self::TEST_ONLY_FILES_DEFAULT,
            unconsumed_workspace_exports: Self::UNCONSUMED_WORKSPACE_EXPORTS_DEFAULT,
            unused_package_imports: Self::UNUSED_PACKAGE_IMPORTS_DEFAULT,
            missing_package_targets: Self::MISSING_PACKAGE_TARGETS_DEFAULT,
            low_signal_tests: Self::LOW_SIGNAL_TESTS_DEFAULT,
            low_signal_tests_configured: false,
            missing_unique_constraints: Self::MISSING_UNIQUE_CONSTRAINTS_DEFAULT,
            unused_store_members: Severity::Warn,
            unprovided_injects: Severity::Warn,
            writes_outside_transaction: Severity::Warn,
            unrendered_components: Severity::Warn,
            unused_component_props: Severity::Warn,
            absent_component_props: Severity::Off,
            constant_parameters: Severity::Off,
            unused_return_keys: Severity::Off,
            unused_argument_keys: Severity::Off,
            absent_component_slots: Severity::Off,
            absent_component_listeners: Severity::Off,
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
            complexity_cyclomatic: Severity::Warn,
            complexity_cognitive: Severity::Warn,
            complexity_crap: Severity::Warn,
            complexity_file_lines: Severity::Warn,
            unresolved_imports: Severity::Warn,
            unlisted_dependencies: Severity::Error,
            unlisted_binaries: Severity::Warn,
            duplicate_exports: Severity::Warn,
            duplicate_export_aliases: Severity::Warn,
            type_only_dependencies: Severity::Warn,
            test_only_dependencies: Severity::Warn,
            dev_dependencies_in_production: Severity::Warn,
            circular_dependencies: Severity::Error,
            re_export_cycle: Severity::Warn,
            package_cycle: Severity::Warn,
            boundary_violation: Severity::Error,
            boundary_coverage: Severity::Error,
            boundary_call_violation: Severity::Error,
            explicitly_disabled: fallow_types::rules::RuleSet::empty(),
            untested_file: Severity::Off,
            untested_export: Severity::Off,
            feature_flags: Severity::Off,
            stale_suppressions: Severity::Warn,
            code_duplication: Severity::Warn,
            invalid_suppression_marker: Severity::Warn,
            invalid_threshold_override: Severity::Warn,
            require_suppression_reason: Severity::Off,
            unused_catalog_entries: Severity::Warn,
            empty_catalog_groups: Severity::Warn,
            unresolved_catalog_references: Severity::Warn,
            unused_dependency_overrides: Severity::Warn,
            misconfigured_dependency_overrides: Severity::Warn,
            security: super::SecurityLevels::default(),
            policy_violation: Severity::Warn,
            invalid_client_export: Severity::Warn,
            mixed_client_server_barrel: Severity::Warn,
            misplaced_directive: Severity::Warn,
            route_collision: Severity::Warn,
            dynamic_segment_name_conflict: Severity::Warn,
            weakened_tests: Severity::Warn,
            added_suppression: Severity::Warn,
            test_only_branch: Severity::Warn,
            diverged_clone_sibling: Severity::Off,
            added_dependency: Severity::Off,
            dropped_mapped_column: Severity::Warn,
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

// Keep reads and explicit opt-in writes on the same exhaustive field mapping.
macro_rules! rule_severities {
    ($($rule:pat => $field:ident,)*) => {
        impl RulesConfig {
            /// The configured severity.
            #[must_use]
            pub const fn severity_for_kind(&self, rule: Rule) -> Severity {
                match rule {
                    Rule::SharedState => Severity::Off,
                    $($rule => self.$field,)*
                    _ => match self.security.get(rule) { Some(level) => level, None => Severity::Off },
                }
            }

            fn severity_mut(&mut self, rule: Rule) -> Option<&mut Severity> {
                match rule {
                    Rule::SharedState => None,
                    $($rule => Some(&mut self.$field),)*
                    _ => None,
                }
            }
        }

        impl PartialRulesConfig {
            /// The severity that these rules set, or `None` when they do not
            /// name the rule.
            #[must_use]
            pub const fn severity_for_kind(&self, rule: Rule) -> Option<Severity> {
                match rule {
                    Rule::SharedState => None,
                    $($rule => self.$field,)*
                    _ => self.security.get(rule),
                }
            }
        }
    };
}

rule_severities! {
    Rule::UnusedFile => unused_files,
    Rule::UnusedExport => unused_exports,
    Rule::UnusedType => unused_types,
    Rule::PrivateTypeLeak => private_type_leaks,
    Rule::DeprecatedExportInUse => deprecated_exports_in_use,
    Rule::UnusedDependency => unused_dependencies,
    Rule::UnusedDevDependency => unused_dev_dependencies,
    Rule::UnusedOptionalDependency => unused_optional_dependencies,
    Rule::MissingSuppressionReason => require_suppression_reason,
    Rule::UnusedEnumMember => unused_enum_members,
    Rule::UnusedClassMember => unused_class_members,
    Rule::UnusedNamespaceMember => unused_namespace_members,
    Rule::UnusedProtectedClassMember => unused_protected_class_members,
    Rule::UnusedFrozenObjectMember => unused_frozen_object_members,
    Rule::NamespaceEscape => namespace_escapes,
    Rule::TestOnlyExport => test_only_exports,
    Rule::TestOnlyFile => test_only_files,
    Rule::UnconsumedWorkspaceExport => unconsumed_workspace_exports,
    Rule::UnusedPackageImport => unused_package_imports,
    Rule::MissingPackageTarget => missing_package_targets,
    Rule::LowSignalTest => low_signal_tests,
    Rule::MissingUniqueConstraint => missing_unique_constraints,
    Rule::UnusedStoreMember => unused_store_members,
    Rule::UnprovidedInject => unprovided_injects,
    Rule::WriteOutsideTransaction => writes_outside_transaction,
    Rule::UnresolvedImport => unresolved_imports,
    Rule::UnlistedDependency => unlisted_dependencies,
    Rule::UnlistedBinary => unlisted_binaries,
    Rule::DuplicateExport => duplicate_exports,
    Rule::DuplicateExportAlias => duplicate_export_aliases,
    Rule::CircularDependency => circular_dependencies,
    Rule::ReExportCycle => re_export_cycle,
    Rule::PackageCycle => package_cycle,
    Rule::TypeOnlyDependency => type_only_dependencies,
    Rule::TestOnlyDependency => test_only_dependencies,
    Rule::DevDependencyInProduction => dev_dependencies_in_production,
    Rule::BoundaryViolation => boundary_violation,
    Rule::BoundaryCallViolation => boundary_call_violation,
    Rule::BoundaryCoverage => boundary_coverage,
    Rule::UntestedFile => untested_file,
    Rule::UntestedExport => untested_export,
    Rule::HighCyclomaticComplexity => complexity_cyclomatic,
    Rule::HighCognitiveComplexity => complexity_cognitive,
    Rule::HighCrapScore => complexity_crap,
    Rule::LongFile => complexity_file_lines,
    Rule::FeatureFlag => feature_flags,
    Rule::StaleSuppression => stale_suppressions,
    Rule::CodeDuplication => code_duplication,
    Rule::InvalidSuppressionMarker => invalid_suppression_marker,
    Rule::InvalidThresholdOverride => invalid_threshold_override,
    Rule::UnusedCatalogEntry => unused_catalog_entries,
    Rule::EmptyCatalogGroup => empty_catalog_groups,
    Rule::UnresolvedCatalogReference => unresolved_catalog_references,
    Rule::UnusedDependencyOverride => unused_dependency_overrides,
    Rule::MisconfiguredDependencyOverride => misconfigured_dependency_overrides,
    Rule::PolicyViolation => policy_violation,
    Rule::InvalidClientExport => invalid_client_export,
    Rule::MixedClientServerBarrel => mixed_client_server_barrel,
    Rule::MisplacedDirective => misplaced_directive,
    Rule::RouteCollision => route_collision,
    Rule::DynamicSegmentNameConflict => dynamic_segment_name_conflict,
    Rule::UnrenderedComponent => unrendered_components,
    Rule::UnusedComponentProp => unused_component_props,
    Rule::AbsentComponentProp => absent_component_props,
    Rule::ConstantParameter => constant_parameters,
    Rule::UnusedReturnKey => unused_return_keys,
    Rule::UnusedArgumentKey => unused_argument_keys,
    Rule::AbsentComponentSlot => absent_component_slots,
    Rule::AbsentComponentListener => absent_component_listeners,
    Rule::UnusedComponentEmit => unused_component_emits,
    Rule::UnusedComponentInput => unused_component_inputs,
    Rule::UnusedComponentOutput => unused_component_outputs,
    Rule::UnusedSvelteEvent => unused_svelte_events,
    Rule::UnusedEffectLayer => unused_effect_layers,
    Rule::UnusedTaggedError => unused_tagged_errors,
    Rule::UnproducedCatchTag => unproduced_catch_tags,
    Rule::UnusedServerAction => unused_server_actions,
    Rule::UnusedLoadDataKey => unused_load_data_keys,
    Rule::PropDrilling => prop_drilling,
    Rule::ThinWrapper => thin_wrapper,
    Rule::DuplicatePropShape => duplicate_prop_shape,
    Rule::CssTokenDrift => css_token_drift,
    Rule::CssDuplicateBlock => css_duplicate_block,
    Rule::CssSelectorComplexity => css_selector_complexity,
    Rule::CssDeadSurface => css_dead_surface,
    Rule::CssBrokenReference => css_broken_reference,
    Rule::WeakenedTest => weakened_tests,
    Rule::AddedSuppression => added_suppression,
    Rule::TestOnlyBranch => test_only_branch,
    Rule::DivergedCloneSibling => diverged_clone_sibling,
    Rule::AddedDependency => added_dependency,
    Rule::DroppedMappedColumn => dropped_mapped_column,
}

impl RulesConfig {
    /// Default severity of the `namespace-escape` rule.
    pub const NAMESPACE_ESCAPES_DEFAULT: Severity = Severity::Off;

    const fn default_namespace_escapes() -> Severity {
        Self::NAMESPACE_ESCAPES_DEFAULT
    }

    /// Default severity of the `test-only-export` rule.
    pub const TEST_ONLY_EXPORTS_DEFAULT: Severity = Severity::Off;

    const fn default_test_only_exports() -> Severity {
        Self::TEST_ONLY_EXPORTS_DEFAULT
    }

    /// Default severity of the `test-only-file` rule.
    pub const TEST_ONLY_FILES_DEFAULT: Severity = Severity::Off;

    const fn default_test_only_files() -> Severity {
        Self::TEST_ONLY_FILES_DEFAULT
    }

    /// Default severity of the `unconsumed-workspace-export` rule.
    pub const UNCONSUMED_WORKSPACE_EXPORTS_DEFAULT: Severity = Severity::Off;

    const fn default_unconsumed_workspace_exports() -> Severity {
        Self::UNCONSUMED_WORKSPACE_EXPORTS_DEFAULT
    }

    /// Default severity of the `unused-package-import` rule.
    pub const UNUSED_PACKAGE_IMPORTS_DEFAULT: Severity = Severity::Off;

    const fn default_unused_package_imports() -> Severity {
        Self::UNUSED_PACKAGE_IMPORTS_DEFAULT
    }

    /// Default severity of the `missing-package-target` rule.
    pub const MISSING_PACKAGE_TARGETS_DEFAULT: Severity = Severity::Off;

    const fn default_missing_package_targets() -> Severity {
        Self::MISSING_PACKAGE_TARGETS_DEFAULT
    }

    /// Default severity of the `low-signal-test` rule.
    pub const LOW_SIGNAL_TESTS_DEFAULT: Severity = Severity::Warn;
    /// Default severity of the `missing-unique-constraint` rule.
    pub const MISSING_UNIQUE_CONSTRAINTS_DEFAULT: Severity = Severity::Warn;

    const fn default_low_signal_tests() -> Severity {
        Self::LOW_SIGNAL_TESTS_DEFAULT
    }
    const fn default_missing_unique_constraints() -> Severity {
        Self::MISSING_UNIQUE_CONSTRAINTS_DEFAULT
    }

    /// The settings that serialization leaves out, as stable text. Two configs
    /// with the same serialized rules can give different findings when this
    /// text differs, so each cache key and fingerprint of a config includes it.
    #[must_use]
    pub fn unserialized_settings(&self) -> String {
        let mut disabled: Vec<&str> = self
            .explicitly_disabled
            .iter()
            .map(|rule| rule.descriptor().code)
            .collect();
        disabled.sort_unstable();
        format!(
            "private-type-leak-set={} unused-class-member-set={} low-signal-test-set={} disabled={}",
            self.private_type_leaks_configured,
            self.unused_class_members_configured,
            self.low_signal_tests_configured,
            disabled.join(",")
        )
    }

    /// Raise explicitly requested opt-in rules without lowering configured errors.
    ///
    /// An explicit `low-signal-test` request also runs every default category.
    pub fn activate_explicit_opt_ins(&mut self, selected: RuleSet) {
        self.low_signal_tests_configured |= selected.names_code(Rule::LowSignalTest);
        for rule in selected.difference(self.explicitly_disabled).iter() {
            if selected.names_code(rule)
                && let Some(level @ Severity::Off) = self.severity_mut(rule)
                && is_opt_in_kind(rule)
            {
                *level = Severity::Warn;
            }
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

    /// Apply a partial rules config on top. Only `Some` fields override.
    pub const fn apply_partial(&mut self, partial: &PartialRulesConfig) {
        self.unused_class_members_configured |= partial.unused_class_members.is_some();
        self.low_signal_tests_configured |= partial.low_signal_tests.is_some();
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
                unused_frozen_object_members,
                namespace_escapes,
                test_only_exports,
                test_only_files,
                unconsumed_workspace_exports,
                unused_package_imports,
                missing_package_targets,
                low_signal_tests,
                missing_unique_constraints,
                unused_store_members,
                unprovided_injects,
                writes_outside_transaction,
                unrendered_components,
                unused_component_props,
                absent_component_props,
                constant_parameters,
                unused_return_keys,
                unused_argument_keys,
                absent_component_slots,
                absent_component_listeners,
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
        self.apply_partial_graph(partial);
        self.apply_partial_security(partial);
        self.apply_partial_audit(partial);
    }

    const fn apply_partial_graph(&mut self, partial: &PartialRulesConfig) {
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
                boundary_coverage,
                boundary_call_violation,
                untested_file,
                untested_export,
                feature_flags,
                stale_suppressions,
                code_duplication,
                invalid_suppression_marker,
                invalid_threshold_override,
                require_suppression_reason,
                unused_catalog_entries,
                empty_catalog_groups,
                unresolved_catalog_references,
                unused_dependency_overrides,
                misconfigured_dependency_overrides,
            ]
        );
    }

    const fn apply_partial_security(&mut self, partial: &PartialRulesConfig) {
        if let Some(level) = partial.sink_group {
            if matches!(
                self.security.secret_to_network,
                Some(Severity::Warn | Severity::Error)
            ) {
                self.security.secret_to_network = Some(level);
            }
            if matches!(
                self.security.hardcoded_secret,
                Some(Severity::Warn | Severity::Error)
            ) {
                self.security.hardcoded_secret = Some(level);
            }
        }
        self.security.apply(&partial.security);
    }

    const fn apply_partial_audit(&mut self, partial: &PartialRulesConfig) {
        apply_partial_rules!(
            self,
            partial,
            [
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
                dropped_mapped_column,
                introduced_clone_group,
            ]
        );
    }
}

/// The default [`Severity`] for a [`Rule`] under zero config.
///
/// Equivalent to `RulesConfig::default().severity_for_kind(kind)`, exposed as a
/// free function so the agent capability manifest (`fallow schema`) can publish
/// each rule's out-of-the-box severity without threading a config through. There
/// is exactly ONE kind-to-severity table (`RulesConfig::severity_for_kind`); this
/// reuses it rather than duplicating the mapping.
#[must_use]
pub fn default_severity_for_kind(kind: Rule) -> Severity {
    RulesConfig::default().severity_for_kind(kind)
}

/// Whether a rule is opt-in: its default severity is `Off`, so it detects and
/// reports nothing until a user explicitly enables it.
///
/// This is the single most load-bearing manifest signal for agents: enabling an
/// opt-in rule blindly (`private-type-leak`, `security-*`) is the most common way
/// to flood a repo with findings, so the manifest exposes it as a first-class bool.
#[must_use]
pub fn is_opt_in_kind(kind: Rule) -> bool {
    matches!(default_severity_for_kind(kind), Severity::Off)
}

/// The finding kinds that the symbol-use query of the type-aware pass can
/// disprove: the query removes a syntactic finding of these kinds when the
/// checker finds a use. For a `test-only-export` finding, only a use in a
/// reachable file that is not test-side counts.
pub const SYMBOL_USE_REFINABLE_KINDS: [Rule; 4] = [
    Rule::UnusedExport,
    Rule::UnusedType,
    Rule::UnusedClassMember,
    Rule::TestOnlyExport,
];

/// The finding kinds that the type-aware pass can disprove.
///
/// The symbol-use kinds of [`SYMBOL_USE_REFINABLE_KINDS`], plus private-type
/// leaks: the API-surface query keeps only the leak candidates that the
/// checker confirms. A run without the pass reports a superset of these
/// findings.
pub const SEMANTIC_REFINABLE_KINDS: [Rule; 5] = [
    SYMBOL_USE_REFINABLE_KINDS[0],
    SYMBOL_USE_REFINABLE_KINDS[1],
    SYMBOL_USE_REFINABLE_KINDS[2],
    SYMBOL_USE_REFINABLE_KINDS[3],
    Rule::PrivateTypeLeak,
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
                Rule::UnusedExport => &mut self.unused_exports,
                Rule::UnusedType => &mut self.unused_types,
                Rule::UnusedClassMember => &mut self.unused_class_members,
                Rule::TestOnlyExport => &mut self.test_only_exports,
                Rule::PrivateTypeLeak => &mut self.private_type_leaks,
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
                Rule::UnusedExport => &mut self.unused_exports,
                Rule::UnusedType => &mut self.unused_types,
                Rule::UnusedClassMember => &mut self.unused_class_members,
                Rule::TestOnlyExport => &mut self.test_only_exports,
                Rule::PrivateTypeLeak => &mut self.private_type_leaks,
                _ => continue,
            };
            *severity = severity.map(cap_at_warn);
        }
    }
}

/// Partial per-rule severity overrides. All fields are optional; omitted
/// rules inherit their top-level severity from `rules`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(feature="schema",schemars(transform=add_group_properties))]
pub struct PartialRulesConfig {
    /// A path group can change the level of an opt-in enabled by a previous layer.
    #[serde(skip)]
    pub sink_group: Option<Severity>,
    /// Override severity for `unused-file` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-file"
    )]
    pub unused_files: Option<Severity>,
    /// Override severity for `unused-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-export"
    )]
    pub unused_exports: Option<Severity>,
    /// Override severity for `unused-type` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-type"
    )]
    pub unused_types: Option<Severity>,
    /// Override severity for `private-type-leak` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "private-type-leak"
    )]
    pub private_type_leaks: Option<Severity>,
    /// Override severity for `deprecated-export-in-use` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "deprecated-export-in-use"
    )]
    pub deprecated_exports_in_use: Option<Severity>,
    /// Override severity for `unused-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-dependency"
    )]
    pub unused_dependencies: Option<Severity>,
    /// Override severity for `unused-dev-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-dev-dependency"
    )]
    pub unused_dev_dependencies: Option<Severity>,
    /// Override severity for `unused-optional-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-optional-dependency"
    )]
    pub unused_optional_dependencies: Option<Severity>,
    /// Override severity for `unused-enum-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-enum-member"
    )]
    pub unused_enum_members: Option<Severity>,
    /// Override severity for `unused-class-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-class-member"
    )]
    pub unused_class_members: Option<Severity>,
    /// Override severity for `unused-namespace-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-namespace-member"
    )]
    pub unused_namespace_members: Option<Severity>,
    /// Override severity for `unused-protected-class-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-protected-class-member"
    )]
    pub unused_protected_class_members: Option<Severity>,
    /// Override severity for `unused-frozen-object-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-frozen-object-member"
    )]
    pub unused_frozen_object_members: Option<Severity>,
    /// Override severity for `namespace-escape` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "namespace-escape"
    )]
    pub namespace_escapes: Option<Severity>,
    /// Override severity for `test-only-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "test-only-export"
    )]
    pub test_only_exports: Option<Severity>,
    /// Override severity for `test-only-file` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "test-only-file"
    )]
    pub test_only_files: Option<Severity>,
    /// Override severity for `unconsumed-workspace-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unconsumed-workspace-export"
    )]
    pub unconsumed_workspace_exports: Option<Severity>,
    /// Override severity for `unused-package-import` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-package-import"
    )]
    pub unused_package_imports: Option<Severity>,
    /// Override severity for `missing-package-target` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "missing-package-target"
    )]
    pub missing_package_targets: Option<Severity>,
    /// Override severity for `low-signal-test` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "low-signal-test"
    )]
    pub low_signal_tests: Option<Severity>,
    /// Override severity for `missing-unique-constraint` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "missing-unique-constraint"
    )]
    pub missing_unique_constraints: Option<Severity>,
    /// Override severity for `unused-store-member` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-store-member"
    )]
    pub unused_store_members: Option<Severity>,
    /// Override severity for `unprovided-inject` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unprovided-inject"
    )]
    pub unprovided_injects: Option<Severity>,
    /// Override severity for `write-outside-transaction` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "write-outside-transaction"
    )]
    pub writes_outside_transaction: Option<Severity>,
    /// Override severity for `unrendered-component` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unrendered-component"
    )]
    pub unrendered_components: Option<Severity>,
    /// Override severity for `unused-component-prop` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-component-prop"
    )]
    pub unused_component_props: Option<Severity>,
    /// Override severity for `absent-component-prop` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "absent-component-prop"
    )]
    pub absent_component_props: Option<Severity>,
    /// Override severity for `constant-parameter` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "constant-parameter"
    )]
    pub constant_parameters: Option<Severity>,
    /// Override severity for `unused-return-key` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-return-key"
    )]
    pub unused_return_keys: Option<Severity>,
    /// Override severity for `unused-argument-key` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-argument-key"
    )]
    pub unused_argument_keys: Option<Severity>,
    /// Override severity for `absent-component-slot` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "absent-component-slot"
    )]
    pub absent_component_slots: Option<Severity>,
    /// Override severity for `absent-component-listener` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "absent-component-listener"
    )]
    pub absent_component_listeners: Option<Severity>,
    /// Override severity for `unused-component-emit` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-component-emit"
    )]
    pub unused_component_emits: Option<Severity>,
    /// Override severity for `unused-component-input` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-component-input"
    )]
    pub unused_component_inputs: Option<Severity>,
    /// Override severity for `unused-component-output` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-component-output"
    )]
    pub unused_component_outputs: Option<Severity>,
    /// Override severity for `unused-svelte-event` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-svelte-event"
    )]
    pub unused_svelte_events: Option<Severity>,
    /// Override severity for `unused-effect-layer` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-effect-layer"
    )]
    pub unused_effect_layers: Option<Severity>,
    /// Override severity for `unused-tagged-error` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-tagged-error"
    )]
    pub unused_tagged_errors: Option<Severity>,
    /// Override severity for `unproduced-catch-tag` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unproduced-catch-tag"
    )]
    pub unproduced_catch_tags: Option<Severity>,
    /// Override severity for `unused-server-action` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-server-action"
    )]
    pub unused_server_actions: Option<Severity>,
    /// Override severity for `unused-load-data-key` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-load-data-key"
    )]
    pub unused_load_data_keys: Option<Severity>,
    /// Override severity for `prop-drilling` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prop_drilling: Option<Severity>,
    /// Override severity for `thin-wrapper` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thin_wrapper: Option<Severity>,
    /// Override severity for `duplicate-prop-shape` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_prop_shape: Option<Severity>,
    /// Override severity for `css-token-drift` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_token_drift: Option<Severity>,
    /// Override severity for `css-duplicate-block` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_duplicate_block: Option<Severity>,
    /// Override severity for `css-selector-complexity` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_selector_complexity: Option<Severity>,
    /// Override severity for `css-dead-surface` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_dead_surface: Option<Severity>,
    /// Override severity for `css-broken-reference` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_broken_reference: Option<Severity>,
    /// Override severity for `high-cyclomatic-complexity` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "high-cyclomatic-complexity"
    )]
    pub complexity_cyclomatic: Option<Severity>,
    /// Override severity for `high-cognitive-complexity` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "high-cognitive-complexity"
    )]
    pub complexity_cognitive: Option<Severity>,
    /// Override severity for `high-crap-score` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "high-crap-score"
    )]
    pub complexity_crap: Option<Severity>,
    /// Override severity for `long-file` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "long-file")]
    pub complexity_file_lines: Option<Severity>,
    /// Override severity for `unresolved-import` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unresolved-import"
    )]
    pub unresolved_imports: Option<Severity>,
    /// Override severity for `unlisted-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unlisted-dependency"
    )]
    pub unlisted_dependencies: Option<Severity>,
    /// Override severity for `unlisted-binary` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unlisted-binary"
    )]
    pub unlisted_binaries: Option<Severity>,
    /// Override severity for `duplicate-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "duplicate-export"
    )]
    pub duplicate_exports: Option<Severity>,
    /// Override severity for `duplicate-export-alias` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "duplicate-export-alias"
    )]
    pub duplicate_export_aliases: Option<Severity>,
    /// Override severity for `type-only-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "type-only-dependency"
    )]
    pub type_only_dependencies: Option<Severity>,
    /// Override severity for `test-only-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "test-only-dependency"
    )]
    pub test_only_dependencies: Option<Severity>,
    /// Override severity for `dev-dependency-in-production` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "dev-dependency-in-production"
    )]
    pub dev_dependencies_in_production: Option<Severity>,
    /// Override severity for `circular-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "circular-dependency"
    )]
    pub circular_dependencies: Option<Severity>,
    /// Override severity for `re-export-cycle` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re_export_cycle: Option<Severity>,
    /// Override severity for `package-cycle` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_cycle: Option<Severity>,
    /// Override severity for `boundary-violation` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_violation: Option<Severity>,
    /// Override `boundary-coverage` for matching files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_coverage: Option<Severity>,
    /// Override `boundary-call-violation` for matching files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_call_violation: Option<Severity>,
    /// Override severity for `untested-file` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "untested-file"
    )]
    pub untested_file: Option<Severity>,
    /// Override severity for exports without test coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untested_export: Option<Severity>,
    /// Override severity for `feature-flag` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "feature-flag"
    )]
    pub feature_flags: Option<Severity>,
    /// Override severity for `stale-suppression` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "stale-suppression"
    )]
    pub stale_suppressions: Option<Severity>,
    /// Set the severity of repeated code in matching files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_duplication: Option<Severity>,
    /// Override the severity of invalid range markers in matching files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_suppression_marker: Option<Severity>,
    /// Set the severity of invalid inline threshold overrides in matching files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_threshold_override: Option<Severity>,
    /// Override severity for `missing-suppression-reason` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "missing-suppression-reason"
    )]
    pub require_suppression_reason: Option<Severity>,
    /// Override severity for `unused-catalog-entry` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-catalog-entry"
    )]
    pub unused_catalog_entries: Option<Severity>,
    /// Override severity for `empty-catalog-group` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "empty-catalog-group"
    )]
    pub empty_catalog_groups: Option<Severity>,
    /// Override severity for `unresolved-catalog-reference` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unresolved-catalog-reference"
    )]
    pub unresolved_catalog_references: Option<Severity>,
    /// Override severity for `unused-dependency-override` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "unused-dependency-override"
    )]
    pub unused_dependency_overrides: Option<Severity>,
    /// Override severity for `misconfigured-dependency-override` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "misconfigured-dependency-override"
    )]
    pub misconfigured_dependency_overrides: Option<Severity>,
    /// Security levels set explicitly by code or group.
    #[serde(flatten)]
    pub security: super::SecurityLevels,
    /// Override severity for `policy-violation` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_violation: Option<Severity>,
    /// Override severity for `invalid-client-export` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid_client_export: Option<Severity>,
    /// Override severity for `mixed-client-server-barrel` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixed_client_server_barrel: Option<Severity>,
    /// Override severity for `misplaced-directive` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub misplaced_directive: Option<Severity>,
    /// Override severity for `route-collision` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_collision: Option<Severity>,
    /// Override severity for `dynamic-segment-name-conflict` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_segment_name_conflict: Option<Severity>,
    /// Override severity for `weakened-test` on matching files. Omit to inherit from top-level `rules`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "weakened-test"
    )]
    pub weakened_tests: Option<Severity>,
    /// Override severity for `added-suppression` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_suppression: Option<Severity>,
    /// Override severity for `test-only-branch` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_only_branch: Option<Severity>,
    /// Override severity for `diverged-clone-sibling` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diverged_clone_sibling: Option<Severity>,
    /// Override severity for `added-dependency` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_dependency: Option<Severity>,
    /// Override severity for `dropped-mapped-column` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_mapped_column: Option<Severity>,
    /// Override severity for `introduced-clone-group` on matching files. Omit to inherit from top-level `rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_clone_group: Option<Severity>,
}

#[path = "known_rules.rs"]
mod known_rules;
#[cfg(test)]
use known_rules::RETIRED_RULE_KEYS;
pub use known_rules::{
    KNOWN_RULE_NAMES, UnknownRuleKey, closest_known_rule_name, find_unknown_rule_keys,
    group_rule_codes, replacement_rule_code,
};

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
