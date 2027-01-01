use fallow_types::sort_rows;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use globset::Glob;

use crate::PathMatcher;
use serde::{Deserialize, Serialize};

use super::boundaries::ResolvedBoundaryConfig;
use super::duplication_config::DuplicationConfig;
use super::entry_effect::EntryEffectRecord;
use super::flags::FlagsConfig;
use super::format::OutputFormat;
use super::glob_validation::{compile_config_matcher, try_compile_matcher};
use super::health::HealthConfig;
use super::ignore_patterns::compile_ignore_patterns;
use super::mutation::MutationConfig;
use super::resolve::ResolveConfig;
use super::rules::{PartialRulesConfig, RulesConfig, Severity};
use super::similar_code::SimilarCodeConfig;
use super::used_class_members::UsedClassMemberRule;
use crate::external_plugin::{ExternalPluginDef, resolve_external_plugins};

use super::{
    BoundaryConfig, CacheConfig, FallowConfig, FindingIgnoreMatcher, IgnoreDependencyMatcher,
    IgnoreExportsUsedInFileConfig, IgnorePatternSet, IgnoreWorkspacesMatcher, ProductionConfig,
    SecurityConfig, TypeAwareConfig, UnusedComponentPropsConfig,
};

/// Rule for ignoring specific exports in matching files.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct IgnoreExportRule {
    /// Glob pattern matching the files to apply this rule to.
    /// A single `*` matches within one path segment; use `**` to match across directories.
    pub file: String,
    /// Export names to ignore (use `"*"` to ignore all exports in matching files).
    pub exports: Vec<String>,
}

/// `IgnoreExportRule` with the glob pre-compiled into a matcher.
#[derive(Debug, Clone)]
pub struct CompiledIgnoreExportRule {
    /// Pre-compiled matcher for the rule's `file` glob.
    pub matcher: crate::PathMatcher,
    /// Export names to ignore (`*` for all), copied from the raw rule.
    pub exports: Vec<String>,
}

/// Rule for suppressing an `unresolved-catalog-reference` finding.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct IgnoreCatalogReferenceRule {
    /// Exact package name whose `unresolved-catalog-reference` finding to
    /// suppress. Matched by exact string equality, so each rule targets one
    /// package.
    ///
    /// Combine with `catalog` and `consumer` to narrow the rule further; all
    /// configured fields must match.
    pub package: String,
    /// Optional exact catalog name to match (for example `"react18"`).
    ///
    /// If set, only references to that catalog are suppressed while other
    /// catalog references for the same package are still reported. If omitted,
    /// references to any catalog match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Optional glob matched against the workspace `package.json` path that
    /// references the catalog.
    ///
    /// If set, only matching workspaces are suppressed (useful during a staged
    /// migration). If omitted, the rule applies to every workspace. A single
    /// `*` matches within one path segment; use `**` to match across
    /// directories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer: Option<String>,
}

/// `IgnoreCatalogReferenceRule` with the optional consumer glob pre-compiled.
#[derive(Debug, Clone)]
pub struct CompiledIgnoreCatalogReferenceRule {
    /// Exact package name the rule suppresses, compared by string equality.
    pub package: String,
    /// Optional exact catalog-name filter; `None` matches any catalog.
    pub catalog: Option<String>,
    /// Optional pre-compiled glob over the consuming workspace `package.json`
    /// path; `None` matches any consumer.
    pub consumer_matcher: Option<crate::PathMatcher>,
}

impl CompiledIgnoreCatalogReferenceRule {
    /// Whether this rule suppresses an `unresolved-catalog-reference` finding.
    #[must_use]
    pub fn matches(&self, package: &str, catalog: &str, consumer_path: &str) -> bool {
        if self.package != package {
            return false;
        }
        if let Some(catalog_filter) = &self.catalog
            && catalog_filter != catalog
        {
            return false;
        }
        if let Some(matcher) = &self.consumer_matcher
            && !matcher.is_match(consumer_path)
        {
            return false;
        }
        true
    }
}

/// Rule for suppressing dependency-override findings.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct IgnoreDependencyOverrideRule {
    /// Exact package name whose `unused-dependency-override` or
    /// `misconfigured-dependency-override` finding to suppress.
    ///
    /// Matched by exact string equality against the override's target package,
    /// so each rule targets one override entry. Combine with `source` to narrow
    /// by declaring file.
    pub package: String,
    /// Optional declaring-file filter, matched by exact string equality
    /// (`"pnpm-workspace.yaml"` or `"package.json"`).
    ///
    /// If set, only overrides declared in that file are suppressed. If omitted,
    /// overrides for the package are suppressed regardless of where they are
    /// declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// `IgnoreDependencyOverrideRule` ready for matching.
#[derive(Debug, Clone)]
pub struct CompiledIgnoreDependencyOverrideRule {
    /// Exact target package name the rule suppresses.
    pub package: String,
    /// Optional declaring-file filter (`"pnpm-workspace.yaml"` or
    /// `"package.json"`); `None` matches either source.
    pub source: Option<String>,
}

impl CompiledIgnoreDependencyOverrideRule {
    /// Whether this rule suppresses a dependency-override finding.
    #[must_use]
    pub fn matches(&self, package: &str, source_label: &str) -> bool {
        if self.package != package {
            return false;
        }
        if let Some(source_filter) = &self.source
            && source_filter != source_label
        {
            return false;
        }
        true
    }
}

/// Per-file rule severity override.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigOverride {
    /// File globs selecting which source files this override applies to (for
    /// example `["src/generated/**", "**/*.test.ts"]`).
    ///
    /// If multiple overrides match the same file, they apply in list order and
    /// later entries take precedence on conflict. A single `*` matches within
    /// one path segment; use `**` to match across directories.
    ///
    /// Globs must match the file where the finding is reported (for
    /// `unresolved-import`, the importing file, not the import target).
    /// Package and binary names are not file globs; use `ignoreDependencies`
    /// and `ignoreBinaries` instead. Fallow reports any glob that matches no
    /// project file as an `override-files-unmatched` diagnostic.
    pub files: Vec<String>,
    /// Rule severities (`error`, `warn`, or `off`) applied to files matching
    /// `files`. Any omitted rule keeps its top-level severity.
    ///
    /// Project-level rules ignore per-file overrides: `unused-dependency`,
    /// `unused-dev-dependency`, `unused-optional-dependency`,
    /// `unlisted-dependency`, `unlisted-binary`, `type-only-dependency`,
    /// `test-only-dependency`, `dev-dependency-in-production`,
    /// `duplicate-export`, `re-export-cycle`, and `unused-catalog-entry`.
    /// Setting one here triggers an `override-rule-ineffective` diagnostic
    /// pointing to the supported option.
    ///
    /// When a rule is `off` at the top level, an override can turn it on only if
    /// it is a security rule or one of `absent-component-prop`,
    /// `added-dependency`, `added-suppression`, `code-duplication`,
    /// `constant-parameter`, `diverged-clone-sibling`,
    /// `dropped-mapped-column`, `duplicate-prop-shape`,
    /// `high-cognitive-complexity`, `high-crap-score`,
    /// `high-cyclomatic-complexity`, `introduced-clone-group`,
    /// `invalid-suppression-marker`, `invalid-threshold-override`, `long-file`,
    /// `low-signal-test`, `missing-unique-constraint`, `prop-drilling`, `stale-suppression` (only for
    /// `code-duplication` markers), `test-only-branch`, `test-only-export`,
    /// `test-only-file`, `thin-wrapper`, `unused-argument-key`,
    /// `unused-return-key`, `weakened-test` and
    /// `write-outside-transaction`. The detector of each other rule does not
    /// run, and fallow reports the entry as an `override-rule-ineffective`
    /// diagnostic.
    #[serde(default, deserialize_with = "super::rules::deserialize_override_rules")]
    pub rules: PartialRulesConfig,
}

/// Resolved override with pre-compiled glob matchers.
#[derive(Debug, Clone)]
pub struct ResolvedOverride {
    /// The `files` globs as written in the config, for diagnostics.
    pub files: Vec<String>,
    /// Pre-compiled matchers for the entry's `files` globs; the override
    /// applies to a file when any matcher matches.
    pub matchers: Vec<crate::PathMatcher>,
    /// Partial severity map applied to matching files.
    pub rules: PartialRulesConfig,
}

/// Which revision an analysis pass describes.
///
/// `fallow audit --base <ref>` analyzes the base revision in an isolated
/// worktree in addition to the working tree. Diagnostics raised while the base
/// pass runs must say which revision they came from, otherwise a base-only
/// condition reads as a defect in the current configuration (issue #2013).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnalysisSnapshot {
    /// The working tree, which is what every command analyzes by default.
    #[default]
    Current,
    /// The base revision analyzed by `audit --base`.
    Base,
}

