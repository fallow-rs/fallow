mod approved_dependencies;
mod audit_weakening;
mod banned_dependencies;
mod baselines_config;
mod boundaries;
mod code_config;
mod config_globs;
mod config_regex;
mod contract_consumers;
mod dependency_ignore;
mod duplication_config;
mod entry_effect;
mod entry_span;
mod finding_ignore;
mod flags;
mod format;
pub mod glob_validation;
mod health;
mod ignore_list_effect;
mod ignore_patterns;
mod ignore_workspaces;
mod keep_export_tags;
mod markup_extensions;
mod merge;
mod mutation;
mod outside_root;
mod outside_values;
#[cfg(all(test, unix))]
pub use outside_root::test_tracked_link_probe;
pub use outside_root::{OutsideKeys, TrackedLinkProbe, set_tracked_link_probe};
pub use outside_values::{outside_value_error, outside_value_files};
mod override_effect;
mod parsing;
mod path_base;
pub use path_base::{ConfigPaths, config_path_base};
mod plugin_entry_filter;
mod production_excluded_zones;
mod resolution;
mod resolve;
mod rule_groups;
mod rules;
mod run_plan;
mod similar_code;
mod tracked_deserializer;
mod type_aware;
mod used_class_members;
mod workspace_settings;
mod zone_matcher;

pub use approved_dependencies::ApprovedDependencyRule;
pub use audit_weakening::{FailOnWeakening, WeakeningKind};
pub use banned_dependencies::{
    BannedDependenciesConfig, BannedDependencyEntry, BannedDependencyPattern, BannedDependencyRule,
    BannedDependencySection, BannedDependencyWorkspaceIndex, BannedPatternSpecificity,
    CompiledBannedDependencies, CompiledBannedDependencyRule,
    canonicalize_banned_dependencies_value, validate_banned_dependency_zones,
};
pub use baselines_config::BaselinesConfig;
pub use boundaries::{
    AuthoredRule, BoundaryCallsConfig, BoundaryConfig, BoundaryCoverageConfig, BoundaryPreset,
    BoundaryRule, BoundaryZone, DEEP_MODULES_ROOT_CANDIDATES, ForbiddenCallRule, ForbiddenCallee,
    InvalidForbiddenCallee, LogicalGroup, LogicalGroupStatus, PresetLayout, RedundantRootPrefix,
    ResolvedBoundaryConfig, ResolvedBoundaryCoverageConfig, ResolvedBoundaryRule, ResolvedZone,
    UnknownZoneRef, ZoneReferenceKind, ZoneValidationError,
};
#[expect(
    clippy::redundant_pub_crate,
    reason = "this module is glob re-exported from lib.rs, so `pub` would leak the helper into the public API; pub(crate) keeps it internal to the crate"
)]
pub(crate) use boundaries::{expand_boundary_preset, wildcard_placement_error};
pub use code_config::{
    CODE_CONFIG_ENV, CodeConfigAccess, CodeConfigError, CodeConfigErrorKind,
    CodeConfigErrorLocation, CodeConfigEvaluation, CodeConfigEvaluator, CodeConfigRequest,
    CodeConfigState, CodeConfigTrust, CodeEnvInput, CodeExtendsSnapshot, CodeFileInput,
    CodeGlobInput, CodeInputs, CodeManifest, CodeRuleMeta, CodeRuntimeInfo, CodeWorkspaceInput,
    code_error_from_report, parse_code_config_trust_value, validate_code_custom_rules,
};
pub use config_globs::{ConfigGlobs, path_below};
pub use config_regex::{compile_config_regex, config_regex_error_reason};
pub use contract_consumers::{ContractConsumerConfig, ResolvedContractConsumer};
pub use dependency_ignore::{IgnoreDependencyMatcher, is_dependency_glob};
pub use duplication_config::{
    DetectionMode, DuplicationConfig, DuplicationTestsConfig, NormalizationConfig,
    ResolvedNormalization, TestDuplicationProfile, is_valid_ignored_clone_key,
    reject_legacy_clone_handle, removed_v3_mode_replacement, validate_min_tokens,
};
pub use entry_effect::EntryEffectRecord;
pub use entry_span::ConfigEntrySpan;
pub use finding_ignore::FindingIgnoreMatcher;
pub use flags::{FlagsConfig, SdkPattern};
pub use format::OutputFormat;
pub use glob_validation::{
    PathMatcher, always_compiles, compile_path_glob, normalize_match_path, try_compile_matcher,
    validate_ignore_workspace_pattern,
};
pub use health::{
    ChangeCouplingConfig, CrapCoverage, CyclomaticPolicy, EmailMode, FailOnStaleThresholdOverride,
    HealthConfig, HealthThresholdOverride, OwnershipConfig, ShallowDirectoriesConfig,
    StaleThresholdOverrideLevel,
};
pub use ignore_list_effect::{IgnoreExportName, IgnoreListEffect, OverrideGlob};
pub use ignore_patterns::{IgnorePatternSet, UNLIFTABLE_IGNORE_SEGMENTS};
#[expect(
    clippy::redundant_pub_crate,
    reason = "this module is glob re-exported from lib.rs, so `pub` would leak the helper into the public API; pub(crate) keeps it internal to the crate"
)]
pub(crate) use ignore_workspaces::collect_relative_strings;
pub use ignore_workspaces::{BoundIgnoreWorkspacesSnapshot, IgnoreWorkspacesMatcher};
pub use keep_export_tags::{KeepExportTag, KeepExportTags};
pub use markup_extensions::{
    DEFAULT_MARKUP_EXTENSIONS, resolve_markup_extensions, template_markup_extension,
};
pub use merge::{ConfigOrigin, ProductionSource, ProductionSources};
pub use mutation::{
    MutationCacheKey, MutationConfig, MutationOperatorName, MutationReachSelection,
    MutationRetryScope, MutationRunner,
};
pub use override_effect::{
    IneffectiveOverrideRule, project_level_override_rules, rules_that_an_override_starts,
};
pub use parsing::{
    CODE_CONFIG_FILE_NAMES, CONFIG_FILE_NAMES, ConfigLoadOptions, RemoteExtendsFetcher,
    STATIC_CONFIG_FILE_NAMES, UNRECOGNIZED_CONFIG_FILE_NAMES, config_file_name,
    extends_timeout_from_env_value, is_code_config_file_name, is_code_config_path,
    remote_config_display,
};
pub use plugin_entry_filter::{PluginEntryFilter, PluginEntryScope};
pub use production_excluded_zones::{ProductionExcludedFiles, ProductionExcludedZones};
pub use resolution::{
    AnalysisSnapshot, CACHE_DIR_ENV, CACHE_MAX_SIZE_ENV, CompiledIgnoreCatalogReferenceRule,
    CompiledIgnoreDependencyOverrideRule, CompiledIgnoreExportRule, ConfigOverride,
    DEFAULT_IGNORE_PATTERNS, DEFAULT_MAX_FILE_SIZE_BYTES, DEFAULT_MAX_FILE_SIZE_MB,
    IgnoreCatalogReferenceRule, IgnoreDependencyOverrideRule, IgnoreExportRule,
    PACKAGE_BASELINES_ENV, ResolvedConfig, ResolvedConfigFlags, ResolvedOverride,
    cache_config_hash, cache_dir_from_env_value, cache_max_size_env_override,
    cache_max_size_from_env_value, config_cache_dir, package_baselines_disabled_by_env_value,
    resolve_max_file_size_bytes,
};
pub use resolve::ResolveConfig;
mod security_levels;
pub use rules::{
    KNOWN_RULE_NAMES, PartialRulesConfig, RulesConfig, SEMANTIC_REFINABLE_KINDS,
    SYMBOL_USE_REFINABLE_KINDS, Severity, any_symbol_use_rule_active, closest_known_rule_name,
    default_severity_for_kind, is_opt_in_kind, replacement_rule_code,
};
pub use run_plan::{
    AnalysisRequest, AnalysisSelection, ConfigKey, PlanSections, PlannedAnalysis, RunCommand,
    RunPlan, RunRequest, SkipReason, plan_run,
};
pub use security_levels::SecurityLevels;
pub use similar_code::SimilarCodeConfig;
pub use type_aware::{TypeAwareConfig, TypeAwareRequire, TypeAwareUnresolvedTypes};
pub use used_class_members::{ScopedUsedClassMemberRule, UsedClassMemberRule};
pub use workspace_settings::ResolvedWorkspaceSettings;

use serde::{Deserialize, Deserializer, Serialize};
use std::ops::Not;
use std::path::PathBuf;

use crate::external_plugin::ExternalPluginDef;
use crate::workspace::WorkspaceConfig;

/// Controls which rules ignore exports used in the declaring file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged, rename_all = "camelCase")]
pub enum IgnoreExportsUsedInFileConfig {
    /// Blanket toggle: `true` ignores any export referenced in its own file, regardless of kind (default: `false`).
    Bool(bool),
    /// Select rules and export kinds independently.
    ByKind(IgnoreExportsUsedInFileByKind),
}

/// A derived untagged deserializer gives only "did not match any variant", so an unknown key in the object form would not be named.
impl<'de> Deserialize<'de> for IgnoreExportsUsedInFileConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct IgnoreExportsVisitor;

        impl<'de> serde::de::Visitor<'de> for IgnoreExportsVisitor {
            type Value = IgnoreExportsUsedInFileConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a boolean or an object with `unusedExports`, `testOnlyExports`, `type` or `interface`")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(IgnoreExportsUsedInFileConfig::Bool(value))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                IgnoreExportsUsedInFileByKind::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )
                .map(IgnoreExportsUsedInFileConfig::ByKind)
            }
        }

        deserializer.deserialize_any(IgnoreExportsVisitor)
    }
}

impl Default for IgnoreExportsUsedInFileConfig {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl From<bool> for IgnoreExportsUsedInFileConfig {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<IgnoreExportsUsedInFileByKind> for IgnoreExportsUsedInFileConfig {
    fn from(value: IgnoreExportsUsedInFileByKind) -> Self {
        Self::ByKind(value)
    }
}

impl IgnoreExportsUsedInFileConfig {
    /// Select the policy for the pass that excludes test imports.
    #[must_use]
    pub const fn for_test_only_exports(self) -> Self {
        match self {
            Self::Bool(_) => self,
            Self::ByKind(kind) => match kind.test_only_exports {
                Some(enabled) => Self::Bool(enabled),
                None => Self::ByKind(IgnoreExportsUsedInFileByKind {
                    unused_exports: false,
                    ..kind
                }),
            },
        }
    }

    /// Whether the current pass needs to look for same-file references.
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        self.suppresses(false) || self.suppresses(true)
    }

    /// Whether the current pass ignores a locally used export of this kind.
    #[must_use]
    pub const fn suppresses(self, is_type_only: bool) -> bool {
        match self {
            Self::Bool(value) => value,
            Self::ByKind(kind) if is_type_only => kind.type_ || kind.interface,
            Self::ByKind(kind) => kind.unused_exports,
        }
    }
}

/// Same-file uses to ignore by rule and export kind.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IgnoreExportsUsedInFileByKind {
    /// Ignore locally used value exports for `unused-export`. This leaves `test-only-export` and `unused-type` unchanged.
    #[serde(default)]
    pub unused_exports: bool,
    /// Ignore locally used exports for `test-only-export`. If omitted, only the `type` and `interface` settings apply to this rule. Set `rules.test-only-export` to `warn` or `error` to enable the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_only_exports: Option<bool>,
    /// If `true`, ignore type-only exports that are referenced in their own file (default: `false`). Because fallow groups type aliases and interfaces under one rule, setting either `type` or `interface` enables the same type-only suppression.
    #[serde(default, rename = "type")]
    pub type_: bool,
    /// If `true`, ignore type-only exports that are referenced in their own file (default: `false`). Fallow groups interfaces and type aliases under one rule, so `interface` behaves identically to `type`: setting either key enables type-only same-file suppression.
    #[serde(default)]
    pub interface: bool,
}

