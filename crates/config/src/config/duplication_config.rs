use serde::{Deserialize, Deserializer, Serialize};

const fn default_true() -> bool {
    true
}

const fn default_min_tokens() -> usize {
    50
}

const fn default_min_lines() -> usize {
    5
}

const fn default_min_occurrences() -> usize {
    2
}

/// Reject `0` at deserialize time. No clone has zero tokens, so the detector
/// would find nothing and the duplication gate would pass on every project.
fn deserialize_min_tokens<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    let value = usize::deserialize(deserializer)?;
    validate_min_tokens(value)
        .map_err(|reason| {
            serde::de::Error::custom(crate::parse_error::own_message(format!(
                "duplication.minTokens {reason}"
            )))
        })
        .map(|()| value)
}

/// Check the minimum token count of a clone group.
///
/// # Errors
///
/// Returns the reason for a value of 0.
pub fn validate_min_tokens(value: usize) -> Result<(), String> {
    if value == 0 {
        return Err(
            "must be at least 1 (got 0). To turn duplication off, set the `code-duplication` rule to `off`"
                .to_owned(),
        );
    }
    Ok(())
}

/// Reject `< 2` at deserialize time. A single occurrence isn't a duplicate;
/// silently clamping would poison reproducibility across config / env / CLI
/// override sources.
fn deserialize_min_occurrences<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    let value = usize::deserialize(deserializer)?;
    if value < 2 {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            format!(
                "minOccurrences must be at least 2 (got {value}); a single occurrence isn't a duplicate"
            ),
        )));
    }
    Ok(value)
}

fn deserialize_threshold<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<f64>::deserialize(deserializer)?;
    match value {
        Some(v) if !v.is_finite() || !(0.0..=100.0).contains(&v) => Err(serde::de::Error::custom(
            crate::parse_error::own_message(format!(
                "duplication.threshold must be a finite number between 0 and 100 (got {v})"
            )),
        )),
        Some(0.0) => Ok(Some(0.0)),
        other => Ok(other),
    }
}

fn deserialize_ignored_clones<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<String>::deserialize(deserializer)?;
    for (index, value) in values.iter().enumerate() {
        if !is_valid_ignored_clone_key(value) {
            return Err(serde::de::Error::custom(crate::parse_error::own_message(
                format!(
                    "ignoredClones[{index}] must use <fingerprint>:<instance_count> with 16 hex digits (for example dup:6f12ab341234abcd:2). Get the fingerprint from fallow duplication --format json. Got {value:?}"
                ),
            )));
        }
    }
    Ok(values)
}

/// Numeric collision ordinals do not identify the same group in a new report.
pub fn reject_legacy_clone_handle(value: &str) -> Result<(), &'static str> {
    if let Some((hash, ordinal)) = value.strip_prefix("dup:").and_then(|s| s.split_once('-'))
        && hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && !ordinal.is_empty()
        && ordinal.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(
            "Numeric clone handles were removed. Run fallow duplication --format json and select the current fingerprint.",
        );
    }
    Ok(())
}

/// Check the content fingerprint and instance count in a saved clone key.
#[must_use]
pub fn is_valid_ignored_clone_key(value: &str) -> bool {
    let Some((fingerprint, count)) = value.rsplit_once(':') else {
        return false;
    };
    if count.is_empty() || count.starts_with('0') {
        return false;
    }
    let Ok(count) = count.parse::<usize>() else {
        return false;
    };
    if count < 2 {
        return false;
    }

    let Some(identifier) = fingerprint.strip_prefix("dup:") else {
        return false;
    };
    let mut parts = identifier.split('-');
    if !parts.next().is_some_and(|hash| is_lower_hex(hash, 16)) {
        return false;
    }
    let mut suffix = parts.next();
    if suffix
        .and_then(|part| part.strip_prefix('d'))
        .is_some_and(|digest| is_lower_hex(digest, 8))
    {
        suffix = parts.next();
    }
    parts.next().is_none() && suffix.is_none_or(is_collision_ordinal)
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The `rN` part of a clone key, with `N` from 1 and no leading zero.
fn is_collision_ordinal(value: &str) -> bool {
    value.strip_prefix('r').is_some_and(|ordinal| {
        !ordinal.starts_with('0')
            && ordinal.bytes().all(|byte| byte.is_ascii_digit())
            && ordinal.parse::<usize>().is_ok_and(|ordinal| ordinal > 0)
    })
}

const fn default_min_corpus_size_for_shingle_filter() -> usize {
    64
}

const fn default_min_corpus_size_for_token_cache() -> usize {
    5_000
}

/// Configuration for code duplication detection.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each field maps to a configuration key"
)]
pub struct DuplicationConfig {
    /// Enable duplication detection by default (default: `true`).
    ///
    /// Setting `false` skips duplication analysis whenever a command would run
    /// it automatically: bare `fallow`, `fallow audit`, and the duplication
    /// metric and penalty in the health score. Explicit requests still run it:
    /// `fallow duplication`, `--only-analyses duplication`, `--include-duplication`, and
    /// `audit.duplication: true`.
    #[serde(default = "default_true")]
    pub enabled: bool,