impl AnalysisSnapshot {
    /// True when this pass analyzes the `audit --base` revision.
    #[must_use]
    pub const fn is_base(self) -> bool {
        matches!(self, Self::Base)
    }
}

fallow_types::flag_set! {
    /// Flags for [`ResolvedConfig`].
    pub struct ResolvedConfigFlags {
        /// When true, skip reading and writing the persistent caches for this run.
        NO_CACHE,
        /// Skip executing code-config `customRules` during dead-code pipeline
        /// passes for commands that do not report `policy-violation` findings
        /// (such as `security`, `health`, `fix`, `trace`, and `flags`).
        SKIP_CUSTOM_RULES,
        /// The run reads the call facts for a section, not for a rule: the
        /// shallow directories section of `fallow health` reads the module-scope
        /// functions from them. Set before the session parses.
        CALL_FACTS_REQUESTED,
        /// The run reads the feature flag facts of the modules: the feature flag
        /// report of `fallow flags` and of the HTML `viz` output. Set before the
        /// session parses.
        FEATURE_FLAGS_REQUESTED,
        /// The run reads the security facts of the modules for a section, not
        /// for a rule: the side-effect check of `fallow mutation` reads the sink
        /// sites. Set before the session parses.
        SECURITY_FACTS_REQUESTED,
        /// The run plans mutants. When the analysis finds no test file, the
        /// default test files of `mutation.runner` are test entry points.
        DEFAULT_TEST_FILES,
        /// Production mode for this analysis pass: test/spec/story/dev files are
        /// excluded from discovery. Out of [`FallowConfig::resolve`] this is the
        /// global `production` bool ([`super::ProductionConfig::global`]); the
        /// per-analysis object form and CLI/env overrides are applied post-resolve.
        PRODUCTION,
        /// Quiet mode from the CLI: suppress non-essential progress and warning
        /// output.
        QUIET,
        /// The run lowered the rules of [`super::SEMANTIC_REFINABLE_KINDS`] to
        /// `warn` because the type-aware pass was requested and no sidecar was
        /// found. The cap then also wins over the `--fail-on-findings` promotion
        /// of these rules. Set only by [`ResolvedConfig::cap_semantic_refinable_rules`].
        SEMANTIC_REFINABLE_CAPPED,
        /// When true, entry-point exports are subject to `unused-export`
        /// detection instead of being auto-credited as used.
        INCLUDE_ENTRY_EXPORTS,
        /// When true, the report keeps the export, member and namespace-escape
        /// findings of an unused file. When false, the rule pass hides them.
        SHOW_CASCADE,
        /// When true, drop Nuxt convention entry-pattern fallbacks that
        /// `nuxt.config` does not explicitly declare; auto-import graph edges are
        /// synthesized regardless.
        AUTO_IMPORTS,
        /// When true, credit an exported type-only namespace when a same-name
        /// value export in the same file is used.
        CREDIT_MERGED_NAMESPACES,
        /// When true, a source file that did not parse cleanly fails the run
        /// through the `parse-error` gate. The CLI flag `--fail-on-parse-error`
        /// arms the same gate.
        FAIL_ON_PARSE_ERROR,
        /// When true, this is a single-run CLI session backed by a fresh file
        /// walk. The session skips in-memory parse fingerprint tracking when
        /// no warm store is installed, and unused-file detection skips
        /// re-statting freshly discovered paths.
        FRESH_DISCOVERY,
    }
}