/// Options for the `unused-component-prop` rule.
///
/// Exempts component props whose local destructured binding name matches a regex, following the leading-underscore convention for intentionally unused props (for example in Svelte 5 `$props()` or React destructuring, matching TypeScript `noUnusedParameters` and ESLint `varsIgnorePattern` or `argsIgnorePattern`). Leave `ignorePattern` unset to keep default behavior.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct UnusedComponentPropsConfig {
    /// Regex matched against each declared prop's local destructured binding name (such as `_stage` in `let { stage: _stage } = $props()`), falling back to the public prop name if there is no alias. Matching props are treated as intentionally unused and are not reported by `unused-component-prop`.
    ///
    /// Matching is unanchored (substring, like JavaScript `RegExp.test`), so anchor with `^_` to match a leading underscore. Invalid regexes fail config load. Applies to Vue, Svelte, Astro, React, and Preact props.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_pattern: Option<String>,
}

impl UnusedComponentPropsConfig {
    /// True when no option is set, so serialization can omit the section.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.ignore_pattern.is_none()
    }
}

/// Options for the `circular-dependency` rule.
///
/// By default, every runtime import edge participates in cycle detection and only type-only edges are skipped.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CircularDependenciesConfig {
    /// Skip import edges that load on demand or on another thread during cycle detection (default: `false`).
    ///
    /// Lazy edges include literal `import()` inside a function, template `import()`, lazy `import.meta.glob`, worker URLs, and webpack worker loader requests (`worker-loader!./work.js`). Top-level `await import()`, `require()`, eager `import.meta.glob`, and any edge that also has a static import remain in the cycle graph.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_lazy_imports: bool,
    /// Accepted circular dependencies (default: `[]`). Each entry lists the files of one cycle in import order, without repeating the first file at the end. An entry matches any rotation of those exact files in that order: `["src/a.ts", "src/b.ts", "src/c.ts"]` also accepts `src/b.ts -> src/c.ts -> src/a.ts`. Any cycle with a different set of files is still reported, even if it shares an import with an accepted cycle.
    ///
    /// Paths must be relative to the project root, including in monorepos (write `packages/app/src/a.ts`, not a workspace-relative path). Matching is case-sensitive on all platforms and does not support globs. Each entry must list at least 2 distinct files.
    ///
    /// An entry that matches no cycle emits a `circular-dependencies-allow-unmatched` diagnostic. Fallow reports at most 20 cycles per group of mutually importing files and ignores cycles longer than 12 files; accepted cycles do not count toward the 20-cycle cap. Entries longer than 12 files, or whose files all belong to a group that hit the cap, skip the unmatched diagnostic because fallow cannot prove they match nothing.
    ///
    /// If a `fallow-ignore-next-line circular-dependency` comment sits on an accepted cycle, it becomes a stale suppression; remove the comment when adding the entry here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(inner(length(min = 2))))]
    pub allow: Vec<Vec<String>>,
}

impl CircularDependenciesConfig {
    /// True when no option is set, so serialization can omit the section.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        !self.ignore_lazy_imports && self.allow.is_empty()
    }

    /// The `allow` entries that can never match a cycle: an entry with fewer than 2 files, and an entry that lists one file more than once. A leading `./` does not make two paths different.
    #[must_use]
    pub fn allow_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (index, entry) in self.allow.iter().enumerate() {
            if entry.len() < 2 {
                let noun = if entry.len() == 1 { "file" } else { "files" };
                errors.push(format!(
                    "circularDependencies.allow[{index}] lists {} {noun}; an entry lists the 2 or \
                     more files of one cycle",
                    entry.len()
                ));
                continue;
            }
            let mut seen = rustc_hash::FxHashSet::default();
            if let Some(repeated) = entry
                .iter()
                .map(|file| file.trim_start_matches("./"))
                .find(|file| !seen.insert(*file))
            {
                errors.push(format!(
                    "circularDependencies.allow[{index}] lists '{repeated}' more than once; a \
                     cycle has each file once"
                ));
            }
        }
        errors
    }
}

/// Options for the `low-signal-test` rule.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LowSignalTestsConfig {
    /// Categories to enable. When omitted, a project that sets or selects the
    /// `low-signal-test` rule runs every category except
    /// `unguarded-assertion-loop`. Any other project runs `empty-test-body`,
    /// `discarded-test-result` and `duplicate-table-case`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<Vec<fallow_types::results::LowSignalTestCategory>>")
    )]
    pub categories: Option<Vec<String>>,
    /// Root-relative source globs. A test file whose static import reach
    /// includes a matching file produces no findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
}

impl LowSignalTestsConfig {
    /// True when no option is set, so serialization can omit the section.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.categories.is_none() && self.keep.is_empty()
    }

    /// Return config errors for any unknown category names, with suggestions.
    #[must_use]
    pub fn category_errors(&self) -> Vec<String> {
        let Some(categories) = &self.categories else {
            return Vec::new();
        };
        let mut errors = Vec::new();
        for (index, raw) in categories.iter().enumerate() {
            if fallow_types::results::LowSignalTestCategory::parse(raw).is_none() {
                let suggestion = crate::levenshtein::closest_match(
                    raw,
                    fallow_types::results::LowSignalTestCategory::ALL_NAMES
                        .iter()
                        .copied(),
                );
                let hint = suggestion.map_or_else(
                    || {
                        format!(
                            "valid categories: {}",
                            fallow_types::results::LowSignalTestCategory::ALL_NAMES.join(", ")
                        )
                    },
                    |match_name| format!("did you mean '{match_name}'?"),
                );
                errors.push(format!(
                    "lowSignalTests.categories[{index}] has unknown category '{raw}' ({hint})"
                ));
            }
        }
        errors
    }
}

impl FallowConfig {
    fn validate_ignore_and_test_globs(
        &self,
        errors: &mut Vec<glob_validation::GlobValidationError>,
    ) {
        use glob_validation::compile_user_glob;

        for rule in &self.ignore_exports {
            if let Err(e) = compile_user_glob(&rule.file, "ignoreExports[].file") {
                errors.push(e);
            }
        }

        for rule in &self.ignore_catalog_references {
            if let Some(consumer) = &rule.consumer
                && let Err(e) = compile_user_glob(consumer, "ignoreCatalogReferences[].consumer")
            {
                errors.push(e);
            }
        }

        glob_validation::validate_user_globs(
            &self.low_signal_tests.keep,
            "lowSignalTests.keep",
            errors,
        );
    }
}

/// Options for the `test-only-export` rule.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct TestOnlyExportsConfig {
    /// Include type-only exports such as type aliases and interfaces. Defaults to `false`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = false)))]
    pub include_types: bool,
}

impl TestOnlyExportsConfig {
    /// Omit the section when only value exports are checked.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        !self.include_types
    }
}

/// Options for projects that use the Effect library.
///
/// By default, Effect exports are reported like any other export.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct EffectConfig {
    /// Report unused exported Effect schemas under `unused-type` instead of `unused-export` (default: `false`). Because an Effect schema defines both a runtime value and a type (`typeof User.Type`), teams that keep exported types as contracts can hide unused schemas with `"unused-type": "off"`.
    ///
    /// Recognized schemas include classes extending a `Schema` class factory (`Schema.Class`, `Schema.TaggedClass`, `Schema.TaggedError`, `Schema.TaggedRequest`, `Schema.Error`, `Schema.Opaque`) and `const` bindings built from `Schema` constructors, members, or `pipe` chains (`Schema.Struct({...})`, `Schema.String.pipe(Schema.brand("Id"))`). Each `pipe` argument must be a `Schema` transform or an `HttpApiSchema` transform call such as `HttpApiSchema.status(201)`.
    ///
    /// Fallow also recognizes `const` calls to local or imported functions whose every `return` statement produces a schema (`const makeUser = () => Schema.Struct({...}); export const User = makeUser()`, while the exported function itself remains an unused export), conditional expressions where both branches are schemas, namespace-import members, calls to functions that return a schema argument, members of local `const` object or array literals and destructured exports of them, and calls to lowercase `Schema` members whose declared return type in Effect 3 or Effect 4 is a schema (`Schema.optional(...)`, `Schema.mutable(...)`). Decoders, encoders, guards, filters, and annotation IDs do not count. `Schema` must be imported from `effect`, `effect/Schema`, or `@effect/schema`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = false)))]
    pub schema_exports_as_types: bool,
}

impl EffectConfig {
    /// True when no option is set, so serialization can omit the section.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        !self.schema_exports_as_types
    }
}

/// Settings for `fallow fix` behavior.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FixConfig {
    /// Settings for `fallow fix` cleanup of unused `pnpm-workspace.yaml` catalog entries. Contains `deletePrecedingComments` (`auto` default, `always`, or `never`).
    #[serde(default)]
    pub catalog: CatalogFixConfig,
}

/// Settings for how `fallow fix` removes unused `pnpm-workspace.yaml` catalog entries.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CatalogFixConfig {
    /// Controls whether `fallow fix` deletes comment lines immediately above a removed unused `pnpm-workspace.yaml` catalog entry (default: `auto`).
    ///
    /// `auto` deletes the adjacent comment block only if it is preceded by a blank line or sits directly under the parent catalog header, and never deletes section banners like `# ====`. `always` always removes the adjacent comment block. `never` keeps all preceding comments, which is useful if your team keeps manual notes above catalog pins. A `fallow-keep` marker anywhere in the block always preserves it.
    #[serde(default)]
    pub delete_preceding_comments: CatalogPrecedingCommentPolicy,
}

/// Policy for comment lines directly above a `pnpm-workspace.yaml` catalog entry that `fallow fix` removes. A `fallow-keep` marker in the comment block always preserves it regardless of this setting.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CatalogPrecedingCommentPolicy {
    /// Delete the adjacent comment block only if it is preceded by a blank line or sits directly under the catalog header, and is not a section banner (default).
    #[default]
    Auto,
    /// Always delete the adjacent comment block along with the entry.
    Always,
    /// Never delete preceding comments.
    Never,
}

/// Schema for `extends`. The loader accepts one string or an array of strings and normalizes both to a list before it deserializes the config (#3351).
#[cfg(feature = "schema")]
fn extends_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "anyOf": [
            { "type": "string" },
            { "type": "array", "items": { "type": "string" } }
        ]
    })
}

/// Configuration file schema for `.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, and `.fallow.toml`.
///
/// Each field documents its default and how it interacts with CLI flags and environment variables. Fallow validates globs, regexes, plugins, and rule packs at load and rejects unknown keys so typos fail immediately.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
// Both `.fallowrc.json` and `.fallowrc.jsonc` are read with the JSONC dialect
// from `crate::jsonc::parse_options`, so the schema declares the same dialect.
// JSON language service clients (VS Code, Zed) read these two keywords off the
// root object and otherwise flag syntax the loader accepts. They are
// annotations only: nothing in fallow reads them back.
#[cfg_attr(feature = "schema", schemars(extend("allowComments" = true, "allowTrailingCommas" = true)))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each field maps to a configuration key"
)]
pub struct FallowConfig {
    /// JSON Schema URL used by editors for autocomplete and validation in the config file. Has no effect on analysis, and fallow omits it when saving a config file.
    ///
    /// Use `./node_modules/fallow/schema.json` for npm installs (version-aligned, offline, and avoids VS Code's untrusted-remote-schema prompt) or `https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json` for non-npm installs. Fallow ignores any other value.
    #[serde(rename = "$schema", default, skip_serializing)]
    pub schema: Option<String>,

    /// Lowest fallow version this config file requires, formatted as `MAJOR.MINOR.PATCH` (optional, unset by default). An older fallow binary stops with a message naming both versions instead of failing on the first unrecognized key.
    ///
    /// Only numeric versions are accepted; pre-release suffixes like `-beta.1` fail config load. Parent config files referenced via `extends` can set this too. Unknown keys still fail on binaries at or above this version.
    ///
    /// Setting `3.34.0` or higher also tells fallow that globs in this config file follow single-segment `*` and `?` matching, suppressing single-segment glob warnings for this file (plugin and rule-pack globs still warn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_version: Option<String>,

