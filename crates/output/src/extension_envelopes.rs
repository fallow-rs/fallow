//! Reports of the rule-pack commands, `fallow config plugins` and
//! `fallow setup recommend`.

use fallow_types::output_dead_code::PolicyViolationFinding;
use serde::Serialize;

/// One rule of a configured rule pack.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RulePackListRule {
    /// The rule id.
    pub id: String,
    /// The rule kind.
    pub kind: &'static str,
    /// The effective severity.
    pub severity: String,
    /// The callees, specifiers, effects, exports or factories that the rule matches.
    pub patterns: Vec<String>,
    /// The globs of the files that the rule checks. Empty means all files.
    pub files: Vec<String>,
    /// The globs of the files that the rule ignores.
    pub exclude: Vec<String>,
    /// The message of the rule author.
    pub message: Option<String>,
    /// The imported names that a `banned-import` rule still allows.
    #[serde(default, rename = "allowNames", skip_serializing_if = "Vec::is_empty")]
    pub allow_names: Vec<String>,
    /// The files that can produce a proof. Present only for a proof producer rule.
    #[serde(
        default,
        rename = "allowedFiles",
        skip_serializing_if = "Option::is_none"
    )]
    pub allowed_files: Option<Vec<String>>,
    /// The proof kinds that the rule limits. Present only for a proof producer rule.
    #[serde(
        default,
        rename = "proofKinds",
        skip_serializing_if = "Option::is_none"
    )]
    pub proof_kinds: Option<Vec<String>>,
    /// Whether each proof kind has one producer.
    #[serde(
        default,
        rename = "uniqueKinds",
        skip_serializing_if = "Option::is_none"
    )]
    pub unique_kinds: Option<bool>,
    /// Whether the rule needs a known origin for each proof.
    #[serde(
        default,
        rename = "strictProvenance",
        skip_serializing_if = "Option::is_none"
    )]
    pub strict_provenance: Option<bool>,
}

/// One configured rule pack.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RulePackListEntry {
    /// The pack name.
    pub name: String,
    /// The file of the pack.
    pub source: Option<String>,
    /// The description of the pack.
    pub description: Option<String>,
    /// The rules of the pack.
    pub rules: Vec<RulePackListRule>,
}

/// The report of `fallow config rule-pack list`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config rule-pack list --format json")
)]
pub struct RulePackListOutput {
    /// The configured packs.
    pub packs: Vec<RulePackListEntry>,
}

/// One source of a config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ConfigFileEntry {
    /// A local file. Each path is absolute and has `/` separators.
    File {
        /// The path as the config names it.
        path: String,
        /// Each symbolic link that `path` goes through, in the order that the
        /// file system follows them. A link of a directory is also in the list.
        links: Vec<String>,
        /// The file that Fallow reads. It is `path` when `links` is empty and
        /// `path` has no `..`.
        target: String,
    },
    /// An `npm:` entry. When the package is a part of the project and not in
    /// `node_modules`, its config is also in the list as a `file`. The
    /// `package.json` that selects this config is then in the list too.
    Package {
        /// The entry as the config names it.
        source: String,
    },
    /// An `https://` entry.
    Url {
        /// The URL without credentials.
        source: String,
    },
}

/// The report of `fallow config show --files`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config show --files --format json")
)]
pub struct ConfigFilesOutput {
    /// The config file first, then each `extends` target of the chain. Empty
    /// when the project has no config file.
    pub files: Vec<ConfigFileEntry>,
    /// Each path where Fallow looks for a file of the config, finds none, and
    /// then uses another file or the default config. A new file at such a path
    /// changes the config. Each path is absolute and has `/` separators.
    pub absent: Vec<String>,
}

/// The report of `fallow config rule-pack init`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config rule-pack init --format json")
)]
pub struct RulePackInitOutput {
    /// The file that the command created.
    pub pack_path: String,
    /// The template of the pack.
    pub template: String,
    /// The number of rules in the pack.
    pub rules: usize,
    /// Whether the command added the pack to the config.
    pub config_updated: bool,
    /// The config file that names the pack or needs the change.
    pub config_path: Option<String>,
}

/// The number of findings of one tested rule.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RulePackTestRule {
    /// The pack name.
    pub pack: String,
    /// The rule id.
    pub rule_id: String,
    /// The rule kind.
    pub kind: &'static str,
    /// The effective severity.
    pub severity: String,
    /// The number of findings.
    pub findings: usize,
}

/// The report of `fallow config rule-pack test`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config rule-pack test --format json")
)]
pub struct RulePackTestOutput<'a> {
    /// The names of the tested packs.
    pub packs: Vec<String>,
    /// Whether the test enabled `policy-violation`, which the config turns off.
    pub forced_severity: bool,
    /// The result for each rule.
    pub rules: Vec<RulePackTestRule>,
    /// The findings.
    pub findings: &'a [PolicyViolationFinding],
}

/// One entry pattern that a manifest gives.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginCheckSeededEntry {
    /// The entry pattern, relative to the project root.
    pub path: String,
    /// Whether the pattern matches a file on disk.
    pub path_exists: bool,
}