/// Fully resolved configuration with all globs pre-compiled.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    /// Project root every analysis path resolves against.
    pub root: PathBuf,
    /// Base of paths written to the loaded config.
    pub config_root: Option<PathBuf>,
    /// Manual entry-point globs from the `entry` config key, matched against
    /// discovered files on top of plugin- and manifest-derived entries.
    pub entry_patterns: Vec<String>,
    /// Support entry-point globs from the `supportEntry` config key. In
    /// production mode, a file that only these globs match takes no part in
    /// the analysis.
    pub support_entry_patterns: Vec<String>,
    /// Compiled union of user `ignorePatterns` and the built-in default
    /// ignores (`node_modules`, `dist`, minified bundles, ...); matching files
    /// are excluded from discovery entirely, unless a `!` entry in
    /// `ignorePatterns` lifts them (issue #2940).
    pub ignore_patterns: IgnorePatternSet,
    /// Compiled `ignoreWorkspaces` matcher and bound ignored-workspace root
    /// index; matching workspaces are left out of workspace discovery, file
    /// discovery, and the module graph.
    pub ignore_workspaces: IgnoreWorkspacesMatcher,
    /// How many globs at the FRONT of [`Self::ignore_patterns`] came from the
    /// user's `ignorePatterns` (the `!` exceptions are not globs of this
    /// union and do not count). The rest, in order, are
    /// [`DEFAULT_IGNORE_PATTERNS`].
    ///
    /// Source discovery needs the split to answer "which pattern removed this
    /// file": a match index below this count is the project's own explicit
    /// choice and is reported nowhere, while an index at or above it names a
    /// built-in the user never asked for (issue #2638).
    pub user_ignore_pattern_count: usize,
    /// Which [`Self::entry_patterns`] matched a file that no other runtime
    /// entry source declares, in the latest entry point discovery (issue
    /// #3824).
    pub entry_pattern_effect: EntryEffectRecord,
    /// Which `circularDependencies.allow` entries matched a cycle in the
    /// latest cycle detection (issue #4623).
    pub circular_dependencies_allow_effect: EntryEffectRecord,
    /// The workspace diagnostics that the stages of this run recorded.
    /// Clones of the config share them, and a new resolution starts empty.
    pub diagnostics: crate::RunDiagnostics,
    /// Which entries of the ignore lists, the `overrides` globs and the entry
    /// pattern lists matched a file or an export in the latest dead-code pass
    /// (issues #5167, #5227 and #8147).
    pub ignore_list_effect: super::IgnoreListEffect,
    /// Post-analysis finding-path matcher built from `ignoreFindings`; hides
    /// findings without removing files from the module graph.
    pub ignore_findings: FindingIgnoreMatcher,
    /// Output format for this run, passed through from the CLI at resolve time.
    pub output: OutputFormat,
    /// Cache directory: `cache.dir` resolved against the root, or the default
    /// `<root>/.fallow`.
    pub cache_dir: PathBuf,
    /// Worker-thread count, passed through from the CLI at resolve time.
    pub threads: usize,
    /// Cache policy, analysis modes and requests for extracted facts.
    pub runtime: ResolvedConfigFlags,
    /// Extraction-cache size ceiling in megabytes (`None` = no ceiling), from
    /// the CLI override, `FALLOW_CACHE_MAX_SIZE`, or `cache.maxSizeMb`.
    pub cache_max_size_mb: Option<u32>,
    /// Hash over extraction-affecting config (the sorted external plugin
    /// names), mixed into cache keys so plugin changes invalidate cached
    /// extractions instead of serving stale results.
    pub cache_config_hash: u64,
    /// Package-relative Markdown declarations from active plugins.
    pub markdown_sources: crate::MarkdownSources,
    /// Optional facts collected for this run. Immutable after session creation.
    pub extraction_mode: fallow_types::shared_state::ExtractionMode,
    /// Exact global root/slot pairs omitted from the inventory.
    pub shared_state_allowlist: Vec<[String; 2]>,
    /// Package names and package-name globs excluded from both
    /// unused-dependency and unlisted-dependency detection.
    pub ignore_dependencies: IgnoreDependencyMatcher,
    /// Binary names and name globs that the `unlisted-binary` rule does
    /// not report.
    pub ignore_binaries: IgnoreDependencyMatcher,
    /// Compiled `workspaces.settings`: per-workspace `ignoreDependencies`
    /// and `includeEntryExports`, bound to the workspaces of each pass.
    pub workspace_settings: super::ResolvedWorkspaceSettings,
    /// Command names whose file arguments do not become entry points; `*`
    /// matches every command.
    pub ignore_command_entries: Vec<String>,
    /// Compiled globs matched against raw import specifiers (not filesystem
    /// paths) whose `unresolved-import` findings are suppressed.
    pub ignore_unresolved_imports: Vec<PathMatcher>,
    /// Raw `ignoreExports` rules as configured, kept alongside the compiled
    /// form for surfaces that need the original glob text (config editing,
    /// diagnostics).
    pub ignore_export_rules: Vec<IgnoreExportRule>,
    /// `ignoreExports` rules with their file globs pre-compiled for matching.
    pub compiled_ignore_exports: Vec<CompiledIgnoreExportRule>,
    /// `ignoreCatalogReferences` rules with consumer globs pre-compiled.
    pub compiled_ignore_catalog_references: Vec<CompiledIgnoreCatalogReferenceRule>,
    /// `ignoreDependencyOverrides` rules ready for matching.
    pub compiled_ignore_dependency_overrides: Vec<CompiledIgnoreDependencyOverrideRule>,
    /// Same-file uses to ignore for unused and test-only exports.
    pub ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig,
    /// JSDoc visibility tags that keep an export out of `unused-export`.
    pub keep_export_tags: super::KeepExportTags,
    /// Class-member names, globs, or heritage-scoped rules treated as
    /// framework-used and exempt from `unused-class-member`.
    pub used_class_members: Vec<UsedClassMemberRule>,
    /// Decorator names stripped of the automatic `unused-class-member`
    /// exemption that decorated members otherwise receive.
    pub ignore_decorators: Vec<String>,
    /// Compiled regex matched against each declared component prop's local
    /// destructure binding name; a matching prop is exempted from
    /// `unused-component-prop`. `None` when `unusedComponentProps.ignorePattern`
    /// is unset. Compiled from the validated raw pattern in [`Self::resolve`].
    pub unused_component_props_ignore: Option<regex::Regex>,
    /// Compiled `health.tailwindIgnorePatterns` matched against normalized
    /// Tailwind arbitrary-value tokens before findings and analytics are built.
    pub tailwind_ignore_patterns: Vec<regex::Regex>,
    /// Options for the `circular-dependency` rule, passed through unchanged.
    pub circular_dependencies: super::CircularDependenciesConfig,
    /// Effect library options, passed through unchanged.
    pub effect: super::EffectConfig,
    /// Options for the `test-only-export` rule.
    pub test_only_exports: super::TestOnlyExportsConfig,
    /// Options for the `low-signal-test` rule, passed through unchanged.
    pub low_signal_tests: super::LowSignalTestsConfig,
    /// Clone-detection settings, passed through unchanged.
    pub duplication: DuplicationConfig,
    /// Explicit similar-code candidate settings, passed through unchanged.
    pub similar_code: SimilarCodeConfig,
    /// Explicit mutation-testing settings, passed through unchanged.
    pub mutation: MutationConfig,
    /// Health and complexity thresholds, passed through unchanged.
    pub health: HealthConfig,
    /// TypeScript semantic-analysis opt-in, passed through unchanged.
    pub type_aware: TypeAwareConfig,
    /// Per-rule severities with production-mode adjustments applied: when
    /// [`Self::production`] is set, `unused-dev-dependency` and
    /// `unused-optional-dependency` are forced to `off`.
    pub rules: RulesConfig,
    /// Resolved architecture boundaries: preset expanded (honoring the
    /// tsconfig `rootDir`), auto-discovered zones added, and rules validated.
    pub boundaries: ResolvedBoundaryConfig,
    /// Rule packs loaded from the `rulePacks` config key, in config order.
    /// Validated at config load (`load_rule_packs` is also the validation
    /// gate in the CLI and programmatic entry points); a pack that fails to
    /// load here is skipped with a `tracing::error!` as defense in depth.
    pub rule_packs: Vec<crate::rule_pack::RulePackDef>,
    /// Source paths from the `rulePacks` config key, index-aligned with
    /// [`Self::rule_packs`] when every configured pack loaded successfully.
    pub rule_pack_sources: Vec<PathBuf>,
    /// Top-level `bannedDependencies` rules.
    pub banned_dependencies: super::BannedDependenciesConfig,
    /// The `production.ignore` globs: project-root-relative paths that
    /// discovery drops only when [`Self::production`] is set.
    pub production_ignore: Vec<String>,
    /// Source files dropped only by production exclusions that matched a
    /// policy `files` glob, recorded by source discovery.
    pub production_excluded_files: super::ProductionExcludedFiles,
    /// External plugin definitions: inline `framework` entries plus those
    /// discovered from `plugins` paths, `.fallow/plugins/`, and root
    /// `fallow-plugin-*` files (first occurrence of a name wins).
    pub external_plugins: Vec<ExternalPluginDef>,
    /// Globs for files loaded dynamically at runtime; matching files are
    /// seeded as entry points so they stay reachable.
    pub dynamically_loaded: Vec<String>,
    /// OpenAPI contract-consumer credit rules with pre-compiled handler matchers.
    pub contract_consumers: Vec<super::ResolvedContractConsumer>,
    /// Template extensions from `markupExtensions`, in addition to
    /// [`super::DEFAULT_MARKUP_EXTENSIONS`]: normalized, sorted, and
    /// deduplicated. Their files count as CSS class references only.
    pub markup_extensions: Vec<String>,
    /// Per-file severity overrides with globs pre-compiled, in config order.
    pub overrides: Vec<ResolvedOverride>,
    /// Authored Git baseline refs keyed by workspace root; validated against
    /// discovered packages when an analysis requests package-scoped changes.
    pub workspace_changed_since: BTreeMap<String, String>,
    /// Workspace package root globs from `workspaces.patterns`, added to the
    /// patterns that the manifests declare.
    pub workspace_patterns: Vec<String>,
    /// In-repo `fallow audit` defaults, passed through unchanged.
    pub audit: super::AuditConfig,
    /// Configured CODEOWNERS path override; `None` probes the standard
    /// locations.
    pub codeowners: Option<String>,
    /// Workspace package names (or globs over them) whose public API is
    /// treated as externally consumed, making their export surface a
    /// reachability root.
    pub public_packages: Vec<String>,
    /// Feature-flag detection settings, passed through unchanged.
    pub flags: FlagsConfig,
    /// Security catalogue scoping with `requestReceivers` normalized
    /// (trimmed, lowercased, deduplicated).
    pub security: SecurityConfig,
    /// `fallow fix` behavior settings, passed through unchanged.
    pub fix: super::FixConfig,
    /// Module-resolver settings (extra `exports` conditions), passed through
    /// unchanged.
    pub resolve: ResolveConfig,
    /// Source files strictly larger than this many bytes are skipped at
    /// discovery (never read, parsed, or analyzed), guarding against the
    /// out-of-memory blowup a single multi-MB generated/vendored/bundled file
    /// causes (issue #1086). `None` means no limit. Declaration files
    /// (`.d.ts`/`.d.mts`/`.d.cts`) are exempt regardless of size because they
    /// are reachability roots for global types. Defaults to
    /// [`DEFAULT_MAX_FILE_SIZE_MB`] MB; the CLI overrides it post-resolve from
    /// `--max-file-size` / `FALLOW_MAX_FILE_SIZE` (`0` = unlimited).
    pub max_file_size_bytes: Option<u64>,
    /// Which revision this analysis pass describes. Always
    /// [`AnalysisSnapshot::Current`] out of [`FallowConfig::resolve`]; the CLI
    /// sets [`AnalysisSnapshot::Base`] post-resolve for the isolated
    /// `audit --base` pass so diagnostics can name the base revision.
    pub analysis_snapshot: AnalysisSnapshot,
    /// Code-config evaluation state when loaded from `fallow.config.{ts,mts,js,mjs}`.
    pub code: Option<super::CodeConfigState>,
    /// A stable hash of the config that decides which dead-code findings a
    /// run reports: the merged user config after `extends`, without the keys
    /// that only shape other commands or output, plus the loaded external
    /// plugin and rule pack definitions. It holds no path of this machine,
    /// so two checkouts of one commit give the same value. Settings that a
    /// surface changes after resolution (for example `--include-entry-exports`)
    /// are not in it; the analysis fingerprint adds them.
    pub detection_config_digest: String,
}

/// Top-level config keys that do not change which dead-code findings a run
/// reports. The detection digest leaves them out, so a health threshold or a
/// cache setting does not change the analysis fingerprint.
const NON_DETECTION_CONFIG_KEYS: &[&str] = &[
    "minimumVersion",
    "duplication",
    "similarCode",
    "mutation",
    "health",
    "markupExtensions",
    "security",
    "fix",
    "codeowners",
    "regression",
    "audit",
    "baselines",
    "failOnParseError",
    "cache",
];

/// The JSON text of `value` with every object key sorted, so a map field
/// gives the same bytes whatever its insertion order.
fn canonical_json(mut value: serde_json::Value) -> String {
    value.sort_all_objects();
    value.to_string()
}

fn canonical_json_string<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value).map_or_default(canonical_json)
}

/// The canonical JSON of the detection-affecting user config keys.
fn detection_config_json(config: &FallowConfig) -> String {
    let mut value = serde_json::to_value(config).unwrap_or_default();
    if let serde_json::Value::Object(map) = &mut value {
        for key in NON_DETECTION_CONFIG_KEYS {
            map.shift_remove(*key);
        }
    }
    canonical_json(value)
}