    /// Parent config source (or ordered array of sources) inherited before this config file's keys apply. Each source can be a path relative to this config file, an `npm:<package>` specifier, or an `https://` URL (`http://` is rejected).
    ///
    /// Sources merge in order: objects merge field by field, while arrays and scalars in this file replace the parent's values. Resolution enforces a cycle guard and a maximum depth of 10 levels. Fallow reads `extends` at load and omits it when saving a config file.
    ///
    /// Remote `https://` sources require `--allow-remote-extends`. Fallow times out after 5 seconds (override with `FALLOW_EXTENDS_TIMEOUT_SECS`) and rejects responses larger than 1 MB.
    #[serde(default, skip_serializing)]
    #[cfg_attr(feature = "schema", schemars(schema_with = "extends_schema"))]
    pub extends: Vec<String>,

    /// Project-root-relative glob patterns for manual entry points, added on top of the framework and `package.json` entry points fallow discovers automatically. Matching files and their transitive imports stay reachable.
    ///
    /// Use this (for example, `["src/main.ts"]`) for runtime roots that no plugin or manifest declares. For dev scripts that do not ship in production, use `supportEntry` and omit them from `entry`, since any file matching `entry` stays a runtime root. Patterns are validated at load. A single `*` matches within one path segment; use `**` to match across directories.
    #[serde(default)]
    pub entry: Vec<String>,

    /// Project-root-relative glob patterns for files to exclude from source analysis. Plugins can still read matching config files to count the packages they name as used. Entries are added to fallow's built-in defaults (`**/node_modules/**`, `**/dist/**`, `**/build/**`, `**/.git/**`, `**/coverage/**`, `**/*.min.js`, `**/*.min.mjs`, `**/*.min.cjs`, `**/*.bundle.js`, and the root `fallow-viz.html` written by `fallow viz`).
    ///
    /// Use this (for example, `["generated/**"]`) to exclude generated or vendored source files. A `!`-prefixed pattern creates an exception applied after the defaults and positive patterns: `"!src/policy/coverage/**"` restores source under `**/coverage/**`, and `"!.config/**"` includes a hidden directory. Paths under `node_modules` or `.git` cannot be re-included, and a `!` pattern naming either segment fails config load. Patterns are validated at load. A single `*` matches within one path segment; use `**` to match across directories.
    #[serde(default)]
    pub ignore_patterns: Vec<String>,

    /// Workspace package names, project-root-relative directory paths, or globs to exclude from workspace discovery, file discovery, and the module graph (default: `[]`).
    ///
    /// Matching workspaces are omitted before fallow walks or parses their files, saving time and memory in large monorepos. Unlike `--workspace`, which builds the full graph and filters only the report, `ignoreWorkspaces` leaves matching workspaces out of analysis completely.
    ///
    /// Entries match either the workspace package name (such as `@acme/api`) or its project-root-relative directory path (such as `services/api` or `services/*`). A single `*` matches within one path segment; use `**` to match across directories. Prefix an entry with `!` to re-include a workspace matched by an earlier wildcard (for example `["services/*", "!services/gateway"]`). Patterns are validated at load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_workspaces: Vec<String>,

    /// Project-root-relative glob patterns for support entry points: dev scripts, tooling, and setup files that do not run in production (default: `[]`).
    ///
    /// In normal runs, a support entry point keeps its file and imports reachable, just like `entry`. In production mode (`--production` or `production` for dead-code analysis), files matched only by `supportEntry` are excluded so their imports do not mark exports, files, or dependencies as used. Files that also match `entry`, a plugin, or `package.json` stay entry points, and any support file imported by production code remains a normal module. A single `*` matches within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub support_entry: Vec<String>,

    /// Project-root-relative glob patterns for hiding source-owned dead-code findings after analysis without excluding matching files from discovery, parsing, resolution, or the module graph (default: `[]`). Use `/` as the path separator on all platforms. A single `*` matches within one path segment; use `**` to match across directories.
    ///
    /// Positive patterns hide matching paths, `!`-prefixed patterns keep matching paths reportable, and a list with only `!` patterns reports only those paths. Human output warns about any pattern that matches no finding. A finding with multiple source locations (such as a cycle, duplicate-export group, or unlisted dependency) is hidden only if every location matches.
    ///
    /// Architecture, policy, suppression-hygiene, framework-correctness, and manifest-owned findings (unused, dev, and optional dependencies, catalog entries, and dependency overrides) always stay visible. Matching files with syntax errors suppress `source-parse-degraded` diagnostics and do not mark other findings incomplete, so reserve this for intentionally broken files like syntax-error test fixtures. Use `ignorePatterns` instead to skip analyzing generated or vendored files altogether.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_findings: Vec<String>,

    /// Inline external framework plugins defined as JSON or TOML data. Each entry has a `name` and either `enablers` (package names that activate it) or `detection` (dependency, file-existence, `all`, or `any` checks, which take precedence over `enablers`). An entry with neither never activates and triggers a config-load warning.
    ///
    /// Each entry can also declare `entryPoints` (with `entryPointRole`: `runtime`, `support`, or `test`), `configPatterns`, `alwaysUsed`, `toolingDependencies`, `usedExports` (`{ pattern, exports }`), and `usedClassMembers`. Use this to keep an in-house framework's entry points and conventions reachable without writing a Rust plugin. Entries are appended after plugins loaded from `plugins`, `.fallow/plugins/`, and root `fallow-plugin-*` files (first plugin with a given name wins), and they cannot perform AST-based config parsing.
    #[serde(default)]
    pub framework: Vec<ExternalPluginDef>,

    /// Monorepo workspace settings. `patterns` adds workspace package roots beyond package-manager manifest discovery. `changedSince` maps exact project-root-relative workspace roots to Git baseline refs; a global `--changed-since` flag overrides those per-workspace baselines.
    #[serde(default)]
    pub workspaces: Option<WorkspaceConfig>,

    /// Package names or package-name globs excluded from both unused-dependency and unlisted-dependency detection. Use this for runtime-provided or deploy-time packages (such as `bun:sqlite` or external peer dependencies) that fallow cannot observe as declared or imported.
    ///
    /// Entries without glob characters match exact package names. Entries with `*`, `?`, `[`, or `{` match as globs where `*` also matches `/`, so `@acme/*` and `@acme*` both match every package in the `@acme` scope. Human output warns about any entry that hid no dependency finding and any glob that matched no declared dependency.
    #[serde(default)]
    pub ignore_dependencies: Vec<String>,

    /// Binary names or globs excluded from `unlisted-binary` findings (default: `[]`). Use this for binaries provided by the operating system, CI image, or tools outside `node_modules` (for example, `["gnome-extensions", "tailscale"]`).
    ///
    /// Entries without glob characters match exact binary names; entries with `*`, `?`, `[`, or `{` match as globs, so `xcrun*` matches every binary starting with `xcrun`. Fallow already skips shell builtins and common OS tools such as `git`, `ssh-keygen`, `curl`, and `ffmpeg`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_binaries: Vec<String>,

    /// Command names whose file arguments fallow should not treat as entry points (default: `[]`). Fallow inspects commands in `package.json` scripts (root and workspaces), CI files, task files such as a `Makefile`, Git hooks, Dockerfiles, Procfiles, and `fly.toml` files, normally treating referenced files (like `node scripts/seed.ts`) as entry points.
    ///
    /// Listed commands still count as used dependencies and still track their `--config` files. Linters and formatters (ESLint, Prettier, Oxlint, Oxfmt, Biome, Stylelint, and similar tools) never turn their target files into entry points and do not need to be listed.
    ///
    /// Use this for commands whose file arguments are data rather than executable code (for example, `["my-codegen"]`), or set `["*"]` to disable command entry-point discovery entirely and declare entries in `entry`. Names match the exact command filename after stripping environment variables and wrapper prefixes (`npx`, `pnpm exec`, `yarn run`, `varlock run --`); `*` is the only wildcard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_command_entries: Vec<String>,

    /// Glob patterns that suppress `unresolved-import` findings for matching raw import specifiers without affecting dependency usage tracking or module resolution.
    ///
    /// Patterns match the import specifier as written in source code, not a filesystem path. List both `@example/icons` and `@example/icons/**` to cover a bare package and its subpaths. Parent-relative specifiers like `../generated/**` are valid; broad patterns like `**` can hide real missing modules. Invalid globs fail config load.
    #[serde(default)]
    pub ignore_unresolved_imports: Vec<String>,

    /// Per-file rules that exempt named exports from `unused-export` and `duplicate-export` findings for files matching a glob.
    ///
    /// Each entry has the form `{ file: <glob>, exports: [<name>, ...] }`, where `exports: ["*"]` exempts every export in matching files. Designed for component-library barrel files (such as shadcn, Radix, or bits-ui `index.ts`) that intentionally re-export the same short names across many files. `fallow fix` can add entries for duplicate exports. A single `*` matches within one path segment; use `**` to match across directories. An invalid `file` glob fails config load.
    #[serde(default)]
    pub ignore_exports: Vec<IgnoreExportRule>,

    /// Rules that suppress `unresolved-catalog-reference` findings when a workspace `package.json` references a `catalog:` or `catalog:<name>` entry not yet declared in the catalog (default: `[]`). Configured here because `package.json` does not support inline ignore comments.
    ///
    /// Each entry requires an exact `package` name and accepts optional `catalog` (exact catalog name) and `consumer` (glob on the consuming `package.json` path). Useful during staged catalog migrations where the catalog update happens separately. An invalid `consumer` glob fails config load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_catalog_references: Vec<IgnoreCatalogReferenceRule>,

    /// Rules that suppress `unused-dependency-override` and `misconfigured-dependency-override` findings for pnpm `overrides` in `pnpm-workspace.yaml` or `package.json`, npm and bun `overrides`, and bun `resolutions` (default: `[]`).
    ///
    /// Each entry matches the override's target `package` exactly and accepts an optional `source` (`"pnpm-workspace.yaml"` or `"package.json"`) to limit the suppression to one file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_dependency_overrides: Vec<IgnoreDependencyOverrideRule>,

    /// Ignore exports used in their declaring file. The default is `false`. Set `true` for all export rules or choose individual rules and kinds. Export specifiers such as `export { foo }` and `export default foo` do not count as uses.
    ///
    /// With `test-only-export` enabled, `{ "testOnlyExports": true }` allows a locally used helper that tests import while `unused-export` still reports a locally used helper that no other file imports. Set `type` or `interface` to ignore locally used types.
    #[serde(default)]
    pub ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig,

    /// JSDoc visibility tags that exempt an export from `unused-export`: `public` (also `@api public`), `internal`, `alpha`, and `beta`, with or without a leading `@`.
    ///
    /// All four tags are enabled by default, so tagged exports are not reported as unused and count as public API for re-exports that forward them. Tags omitted from this list are checked like untagged exports: set `["public"]` if `@internal`, `@alpha`, and `@beta` mark internal code (such as `/** @internal Exported for tests. */`), or `[]` to check `@public` exports too. `@expected-unused` is always active and cannot be configured.
    #[serde(default)]
    pub keep_export_tags: KeepExportTags,

    /// Decorator names that do not automatically exempt a class member from `unused-class-member` findings (default: `[]`). By default, decorated members are skipped because frameworks often invoke them reflectively.
    ///
    /// A member is checked normally if every decorator on it appears in this list; a member with any unlisted decorator stays skipped. Dotted entries match the full decorator path (`ns.foo`), and bare entries match the leftmost segment (`"decorators"` matches every `@decorators.*`). Leading `@` is optional (`"@step"` and `"step"` are equivalent). An unmatched entry emits a one-time warning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub ignore_decorators: Vec<String>,

    /// Class-member names or glob patterns treated as used by a framework, preventing `unused-class-member` findings on methods invoked reflectively (such as ag-Grid `agInit` and `refresh`, or Web Component `connectedCallback`). Applies to class members only, not enum members.
    ///
    /// Each entry is either a plain string or glob (`"agInit"`, `"enter*"`, `"*"`) applied to every class, or a scoped object `{ extends?, implements?, members: [...] }` that requires at least one of `extends` or `implements`. A rule with `"extends": "Base"` applies to subclasses of `Base`, not `Base` itself; to exempt a single class's members, add `// fallow-ignore-file unused-class-member` to its file. Patterns that match no members emit a one-time warning.
    #[serde(default)]
    pub used_class_members: Vec<UsedClassMemberRule>,