    /// Token matching mode (`exact`, `structural`, or `loose`). Defaults to
    /// `exact`.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(schema_with = "detection_mode_schema"))]
    pub mode: DetectionMode,

    /// Detect structurally similar function bodies with small edits (default:
    /// `false`).
    #[serde(default)]
    pub near: bool,

    /// Minimum number of tokens required to report a clone group (default:
    /// `50`, minimum: `1`).
    #[serde(
        default = "default_min_tokens",
        deserialize_with = "deserialize_min_tokens"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub min_tokens: usize,

    /// Minimum number of lines required to report a clone group (default: `5`).
    #[serde(default = "default_min_lines")]
    pub min_lines: usize,

    /// Minimum number of instances required before a clone group is reported
    /// (default: `2`, minimum: `2`). Raise this to focus on widespread
    /// duplication worth refactoring and skip isolated pairs.
    #[serde(
        default = "default_min_occurrences",
        deserialize_with = "deserialize_min_occurrences"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 2)))]
    pub min_occurrences: usize,

    /// Maximum duplication percentage (0 to 100). Omit or set to null to
    /// disable the gate. Zero fails the gate for any positive percentage.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_threshold"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 100.0)))]
    pub threshold: Option<f64>,

    /// Additional glob patterns to exclude from duplication analysis. A single
    /// `*` matches within one path segment; use `**` to match across
    /// directories.
    #[serde(default)]
    pub ignore: Vec<String>,

    /// Reviewed clone groups to hide from duplication results.
    ///
    /// Each entry has the form `<fingerprint>:<instance_count>`, for example
    /// `dup:6f12ab341234abcd:2`. If the duplicated code or its instance count changes,
    /// its key changes and the clone group is reported again.
    /// Some syntax is not part of the key: `?.`, `!`, `#private` names, class
    /// member modifiers, JSX text and type operators. After an edit of this
    /// syntax, review the group and write its key again.
    #[serde(default, deserialize_with = "deserialize_ignored_clones")]
    #[cfg_attr(
        feature = "schema",
        schemars(inner(regex(
            pattern = r"^dup:[0-9a-f]{16}(?:-d[0-9a-f]{8})?(?:-r[1-9][0-9]*)?:(?:[2-9]|[1-9][0-9]+)$"
        )))
    )]
    pub ignored_clones: Vec<String>,

    /// Test-file settings for clone groups. Test files are excluded by default
    /// (`ignore: true`). Set `tests.ignore` to `false` to analyze test files.
    /// When included, each clone group has a `location`: `source`, `test`
    /// (every instance is in a test file) or `mixed`. The minimums apply only
    /// to `test` groups.
    #[serde(default, skip_serializing_if = "DuplicationTestsConfig::is_default")]
    pub tests: DuplicationTestsConfig,

    /// Merge built-in ignore patterns with `ignore` (default: `true`).
    ///
    /// Built-in patterns exclude generated build output (`**/.next/**`,
    /// `**/.nuxt/**`, `**/.svelte-kit/**`, `**/.turbo/**`,
    /// `**/.parcel-cache/**`, `**/.vite/**`, `**/.cache/**`, `**/out/**`,
    /// `**/storybook-static/**`). Test files are controlled separately by
    /// `tests.ignore` (default: `true`).
    #[serde(default = "default_true")]
    pub ignore_defaults: bool,

    /// Report only clone groups that span multiple directories (default:
    /// `false`).
    #[serde(default)]
    pub skip_local: bool,

    /// Exclude instances whose file path is a symlink, or lies under a
    /// symlinked directory, inside the project root (default: `true`).
    ///
    /// When `false`, symlinked instances remain in the report with
    /// `is_symlink: true` in JSON output. Set to `true` to report duplication
    /// only between real files; any clone group left with fewer than two
    /// instances is dropped, and `stats` (file, line, and token counts, plus
    /// the duplication percentage checked by `threshold`) count only real
    /// files.
    #[serde(default = "default_true")]
    pub ignore_symlinks: bool,

    /// Strip TypeScript type annotations so fallow can detect clone groups
    /// across `.ts` and `.js` files (default: `false`).
    ///
    /// When `true`, fallow removes parameter types, return types, generics,
    /// interfaces, and type aliases from the token stream before matching.
    #[serde(default)]
    pub cross_language: bool,

    /// Exclude import and re-export declarations from duplication detection
    /// (default: `true`).
    ///
    /// When `true`, fallow strips ES imports, re-export declarations, and
    /// top-level static CommonJS `require("...")` binding declarations from the
    /// token stream so matching import blocks are not reported as clone groups.
    /// Dynamic imports, side-effect or nested `require()` calls, dynamic
    /// `require()` arguments, and mixed declarations are still analyzed. Set to
    /// `false` to include all import declarations.
    #[serde(default = "default_true")]
    pub ignore_imports: bool,

    /// Fine-grained token normalization overrides applied on top of `mode`.
    #[serde(default)]
    pub normalization: NormalizationConfig,

    /// Minimum number of tokenized files before duplication analysis
    /// prefilters files using k-token shingles (default: `64`).
    #[serde(default = "default_min_corpus_size_for_shingle_filter")]
    pub min_corpus_size_for_shingle_filter: usize,

    /// Minimum number of files that duplication analysis reads before the
    /// persistent duplication token cache activates (default: `5000`). Files
    /// that `ignore`, `ignoreDefaults` or `tests.ignore` skips do not count.
    /// Below this threshold, loading and saving the cache costs more than
    /// re-tokenizing, so the cache stays disabled even without `--no-cache`.
    #[serde(default = "default_min_corpus_size_for_token_cache")]
    pub min_corpus_size_for_token_cache: usize,

    /// Whether clone detection checks the `code-duplication` suppression
    /// markers for stale ones. Not a config key: a run sets it to `false`
    /// when the `stale-suppression` rule is `off`, so the run skips the
    /// check pass.
    #[serde(skip, default = "default_true")]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub check_stale_markers: bool,

    /// Markdown dialects from the project that supplied the files.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub markdown_sources: crate::MarkdownSources,
}