/// Default per-file size ceiling (in megabytes) for source discovery. A value
/// chosen so hand-written source effectively never reaches it while generated
/// API clients, vendored bundles, and minified blobs do. See issue #1086.
pub const DEFAULT_MAX_FILE_SIZE_MB: u32 = 5;

/// [`DEFAULT_MAX_FILE_SIZE_MB`] expressed in bytes.
pub const DEFAULT_MAX_FILE_SIZE_BYTES: u64 = DEFAULT_MAX_FILE_SIZE_MB as u64 * 1024 * 1024;

/// Convert a user-supplied megabyte ceiling into the byte limit stored on
/// [`ResolvedConfig::max_file_size_bytes`]. `Some(0)` means "no limit"
/// (`None`); any other `Some(n)` is `n` MB in bytes; `None` (unset) keeps the
/// built-in [`DEFAULT_MAX_FILE_SIZE_BYTES`].
#[must_use]
pub fn resolve_max_file_size_bytes(max_file_size_mb: Option<u32>) -> Option<u64> {
    match max_file_size_mb {
        None => Some(DEFAULT_MAX_FILE_SIZE_BYTES),
        Some(0) => None,
        Some(mb) => Some(u64::from(mb) * 1024 * 1024),
    }
}

/// Hash the extraction-affecting configuration a persisted cache is keyed on:
/// the external plugin names and the user flag patterns, which the parse
/// applies. Built-in-only flag patterns add nothing, so a config without a
/// `flags` section keeps the hash it had before flag patterns joined it.
///
/// Public because a run is not the only thing that needs it: `fallow doctor`
/// inspects the cache without running an analysis, and it resolves config with
/// caching disabled, which zeroes the stored hash. Comparing against that zero
/// reported every healthy cache as config drift.
#[must_use]
pub fn cache_config_hash(external_plugins: &[ExternalPluginDef], flags: &FlagsConfig) -> u64 {
    let mut names: Vec<&str> = external_plugins.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    for name in names {
        hash_str(&mut hasher, name);
    }
    let patterns = flags.patterns();
    if !patterns.is_builtin_only() {
        hasher.update(b"\0flags");
        hasher.update(&(patterns.sdk_patterns.len() as u64).to_le_bytes());
        for (function, name_arg, provider) in &patterns.sdk_patterns {
            hash_str(&mut hasher, function);
            hasher.update(&(*name_arg as u64).to_le_bytes());
            hash_str(&mut hasher, provider);
        }
        hasher.update(&(patterns.env_prefixes.len() as u64).to_le_bytes());
        for prefix in &patterns.env_prefixes {
            hash_str(&mut hasher, prefix);
        }
        hasher.update(&[u8::from(patterns.config_object_heuristics)]);
    }
    hasher.digest()
}

fn hash_str(hasher: &mut xxhash_rust::xxh3::Xxh3, value: &str) {
    hasher.update(&(value.len() as u32).to_le_bytes());
    hasher.update(value.as_bytes());
}

/// Environment variable that moves the persistent analysis cache.
pub const CACHE_DIR_ENV: &str = "FALLOW_CACHE_DIR";

/// Parse a raw `FALLOW_CACHE_DIR` value. An empty value is no override.
#[must_use]
pub fn cache_dir_from_env_value(raw: OsString) -> Option<PathBuf> {
    Some(PathBuf::from(raw)).filter(|path| !path.as_os_str().is_empty())
}

/// Environment variable that caps the extraction cache size in megabytes.
/// It is not a CLI flag because the cap is a platform or CI concern, not an
/// analysis input (ADR-009).
pub const CACHE_MAX_SIZE_ENV: &str = "FALLOW_CACHE_MAX_SIZE";

/// Read `FALLOW_CACHE_MAX_SIZE` from the process environment. It wins over
/// `cache.maxSizeMb` on every host, like `FALLOW_CACHE_DIR` wins over
/// `cache.dir`.
#[must_use]
pub fn cache_max_size_env_override() -> Option<u32> {
    std::env::var_os(CACHE_MAX_SIZE_ENV)
        .as_deref()
        .and_then(cache_max_size_from_env_value)
}

/// Parse a raw `FALLOW_CACHE_MAX_SIZE` value. Only a positive whole number of
/// megabytes is an override.
#[must_use]
pub fn cache_max_size_from_env_value(raw: &OsStr) -> Option<u32> {
    raw.to_str()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|mb| *mb > 0)
}

/// Environment variable that turns `workspaces.changedSince` off for every
/// run of a process, like `--no-package-baselines` does for one run. A CI job
/// that saves or gates a whole-project baseline sets it once.
pub const PACKAGE_BASELINES_ENV: &str = "FALLOW_PACKAGE_BASELINES";

/// Whether a raw `FALLOW_PACKAGE_BASELINES` value turns the package map off.
/// `false`, `0`, `no` and `off` do, in any case. Every other value keeps the
/// map, so a typo never widens a run.
#[must_use]
pub fn package_baselines_disabled_by_env_value(raw: &OsStr) -> bool {
    raw.to_str().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "false" | "0" | "no" | "off"
        )
    })
}

/// The cache directory for the `cache.dir` value of a config file.
///
/// A config file can come from the analyzed repository, so its `cache.dir`
/// must stay below the project root. An absolute path or a `..` path that
/// leaves the root, the root itself, and a path in `.git` are ignored with a
/// warning, and the
/// default `<root>/.fallow` is used. A kept path has its `..` parts resolved.
/// `FALLOW_CACHE_DIR` can still move the cache to any directory.
#[must_use]
pub fn config_cache_dir(root: &Path, configured: Option<PathBuf>) -> PathBuf {
    let default = root.join(".fallow");
    let Some(configured) = configured else {
        return default;
    };
    let absolute = |path: &Path| {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        fallow_io::path_guard::lexically_normalized(&path)
    };
    let dir = resolve_cache_dir(root, Some(configured.clone()));
    // The check uses absolute paths, so a relative root such as `.` cannot
    // accept every path. The result keeps the form of the caller's root.
    let relative = absolute(&dir)
        .strip_prefix(absolute(root))
        .map(Path::to_path_buf)
        .ok();
    if let Some(relative) = relative
        && relative.components().next().is_some()
        && !relative.components().any(|part| {
            // Git metadata in any case. Windows drops trailing dots and
            // spaces from a name, so `.git.` and `.git ` name `.git` there.
            // A `:` names an NTFS stream (`.git::$INDEX_ALLOCATION`), and
            // `GIT~1` is the 8.3 short name of `.git`. A name that is not
            // UTF-8 is refused too. The rule is the same on every platform.
            part.as_os_str().to_str().is_none_or(|name| {
                let trimmed = name.trim_end_matches(['.', ' ']);
                let short_name = trimmed
                    .get(..4)
                    .is_some_and(|head| head.eq_ignore_ascii_case("git~"))
                    && trimmed.len() > 4
                    && trimmed[4..].bytes().all(|byte| byte.is_ascii_digit());
                trimmed.eq_ignore_ascii_case(".git") || name.contains(':') || short_name
            })
        })
    {
        return root.join(relative);
    }
    if let Some(files) = super::outside_value_files(root, "cache.dir", &configured) {
        tracing::warn!(
            "ignoring cache.dir from a config file outside the project ({files}): it must be a directory inside the project; set {CACHE_DIR_ENV} to put the cache outside the project. The text of a file outside the project is not shown"
        );
        return default;
    }
    tracing::warn!(
        "ignoring cache.dir `{}` from the config file: it must be a directory inside the project; set {CACHE_DIR_ENV} to put the cache outside the project",
        configured.display()
    );
    default
}

fn resolve_cache_dir(root: &Path, configured: Option<PathBuf>) -> PathBuf {
    let Some(dir) = configured else {
        return root.join(".fallow");
    };
    if dir.is_absolute() {
        dir
    } else {
        root.join(dir)
    }
}

fn cache_dir_is_inside_root(root: &Path, cache_dir: &Path) -> bool {
    if cache_dir.starts_with(root) {
        return true;
    }
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let canonical_cache =
        dunce::canonicalize(cache_dir).unwrap_or_else(|_| cache_dir.to_path_buf());
    canonical_cache.starts_with(&canonical_root)
}

/// Name of the subdirectory that one project root owns inside a shared cache
/// directory: the root's folder name for a reader, then a hash of the full
/// root path, so two roots with the same folder name stay apart.
fn per_root_cache_subdir(root: &Path) -> String {
    let path = root.to_string_lossy().replace('\\', "/");
    let hash = xxhash_rust::xxh3::xxh3_64(path.as_bytes());
    let name: String = root
        .file_name()
        .map_or_default(|name| name.to_string_lossy())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        format!("{hash:016x}")
    } else {
        format!("{name}-{hash:016x}")
    }
}