    /// Configuration for code duplication detection (`fallow duplication`, bare `fallow`, `fallow audit`, and the health score).
    ///
    /// The default mode matches exact AST tokens. Structural mode permits local
    /// renames. Loose mode also normalizes API names and literals. The minimum
    /// is 50 tokens, 5 lines and 2 instances. Near matches are opt-in and do
    /// not count toward the optional percentage threshold.
    /// Generated output, symlinked paths, imports and test files are excluded by default.
    /// Set duplication.tests.ignore to false to analyze test files.
    #[serde(default)]
    pub duplication: DuplicationConfig,

    /// Configuration for the opt-in local `similar-code` workflow: `threshold` (default `0.80`, model-specific cosine similarity floor), `minLines` (default `3`), and extra `ignore` globs. Provider identity, setup, executables, endpoints, credentials, and consent cannot be configured in a project config file.
    #[serde(default)]
    pub similar_code: SimilarCodeConfig,

    /// Configuration for the opt-in `fallow mutation` workflow: `runner` (`auto`, `vitest`, `node-test`, or `bun-test`), `include` and `ignore` (project-root-relative globs scoping mutation runs without affecting `dead-code`, `health`, or `duplication`), `operators` (kebab-case operator names, defaulting to the standard set), `minScore` (`0` to `100`; a lower score exits with code 1), `minCoverage` (`0` to `100`; lower mutant coverage exits with code 1), `ignoreStatic` (default `false`; skip covered module-load mutants without running tests), and `concurrency` (one worker per usable core up to 4, then half of remaining cores). Setting keys here never starts a mutation run, and the side-effect override is available only as a CLI flag.
    #[serde(default, skip_serializing_if = "MutationConfig::is_default")]
    pub mutation: MutationConfig,

    /// Complexity and health settings for `fallow health`, bare `fallow`, and `fallow audit`.
    ///
    /// Threshold keys include `maxCyclomatic` (`20`), `maxCognitive` (`15`), `maxCrap` (`30.0`, reports functions at or above this score), `crapRefactorBand` (`5`, cyclomatic margin below `maxCyclomatic` that adds a secondary refactor action), `maxUnitSize` (`60` lines before reporting a large function), and `maxFileLines` (physical line limit per file; `0` disables it). These `max*` thresholds control findings only and never change `health_score`, which uses fixed calibration so grades stay comparable across projects.
    ///
    /// Additional keys include `coverage` and `coverageRoot` (Istanbul or V8 coverage path and path-prefix strip for exact CRAP scores), `ignore` globs (exclude files from both findings and `health_score`), `tailwindIgnorePatterns` (regexes on normalized `prefix-[value]` Tailwind arbitrary-value tokens excluded from `--css` findings and analytics), `thresholdOverrides` (per-file or per-function ceilings with `files`, `functions`, `maxCyclomatic`, `maxCognitive`, `maxCrap`, `maxUnitSize`, `maxFileLines`, and `reason`), `ownership` (`botPatterns` and `emailMode` for `--ownership`), and `suggestInlineSuppression` (default `true`, include `suppress-line` action hints in JSON output).
    #[serde(default)]
    pub health: HealthConfig,

    /// Opt-in type-aware analysis for project-wide symbol usage, provenance, public API boundaries, symbol impact, and public-signature coupling. Does not report TypeScript compiler diagnostics or typed lint rules.
    #[serde(default, skip_serializing_if = "TypeAwareConfig::is_default")]
    pub type_aware: TypeAwareConfig,

    /// Use the report code for each severity setting: `error` reports findings and fails CI (exit code 1), `warn` reports without failing, and `off` disables detection and reporting (for example, `{ "unused-file": "error", "unused-export": "warn", "private-type-leak": "off" }`).
    ///
    /// Most rules default to `warn`. The rule descriptions give the defaults. Use only report codes such as `unused-file`. Set each member of a selection group separately.
    #[serde(default, deserialize_with = "rules::deserialize_project_rules")]
    pub rules: RulesConfig,