impl DuplicationConfig {
    /// Whether a consumer of duplication data that no flag selects measures
    /// duplication: the health score and the editor diagnostics. The flags of
    /// the run do not change this answer, so the health score of a project
    /// does not depend on the analyses that one run selects.
    #[must_use]
    pub const fn runs_by_default(&self) -> bool {
        super::plan_run(
            super::PlanSections {
                duplication: self,
                audit: NO_AUDIT_KEYS,
            },
            super::RunRequest {
                command: super::RunCommand::Combined,
                dead_code: super::AnalysisRequest::Default,
                duplication: super::AnalysisRequest::Default,
                health: super::AnalysisRequest::Default,
            },
        )
        .duplication
        .runs()
    }
}

/// An `audit` section without keys. The combined plan reads no `audit` key.
const NO_AUDIT_KEYS: &super::AuditConfig = &super::AuditConfig {
    gate: super::AuditGate::NewOnly,
    worsened: super::AuditWorsened::Warn,
    worsened_tolerance: None,
    fail_on_findings: None,
    fail_on_weakening: None,
    fail_on_baseline_growth: None,
    gate_test_files: None,
    dead_code: None,
    health: None,
    duplication: None,
    css: None,
    css_deep: None,
    cache_max_age_days: None,
    cache_max_size_mb: None,
    type_aware: None,
    approved_dependencies: Vec::new(),
    added_dependency_scope: super::AddedDependencyScope::Manifest,
};

impl Default for DuplicationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: DetectionMode::default(),
            near: false,
            min_tokens: default_min_tokens(),
            min_lines: default_min_lines(),
            min_occurrences: default_min_occurrences(),
            threshold: None,
            ignore: vec![],
            ignored_clones: vec![],
            tests: DuplicationTestsConfig::default(),
            ignore_defaults: true,
            skip_local: false,
            ignore_symlinks: true,
            cross_language: false,
            ignore_imports: true,
            normalization: NormalizationConfig::default(),
            min_corpus_size_for_shingle_filter: default_min_corpus_size_for_shingle_filter(),
            min_corpus_size_for_token_cache: default_min_corpus_size_for_token_cache(),
            check_stale_markers: true,
            markdown_sources: crate::MarkdownSources::default(),
        }
    }
}

/// How test-only clone groups (`location: "test"`) interact with duplication
/// gates and reporting (`duplication.tests.profile`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TestDuplicationProfile {
    /// Standard behavior: when `duplication.tests.ignore` is `false`, test-only
    /// clone groups participate in `stats.duplication_percentage`, `threshold`
    /// gates, and `code-duplication` error gates alongside source clones.
    #[default]
    Standard,
    /// Report-only test-harness profile: analyzes test files and reports
    /// test-only clone groups (`location: "test"`) in an additive, non-gating
    /// `test_harness_profile` section, while excluding them from
    /// `stats.duplication_percentage`, `duplication.threshold`,
    /// `code-duplication` error counts, and `--fail-on-findings` / `--ci` gates.
    ReportOnly,
}

impl TestDuplicationProfile {
    /// Whether this profile is the default [`Self::Standard`] variant.
    #[must_use]
    pub const fn is_standard(&self) -> bool {
        matches!(self, Self::Standard)
    }

    /// Whether this profile is [`Self::ReportOnly`].
    #[must_use]
    pub const fn is_report_only(self) -> bool {
        matches!(self, Self::ReportOnly)
    }
}

impl std::fmt::Display for TestDuplicationProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Standard => "standard",
            Self::ReportOnly => "report-only",
        })
    }
}

impl std::str::FromStr for TestDuplicationProfile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standard" => Ok(Self::Standard),
            "report-only" => Ok(Self::ReportOnly),
            other => Err(format!(
                "unknown test duplication profile: '{other}' (expected 'standard' or 'report-only')"
            )),
        }
    }
}