/// Built-in discovery ignore patterns, unioned into
/// [`ResolvedConfig::ignore_patterns`] after the user's own `ignorePatterns`.
///
/// Public and ordered because the order IS the index layout of that union:
/// user patterns occupy `0..user_ignore_pattern_count` and these follow, in
/// this order. Source discovery maps a match index back to the pattern text
/// through that layout when it reports which built-in removed a candidate
/// source file (issue #2638), so reordering this list or changing where it is
/// appended changes an output contract.
///
/// A `!` entry in `ignorePatterns` is not part of this union. It is an
/// exception that the ignore set applies after the union, so it can lift a
/// built-in for its own subtree (issue #2940). The `node_modules` and `.git`
/// patterns can never be lifted.
///
/// The root `fallow-viz.html` is the default output file of `fallow viz`.
/// Without this entry, discovery parses the map as an HTML source file on
/// the next run, and the next map shows the map itself.
pub const DEFAULT_IGNORE_PATTERNS: &[&str] = &[
    "**/node_modules/**",
    "**/dist/**",
    "**/build/**",
    "**/.git/**",
    "**/coverage/**",
    "**/*.min.js",
    "**/*.min.mjs",
    "**/*.min.cjs",
    "**/*.bundle.js",
    "fallow-viz.html",
];

fn compile_ignore_unresolved_imports(patterns: &[String]) -> Vec<PathMatcher> {
    patterns
        .iter()
        .filter_map(|pattern| {
            let normalized = super::glob_validation::normalize_path_pattern(pattern);
            let compiled = Glob::new(normalized)
                .map_err(|error| error.to_string())
                .and_then(|glob| try_compile_matcher(&glob).map_err(|error| error.to_string()));
            compiled
                .map_err(|error| {
                    tracing::warn!(
                        "ignoreUnresolvedImports: glob '{pattern}' cannot be compiled and matches no import: {error}"
                    );
                })
                .ok()
        })
        .collect()
}

fn resolve_rules_for_production(mut rules: RulesConfig, production: bool) -> RulesConfig {
    if production {
        rules.unused_dev_dependencies = Severity::Off;
        rules.unused_optional_dependencies = Severity::Off;
    }
    rules
}

fn resolve_boundaries(
    mut boundaries: super::boundaries::BoundaryConfig,
    root: &Path,
) -> ResolvedBoundaryConfig {
    let optional_zones = boundaries.optional_preset_zones();
    super::boundaries::expand_boundary_preset(&mut boundaries, root);
    let logical_groups = boundaries.expand_auto_discover(root);
    let mut resolved = boundaries.resolve();
    resolved.logical_groups = logical_groups;
    resolved.optional_zones = optional_zones;
    resolved
}

fn compile_overrides(overrides: Vec<ConfigOverride>) -> Vec<ResolvedOverride> {
    overrides
        .into_iter()
        .filter_map(|override_entry| {
            let matchers: Vec<crate::PathMatcher> = override_entry
                .files
                .iter()
                .filter_map(|pattern| compile_config_matcher(pattern, "overrides[].files"))
                .collect();
            if matchers.is_empty() {
                None
            } else {
                Some(ResolvedOverride {
                    files: override_entry.files,
                    matchers,
                    rules: override_entry.rules,
                })
            }
        })
        .collect()
}

/// Compile `ignoreExports` file globs into matchers paired with export names.
fn compile_ignore_export_rules(rules: &[IgnoreExportRule]) -> Vec<CompiledIgnoreExportRule> {
    rules
        .iter()
        .filter_map(|rule| {
            Some(CompiledIgnoreExportRule {
                matcher: compile_config_matcher(&rule.file, "ignoreExports[].file")?,
                exports: rule.exports.clone(),
            })
        })
        .collect()
}

/// Compile `ignoreCatalogReferences` rules, pre-compiling the consumer glob.
/// A rule whose consumer glob does not compile is left out, so it cannot
/// widen to every consumer.
fn compile_ignore_catalog_reference_rules(
    rules: &[IgnoreCatalogReferenceRule],
) -> Vec<CompiledIgnoreCatalogReferenceRule> {
    rules
        .iter()
        .filter_map(|rule| {
            let consumer_matcher = match rule.consumer.as_deref() {
                Some(pattern) => Some(compile_config_matcher(
                    pattern,
                    "ignoreCatalogReferences[].consumer",
                )?),
                None => None,
            };
            Some(CompiledIgnoreCatalogReferenceRule {
                package: rule.package.clone(),
                catalog: rule.catalog.clone(),
                consumer_matcher,
            })
        })
        .collect()
}

/// Convert `ignoreDependencyOverrides` rules into their match-ready form.
fn compile_ignore_dependency_override_rules(
    rules: &[IgnoreDependencyOverrideRule],
) -> Vec<CompiledIgnoreDependencyOverrideRule> {
    rules
        .iter()
        .map(|rule| CompiledIgnoreDependencyOverrideRule {
            package: rule.package.clone(),
            source: rule.source.clone(),
        })
        .collect()
}

struct CompiledIgnoreSettings {
    patterns: IgnorePatternSet,
    user_pattern_count: usize,
    workspaces: IgnoreWorkspacesMatcher,
    findings: FindingIgnoreMatcher,
    unresolved_imports: Vec<PathMatcher>,
    exports: Vec<CompiledIgnoreExportRule>,
    catalog_references: Vec<CompiledIgnoreCatalogReferenceRule>,
    dependency_overrides: Vec<CompiledIgnoreDependencyOverrideRule>,
}

fn compile_ignore_settings(config: &FallowConfig) -> CompiledIgnoreSettings {
    let (patterns, user_pattern_count) = compile_ignore_patterns(&config.ignore_patterns);
    CompiledIgnoreSettings {
        patterns,
        user_pattern_count,
        workspaces: IgnoreWorkspacesMatcher::compile(&config.ignore_workspaces),
        findings: FindingIgnoreMatcher::compile(&config.ignore_findings),
        unresolved_imports: compile_ignore_unresolved_imports(&config.ignore_unresolved_imports),
        exports: compile_ignore_export_rules(&config.ignore_exports),
        catalog_references: compile_ignore_catalog_reference_rules(
            &config.ignore_catalog_references,
        ),
        dependency_overrides: compile_ignore_dependency_override_rules(
            &config.ignore_dependency_overrides,
        ),
    }
}

struct ResolvedPluginSettings {
    external_plugins: Vec<ExternalPluginDef>,
    rule_packs: Vec<crate::rule_pack::RulePackDef>,
    rule_pack_sources: Vec<PathBuf>,
}

/// The digest of the detection config plus the external plugins (sorted by
/// name), the rule packs, and (only when present) the code custom-rule digest.
fn detection_config_digest(
    root: &Path,
    config_json: &str,
    plugins: &ResolvedPluginSettings,
    code: Option<&super::CodeConfigState>,
) -> String {
    let plugins_json = canonical_json_string(&sorted_by_name(&plugins.external_plugins));
    let packs_json = canonical_json_string(&plugins.rule_packs);
    match code.and_then(|state| state.code_digest(root)) {
        Some(digest) => fallow_types::identity::fnv1a64_parts(&[
            "config",
            config_json,
            &plugins_json,
            &packs_json,
            "code-rules",
            &digest,
        ]),
        None => fallow_types::identity::fnv1a64_parts(&[
            "config",
            config_json,
            &plugins_json,
            &packs_json,
        ]),
    }
}

fn resolve_plugin_settings(
    root: &Path,
    rule_pack_root: &Path,
    configured_plugins: &[String],
    framework: Vec<ExternalPluginDef>,
    rule_packs: &[crate::rule_pack::RulePackRef],
) -> ResolvedPluginSettings {
    let external_plugins = resolve_external_plugins(root, configured_plugins, framework);

    let configured_rule_packs = rule_packs;
    let rule_packs = crate::rule_pack::load_rule_packs(rule_pack_root, configured_rule_packs)
        .unwrap_or_else(|errors| {
            for error in &errors {
                tracing::error!("invalid rule pack: {error}");
            }
            Vec::new()
        });
    let rule_pack_sources = if rule_packs.len() == configured_rule_packs.len() {
        configured_rule_packs
            .iter()
            .map(|entry| PathBuf::from(entry.source_label()))
            .collect()
    } else {
        Vec::new()
    };

    ResolvedPluginSettings {
        external_plugins,
        rule_packs,
        rule_pack_sources,
    }
}

struct ResolvedCacheSettings {
    dir: PathBuf,
    max_size_mb: Option<u32>,
    config_hash: u64,
}

struct ResolvedProductionRules {
    production: bool,
    ignore: Vec<String>,
    rules: RulesConfig,
}