    #[serde(
        default,
        skip_serializing_if = "UnusedComponentPropsConfig::is_default"
    )]
    /// Options for the `unused-component-prop` rule.
    ///
    /// Sets `ignorePattern`, a regex matched against each declared prop's local destructured binding name (falling back to the public prop name if unaliased) to exempt intentionally unused props such as `{ "ignorePattern": "^_" }` for `_stage`. Matching is unanchored (substring, like JavaScript `RegExp.test`), so anchor with `^`. Invalid regexes fail config load. Applies to Vue, Svelte, Astro, React, and Preact props.
    pub unused_component_props: UnusedComponentPropsConfig,

    #[serde(
        default,
        skip_serializing_if = "CircularDependenciesConfig::is_default"
    )]
    /// Options for the `circular-dependency` rule: `ignoreLazyImports` and `allow` (accepted cycles).
    ///
    /// Set `{ "ignoreLazyImports": true }` to skip import edges that load on demand or on another thread during cycle detection: `import()` inside a function, template `import()`, lazy `import.meta.glob`, worker URLs, and webpack worker loader requests like `worker-loader!./work.js`. Top-level `await import()`, `require()`, eager `import.meta.glob`, and edges that also have a static import remain in the cycle graph. Defaults to `false`.
    pub circular_dependencies: CircularDependenciesConfig,

    #[serde(default, skip_serializing_if = "EffectConfig::is_default")]
    /// Options for projects that use the Effect library, containing `schemaExportsAsTypes` (default: `false`).
    ///
    /// Set `{ "schemaExportsAsTypes": true }` to report unused exported Effect schemas under `unused-type` instead of `unused-export`, so `"unused-type": "off"` hides them. Recognized schemas include classes extending `Schema` class factories (`Schema.Class`, `Schema.TaggedClass`, `Schema.TaggedError`, and the other `Schema` factories), `const` schemas (`Schema.Struct({...})`, `Schema.String.pipe(Schema.brand("Id"))`), re-exports of schemas from other modules, and in modules that import Effect, chains on imported schemas (`Imported.pipe(Schema.brand("Id"))`, `Imported.annotations({...})`) and aliases (`export const Copy = Imported`).
    ///
    /// Also recognized: calls to local or imported functions whose every `return` produces a schema (`export const User = makeUser()`), conditional expressions where both branches are schemas (`flag ? Schema.String : Schema.Number`), namespace-import members (`Imported.makeUser()`), calls to functions that return a schema argument (`identity(Schema.String)`), members of local `const` object or array literals (`schemas[0]`, `factories.make()`) and destructured exports of them, and calls to lowercase `Schema` members whose declared return type in Effect 3 or Effect 4 is a schema (`Schema.optional(...)`). Decoders, encoders, guards, and annotation IDs (such as `Schema.BrandSchemaId`) do not count. `Schema` must come from `effect`, `effect/Schema`, or `@effect/schema`.
    pub effect: EffectConfig,

    /// Set `includeTypes` to `true` to check type-only exports alongside values.
    /// Enable the rule with `rules.test-only-export` or `--only-rules test-only-export`.
    #[serde(default, skip_serializing_if = "TestOnlyExportsConfig::is_default")]
    pub test_only_exports: TestOnlyExportsConfig,

    #[serde(default, skip_serializing_if = "LowSignalTestsConfig::is_default")]
    /// Options for the `low-signal-test` rule: `categories` (subset of `smoke`, `mock-call-mirror`, `real-timer-wait`, `wall-clock-perf`, `duplicate-table-case`, `empty-test-body`, `discarded-test-result`, `no-production-reach`, and opt-in `unguarded-assertion-loop`) and `keep` (root-relative globs whose static-import-reachable test files produce no findings).
    pub low_signal_tests: LowSignalTestsConfig,

    /// Architecture boundary configuration defining source zones and allowed imports between them. Violations report as `boundary-violation`, `boundary-coverage`, and `boundary-call-violation` findings. Each of the three has its own severity in `rules`, default `error`.
    ///
    /// Supports `preset` (`layered`, `hexagonal`, `feature-sliced`, `bulletproof`, or `deep-modules`, whose default zones and rules merge with user-defined zones and rules taking precedence), `presetPublicFiles`, `zones` (`name`, `patterns`, `autoDiscover`, optional `root`, and `publicFiles`), `rules` (`from`, `allow`, `allowTypeOnly`), `coverage` (`requireAllFiles` and `allowUnmatched` globs), and `calls` (a `forbidden` list of `{ from, callee }` banned-call rules per zone).
    #[serde(default)]
    pub boundaries: BoundaryConfig,

    /// Feature-flag detection settings. Feature-flag findings are reported only when the `feature-flag` rule is enabled (default: `off`).
    ///
    /// Supports `sdkPatterns` (custom call signatures `{ function, nameArg, provider? }` with zero-based `nameArg`, default `0`, merged with built-ins for LaunchDarkly, Statsig, Unleash, GrowthBook, Split, PostHog, Vercel Flags, ConfigCat, Flagsmith, Optimizely, and Eppo), `envPrefixes` (environment variable prefixes for `process.env.*` and `import.meta.env.*`, merged with built-ins), `configObjectHeuristics` (default `false`; if `true`, reports property accesses on objects whose name contains `feature`, `flag`, or `toggle` as low-confidence flags, with a higher false-positive rate), and `vendorKeyPrefix` (prefix stripped from `--flag-state` vendor keys).
    #[serde(default)]
    pub flags: FlagsConfig,
    /// Global slots excluded from `fallow architecture --shared-state` (default: `[]`). Each entry is an exact pair of a global root (`window`, `globalThis`, `self`, or `global`) and a direct property name, for example `["window", "analyticsQueue"]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub shared_state_allowlist: Vec<[String; 2]>,

    /// Security evidence and request settings.
    ///
    /// Use `rules` to enable or disable security checks and to set their severity. Enable `hardcoded-secret` and `secret-to-network` explicitly by setting each code to `warn` or `error`.
    ///
    /// Use `candidates` to report matches without source evidence for enabled codes or groups. Use `requestReceivers` to add HTTP request object names to the built-in `*.query`, `*.params`, and `*.body` allowlist.
    #[serde(default)]
    pub security: SecurityConfig,

    /// Settings for `fallow fix`. Contains `catalog.deletePrecedingComments` (`auto` default, `always`, or `never`), which controls whether comment lines directly above a removed unused `pnpm-workspace.yaml` catalog entry are deleted with it.
    #[serde(default)]
    pub fix: FixConfig,

    /// Module resolver settings. Its `conditions` key lists extra `package.json` `exports` and `imports` condition names, matched ahead of fallow's built-in conditions (`development`, `import`, `require`, `default`, `types`, `node`, plus `react-native` and `browser` when the React Native or Expo plugin is active). Use this when packages define custom export branches such as `worker`, `deno`, or `edge`.
    #[serde(default)]
    pub resolve: ResolveConfig,

    /// Enable production mode, which excludes test, spec, story, and dev files from discovery and sets `unused-dev-dependency` and `unused-optional-dependency` to `off`.
    ///
    /// Accepts a boolean (`false` by default) applied to all analyses, or a per-analysis object `{ deadCode?, health?, duplication?, ignore? }`. Each analysis flag (boolean, default `false`) scopes production mode to its standalone command (`fallow dead-code`, `fallow health`, `fallow duplication`) and its pass in bare `fallow` and `fallow audit`. `ignore` adds extra globs excluded only in production mode.
    ///
    /// Precedence from highest to lowest: CLI flags (`--production`, `--no-production`, `--production-dead-code`, `--production-health`, `--production-duplication`), per-analysis `FALLOW_PRODUCTION_*` env vars, `FALLOW_PRODUCTION`, and this config value.
    #[serde(default)]
    pub production: ProductionConfig,

    /// Project-root-relative paths to external plugin definition files or directories (JSONC, JSON, or TOML), loaded in addition to `.fallow/plugins/` and root `fallow-plugin-*` files. Paths must stay inside the project root; any path resolving outside is skipped with a warning. Paths listed here are searched before auto-discovered locations, and the first definition for a plugin name wins.
    #[serde(default)]
    pub plugins: Vec<String>,

    /// Project-root-relative paths to declarative rule-pack files (JSON or JSONC) or inline rule-pack objects (default: `[]`). Each pack declares `banned-call`, `banned-import`, `banned-effect`, `banned-export`, `proof-producer`, or `gdp-proof-producer` rules reported as `policy-violation` findings. Packs are data-only and execute no project code; invalid or missing packs fail config load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub rule_packs: Vec<crate::rule_pack::RulePackRef>,

    /// Packages banned in `package.json` manifests and source imports, re-exports, `require()`, literal `import()`, `require.resolve()`, and `import.meta.resolve()` calls, reported as `policy-violation` findings (`kind: "banned-dependency"`). Accepts either a list of package patterns (`["moment", "@legacy/*"]`) or an object map from package pattern to a reason string or structured rule object (`reason`, `replacement`, `severity`, `files`, `exclude`, `zones`, `workspaces`, `allowWorkspaces`, `sections`, `ignoreTypeOnly`).
    ///
    /// Entries default to `error` severity (unless a per-file `overrides` rule sets `policy-violation`, or top-level `rules."policy-violation"` is `off`; a top-level `rules."policy-violation": "warn"` leaves the rule-level default at `error`). Patterns match raw specifiers before tsconfig `paths` resolution, covering exact packages (`moment`, `@aws-sdk/client-s3`) including subpath imports (`lodash/get` when `lodash` is banned) and `npm:` aliases, scope wildcards (`@legacy/*`), or exact subpaths (`lodash/fp`, source-only). Under `--production`, source analysis narrows to production files while manifest checking still covers configured sections (use `sections: ["dependencies"]` to skip `devDependencies`). When multiple in-scope patterns match, the most specific pattern wins (`deeper subpath > shallower subpath > exact package > scope wildcard`), so a specific entry with `severity: "off"` exempts one package or subpath under a broader ban. In `extends`, entries merge key by key across array, string, and object forms.
    #[serde(default, skip_serializing_if = "BannedDependenciesConfig::is_empty")]
    pub banned_dependencies: BannedDependenciesConfig,

    /// Project-root-relative glob patterns for files loaded at runtime in ways static import analysis cannot trace (such as dynamic path resolution or config-driven loading). Matching files become entry points so they and their imports stay reachable (default: `[]`, for example `["plugins/**/*.ts", "locales/**/*.json"]`). A single `*` matches within one path segment; use `**` to match across directories. When these globs match an analyzed JS, TS, or component module, `constant-parameter`, `unused-return-key` and `unused-argument-key` scope computed `import()` and `require()` loads to those files. List every file that a computed load can reach.
    #[serde(default)]
    pub dynamically_loaded: Vec<String>,

    /// OpenAPI 3.x or Swagger 2.x contract-consumer credit rules (default: `[]`).
    ///
    /// Each entry names a project-relative OpenAPI `spec` file (`.json`, `.yaml`, or `.yml`), `clients` globs for non-JS client files (such as Swift, Rust, Kotlin, Go, or Python), and optional `handlers` globs limiting which TS/JS files can receive credits. Matching exported handlers and their transitive imports stay reachable, while unreferenced operations remain reported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub contract_consumers: Vec<ContractConsumerConfig>,

    /// File extensions (without a leading dot) for server-side templates scanned for CSS class references during `fallow health --css` (default: `[]`). Extensions `liquid`, `njk`, `hbs`, `handlebars`, `twig`, and `blade.php` are always scanned; add others such as `["tpl", "erb"]` here. In `extends`, a child list replaces the parent list.
    ///
    /// Template files are read as plain text and do not join source discovery or the module graph, so they are never reported as unused files and their imports are not followed. Unlike Markdown files (which only contribute dynamic class syntax), the entire text of a template counts as dynamic class references, so any class-like word in prose or tags (such as `hidden` or `title`) marks that CSS class as used.
    ///
    /// Extensions match case-insensitively at the end of a filename (`blade.php` matches `welcome.blade.php`) and may contain only letters, digits, `.`, `-`, and `_`. Extensions ending in a script, stylesheet, data, or asset extension (`js`, `ts`, `css`, `json`, `svg`, `xml`, `map`, including `module.css` or `d.ts`), or a compound extension ending in a markup extension fallow already reads (`page.html`), fail config load. File scanning respects `.gitignore` and `.ignore`, skips `ignorePatterns`, `health.ignore`, `node_modules`, `vendor`, and build output directories, reads only regular files, and skips files exceeding `--max-file-size`.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "markup_extensions::deserialize_markup_extensions"
    )]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub markup_extensions: Vec<String>,

    /// Ordered list of per-file rule severity overrides layered on top of top-level `rules`. Each entry specifies `files` (glob patterns) and `rules` (partial map of rules to `error`, `warn`, or `off`). Entries apply in order, and later entries win if multiple entries match the same file. A single `*` matches within one path segment; use `**` to match across directories.
    ///
    /// An override can turn on a rule that is `off` at the top level only for the security rules and for `absent-component-listener`, `absent-component-prop`, `absent-component-slot`, `added-dependency`, `added-suppression`, `code-duplication`, `constant-parameter`, `diverged-clone-sibling`, `dropped-mapped-column`, `duplicate-prop-shape`, `high-cognitive-complexity`, `high-crap-score`, `high-cyclomatic-complexity`, `introduced-clone-group`, `invalid-suppression-marker`, `invalid-threshold-override`, `long-file`, `low-signal-test`, `missing-unique-constraint`, `prop-drilling`, `stale-suppression` (only for `code-duplication` markers), `test-only-branch`, `test-only-export`, `test-only-file`, `thin-wrapper`, `unused-argument-key`, `unused-frozen-object-member`, `unused-return-key`, `weakened-test` and `write-outside-transaction`. The detector of each other rule does not run while the top-level rule is `off`, and fallow reports the entry as an `override-rule-ineffective` diagnostic. Turn such a rule on in `rules` and use an override to set `off` for excluded paths. Project-level rules ignore per-file overrides: `unused-dependency`, `unused-dev-dependency`, `unused-optional-dependency`, `unlisted-dependency`, `unlisted-binary`, `type-only-dependency`, `test-only-dependency`, `dev-dependency-in-production`, `duplicate-export`, `re-export-cycle`, and `unused-catalog-entry`. Setting any of those in an override emits an `override-rule-ineffective` diagnostic naming the right setting to use.
    #[serde(default)]
    pub overrides: Vec<ConfigOverride>,

    /// Path to a `CODEOWNERS` file, relative to the project root or absolute, resolving inside the project scope base (the git top level). Used by `--group-by owner`, `--group-by section`, and `fallow health --hotspots --ownership` to attribute declared owners and detect unowned or drifting ownership. Defaults to `null`, which checks `CODEOWNERS`, `.github/CODEOWNERS`, `.gitlab/CODEOWNERS`, and `docs/CODEOWNERS` in order. Set this only if your `CODEOWNERS` file is at a non-standard path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codeowners: Option<String>,

    /// Internal workspace package names or globs whose public API is consumed outside the repository (for example, `["@myorg/shared-lib", "@myorg/*"]`). Entry points and re-exported symbols of matching workspaces become reachability roots, so their exported files, public exports, and members of exported classes and enums are not reported as unused. Internal exports and members not reachable from those entry points are still reported. Has no effect when empty or outside a workspace monorepo.
    #[serde(default)]
    pub public_packages: Vec<String>,

    /// In-repo defaults for `fallow audit` (the changed-code check), so CLI flags do not need to be repeated on every run. Supports `gate` (`new-only` or `all`), `worsened` (`warn`, `error`, or `off`), `failOnFindings` (fail the verdict on a counted `warn` finding), sub-analysis toggles (`deadCode`, `health`, `duplication`, `css`, `cssDeep`), `typeAware`, `cacheMaxAgeDays` (retention window in days for reusable base-snapshot worktree caches). The matching CLI flag overrides each field.
    #[serde(default, skip_serializing_if = "AuditConfig::is_empty")]
    pub audit: AuditConfig,

    /// Shared baseline file paths (`deadCode`, `health`, and `duplication`), resolved relative to the project root and read by every command that accepts that baseline without a CLI flag. A baseline flag overrides the matching key for that run, and `--no-baseline` disables all baselines for that run. Use one file for all analyses or a different path for each analysis.
    #[serde(default, skip_serializing_if = "BaselinesConfig::is_empty")]
    pub baselines: BaselinesConfig,

    /// Restrict `extends` to file-relative paths that resolve inside this config file's own directory (default: `false`). If `true`, any `https://` URL, `npm:` package, or relative path escaping that directory fails config load. Set to `true` to prevent loading remote or out-of-tree base configs.
    #[serde(default)]
    pub sealed: bool,

    /// Check exports of all entry-point files for `unused-export` (default: `false`; CLI equivalent: `--include-entry-exports`).
    ///
    /// When `false`, fallow treats all exports of an entry-point file as used unless a plugin `usedExports` rule matches that file (in which case unlisted exports, such as a misspelled `meatdata` instead of `metadata` in a framework route, are reported). When `true`, package entries and other unmatched entry-point files are checked too, while names listed in plugin `usedExports` stay credited.
    ///
    /// Symbols re-exported from an entry point via `export *` also require an importer; fallow reports unused ones at their declaration, and an `ignoreExports` rule on the entry-point file covers them. Enabling this also runs unused enum-member, class-member, and namespace-member checks on exports declared in entry-point files, plus unused enum-member checks on enums re-exported by public package entries.
    #[serde(default)]
    pub include_entry_exports: bool,

    /// Keep `unused-export`, `unused-type`, `unused-class-member`, `unused-enum-member`, and `namespace-escape` findings on files that are already reported as unused files (default: `false`; CLI equivalent: `--show-cascade`). When `false`, fallow hides these cascading findings and reports their count in `cascade_hidden`, because deleting the unused file removes them.
    #[serde(default)]
    pub show_cascade: bool,

    /// Drop Nuxt convention-based entry-point fallbacks so unreferenced convention files are reported as unused files (default: `false`). Auto-import graph edges (resolving `<Card />` or `useUserStore()` to their convention files) are synthesized regardless of this flag.
    ///
    /// Component fallbacks stay active if `nuxt.config` customizes `components:` in a way fallow does not model, and composable or utility fallbacks stay active if it customizes `imports:`. Configs that scan no more than Nuxt defaults (`components: false`, `components: []`, `components: { dirs: [] }`, `components: true`, `imports: { scan: false }`, `imports: {}`, `imports: { dirs: [] }`) drop their fallbacks; `imports: { autoImport: false }` alone keeps them because those directories stay registered behind `#imports`. If `nuxt.config` has an unreadable top-level key, computed key, accessor, or object spread (such as `{ ...base, devtools: {} }`), fallow keeps both component and import fallbacks for that root. When the config object is statically readable, only top-level keys count (a nested `routeRules` path ending in `components` does not keep fallbacks), along with `components` or `imports` inside `$production`, `$development`, `$test`, `$env.<name>`, or `hooks` (including `components:*` hook keys; unreadable override or `hooks` objects fall back to text matching).
    ///
    /// Each workspace root is classified from its own `nuxt.config` plus its local layers, so one custom config in a monorepo does not keep fallbacks for other workspaces. A local layer is a directory named in `extends` or under `layers/<name>` that contains a `nuxt.config`; its convention files act as entry points when `autoImports` is `false` and as auto-import sources when `true`, and `#layers/<name>/` resolves by `$meta.name` (or directory name under `layers/<name>`). Remote or package layers count only as dependency references.
    ///
    /// Component naming follows Nuxt conventions: components under `components/global` or `components/islands` take their own directory name (`components/global/Foo.vue` resolves to `<Foo>`), and `.client`, `.server`, `.global`, and `.island` suffixes are stripped. Explicit named imports or re-exports from `#components` or `#imports` credit their convention file just like a template tag or bare call; namespace imports credit nothing.
    #[serde(default)]
    pub auto_imports: bool,

    /// Treat an exported type-only namespace (`export declare namespace X`) as used when a same-name value export (`X`) in the same file is used (default: `false`).
    ///
    /// When `false`, `export declare namespace X` is governed by type usage alone and reports as `unused-type` until another file reads a member such as `X.Options`. When `true`, using `X` as a value credits the merged namespace too. If `X` is unused as a value and as a type, both halves still report. Namespaces without a same-name exported value and non-namespace type exports (`export type X`, `export interface X`) do not change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub credit_merged_namespaces: bool,

    /// Fail the run with exit code 1 if fallow cannot parse a source file cleanly (default: `false`; CLI equivalent: `--fail-on-parse-error`).
    ///
    /// When `true`, any `source-parse-degraded` or `source-nesting-too-deep` diagnostic in `workspace_diagnostics[]` triggers the `parse-error` gate in `gate_outcomes` and lists the affected files. When `false`, parse errors only warn. Applies to `fallow dead-code`, `fallow architecture`, `fallow duplication`, `fallow health`, `fallow audit`, and bare `fallow`. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default)]
    pub fail_on_parse_error: bool,

    /// Location and size limit for fallow's persistent analysis cache (default: `.fallow/cache.bin` under the project root). Contains `dir` (cache directory resolved relative to the project root) and `maxSizeMb` (size limit in megabytes, overridden by `FALLOW_CACHE_MAX_SIZE`).
    #[serde(default, skip_serializing_if = "CacheConfig::is_default")]
    pub cache: CacheConfig,

    /// The keys whose value can come from a local config file outside the project, set by the load. Checks after the load name these keys without their values. It is not part of the config file format.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[doc(hidden)]
    pub outside_keys: OutsideKeys,

    /// Path diagnostics from the merged file, before analysis defaults.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub paths: ConfigPaths,

    /// Per-analysis provenance of `production` settings from loaded config files.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[doc(hidden)]
    pub production_sources: ProductionSources,

    /// Non-JSON state attached when this config was evaluated from a code config file.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    #[doc(hidden)]
    pub code: Option<CodeConfigState>,
}