/// Test-file settings for duplication detection (`duplication.tests`).
///
/// A file is a test file when a built-in test pattern (`**/*.test.*`,
/// `**/*.spec.*`, `**/__tests__/**`, `**/test/**`, `**/tests/**` and
/// others) or a glob in `patterns` matches its path. Test files are excluded
/// by default (`ignore: true`). Set `ignore` to `false` to analyze test files,
/// or set `profile` to `report-only` to report test-only clones in a separate
/// non-gating `test_harness_profile` section. A clone group is `test` when
/// every instance is in a test file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DuplicationTestsConfig {
    /// Exclude all detected test files, including those matched by `patterns`,
    /// before detection (default: `true`). Set to `false` to analyze test files.
    /// Ignored when `profile` is `report-only`, which always analyzes test files.
    #[serde(default = "default_true")]
    pub ignore: bool,

    /// More glob patterns for test files, relative to the project root (for
    /// example `src/**/*.test-prop.ts`). A single `*` matches within one path
    /// segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<String>,

    /// Minimum number of tokens for a `test` clone group (default: the value
    /// of `minTokens`). A value at or below `minTokens` has no effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_tokens: Option<usize>,

    /// Minimum number of lines for a `test` clone group (default: the value
    /// of `minLines`). A value at or below `minLines` has no effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_lines: Option<usize>,

    /// Reporting and gating profile for test-only clone groups (`standard` or
    /// `report-only`, default: `standard`). Set to `report-only` to report
    /// test-harness clones in a non-gating `test_harness_profile` section
    /// without affecting production duplication thresholds or failure gates.
    #[serde(default, skip_serializing_if = "TestDuplicationProfile::is_standard")]
    pub profile: TestDuplicationProfile,
}

impl Default for DuplicationTestsConfig {
    fn default() -> Self {
        Self {
            ignore: true,
            patterns: Vec::new(),
            min_tokens: None,
            min_lines: None,
            profile: TestDuplicationProfile::Standard,
        }
    }
}

impl DuplicationTestsConfig {
    /// Whether all fields hold their default values.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.ignore
            && self.patterns.is_empty()
            && self.min_tokens.is_none()
            && self.min_lines.is_none()
            && self.profile.is_standard()
    }

    /// Whether test files are excluded before clone detection.
    ///
    /// When `profile` is `report-only`, test files are analyzed so test-only
    /// clones can be emitted in the non-gating `test_harness_profile` section.
    #[must_use]
    pub const fn ignores_test_files(&self) -> bool {
        self.ignore && !self.profile.is_report_only()
    }

    /// Whether test-only clone groups are separated into the non-gating
    /// `test_harness_profile` section.
    #[must_use]
    pub const fn is_report_only(&self) -> bool {
        self.profile.is_report_only()
    }
}

/// Fine-grained token normalization overrides.
///
/// Setting an option to `true` enables that normalization regardless of `mode`.
/// Setting it to `false` preserves those tokens. Leaving it unset uses the
/// active `mode` default.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NormalizationConfig {
    /// Treat all identifiers (variable, function, and member names) as
    /// identical. Enabled by default in `structural` mode for local names, and
    /// in `loose` mode for all names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_identifiers: Option<bool>,

    /// Treat all string literal values as identical. Enabled by default in
    /// `loose` mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_string_values: Option<bool>,

    /// Treat all numeric literal values as identical. Enabled by default in
    /// `loose` mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_numeric_values: Option<bool>,

    /// Require a one-to-one mapping between identifier names across instances
    /// of a clone group (default: true with identifier normalization).
    ///
    /// Applies only if `ignoreIdentifiers` is active: `a = b + c` matches
    /// `x = y + z`, but not `x = x + x`. If a match breaks the one-to-one
    /// mapping, fallow splits it into the largest spans that preserve it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consistent_identifiers: Option<bool>,
}

/// Resolved normalization flags: mode defaults merged with user overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Each field maps to a configuration key"
)]
pub struct ResolvedNormalization {
    /// Blind all identifiers (variable, function, member names) to one hash.
    pub ignore_identifiers: bool,
    /// Limit identifier normalization to local bindings and references.
    pub locals_only: bool,
    /// Blind string literal values to one hash.
    pub ignore_string_values: bool,
    /// Blind numeric literal values to one hash.
    pub ignore_numeric_values: bool,
    /// Require a one-to-one identifier mapping between clone instances.
    /// Only `true` when `ignore_identifiers` is also `true`.
    pub consistent_identifiers: bool,
}

impl ResolvedNormalization {
    /// Resolve normalization from a detection mode and optional overrides.
    #[must_use]
    pub fn resolve(mode: DetectionMode, overrides: &NormalizationConfig) -> Self {
        let (default_ids, default_strings, default_numbers) = match mode {
            DetectionMode::Exact => (false, false, false),
            DetectionMode::Structural => (true, false, false),
            DetectionMode::Loose => (true, true, true),
        };

        let ignore_identifiers = overrides.ignore_identifiers.unwrap_or(default_ids);
        Self {
            ignore_identifiers,
            locals_only: ignore_identifiers && mode == DetectionMode::Structural,
            ignore_string_values: overrides.ignore_string_values.unwrap_or(default_strings),
            ignore_numeric_values: overrides.ignore_numeric_values.unwrap_or(default_numbers),
            consistent_identifiers: ignore_identifiers
                && overrides.consistent_identifiers.unwrap_or(true),
        }
    }
}