fn resolve_production_rules(
    production_config: &ProductionConfig,
    rules: RulesConfig,
) -> ResolvedProductionRules {
    let production = production_config.global();
    ResolvedProductionRules {
        production,
        ignore: production_config.ignore().to_vec(),
        rules: resolve_rules_for_production(rules, production),
    }
}

fn resolve_cache_settings(
    root: &Path,
    cache: CacheConfig,
    override_max_size_mb: Option<u32>,
    no_cache: bool,
    config_hash: impl FnOnce() -> u64,
) -> ResolvedCacheSettings {
    ResolvedCacheSettings {
        dir: config_cache_dir(root, cache.dir),
        max_size_mb: override_max_size_mb.or(cache.max_size_mb),
        config_hash: if no_cache { 0 } else { config_hash() },
    }
}

fn normalize_security_config(security: SecurityConfig) -> SecurityConfig {
    SecurityConfig {
        request_receivers: security.normalized_request_receivers(),
        ..security
    }
}

struct ResolvedPathPolicySettings {
    boundaries: ResolvedBoundaryConfig,
    overrides: Vec<ResolvedOverride>,
}

fn resolve_path_policy_settings(
    boundaries: BoundaryConfig,
    overrides: Vec<ConfigOverride>,
    root: &Path,
) -> ResolvedPathPolicySettings {
    ResolvedPathPolicySettings {
        boundaries: resolve_boundaries(boundaries, root),
        overrides: compile_overrides(overrides),
    }
}

fn compile_unused_component_props_ignore(
    config: &UnusedComponentPropsConfig,
) -> Option<regex::Regex> {
    config.ignore_pattern.as_deref().and_then(|pattern| {
        match crate::compile_config_regex(pattern) {
            Ok(re) => Some(re),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "ignoring invalid unusedComponentProps.ignorePattern; this config was \
                     not validated through FallowConfig::load"
                );
                None
            }
        }
    })
}

fn compile_tailwind_ignores(health: &HealthConfig) -> Vec<regex::Regex> {
    health
        .tailwind_ignore_patterns
        .iter()
        .filter_map(|pattern| match crate::compile_config_regex(pattern) {
            Ok(re) => Some(re),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "ignoring invalid health.tailwindIgnorePatterns entry; this config was \
                     not validated through FallowConfig::load"
                );
                None
            }
        })
        .collect()
}

/// Split `workspaces` into its patterns, its per-package baselines and its
/// compiled per-workspace settings.
fn resolve_workspace_settings(
    workspaces: Option<crate::WorkspaceConfig>,
) -> (
    Vec<String>,
    BTreeMap<String, String>,
    super::ResolvedWorkspaceSettings,
) {
    workspaces.map_or_default(|workspaces| {
        (
            workspaces.patterns,
            workspaces.changed_since,
            super::ResolvedWorkspaceSettings::compile(&workspaces.settings),
        )
    })
}

impl FallowConfig {
    /// Resolve into a fully resolved config with compiled globs.
    #[expect(
        clippy::too_many_arguments,
        reason = "public cross-crate API: ResolvedConfig builder whose runtime-override parameters (root, output, threads, no_cache, quiet, cache_max_size_mb) are an established stable signature; bundling them would break callers"
    )]
    pub fn resolve(
        self,
        root: PathBuf,
        output: OutputFormat,
        threads: usize,
        no_cache: bool,
        quiet: bool,
        cache_max_size_mb: Option<u32>,
    ) -> ResolvedConfig {
        self.resolve_inner(
            root,
            None,
            output,
            threads,
            no_cache,
            quiet,
            cache_max_size_mb,
        )
    }

    /// Resolve into a fully resolved config, reading `rulePacks` from
    /// `rule_pack_root` instead of `root`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors FallowConfig::resolve with one extra root for rule packs"
    )]
    pub fn resolve_with_rule_pack_root(
        self,
        root: PathBuf,
        rule_pack_root: &Path,
        output: OutputFormat,
        threads: usize,
        no_cache: bool,
        quiet: bool,
        cache_max_size_mb: Option<u32>,
    ) -> ResolvedConfig {
        self.resolve_inner(
            root,
            Some(rule_pack_root),
            output,
            threads,
            no_cache,
            quiet,
            cache_max_size_mb,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared implementation of FallowConfig::resolve and resolve_with_rule_pack_root"
    )]
    fn resolve_inner(
        mut self,
        root: PathBuf,
        rule_pack_root: Option<&Path>,
        output: OutputFormat,
        threads: usize,
        no_cache: bool,
        quiet: bool,
        cache_max_size_mb: Option<u32>,
    ) -> ResolvedConfig {
        let compiled_ignores = compile_ignore_settings(&self);
        let config_json = detection_config_json(&self);
        let plugins = self.resolve_plugins(&root, rule_pack_root);
        let production_rules = resolve_production_rules(&self.production, self.rules);
        let cache = resolve_cache_settings(&root, self.cache, cache_max_size_mb, no_cache, || {
            cache_config_hash(&plugins.external_plugins, &self.flags)
        });
        let digest = detection_config_digest(&root, &config_json, &plugins, self.code.as_ref());
        let path_policy = resolve_path_policy_settings(self.boundaries, self.overrides, &root);
        let (workspace_patterns, workspace_changed_since, workspace_settings) =
            resolve_workspace_settings(self.workspaces);

        ResolvedConfig {
            root,
            config_root: self.paths.config_root,
            entry_patterns: self.entry,
            support_entry_patterns: self.support_entry,
            ignore_patterns: compiled_ignores.patterns,
            ignore_workspaces: compiled_ignores.workspaces,
            user_ignore_pattern_count: compiled_ignores.user_pattern_count,
            entry_pattern_effect: EntryEffectRecord::default(),
            circular_dependencies_allow_effect: EntryEffectRecord::default(),
            diagnostics: crate::RunDiagnostics::default(),
            ignore_list_effect: super::IgnoreListEffect::default(),
            ignore_findings: compiled_ignores.findings,
            output,
            cache_dir: cache.dir,
            threads,
            runtime: fallow_types::flag_set!(ResolvedConfigFlags {
                NO_CACHE: no_cache,
                PRODUCTION: production_rules.production,
                QUIET: quiet,
                INCLUDE_ENTRY_EXPORTS: self.include_entry_exports,
                SHOW_CASCADE: self.show_cascade,
                AUTO_IMPORTS: self.auto_imports,
                CREDIT_MERGED_NAMESPACES: self.credit_merged_namespaces,
                FAIL_ON_PARSE_ERROR: self.fail_on_parse_error,
            }),
            cache_max_size_mb: cache.max_size_mb,
            cache_config_hash: cache.config_hash,
            markdown_sources: crate::MarkdownSources::default(),
            extraction_mode: fallow_types::shared_state::ExtractionMode::Standard,
            shared_state_allowlist: self.shared_state_allowlist,
            ignore_dependencies: IgnoreDependencyMatcher::compile(&self.ignore_dependencies),
            ignore_binaries: IgnoreDependencyMatcher::compile(&self.ignore_binaries),
            workspace_settings,
            ignore_command_entries: self.ignore_command_entries,
            ignore_unresolved_imports: compiled_ignores.unresolved_imports,
            ignore_export_rules: self.ignore_exports,
            compiled_ignore_exports: compiled_ignores.exports,
            compiled_ignore_catalog_references: compiled_ignores.catalog_references,
            compiled_ignore_dependency_overrides: compiled_ignores.dependency_overrides,
            ignore_exports_used_in_file: self.ignore_exports_used_in_file,
            keep_export_tags: self.keep_export_tags,
            used_class_members: self.used_class_members,
            ignore_decorators: self.ignore_decorators,
            unused_component_props_ignore: compile_unused_component_props_ignore(
                &self.unused_component_props,
            ),
            tailwind_ignore_patterns: compile_tailwind_ignores(&self.health),
            circular_dependencies: self.circular_dependencies,
            effect: self.effect,
            test_only_exports: self.test_only_exports,
            low_signal_tests: self.low_signal_tests,
            duplication: self.duplication,
            similar_code: self.similar_code,
            mutation: self.mutation,
            health: self.health,
            type_aware: self.type_aware,
            rules: production_rules.rules,
            boundaries: path_policy.boundaries,
            rule_packs: plugins.rule_packs,
            rule_pack_sources: plugins.rule_pack_sources,
            banned_dependencies: self.banned_dependencies,
            production_ignore: production_rules.ignore,
            production_excluded_files: super::ProductionExcludedFiles::default(),
            external_plugins: plugins.external_plugins,
            dynamically_loaded: self.dynamically_loaded,
            contract_consumers: super::ResolvedContractConsumer::compile_all(
                self.contract_consumers,
            ),
            markup_extensions: super::resolve_markup_extensions(&self.markup_extensions),
            overrides: path_policy.overrides,
            workspace_changed_since,
            workspace_patterns,
            audit: self.audit,
            codeowners: self.codeowners,
            public_packages: self.public_packages,
            flags: self.flags,
            security: normalize_security_config(self.security),
            fix: self.fix,
            resolve: self.resolve,
            max_file_size_bytes: Some(DEFAULT_MAX_FILE_SIZE_BYTES),
            analysis_snapshot: AnalysisSnapshot::Current,
            code: self.code,
            detection_config_digest: digest,
        }
    }

    fn resolve_plugins(
        &mut self,
        root: &Path,
        rule_pack_root: Option<&Path>,
    ) -> ResolvedPluginSettings {
        let base = self.config_base(root).to_owned();
        let pack_base = self
            .rule_pack_base(root, rule_pack_root.unwrap_or(root))
            .to_owned();
        let framework = std::mem::take(&mut self.framework);
        resolve_plugin_settings(
            &base,
            &pack_base,
            &self.plugins,
            framework,
            &self.rule_packs,
        )
    }
}