/// Evidence and request sources for the security analysis.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SecurityConfig {
    /// Report matches without source evidence for these security codes or groups.
    /// This does not enable disabled checks.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_candidates"
    )]
    pub candidates: Vec<String>,
    /// Extra project-local names for HTTP request objects, added to the built-in allowlist for `*.query`, `*.params`, and `*.body` sources. Extends rather than replaces the built-ins and does not affect `*.searchParams`, which stays ungated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_receivers: Vec<String>,
}

impl SecurityConfig {
    /// The configured `requestReceivers` trimmed, lowercased, and deduplicated in first-seen order, with empty entries dropped; the form the matcher compares receiver names against (matching is case-insensitive).
    #[must_use]
    pub fn normalized_request_receivers(&self) -> Vec<String> {
        let mut receivers = Vec::new();
        for receiver in &self.request_receivers {
            let normalized = receiver.trim().to_ascii_lowercase();
            if !normalized.is_empty() && !receivers.contains(&normalized) {
                receivers.push(normalized);
            }
        }
        receivers
    }

    /// False when any configured receiver is empty or whitespace-only, which config validation reports as an error instead of silently dropping it.
    #[must_use]
    pub fn request_receivers_are_valid(&self) -> bool {
        self.request_receivers
            .iter()
            .all(|receiver| !receiver.trim().is_empty())
    }
}

fn deserialize_candidates<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    fallow_types::rules::resolve_rule_names(
        names.iter().map(String::as_str),
        fallow_types::rules::RuleSurface::Security,
    )
    .map_err(serde::de::Error::custom)?;
    Ok(names)
}

/// Location and size limit for fallow's persistent analysis caches (default directory: `<root>/.fallow`).
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CacheConfig {
    /// Directory for fallow's persistent analysis cache, resolved relative to the project root. Must stay inside the project root; an absolute path or one that escapes the root is ignored with a warning. Use `FALLOW_CACHE_DIR` to store the cache outside the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Maximum size of the persistent analysis cache in megabytes (default: `256`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = 256)))]
    pub max_size_mb: Option<u32>,
}

impl CacheConfig {
    /// True when neither field is set, so serialization can omit the section.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.dir.is_none() && self.max_size_mb.is_none()
    }
}

/// The analysis families production mode can be scoped to independently via the object form of the `production` config key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductionAnalysis {
    /// Unused files/exports/dependencies detection.
    DeadCode,
    /// Complexity and health scoring.
    Health,
    /// Clone detection.
    Duplication,
}

/// Configuration for `production`: excludes test, spec, story, and dev files from discovery, either globally or per analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ProductionConfig {
    /// Boolean applied to every analysis (default: `false`).
    Global(bool),
    /// Per-analysis object (`{ deadCode?, health?, duplication?, ignore? }`) scoping production mode individually.
    PerAnalysis(PerAnalysisProductionConfig),
}

impl<'de> Deserialize<'de> for ProductionConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ProductionConfigVisitor;

        impl<'de> serde::de::Visitor<'de> for ProductionConfigVisitor {
            type Value = ProductionConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a boolean or per-analysis production config object")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(ProductionConfig::Global(value))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                PerAnalysisProductionConfig::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )
                .map(ProductionConfig::PerAnalysis)
            }
        }

        deserializer.deserialize_any(ProductionConfigVisitor)
    }
}

impl Default for ProductionConfig {
    fn default() -> Self {
        Self::Global(false)
    }
}

impl From<bool> for ProductionConfig {
    fn from(value: bool) -> Self {
        Self::Global(value)
    }
}

impl Not for ProductionConfig {
    type Output = bool;

    fn not(self) -> Self::Output {
        !self.any_enabled()
    }
}

impl Not for &ProductionConfig {
    type Output = bool;

    fn not(self) -> Self::Output {
        !self.any_enabled()
    }
}

impl ProductionConfig {
    /// Whether production mode applies to `analysis` under this config.
    #[must_use]
    pub const fn for_analysis(&self, analysis: ProductionAnalysis) -> bool {
        match self {
            Self::Global(value) => *value,
            Self::PerAnalysis(config) => match analysis {
                ProductionAnalysis::DeadCode => config.dead_code,
                ProductionAnalysis::Health => config.health,
                ProductionAnalysis::Duplication => config.duplication,
            },
        }
    }

    /// The boolean form's value. The per-analysis form counts as global production mode only when it turns on every analysis family.
    #[must_use]
    pub const fn global(&self) -> bool {
        match self {
            Self::Global(value) => *value,
            Self::PerAnalysis(config) => config.dead_code && config.health && config.duplication,
        }
    }

    /// Whether production mode is enabled for at least one analysis family.
    #[must_use]
    pub const fn any_enabled(&self) -> bool {
        match self {
            Self::Global(value) => *value,
            Self::PerAnalysis(config) => config.dead_code || config.health || config.duplication,
        }
    }

    /// The `ignore` globs of the object form. The boolean form has none.
    #[must_use]
    pub fn ignore(&self) -> &[String] {
        match self {
            Self::Global(_) => &[],
            Self::PerAnalysis(config) => &config.ignore,
        }
    }

    /// The config of one run, with production mode set to `enabled` for every analysis family. The `ignore` globs stay, so a run in production mode still drops them when a CLI flag or one analysis selects the mode.
    #[must_use]
    pub fn for_run(&self, enabled: bool) -> Self {
        let ignore = self.ignore();
        if ignore.is_empty() {
            return Self::Global(enabled);
        }
        Self::PerAnalysis(PerAnalysisProductionConfig {
            dead_code: enabled,
            health: enabled,
            duplication: enabled,
            ignore: ignore.to_vec(),
        })
    }
}

/// Object form of `production`, enabling production mode independently for each analysis in bare `fallow` and `fallow audit`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PerAnalysisProductionConfig {
    /// Enable production mode for dead-code analysis only (default: `false`). Excludes test, spec, story, and dev files and sets `unused-dev-dependency` and `unused-optional-dependency` to `off`, while health and duplication still analyze the full project.
    pub dead_code: bool,
    /// Enable production mode for health analysis only (default: `false`). Scores only shipped code (excluding test, spec, story, and dev files), while dead-code and duplication still analyze the full project.
    pub health: bool,
    /// Enable production mode for duplication analysis only (default: `false`). Runs clone detection on shipped code only (excluding test, spec, story, and dev files), while dead-code and health still analyze the full project.
    pub duplication: bool,
    /// Project-root-relative glob patterns for extra paths excluded only in production mode, on top of the built-in test, spec, story, and dev patterns (default: `[]`).
    ///
    /// Normal runs keep these paths. Applies to every analysis running in production mode, including when activated by `--production` or `FALLOW_PRODUCTION*`. Use this for tooling, CI scripts, seeds, and test harnesses that never ship (for example, `["scripts/**"]`). A single `*` matches within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<String>,
}

/// Growth allowed above a saved health anchor under the new-only gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct WorsenedTolerance {
    /// Additional cyclomatic points. The default is 2.
    pub cyclomatic: u16,
    /// Additional cognitive points. The default is 3.
    pub cognitive: u16,
    /// Additional lines, including comments and blank lines. The default is 5.
    pub lines: u32,
}

impl Default for WorsenedTolerance {
    fn default() -> Self {
        Self {
            cyclomatic: 2,
            cognitive: 3,
            lines: 5,
        }
    }
}