#[cfg(feature = "schema")]
fn detection_mode_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "oneOf": [
            {"const": "exact", "description": "Compare AST tokens, names and literals."},
            {"const": "structural", "description": "Allow consistent local renames and strip annotations in functions with bodies. Also report each copy that `exact` reports."},
            {"const": "loose", "description": "Normalize all identifiers and literal values."}
        ]
    })
}

/// Replacement guidance for a v3 duplication mode name removed in v4.
/// Returns `None` for non-v3 values.
#[must_use]
pub fn removed_v3_mode_replacement(mode: &str) -> Option<&'static str> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "strict" | "mild" => Some("exact"),
        "weak" => Some("exact with normalization.ignoreStringValues: true"),
        "semantic" => {
            Some("loose (set normalization.consistentIdentifiers: false to keep v3 matches)")
        }
        _ => None,
    }
}

/// Token normalization mode for duplication detection.
///
/// Comments and whitespace do not participate in AST token matching.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum DetectionMode {
    /// Match AST tokens with their names and literals.
    #[default]
    Exact,
    /// Rename locals consistently and strip annotations in functions with bodies.
    Structural,
    /// Normalize identifiers, including API names, and literal values.
    Loose,
}

impl std::fmt::Display for DetectionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Exact => "exact",
            Self::Structural => "structural",
            Self::Loose => "loose",
        })
    }
}