/// The external plugins in name order, for a digest that does not depend on
/// the discovery order.
fn sorted_by_name(plugins: &[ExternalPluginDef]) -> Vec<&ExternalPluginDef> {
    let mut sorted: Vec<&ExternalPluginDef> = plugins.iter().collect();
    sort_rows(&mut sorted, |a, b| a.name.cmp(&b.name));
    sorted
}

/// The mutators that change a decided field after resolution are
/// `#[doc(hidden)]`: the resolver of the engine applies them to each mode
/// entry of a run, and a host reads the result from the run.
impl ResolvedConfig {
    /// Whether this analysis excludes development files.
    #[must_use]
    pub const fn production(&self) -> bool {
        self.runtime.contains(ResolvedConfigFlags::PRODUCTION)
    }

    /// Whether the loaded code config defines at least one custom rule.
    #[must_use]
    pub fn has_custom_rules(&self) -> bool {
        self.code
            .as_ref()
            .is_some_and(|code| !code.manifest.rules.is_empty())
    }

    /// Whether this run bypasses the persistent caches.
    #[must_use]
    pub const fn no_cache(&self) -> bool {
        self.runtime.contains(ResolvedConfigFlags::NO_CACHE)
    }

    /// Whether to suppress progress and optional notices.
    #[must_use]
    pub const fn quiet(&self) -> bool {
        self.runtime.contains(ResolvedConfigFlags::QUIET)
    }

    /// Whether to use framework auto-imports.
    #[must_use]
    pub const fn auto_imports(&self) -> bool {
        self.runtime.contains(ResolvedConfigFlags::AUTO_IMPORTS)
    }

    /// Whether to check the exports of entry points.
    #[must_use]
    pub const fn include_entry_exports(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS)
    }

    /// Whether to report findings inside unused files.
    #[must_use]
    pub const fn show_cascade(&self) -> bool {
        self.runtime.contains(ResolvedConfigFlags::SHOW_CASCADE)
    }

    /// Whether to credit exported type-only namespaces whose same-name value
    /// export in the same file is used.
    #[must_use]
    pub const fn credit_merged_namespaces(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::CREDIT_MERGED_NAMESPACES)
    }

    /// Whether a parse error fails the run.
    #[must_use]
    pub const fn fail_on_parse_error(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::FAIL_ON_PARSE_ERROR)
    }

    /// Lower every `error` rule of [`super::SEMANTIC_REFINABLE_KINDS`] to
    /// `warn`, in the base rules and in each override, for a run whose
    /// type-aware pass found no sidecar. See
    /// [`ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED`].
    pub fn cap_semantic_refinable_rules(&mut self) {
        self.rules.cap_semantic_refinable_at_warn();
        for entry in &mut self.overrides {
            entry.rules.cap_semantic_refinable_at_warn();
        }
        self.runtime = self
            .runtime
            .with(ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED);
    }

    /// Lower the refinable rules of `rules` to `warn` again when the cap of
    /// [`ResolvedConfig::cap_semantic_refinable_rules`] is on. Call it after a
    /// `--fail-on-findings` promotion of `rules`, so the cap wins.
    pub fn apply_semantic_refinable_cap(&self, rules: &mut super::RulesConfig) {
        if self
            .runtime
            .contains(ResolvedConfigFlags::SEMANTIC_REFINABLE_CAPPED)
        {
            rules.cap_semantic_refinable_at_warn();
        }
    }

    /// Turn `includeEntryExports` on in every workspace for this run, the
    /// way the `--include-entry-exports` flag does. It wins over a
    /// `workspaces.settings` value of `false`.
    #[doc(hidden)]
    pub const fn force_include_entry_exports(&mut self) {
        self.runtime = self
            .runtime
            .with(ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
        self.workspace_settings.force_include_entry_exports();
    }

    /// The effective `includeEntryExports` value for the file at `path`.
    #[must_use]
    pub fn include_entry_exports_for(&self, path: &Path) -> bool {
        self.workspace_settings
            .include_entry_exports_for(path, self.include_entry_exports())
    }

    /// Whether `ignoreDependencies` hides the dependency finding for
    /// `package_name` that `path` owns: a `package.json` for an unused
    /// dependency, or the importing file for an unlisted dependency. The
    /// global list applies everywhere; a `workspaces.settings` list applies
    /// in the workspaces that its key selects.
    #[must_use]
    pub fn suppresses_dependency_at(&self, path: &Path, package_name: &str) -> bool {
        self.ignore_dependencies.suppresses(package_name)
            || self
                .workspace_settings
                .suppresses_dependency_at(path, package_name)
    }

    /// Apply a `FALLOW_PACKAGE_BASELINES` value: a false value empties
    /// `workspaces.changedSince`, so no run of the process reads the map.
    #[doc(hidden)]
    pub fn apply_package_baselines_env(&mut self, raw: Option<&OsStr>) {
        if raw.is_some_and(package_baselines_disabled_by_env_value) {
            self.workspace_changed_since.clear();
        }
    }

    /// Replace the resolved cache directory with a host override, such as
    /// `FALLOW_CACHE_DIR`. A relative path resolves from the project root,
    /// the same base as `cache.dir`.
    #[doc(hidden)]
    pub fn override_cache_dir(&mut self, dir: PathBuf) {
        self.cache_dir = resolve_cache_dir(&self.root, Some(dir));
    }

    /// The cache directory with the base that its writes must stay in.
    #[must_use]
    pub fn cache_target(&self) -> fallow_io::path_guard::CacheTarget<'_> {
        fallow_io::path_guard::CacheTarget::new(&self.root, &self.cache_dir)
    }

    /// Give this project root its own subdirectory when the cache directory
    /// is outside the root.
    ///
    /// A host that analyzes more than one root in one process, such as the
    /// language server with a multi-root workspace, calls this. Without it,
    /// the roots write the same `cache.bin` and `graph-cache.bin`, and each
    /// save replaces the cache of the other root. The CLI does not call it,
    /// so a shared CI cache stays valid when the checkout path changes. A
    /// cache directory inside the root already belongs to that root and
    /// stays unchanged.
    #[doc(hidden)]
    pub fn scope_shared_cache_dir_to_root(&mut self) {
        if cache_dir_is_inside_root(&self.root, &self.cache_dir) {
            return;
        }
        self.cache_dir = self.cache_dir.join(per_root_cache_subdir(&self.root));
    }

    /// Resolve the effective rules for a given file path.
    /// Starts with base rules and applies matching overrides in order.
    #[must_use]
    pub fn resolve_rules_for_path(&self, path: &Path) -> RulesConfig {
        if self.overrides.is_empty() {
            return self.rules.clone();
        }

        let mut rules = self.rules.clone();
        for override_entry in self.overrides_for_path(path) {
            rules.apply_partial(&override_entry.rules);
        }
        rules
    }

    /// The severity that the `overrides` entries set for one rule of `path`,
    /// or `None` when no matching entry sets the rule. The last matching
    /// entry that sets the rule wins.
    ///
    /// `resolve_rules_for_path` cannot tell an `off` override from a
    /// top-level `off`. This function can.
    #[must_use]
    pub fn override_severity_for_path(
        &self,
        path: &Path,
        rule: fn(&PartialRulesConfig) -> Option<Severity>,
    ) -> Option<Severity> {
        self.overrides_for_path(path)
            .filter_map(|override_entry| rule(&override_entry.rules))
            .last()
    }

    fn overrides_for_path<'a>(
        &'a self,
        path: &'a Path,
    ) -> impl Iterator<Item = &'a ResolvedOverride> + 'a {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let relative_str = relative.to_string_lossy();
        self.overrides.iter().filter(move |override_entry| {
            override_entry
                .matchers
                .iter()
                .any(|m| m.is_match(relative_str.as_ref()))
        })
    }
}