/// In-repo defaults for `fallow audit`. The matching CLI flag overrides each field.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AuditConfig {
    /// Selects which findings determine the `fallow audit` verdict (default: `new-only`; CLI override: `--gate`).
    ///
    /// `new-only` fails only on findings introduced by the current change (using a base-snapshot comparison). `all` fails on every finding in changed files and skips the base-snapshot pass.
    #[serde(default, skip_serializing_if = "AuditGate::is_default")]
    pub gate: AuditGate,

    /// Controls how a worsened complexity finding affects the `fallow audit` verdict under `gate: new-only` (default: `warn`; CLI override: `--worsened`).
    ///
    /// With a saved health anchor, growth must exceed the margin in `worsenedTolerance`. Without one, any increase in complexity or CRAP counts. Line count must increase by at least 5. A new threshold violation or a higher severity tier still counts as introduced when the metric grows.
    ///
    /// `warn` sets the verdict to at least `warn` without failing the run. `error` treats worsened findings like introduced findings. `off` ignores growth in metrics that do not exceed their threshold, while growth in an already exceeded metric still produces at least `warn`.
    #[serde(default, skip_serializing_if = "AuditWorsened::is_default")]
    pub worsened: AuditWorsened,

    /// Growth allowed above the lower of each saved metric and its value at the base of the change. Run `fallow health --save-baseline` to save anchors. CRAP must increase and either cyclomatic complexity must exceed its margin or measured coverage must drop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worsened_tolerance: Option<WorsenedTolerance>,

    /// Fail the `fallow audit` verdict on a `warn` finding that the active gate counts (default: `false`; CLI override: `--fail-on-findings` and `--no-fail-on-findings`).
    ///
    /// Under `gate: new-only`, the gate counts introduced findings, and worsened complexity findings under `worsened: error`. Under `gate: all`, it counts every finding in the changed files. A counted `warn` dead-code, complexity, or clone-group finding then fails the audit with exit code 1, and the JSON `verdict` is `fail`. Each finding keeps its configured severity. Diff-risk findings, worsened findings that the gate does not count, complexity findings in test files (see `gateTestFiles`), and advisory component-health warnings stay `warn`. To gate on dead code only, set `health: false` and `duplication: false`, or pass `--only-analyses dead-code`. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_on_findings: Option<bool>,

    /// Fail `fallow audit` with exit code 1 when the change weakens a guardrail (default: off; CLI override: `--fail-on-weakening` and `--no-fail-on-weakening`).
    ///
    /// `true` gates every weakening kind. A list gates only the listed kinds: `test-weakened` (a test removed, skipped or focused, or fewer assertions), `threshold-lowered` (a lower coverage threshold or a less strict Fallow rule), `suppression-added` (a new suppression comment or a new Fallow ignore entry), `security-check-removed` (a security step removed from a CI workflow, or a security sink swapped in a source file), `trusted-file-edited` (a change of a file in the `allowedFiles` of a proof producer rule), `policy-relaxed` (a config change that removes a kind from this key, moves `gate` from `all` to `new-only`, turns off `failOnFindings` or `failOnBaselineGrowth`, points a `baselines` key at another file, or removes the `sealed` flag of a config source), and `unique-constraint-removed` (a Prisma or Drizzle model that loses a unique constraint or a primary key and keeps its fields). The `guardrail-weakening` entry of `gate_outcomes` reports the result. When the CI security scan cannot compare every selected file, the gate fails. When `policy-relaxed` is armed and a config source that Fallow cannot read, such as an `npm:` extends target, can set one of these values, the gate also fails. The gate is independent of the audit verdict, and the review brief never applies it. Some kinds come from the `weakened-test` and `added-suppression` rules, so a rule set to `off` gives no signal for its kinds. When the config at the base of the change arms `policy-relaxed`, a change that removes the kind or this key still fails with that signal. A CI job that must not depend on the config passes `--fail-on-weakening` on the command line. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_on_weakening: Option<FailOnWeakening>,

    /// Fail `fallow audit` with exit code 1 when a baseline of the `baselines` section, or of a baseline flag, has a key that the same file at the audit base does not have (default: `false`; CLI override: `--fail-on-baseline-growth` and `--no-fail-on-baseline-growth`).
    ///
    /// The gate stops a change that adds a finding and saves it in the baseline. A baseline file that does not exist at the audit base passes, so a project can add its first baseline. A run without a baseline passes. Keys that the change merged from the remote default branch do not count. The `baseline-growth` entry of `gate_outcomes` reports the result. The gate is independent of the audit verdict, and the review brief never applies it. The key applies to `fallow audit` only. Other commands use `--fail-on-baseline-growth`. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_on_baseline_growth: Option<bool>,

    /// Gate complexity findings in test files like findings in other files (default: `false`).
    ///
    /// By default, `fallow audit` reports a complexity finding in a test file (a spec, a test directory, an end-to-end suite, a mock, or a fixture) with `effective_severity: warn` and `gate_exemption: "test-file"`, and the finding never fails the verdict. Set to `true` to remove this exemption: the finding has no `gate_exemption`, and the gate rules for findings in other files apply to it (CLI override: `--gate-test-files` and `--no-gate-test-files`). `fallow health` always reports test-file findings at their rule severity. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_test_files: Option<bool>,

    /// Run the dead-code pass in `fallow audit` (unused files, exports, types, members, and dependencies, plus boundary violations and circular dependencies). Enabled by default when unset.
    ///
    /// Set to `false` to omit dead-code analysis from the verdict, summary, and base-snapshot comparison. `--skip-analyses dead-code` disables it for one run, and `--only-analyses` replaces this selection. Review briefs (`--brief`) always run all passes because they need the module graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<bool>,

    /// Run the health pass in `fallow audit` (complexity, CRAP, and styling findings). Enabled by default when unset.
    ///
    /// Set to `false` to omit health analysis from the verdict, summary, and base-snapshot comparison. `--skip-analyses health` disables it for one run, and `--only-analyses` replaces this selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<bool>,

    /// Run the duplication pass in `fallow audit`. When unset, inherits `duplication.enabled` (enabled by default).
    ///
    /// Set to `false` to omit clone groups from the verdict, summary, and base-snapshot comparison. `--skip-analyses duplication` disables it for one run, and `--only-analyses` replaces this selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<bool>,

    /// Run styling analytics (CSS and CSS-in-JS) during the `fallow audit` health pass (enabled by default when unset). Styling findings do not change the verdict unless a `css-*` rule is set to `error`. Set to `false` to skip styling analysis; `--no-css` disables it regardless.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<bool>,

    /// Run the project-wide CSS reachability pass in `fallow audit`, narrowing cross-file findings back to changed files (enabled by default when unset, and runs only if styling analytics are enabled). Set to `false` to keep local styling analytics without the whole-project scan; `--css-deep` enables it and `--no-css-deep` disables it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_deep: Option<bool>,

    /// Retention window, in whole days, for the reusable base-snapshot worktree caches created by `fallow audit` (default: `30` days; `0` disables cleanup; overridden by `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS`).
    ///
    /// Each audit run removes cached entries older than this window, including abandoned entries from deleted or moved repositories and other git worktrees whose owner root does not exist (entries whose owner root still exists follow that repository's own setting). The same window applies to base-snapshot files in the project cache directory based on last use, and `fallow audit` always keeps at most the newest 32 of those files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_max_age_days: Option<u32>,

    /// Size cap, in MiB, for the reusable base-snapshot worktree caches of this repository (default: `10240`; `0` disables the size cap; overridden by `FALLOW_AUDIT_CACHE_MAX_SIZE_MB`).
    ///
    /// After the age-based cleanup, each audit run keeps the most recently used cache entries of this repository until their total size reaches the cap, and removes the other entries. The entry that the current run uses is never removed by size. Entries of other repositories never count toward this cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_max_size_mb: Option<u32>,

    /// Override `typeAware.enabled` for `fallow audit` only. Set `false` to keep type-aware analysis enabled for cleanup commands (`dead-code`, `fix`, `health`) while keeping `fallow audit` syntactic, or `true` to enable it only for `fallow audit`. Unset inherits `typeAware.enabled`. Overridden by `--type-aware`, `--no-type-aware`, and `FALLOW_TYPE_AWARE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_aware: Option<bool>,

    /// Reviewed package additions exempted from the `added-dependency` diff-risk rule (default: `[]`).
    ///
    /// Each entry matches an exact `package` name and accepts optional `manifest` (project-root-relative path such as `"package.json"` or `"packages/web/package.json"`) and `section` (`"dependencies"`, `"devDependencies"`, `"peerDependencies"`, or `"optionalDependencies"`) selectors, plus an optional `reason` for review metadata. Use this to approve one reviewed package addition while keeping `added-dependency` enabled for all other packages in the same manifest.
    ///
    /// Entries waive `added-dependency` only and never bypass `bannedDependencies`. As with other config arrays, a child config using `extends` replaces a parent `audit.approvedDependencies` list. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_dependencies: Vec<ApprovedDependencyRule>,

    /// Selects which added packages the `added-dependency` diff-risk rule reports (default: `manifest`).
    ///
    /// `manifest` reports each package that the changed `package.json` did not declare at the audit base. `repository` reports only external packages that are new to the project: it skips workspace dependencies, and packages that the root manifest or a workspace manifest had in `dependencies`, `devDependencies`, or `optionalDependencies` at the base. The section and the version do not count, so a package that is a development dependency in one workspace can become a runtime dependency in another without a finding. When two workspaces add the same new package, each manifest gets a finding.
    ///
    /// `repository` compares the package that an entry installs: `"x": "npm:y@1"` counts as `y`, also when it replaces an existing `"x": "^1.0.0"`, and `audit.approvedDependencies` must then name `y`. A `catalog:` entry counts by its key. The lockfile does not count, so a transitive package is new when a manifest first declares it.
    ///
    /// The project is the analysis root and its workspaces, without `ignoreWorkspaces`. A workspace name with a plain version range counts as a workspace dependency. The audit still lists new workspace dependencies in `workspace_changes`. The key has no effect while `rules.added-dependency` is `off`, its default. Older fallow versions reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "AddedDependencyScope::is_default")]
    pub added_dependency_scope: AddedDependencyScope,
}

impl AuditConfig {
    /// True when every field is unset, so serialization can omit the section.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.gate.is_default()
            && self.worsened.is_default()
            && self.worsened_tolerance.is_none()
            && self.fail_on_findings.is_none()
            && self.fail_on_weakening.is_none()
            && self.fail_on_baseline_growth.is_none()
            && self.gate_test_files.is_none()
            && self.dead_code.is_none()
            && self.health.is_none()
            && self.duplication.is_none()
            && self.css.is_none()
            && self.css_deep.is_none()
            && self.cache_max_age_days.is_none()
            && self.cache_max_size_mb.is_none()
            && self.type_aware.is_none()
            && self.approved_dependencies.is_empty()
            && self.added_dependency_scope.is_default()
    }

    /// Validation errors for `audit.approvedDependencies` entries.
    #[must_use]
    pub fn approved_dependency_errors(&self) -> Vec<String> {
        approved_dependencies::validate_approved_dependencies(&self.approved_dependencies)
    }
}

/// Value of `audit.gate`: which findings determine the `fallow audit` verdict.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AuditGate {
    /// Fail only on findings introduced by the current change, determined by comparing against a base snapshot (default). Dead-code findings outside the changed files still count if the base snapshot did not report them.
    #[default]
    NewOnly,
    /// Fail on every finding in changed files and skip the base-snapshot comparison.
    All,
}

impl AuditGate {
    /// True for the default `new-only` gate, so serialization can omit it.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::NewOnly)
    }
}

/// Value of `audit.addedDependencyScope`: what the `added-dependency` rule compares a changed manifest with.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AddedDependencyScope {
    /// Compare with the same manifest at the audit base (default).
    #[default]
    Manifest,
    /// Compare with the root manifest and every workspace manifest at the audit base, and skip workspace dependencies.
    Repository,
}

impl AddedDependencyScope {
    /// True for the default `manifest` scope, so serialization can omit it.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Manifest)
    }
}

/// Value of `audit.worsened`: how a worsened complexity finding affects the `fallow audit` verdict.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AuditWorsened {
    /// Set the verdict to at least `warn` without failing the run (default).
    #[default]
    Warn,
    /// Treat worsened findings like introduced findings.
    Error,
    /// Keep growth in non-exceeded metrics inherited, while growth in an already exceeded metric still produces at least `warn`.
    Off,
}

impl AuditWorsened {
    /// True for the default `warn` mode, so serialization can omit it.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Warn)
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires a reference"
)]
const fn is_zero_count(count: &usize) -> bool {
    *count == 0
}