impl std::str::FromStr for DetectionMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "exact" => Ok(Self::Exact),
            "structural" => Ok(Self::Structural),
            "loose" => Ok(Self::Loose),
            other => {
                if let Some(replacement) = removed_v3_mode_replacement(other) {
                    Err(format!(
                        "duplication mode '{other}' was removed in v4. Use {replacement}."
                    ))
                } else {
                    Err(format!("unknown detection mode: '{other}'"))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplication_config_defaults() {
        let config = DuplicationConfig::default();
        assert!(config.enabled);
        assert_eq!(config.mode, DetectionMode::Exact);
        assert_eq!(config.min_tokens, 50);
        assert_eq!(config.min_lines, 5);
        assert_eq!(config.min_occurrences, 2);
        assert_eq!(config.threshold, None);
        assert!(config.ignore.is_empty());
        assert!(config.ignore_defaults);
        assert!(config.tests.ignore);
        assert!(config.tests.is_default());
        assert!(!config.skip_local);
        assert!(config.ignore_symlinks);
        assert!(!config.cross_language);
        assert!(config.ignore_imports);
        assert_eq!(config.min_corpus_size_for_shingle_filter, 64);
        assert_eq!(config.min_corpus_size_for_token_cache, 5_000);
    }

    #[test]
    fn detection_mode_from_str_all_variants() {
        assert_eq!(
            "exact".parse::<DetectionMode>().unwrap(),
            DetectionMode::Exact
        );
        assert_eq!(
            "structural".parse::<DetectionMode>().unwrap(),
            DetectionMode::Structural
        );
        assert_eq!(
            "loose".parse::<DetectionMode>().unwrap(),
            DetectionMode::Loose
        );
    }

    #[test]
    fn detection_mode_from_str_rejects_removed_v3_names() {
        for (old, expected) in [
            ("strict", "Use exact."),
            ("mild", "Use exact."),
            (
                "weak",
                "Use exact with normalization.ignoreStringValues: true.",
            ),
            (
                "semantic",
                "Use loose (set normalization.consistentIdentifiers: false to keep v3 matches).",
            ),
        ] {
            let err = old.parse::<DetectionMode>().unwrap_err();
            assert!(err.contains(old) && err.contains(expected), "{old}: {err}");
        }
    }

    #[test]
    fn detection_mode_from_str_unknown() {
        let err = "foobar".parse::<DetectionMode>().unwrap_err();
        assert!(err.contains("unknown detection mode"));
        assert!(err.contains("foobar"));
    }

    #[test]
    fn detection_mode_display() {
        assert_eq!(DetectionMode::Exact.to_string(), "exact");
        assert_eq!(DetectionMode::Structural.to_string(), "structural");
        assert_eq!(DetectionMode::Loose.to_string(), "loose");
    }

    #[test]
    fn resolve_exact_mode_all_false() {
        let resolved =
            ResolvedNormalization::resolve(DetectionMode::Exact, &NormalizationConfig::default());
        assert!(!resolved.ignore_identifiers);
        assert!(!resolved.ignore_string_values);
        assert!(!resolved.ignore_numeric_values);
    }

    #[test]
    fn structural_only_normalizes_local_names() {
        let resolved = ResolvedNormalization::resolve(
            DetectionMode::Structural,
            &NormalizationConfig::default(),
        );
        assert!(
            resolved.ignore_identifiers && resolved.locals_only && resolved.consistent_identifiers
        );
        assert!(!resolved.ignore_string_values && !resolved.ignore_numeric_values);
    }

    #[test]
    fn resolve_exact_with_ignore_string_values_only_strings_true() {
        let overrides = NormalizationConfig {
            ignore_string_values: Some(true),
            ..NormalizationConfig::default()
        };
        let resolved = ResolvedNormalization::resolve(DetectionMode::Exact, &overrides);
        assert!(!resolved.ignore_identifiers);
        assert!(resolved.ignore_string_values);
        assert!(!resolved.ignore_numeric_values);
    }

    #[test]
    fn resolve_loose_mode_all_true() {
        let resolved =
            ResolvedNormalization::resolve(DetectionMode::Loose, &NormalizationConfig::default());
        assert!(resolved.ignore_identifiers);
        assert!(resolved.ignore_string_values);
        assert!(resolved.ignore_numeric_values);
    }

    #[test]
    fn resolve_override_forces_true() {
        let overrides = NormalizationConfig {
            ignore_identifiers: Some(true),
            ignore_string_values: None,
            ignore_numeric_values: None,
            consistent_identifiers: None,
        };
        let resolved = ResolvedNormalization::resolve(DetectionMode::Exact, &overrides);
        assert!(resolved.ignore_identifiers);
        assert!(!resolved.ignore_string_values);
        assert!(!resolved.ignore_numeric_values);
    }

    #[test]
    fn resolve_override_forces_false() {
        let overrides = NormalizationConfig {
            ignore_identifiers: Some(false),
            ignore_string_values: Some(false),
            ignore_numeric_values: None,
            consistent_identifiers: None,
        };
        let resolved = ResolvedNormalization::resolve(DetectionMode::Loose, &overrides);
        assert!(!resolved.ignore_identifiers);
        assert!(!resolved.ignore_string_values);
        assert!(resolved.ignore_numeric_values); // not overridden
    }

    #[test]
    fn resolve_all_overrides_on_structural() {
        let overrides = NormalizationConfig {
            ignore_identifiers: Some(false),
            ignore_string_values: Some(true),
            ignore_numeric_values: Some(true),
            consistent_identifiers: None,
        };
        let resolved = ResolvedNormalization::resolve(DetectionMode::Structural, &overrides);
        assert!(!resolved.ignore_identifiers);
        assert!(resolved.ignore_string_values);
        assert!(resolved.ignore_numeric_values);
    }

    #[test]
    fn consistent_identifiers_needs_ignore_identifiers() {
        let consistent_only = NormalizationConfig {
            consistent_identifiers: Some(true),
            ..NormalizationConfig::default()
        };
        assert!(
            !ResolvedNormalization::resolve(DetectionMode::Exact, &consistent_only)
                .consistent_identifiers
        );
        assert!(
            ResolvedNormalization::resolve(DetectionMode::Loose, &consistent_only)
                .consistent_identifiers
        );
        assert!(
            ResolvedNormalization::resolve(DetectionMode::Loose, &NormalizationConfig::default())
                .consistent_identifiers,
            "loose requires consistent renaming"
        );
    }

    #[test]
    fn duplication_config_json_all_fields() {
        let json = r#"{
            "enabled": false,
            "mode": "loose",
            "near": true,
            "minTokens": 100,
            "minLines": 10,
            "minOccurrences": 3,
            "threshold": 5.0,
            "ignore": ["**/vendor/**"],
            "ignoredClones": ["dup:6f12ab341234abcd:2", "dup:0123456789abcdef-r1:3"],
            "ignoreDefaults": false,
            "skipLocal": true,
            "crossLanguage": true,
            "ignoreImports": true
        }"#;
        let config: DuplicationConfig = serde_json::from_str(json).unwrap();
        assert!(!config.enabled);
        assert_eq!(config.mode, DetectionMode::Loose);
        assert!(config.near);
        assert_eq!(config.min_tokens, 100);
        assert_eq!(config.min_lines, 10);
        assert_eq!(config.min_occurrences, 3);
        assert!((config.threshold.unwrap() - 5.0).abs() < f64::EPSILON);
        assert_eq!(config.ignore, vec!["**/vendor/**"]);
        assert_eq!(
            config.ignored_clones,
            vec!["dup:6f12ab341234abcd:2", "dup:0123456789abcdef-r1:3"]
        );
        assert!(!config.ignore_defaults);
        assert!(config.skip_local);
        assert!(config.cross_language);
        assert!(config.ignore_imports);
    }

    #[test]
    fn duplication_config_json_partial_uses_defaults() {
        let json = r#"{"mode": "structural"}"#;
        let config: DuplicationConfig = serde_json::from_str(json).unwrap();
        assert!(config.enabled); // default
        assert_eq!(config.mode, DetectionMode::Structural);
        assert_eq!(config.min_tokens, 50); // default
        assert_eq!(config.min_lines, 5); // default
        assert!(config.ignored_clones.is_empty());
        assert!(config.ignore_defaults);
    }

    #[test]
    fn ignored_clones_accepts_report_scoped_collision_handles() {
        let keys = [
            "dup:0123456789abcdef-r1:2",
            "dup:0123456789abcdef-d0a1b2c3d:2",
            "dup:0123456789abcdef-d0a1b2c3d-r2:3",
        ];
        let config: DuplicationConfig = serde_json::from_value(serde_json::json!({
            "ignoredClones": keys
        }))
        .expect("report-scoped key");
        assert_eq!(config.ignored_clones, keys);
    }

    #[test]
    fn ignored_clones_rejects_malformed_keys() {
        for key in [
            "dup:6f12ab34:2",
            "6f12ab34:2",
            "dup:6f12ab3:2",
            "dup:6F12AB34:2",
            "dup:6f12ab34:1",
            "dup:6f12ab34:02",
            "dup:0123456789abcdef-1:2",
            "dup:0123456789abcdef-0:2",
            "dup:0123456789abcdef-01:2",
            "dup:0123456789abcdef-extra:2",
            "dup:0123456789abcdef-r:2",
            "dup:0123456789abcdef-r0:2",
            "dup:0123456789abcdef-r01:2",
            "dup:0123456789abcdef-r+1:2",
            "dup:0123456789abcdef-+1:2",
            "dup:0123456789abcdef-rr1:2",
            "dup:0123456789abcdef-d0a1b2c3:2",
            "dup:0123456789abcdef-d0A1B2C3D:2",
            "dup:0123456789abcdef-r1-d0a1b2c3d:2",
            "dup:0123456789abcdef-d0a1b2c3d-:2",
            "dup:6f12ab34-r1:2",
        ] {
            let json = serde_json::json!({ "ignoredClones": [key] });
            let error = serde_json::from_value::<DuplicationConfig>(json).unwrap_err();
            assert!(
                error.to_string().contains("ignoredClones[0]"),
                "unexpected error for {key}: {error}"
            );
        }
    }

    #[test]
    fn ignore_imports_defaults_true_when_field_omitted() {
        // The field-level serde default is `default_true`, NOT `bool::default()`
        // (which would be `false`). An empty duplication object and a config that
        // sets only an unrelated field must both leave `ignoreImports` at `true`.
        let empty: DuplicationConfig = serde_json::from_str("{}").unwrap();
        assert!(empty.ignore_imports);
        let partial: DuplicationConfig = serde_json::from_str(r#"{"minLines": 8}"#).unwrap();
        assert!(partial.ignore_imports);
    }

    #[test]
    fn ignore_imports_false_opts_out() {
        let json: DuplicationConfig = serde_json::from_str(r#"{"ignoreImports": false}"#).unwrap();
        assert!(!json.ignore_imports);
        let toml_cfg: DuplicationConfig = toml::from_str("ignoreImports = false").unwrap();
        assert!(!toml_cfg.ignore_imports);
    }

    #[test]
    fn duplication_config_json_roundtrip() {
        let config = DuplicationConfig {
            enabled: false,
            mode: DetectionMode::Loose,
            near: true,
            min_tokens: 100,
            min_lines: 10,
            min_occurrences: 4,
            threshold: Some(5.5),
            ignore: vec!["test/**".to_string()],
            ignored_clones: vec!["dup:6f12ab341234abcd:2".to_string()],
            tests: DuplicationTestsConfig {
                ignore: false,
                patterns: vec!["src/**/*.test-prop.ts".to_string()],
                min_tokens: Some(120),
                min_lines: None,
                profile: TestDuplicationProfile::ReportOnly,
            },
            ignore_defaults: false,
            skip_local: true,
            ignore_symlinks: true,
            cross_language: true,
            ignore_imports: true,
            normalization: NormalizationConfig {
                ignore_identifiers: Some(true),
                ignore_string_values: None,
                ignore_numeric_values: Some(false),
                consistent_identifiers: None,
            },
            min_corpus_size_for_shingle_filter: 2048,
            min_corpus_size_for_token_cache: 8_000,
            check_stale_markers: false,
            markdown_sources: crate::MarkdownSources::default(),
        };
        let json = serde_json::to_string(&config).unwrap();
        let restored: DuplicationConfig = serde_json::from_str(&json).unwrap();
        assert!(
            !json.contains("checkStaleMarkers"),
            "the run-time switch is not a config key"
        );
        assert!(restored.check_stale_markers);
        assert!(!restored.enabled);
        assert_eq!(restored.mode, DetectionMode::Loose);
        assert_eq!(restored.tests, config.tests);
        assert!(restored.near);
        assert_eq!(restored.min_tokens, 100);
        assert_eq!(restored.min_lines, 10);
        assert_eq!(restored.min_occurrences, 4);
        assert!((restored.threshold.unwrap() - 5.5).abs() < f64::EPSILON);
        assert!(!restored.ignore_defaults);
        assert_eq!(restored.ignored_clones, vec!["dup:6f12ab341234abcd:2"]);
        assert!(restored.skip_local);
        assert!(restored.ignore_symlinks);
        assert!(restored.cross_language);
        assert_eq!(restored.min_corpus_size_for_shingle_filter, 2048);
        assert_eq!(restored.min_corpus_size_for_token_cache, 8_000);
        assert!(restored.ignore_imports);
        assert_eq!(restored.normalization.ignore_identifiers, Some(true));
        assert!(restored.normalization.ignore_string_values.is_none());
        assert_eq!(restored.normalization.ignore_numeric_values, Some(false));
    }

    #[test]
    fn min_occurrences_accepts_two_or_more() {
        let json = r#"{"minOccurrences": 2}"#;
        let config: DuplicationConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.min_occurrences, 2);

        let json = r#"{"minOccurrences": 5}"#;
        let config: DuplicationConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.min_occurrences, 5);
    }

    #[test]
    fn tests_ignore_defaults_true_and_omits_default_tests_section() {
        let empty: DuplicationConfig = serde_json::from_str("{}").unwrap();
        assert!(empty.tests.ignore);
        let serialized = serde_json::to_string(&empty).unwrap();
        assert!(
            !serialized.contains("\"tests\""),
            "default tests section should be omitted: {serialized}"
        );

        let partial: DuplicationConfig =
            serde_json::from_str(r#"{"tests": {"patterns": ["src/**/*.test-prop.ts"]}}"#).unwrap();
        assert!(partial.tests.ignore);
        assert!(!partial.tests.is_default());

        let opt_in: DuplicationConfig =
            serde_json::from_str(r#"{"tests": {"ignore": false}}"#).unwrap();
        assert!(!opt_in.tests.ignore);
        assert!(!opt_in.tests.is_default());
        let opt_in_json = serde_json::to_string(&opt_in).unwrap();
        assert!(opt_in_json.contains("\"tests\":{\"ignore\":false}"));
    }

    #[test]
    fn min_occurrences_rejects_one() {
        let json = r#"{"minOccurrences": 1}"#;
        let err = serde_json::from_str::<DuplicationConfig>(json).unwrap_err();
        assert!(err.to_string().contains("at least 2"));
    }

    #[test]
    fn min_tokens_rejects_zero() {
        let err = serde_json::from_str::<DuplicationConfig>(r#"{"minTokens": 0}"#).unwrap_err();
        assert!(err.to_string().contains("at least 1"), "{err}");
        let config: DuplicationConfig = serde_json::from_str(r#"{"minTokens": 1}"#).unwrap();
        assert_eq!(config.min_tokens, 1);
    }

    #[test]
    fn threshold_validates_finite_percentage_bounds() {
        let omitted: DuplicationConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.threshold, None);

        let null_val: DuplicationConfig = serde_json::from_str(r#"{"threshold": null}"#).unwrap();
        assert_eq!(null_val.threshold, None);

        let zero: DuplicationConfig = serde_json::from_str(r#"{"threshold": 0}"#).unwrap();
        assert_eq!(zero.threshold, Some(0.0));
        assert!(!zero.threshold.unwrap().is_sign_negative());

        let neg_zero: DuplicationConfig = serde_json::from_str(r#"{"threshold": -0.0}"#).unwrap();
        assert_eq!(neg_zero.threshold, Some(0.0));
        assert!(
            !neg_zero.threshold.unwrap().is_sign_negative(),
            "-0.0 must normalize to 0.0"
        );

        let hundred: DuplicationConfig = serde_json::from_str(r#"{"threshold": 100}"#).unwrap();
        assert_eq!(hundred.threshold, Some(100.0));

        for invalid in [r#"{"threshold": -1}"#, r#"{"threshold": 101}"#] {
            let err = serde_json::from_str::<DuplicationConfig>(invalid)
                .expect_err(&format!("{invalid} must be rejected"));
            assert!(
                err.to_string().contains("between 0 and 100"),
                "unexpected error for {invalid}: {err}"
            );
        }
    }

    #[test]
    fn load_toml_rejects_non_finite_and_out_of_range_threshold() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["nan", "inf", "-inf", "-1", "101"] {
            let cfg_path = dir.path().join("fallow.toml");
            std::fs::write(&cfg_path, format!("[duplication]\nthreshold = {bad}\n")).unwrap();
            let err = crate::FallowConfig::load(&cfg_path)
                .expect_err(&format!("TOML threshold = {bad} must fail"));
            let msg = format!("{err:#}");
            assert!(
                msg.contains("duplication.threshold") || msg.contains("between 0 and 100"),
                "unexpected error for TOML threshold = {bad}: {msg}"
            );
        }

        let cfg_path = dir.path().join("fallow.toml");
        std::fs::write(&cfg_path, "[duplication]\nthreshold = 0\n").unwrap();
        let loaded = crate::FallowConfig::load(&cfg_path).expect("threshold = 0 must succeed");
        assert_eq!(loaded.duplication.threshold, Some(0.0));
    }
}