#[cfg(test)]
#[path = "resolution_tests.rs"]
mod tests;

impl ResolvedConfig {
    /// Whether `relative` (a project-root-relative path) is excluded from
    /// analysis by `ignorePatterns` or by `ignoreWorkspaces`.
    #[must_use]
    pub fn is_path_ignored(&self, relative: &Path) -> bool {
        self.ignore_patterns.is_match(relative)
            || self
                .ignore_workspaces
                .is_ignored_relative_for(&self.root, relative)
    }

    /// Whether the run reads the call facts of the modules: the
    /// `constant-parameter`, `unused-return-key` or `unused-argument-key` rule is on, globally or
    /// in an override, the
    /// `low-signal-test` rule is on with `no-production-reach` active (outside
    /// production mode), a `proof-producer` rule names a `module` factory, or a
    /// section set [`ResolvedConfigFlags::CALL_FACTS_REQUESTED`].
    ///
    /// A run for which this is `false` neither stores nor decodes call facts.
    /// The parse cache records which entries hold them, so a later run that
    /// reads them parses only the files whose entry lacks them.
    #[must_use]
    pub fn reads_call_facts(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::CALL_FACTS_REQUESTED)
            || self.constant_parameters_enabled()
            || self.unused_return_keys_enabled()
            || self.unused_argument_keys_enabled()
            || self.low_signal_no_production_reach_enabled()
            || self.rule_packs.iter().any(|pack| {
                pack.rules
                    .iter()
                    .any(crate::rule_pack::RulePackRule::reads_local_factory_calls)
            })
    }

    /// Whether the run reads the low-signal test facts of the modules: the
    /// `low-signal-test` rule is on, globally or in an override, and the run
    /// analyzes test files.
    ///
    /// A run for which this is `false` does not collect the facts. The parse
    /// cache records which entries hold them.
    #[must_use]
    pub fn reads_test_signals(&self) -> bool {
        !self.production()
            && (self.rules.low_signal_tests != Severity::Off
                || self.low_signal_tests_on_in_override())
    }

    /// Whether the run reads the creates that depend on a read of the same
    /// table: the `missing-unique-constraint` rule is on, globally or in an
    /// override.
    #[must_use]
    pub fn reads_checked_creates(&self) -> bool {
        self.rules.missing_unique_constraints != Severity::Off
            || self.overrides.iter().any(|override_config| {
                override_config
                    .rules
                    .missing_unique_constraints
                    .is_some_and(|severity| severity != Severity::Off)
            })
    }

    /// Whether the `no-production-reach` category of `low-signal-test` runs on
    /// some file. It is not on by default, so a project must list it, or set
    /// the rule, or select it.
    #[must_use]
    pub fn low_signal_no_production_reach_enabled(&self) -> bool {
        if !self.reads_test_signals() {
            return false;
        }
        let Some(listed) = &self.low_signal_tests.categories else {
            return (self.rules.low_signal_tests_configured
                && self.rules.low_signal_tests != Severity::Off)
                || self.low_signal_tests_on_in_override();
        };
        listed
            .iter()
            .any(|category| category == "no-production-reach")
    }

    fn low_signal_tests_on_in_override(&self) -> bool {
        self.overrides.iter().any(|override_config| {
            override_config
                .rules
                .low_signal_tests
                .is_some_and(|severity| severity != Severity::Off)
        })
    }

    /// Whether a rule pack rule reports exported provers or forged proof
    /// types. Such a rule reads the proof facts of each module, so analysis
    /// keeps them.
    #[must_use]
    pub fn reads_proof_facts(&self) -> bool {
        self.rule_packs.iter().any(|pack| {
            pack.rules
                .iter()
                .any(|rule| rule.checks_exported_provers() || rule.checks_proof_forging())
        })
    }

    /// Whether the run reads the feature flag facts of the modules. Only a
    /// surface that reports feature flags sets
    /// [`ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED`]. No rule reads them.
    ///
    /// A run for which this is `false` does not walk the modules for flags.
    /// The parse cache records which entries hold the flag facts.
    #[must_use]
    pub const fn reads_feature_flags(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::FEATURE_FLAGS_REQUESTED)
    }

    /// Whether the run reads the security facts of the modules
    /// (`ModuleInfo::security_sinks` and the related fields): a security rule
    /// is on, globally or in an override, or a section set
    /// [`ResolvedConfigFlags::SECURITY_FACTS_REQUESTED`].
    ///
    /// A run for which this is `false` does not capture the facts. The parse
    /// cache records which entries hold them.
    #[must_use]
    pub fn reads_security_facts(&self) -> bool {
        self.runtime
            .contains(ResolvedConfigFlags::SECURITY_FACTS_REQUESTED)
            || self.rules.security.enabled()
            || self
                .overrides
                .iter()
                .any(|entry| entry.rules.security.enabled())
    }

    /// Whether the run reads the component contracts of the modules: the
    /// `absent-component-prop`, `absent-component-slot` or
    /// `absent-component-listener` rule is on, globally or in an override.
    ///
    /// A run for which this is `false` does not collect the contracts. The
    /// parse cache records which entries hold them.
    #[must_use]
    pub fn reads_component_contracts(&self) -> bool {
        self.absent_component_props_enabled()
            || self.absent_component_slots_enabled()
            || self.absent_component_listeners_enabled()
    }

    /// Whether the `absent-component-prop` rule is on, globally or in an
    /// override.
    #[must_use]
    pub fn absent_component_props_enabled(&self) -> bool {
        self.rules.absent_component_props != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .absent_component_props
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `absent-component-slot` rule is on, globally or in an
    /// override.
    #[must_use]
    pub fn absent_component_slots_enabled(&self) -> bool {
        self.rules.absent_component_slots != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .absent_component_slots
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `absent-component-listener` rule is on, globally or in an
    /// override.
    #[must_use]
    pub fn absent_component_listeners_enabled(&self) -> bool {
        self.rules.absent_component_listeners != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .absent_component_listeners
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `constant-parameter` rule is on, globally or in an
    /// override. A section that requests the call facts does not turn the
    /// rule on.
    #[must_use]
    pub fn constant_parameters_enabled(&self) -> bool {
        self.rules.constant_parameters != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .constant_parameters
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `unused-return-key` rule is on, globally or in an
    /// override. A section that requests the call facts does not turn the
    /// rule on.
    #[must_use]
    pub fn unused_return_keys_enabled(&self) -> bool {
        self.rules.unused_return_keys != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .unused_return_keys
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `unused-frozen-object-member` rule is on, globally or in
    /// an override.
    #[must_use]
    pub fn unused_frozen_object_members_enabled(&self) -> bool {
        self.rules.unused_frozen_object_members != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .unused_frozen_object_members
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Whether the `unused-argument-key` rule is on, globally or in an
    /// override. A section that requests the call facts does not turn the
    /// rule on.
    #[must_use]
    pub fn unused_argument_keys_enabled(&self) -> bool {
        self.rules.unused_argument_keys != crate::Severity::Off
            || self.overrides.iter().any(|overrides| {
                overrides
                    .rules
                    .unused_argument_keys
                    .is_some_and(|severity| severity != crate::Severity::Off)
            })
    }

    /// Default the opt-in `private-type-leak` rule to `warn` when
    /// `type_aware.enabled` is set, because semantic confirmation makes the
    /// findings trustworthy. An explicit rule in the config always wins, so
    /// `"private-type-leak": "off"` stays off (issue #2170).
    ///
    /// Every surface that runs a type-aware dead-code analysis calls this
    /// after it decides `type_aware.enabled`. A surface that skips it reports
    /// no leaks, so its count differs from the other surfaces (#5321).
    /// `finding_filters_active` is true when the run reports only a selection of
    /// rules that does not hold the leaks: the rule stays off and the
    /// companion does no API-surface work.
    pub fn apply_type_aware_rule_defaults(&mut self, finding_filters_active: bool) {
        if self.type_aware.enabled
            && !finding_filters_active
            && self.rules.private_type_leaks == Severity::Off
            && !self.rules.private_type_leaks_configured
        {
            self.rules.private_type_leaks = Severity::Warn;
        }
    }

    /// Request optional shared-state facts with a distinct cache identity.
    pub fn request_shared_state(&mut self) {
        if self.extraction_mode == fallow_types::shared_state::ExtractionMode::Standard {
            self.extraction_mode = fallow_types::shared_state::ExtractionMode::SharedState;
            // Domain separation preserves the exact normal-mode cache identity.
            const SHARED_STATE_CACHE_DOMAIN: u64 = 0x7368_6172_6564_0001;
            self.cache_config_hash ^= SHARED_STATE_CACHE_DOMAIN;
        }
    }
}