/// One manifest that a plugin rule matched.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginCheckManifest {
    /// The manifest, relative to the project root.
    pub path: String,
    /// Whether the manifest passed the `when` condition.
    pub when_passed: bool,
    /// The entry patterns of the manifest.
    pub seeded: Vec<PluginCheckSeededEntry>,
}

/// One problem of a plugin rule. `kind` decides which other field is present.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginCheckWarning {
    /// The stable code of the problem.
    pub kind: &'static str,
    /// The `manifests` glob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
    /// The field path of the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_path: Option<String>,
    /// The manifest, relative to the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// The entry pattern or template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The limit that the rule exceeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// The result of one `manifestEntries` rule in one package.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginCheckRule {
    /// The `manifests` glob of the rule.
    pub manifests: String,
    /// The manifests that the glob matched.
    pub manifests_matched: Vec<String>,
    /// The result for each manifest.
    pub matched: Vec<PluginCheckManifest>,
    /// The problems of the rule.
    pub warnings: Vec<PluginCheckWarning>,
    /// The workspace package of the rule. Absent for the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
}

/// One external plugin.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginCheckPlugin {
    /// The plugin name.
    pub name: String,
    /// Whether the plugin is active in a package.
    pub active: bool,
    /// What activates the plugin. Present only for an inactive plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_requirement: Option<String>,
    /// The packages with the active plugin. `.` is the project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_in: Option<Vec<String>>,
    /// The result of each `manifestEntries` rule. Present only for an active plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_rules: Option<Vec<PluginCheckRule>>,
}

/// The report of `fallow config plugins`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config plugins --format json")
)]
pub struct PluginCheckOutput {
    /// How to read `path_exists`.
    pub note: &'static str,
    /// The external plugins.
    pub plugins: Vec<PluginCheckPlugin>,
}

/// The project facts behind a recommendation.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct RecommendationDetected {
    /// Whether the project is a monorepo.
    pub is_monorepo: bool,
    /// The workspace tool.
    pub workspace_tool: Option<String>,
    /// The workspace globs.
    pub workspace_patterns: Vec<String>,
    /// Whether the project uses TypeScript.
    pub has_typescript: bool,
    /// The test framework.
    pub test_framework: Option<String>,
    /// Whether the project has more than one test framework.
    pub test_framework_ambiguous: bool,
    /// The UI framework.
    pub ui_framework: Option<String>,
    /// The frameworks that the dependencies show.
    pub frameworks_present: Vec<&'static str>,
    /// Whether the workspaces use different UI frameworks.
    pub heterogeneous_frameworks: bool,
    /// Whether the project has a Storybook config.
    pub has_storybook: bool,
    /// The package manager.
    pub package_manager: Option<String>,
}

/// One setting that `fallow init` writes with a value different from the
/// resolved zero-config default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SeedAdjustment {
    /// Dot-separated config path, e.g. `duplication.minOccurrences`.
    pub setting: &'static str,
    /// Value written by `fallow init`.
    pub seed_value: &'static str,
    /// Resolved value when the setting is omitted.
    pub default_value: &'static str,
    /// Reason `fallow init` sets this value.
    pub reason: String,
}

/// Who decides a recommended setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RecommendationDecisionKind {
    /// Decided from detection, applied silently (still disclosed in the output).
    Auto,
    /// A defensible default, disclosed and overridable, carrying a rationale.
    Default,
    /// A genuinely subjective choice surfaced to the user as an open question.
    Taste,
}

/// One answer to a question.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecommendationOption {
    /// The short answer.
    pub label: String,
    /// The effect of the answer and its cost.
    pub description: String,
}

/// One question for the user.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecommendationQuestion {
    /// The short title of the question.
    pub header: String,
    /// The question.
    pub question: String,
    /// The answers.
    pub options: Vec<RecommendationOption>,
}

/// One entry in the recommendation's decision list.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecommendationDecision {
    /// What is being decided (a config path or a capability name).
    pub setting: String,
    /// The recommended value, or `null` for an informational decision.
    pub value: serde_json::Value,
    /// Why, quantified where possible.
    pub rationale: String,
    /// The decision tier.
    pub kind: RecommendationDecisionKind,
    /// The question for the user. `null` for `auto` and `default`.
    pub question: Option<RecommendationQuestion>,
}

/// The report of `fallow setup recommend`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow setup recommend --format json")
)]
pub struct RecommendationOutput {
    /// The project facts.
    pub detected: RecommendationDetected,
    /// The config to write. `fallow schema config` is its contract.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "serde_json::Map<String, serde_json::Value>")
    )]
    pub proposed_config: serde_json::Value,
    /// The settings that `fallow init` changes from the defaults.
    pub init_seed_adjustments: Vec<SeedAdjustment>,
    /// The decision for each setting.
    pub decisions: Vec<RecommendationDecision>,
    /// How to use the recommendation.
    pub note: &'static str,
    /// The command that prints the config schema.
    pub config_schema_command: &'static str,
}