/// Saved per-rule finding counts written by `--save-regression-baseline` and compared by `--fail-on-regression`. Missing fields default to `0` so trimmed baselines remain valid.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct RegressionBaseline {
    /// Baseline count of optional component prop review candidates.
    #[serde(default)]
    pub absent_component_props: usize,

    /// Baseline count of constant parameter review candidates. Omitted when zero so baselines without this opt-in rule keep their existing keys.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub constant_parameters: usize,
    /// Keys that no caller reads on a returned object.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub unused_return_keys: usize,
    /// Keys of object arguments that the called function never reads.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub unused_argument_keys: usize,
    /// Named Vue slots that no inspected reachable caller fills.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub absent_component_slots: usize,
    /// Emitted Vue events that no inspected reachable caller listens to.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub absent_component_listeners: usize,

    /// Compatibility identity for the analysis that produced these counts. Missing values in existing config files are treated as syntactic.
    #[serde(default)]
    pub analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity,
    /// Baseline count across all rules.
    #[serde(default)]
    pub total_findings: usize,
    /// Baseline count of `unused-file` findings.
    #[serde(default)]
    pub unused_files: usize,
    /// Baseline count of `unused-export` findings.
    #[serde(default)]
    pub unused_exports: usize,
    /// Baseline count of `unused-type` findings.
    #[serde(default)]
    pub unused_types: usize,
    /// Baseline count of `unused-dependency` findings.
    #[serde(default)]
    pub unused_dependencies: usize,
    /// Baseline count of `unused-dev-dependency` findings.
    #[serde(default)]
    pub unused_dev_dependencies: usize,
    /// Baseline count of `unused-optional-dependency` findings.
    #[serde(default)]
    pub unused_optional_dependencies: usize,
    /// Baseline count of `unused-enum-member` findings.
    #[serde(default)]
    pub unused_enum_members: usize,
    /// Baseline count of `unused-class-member` findings.
    #[serde(default)]
    pub unused_class_members: usize,
    /// Baseline count of `unresolved-import` findings.
    #[serde(default)]
    pub unresolved_imports: usize,
    /// Baseline count of `unlisted-dependency` findings.
    #[serde(default)]
    pub unlisted_dependencies: usize,
    /// Baseline count of `unlisted-binary` findings.
    #[serde(default)]
    pub unlisted_binaries: usize,
    /// Baseline count of `duplicate-export` findings.
    #[serde(default)]
    pub duplicate_exports: usize,
    /// Baseline count of `circular-dependency` findings.
    #[serde(default)]
    pub circular_dependencies: usize,
    /// Baseline count of `re-export-cycle` findings.
    #[serde(default)]
    pub re_export_cycles: usize,
    /// Baseline count of `package-cycle` findings.
    #[serde(default)]
    pub package_cycles: usize,
    /// Baseline count of `type-only-dependency` findings.
    #[serde(default)]
    pub type_only_dependencies: usize,
    /// Baseline count of `test-only-dependency` findings.
    #[serde(default)]
    pub test_only_dependencies: usize,
    /// Baseline count of `dev-dependency-in-production` findings.
    #[serde(default)]
    pub dev_dependencies_in_production: usize,
    /// Baseline count of `boundary-violation` findings.
    #[serde(default)]
    pub boundary_violations: usize,
    /// Baseline count of `boundary-coverage` findings.
    #[serde(default)]
    pub boundary_coverage_violations: usize,
    /// Baseline count of `boundary-call-violation` findings.
    #[serde(default)]
    pub boundary_call_violations: usize,
    /// Baseline count of `policy-violation` findings.
    #[serde(default)]
    pub policy_violations: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_baseline_preserves_absent_component_prop_count() {
        let baseline: RegressionBaseline =
            serde_json::from_value(serde_json::json!({"absentComponentProps":7})).unwrap();
        assert_eq!(
            serde_json::to_value(baseline).unwrap()["absentComponentProps"],
            7
        );
    }

    #[test]
    fn default_config_has_empty_collections() {
        let config = FallowConfig::default();
        assert!(config.schema.is_none());
        assert!(config.extends.is_empty());
        assert!(config.entry.is_empty());
        assert!(config.ignore_patterns.is_empty());
        assert!(config.ignore_findings.is_empty());
        assert!(config.framework.is_empty());
        assert!(config.workspaces.is_none());
        assert!(config.ignore_dependencies.is_empty());
        assert!(config.ignore_exports.is_empty());
        assert!(config.used_class_members.is_empty());
        assert!(config.plugins.is_empty());
        assert!(config.dynamically_loaded.is_empty());
        assert!(config.overrides.is_empty());
        assert!(config.public_packages.is_empty());
        assert_eq!(
            config.fix.catalog.delete_preceding_comments,
            CatalogPrecedingCommentPolicy::Auto
        );
        assert!(!config.production);
    }

    #[test]
    fn deserialize_type_aware_config() {
        let config: FallowConfig = serde_json::from_str(
            r#"{"typeAware":{"enabled":true,"projects":["tsconfig.app.json"],"require":"complete"}}"#,
        )
        .unwrap();

        assert!(config.type_aware.enabled);
        assert_eq!(config.type_aware.projects, ["tsconfig.app.json"]);
        assert_eq!(config.type_aware.require, TypeAwareRequire::Complete);
    }

    #[test]
    fn deserialize_json_with_all_top_level_fields() {
        let json = r#"{
            "$schema": "./node_modules/fallow/schema.json",
            "entry": ["src/main.ts"],
            "ignorePatterns": ["generated/**"],
            "ignoreFindings": ["**/*.test.ts", "!src/public/**"],
            "ignoreDependencies": ["postcss"],
            "production": true,
            "plugins": ["custom-plugin.toml"],
            "rules": {"unused-file": "warn"},
            "duplication": {"enabled": false},
            "health": {"maxCyclomatic": 30}
        }"#;
        let config: FallowConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.schema.as_deref(),
            Some("./node_modules/fallow/schema.json")
        );
        assert_eq!(config.entry, vec!["src/main.ts"]);
        assert_eq!(config.ignore_patterns, vec!["generated/**"]);
        assert_eq!(
            config.ignore_findings,
            vec!["**/*.test.ts", "!src/public/**"]
        );
        assert_eq!(config.ignore_dependencies, vec!["postcss"]);
        assert!(config.production);
        assert_eq!(config.plugins, vec!["custom-plugin.toml"]);
        assert_eq!(config.rules.unused_files, Severity::Warn);
        assert!(!config.duplication.enabled);
        assert_eq!(config.health.max_cyclomatic, 30);
    }

    #[test]
    fn deserialize_json_deny_unknown_fields() {
        let json = r#"{"unknownField": true}"#;
        let result: Result<FallowConfig, _> = serde_json::from_str(json);
        assert!(result.is_err(), "unknown fields should be rejected");
    }

    #[test]
    fn ignore_findings_serialization_is_canonical_and_sparse() {
        let default_value = serde_json::to_value(FallowConfig::default()).unwrap();
        assert!(default_value.get("ignoreFindings").is_none());

        let config = FallowConfig {
            ignore_findings: vec!["**/*.test.ts".to_string(), "!src/public/**".to_string()],
            ..Default::default()
        };
        let value = serde_json::to_value(config).unwrap();
        assert_eq!(
            value.get("ignoreFindings"),
            Some(&serde_json::json!(["**/*.test.ts", "!src/public/**"]))
        );
    }

    #[test]
    fn ignore_findings_deserializes_from_toml() {
        let config: FallowConfig =
            toml::from_str(r#"ignoreFindings = ["**/*.test.ts", "!src/public/**"]"#).unwrap();

        assert_eq!(
            config.ignore_findings,
            vec!["**/*.test.ts", "!src/public/**"]
        );
    }

    #[test]
    fn generic_ignore_alias_is_rejected() {
        let result = serde_json::from_str::<FallowConfig>(r#"{"ignore": ["**/*.test.ts"]}"#);

        assert!(result.is_err());
    }

    #[test]
    fn deserialize_json_per_analysis_production_mode() {
        let config: FallowConfig = serde_json::from_str(
            r#"{"production": {"deadCode": false, "health": true, "duplication": false}}"#,
        )
        .unwrap();
        assert!(!config.production.for_analysis(ProductionAnalysis::DeadCode));
        assert!(config.production.for_analysis(ProductionAnalysis::Health));
        assert!(
            !config
                .production
                .for_analysis(ProductionAnalysis::Duplication)
        );
    }

    #[test]
    fn deserialize_json_production_ignore() {
        let config: FallowConfig =
            serde_json::from_str(r#"{"production": {"deadCode": true, "ignore": ["scripts/**"]}}"#)
                .unwrap();
        assert!(config.production.for_analysis(ProductionAnalysis::DeadCode));
        assert_eq!(config.production.ignore(), ["scripts/**".to_string()]);
        assert!(
            ProductionConfig::Global(true).ignore().is_empty(),
            "the boolean form has no ignore globs"
        );
    }

    #[test]
    fn production_for_run_keeps_ignore_globs() {
        let config: FallowConfig =
            serde_json::from_str(r#"{"production": {"ignore": ["scripts/**"]}}"#).unwrap();
        let on = config.production.for_run(true);
        assert!(on.global());
        assert_eq!(on.ignore(), ["scripts/**".to_string()]);
        let off = config.production.for_run(false);
        assert!(!off.any_enabled());
        assert_eq!(off.ignore(), ["scripts/**".to_string()]);
        assert_eq!(
            ProductionConfig::Global(false).for_run(true),
            ProductionConfig::Global(true),
            "a config without ignore globs keeps the boolean form"
        );
    }

    #[test]
    fn production_global_needs_every_analysis_in_the_object_form() {
        let partial: FallowConfig =
            serde_json::from_str(r#"{"production": {"deadCode": true, "health": true}}"#).unwrap();
        assert!(!partial.production.global());
        let all: FallowConfig = serde_json::from_str(
            r#"{"production": {"deadCode": true, "health": true, "duplication": true}}"#,
        )
        .unwrap();
        assert!(all.production.global());
    }

    #[test]
    fn deserialize_json_used_class_members_supports_strings_and_scoped_rules() {
        let json = r#"{
            "usedClassMembers": [
                "agInit",
                { "implements": "ICellRendererAngularComp", "members": ["refresh"] },
                { "extends": "BaseCommand", "implements": "CanActivate", "members": ["execute"] }
            ]
        }"#;
        let config: FallowConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.used_class_members,
            vec![
                UsedClassMemberRule::from("agInit"),
                UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
                    extends: None,
                    implements: Some("ICellRendererAngularComp".to_string()),
                    members: vec!["refresh".to_string()],
                }),
                UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
                    extends: Some("BaseCommand".to_string()),
                    implements: Some("CanActivate".to_string()),
                    members: vec!["execute".to_string()],
                }),
            ]
        );
    }

    #[test]
    fn deserialize_json_used_class_members_rejects_unconstrained_scoped_rules() {
        let result = serde_json::from_str::<FallowConfig>(
            r#"{"usedClassMembers":[{"members":["refresh"]}]}"#,
        );
        assert!(
            result.is_err(),
            "unconstrained scoped rule should be rejected"
        );
    }

    #[test]
    fn deserialize_ignore_exports_used_in_file_bool() {
        let config: FallowConfig =
            serde_json::from_str(r#"{"ignoreExportsUsedInFile":true}"#).unwrap();

        assert!(config.ignore_exports_used_in_file.suppresses(false));
        assert!(config.ignore_exports_used_in_file.suppresses(true));
    }

    #[test]
    fn deserialize_effect_schema_exports_as_types() {
        let default: FallowConfig = serde_json::from_str("{}").unwrap();
        assert!(!default.effect.schema_exports_as_types);
        assert!(
            !serde_json::to_string(&default)
                .unwrap()
                .contains("\"effect\""),
            "the default section is not serialized"
        );

        let config: FallowConfig =
            serde_json::from_str(r#"{"effect":{"schemaExportsAsTypes":true}}"#).unwrap();
        assert!(config.effect.schema_exports_as_types);

        let toml: FallowConfig = toml::from_str("[effect]\nschemaExportsAsTypes = true\n").unwrap();
        assert!(toml.effect.schema_exports_as_types);

        let typo = serde_json::from_str::<FallowConfig>(r#"{"effect":{"schemaExports":true}}"#);
        assert!(typo.is_err(), "an unknown effect key fails the load");
    }

    #[test]
    fn deserialize_ignore_exports_used_in_file_kind_form() {
        let config: FallowConfig =
            serde_json::from_str(r#"{"ignoreExportsUsedInFile":{"type":true}}"#).unwrap();

        assert!(!config.ignore_exports_used_in_file.suppresses(false));
        assert!(config.ignore_exports_used_in_file.suppresses(true));
    }

    #[test]
    fn schema_field_not_serialized() {
        let config = FallowConfig {
            schema: Some("https://example.com/schema.json".to_string()),
            ..FallowConfig::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(
            !json.contains("$schema"),
            "schema field should be skipped in serialization"
        );
    }

    #[test]
    fn extends_field_not_serialized() {
        let config = FallowConfig {
            extends: vec!["base.json".to_string()],
            ..FallowConfig::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(
            !json.contains("extends"),
            "extends field should be skipped in serialization"
        );
    }

    #[test]
    fn deserialize_json_with_overrides() {
        let json = r#"{
            "overrides": [
                {
                    "files": ["*.test.ts", "*.spec.ts"],
                    "rules": {
                        "unused-export": "off",
                        "unused-file": "warn"
                    }
                }
            ]
        }"#;
        let config: FallowConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.overrides.len(), 1);
        assert_eq!(config.overrides[0].files.len(), 2);
        assert_eq!(
            config.overrides[0].rules.unused_exports,
            Some(Severity::Off)
        );
        assert_eq!(config.overrides[0].rules.unused_files, Some(Severity::Warn));
    }

    #[test]
    fn public_packages_serialize_wire_key_and_roundtrip() {
        let config = FallowConfig {
            public_packages: vec!["@myorg/shared-lib".to_string()],
            ..FallowConfig::default()
        };
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(
            value["publicPackages"],
            serde_json::json!(["@myorg/shared-lib"])
        );
        let restored: FallowConfig = serde_json::from_value(value).unwrap();
        assert_eq!(restored.public_packages, vec!["@myorg/shared-lib"]);
    }
}
