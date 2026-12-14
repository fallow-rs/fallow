use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const fn default_max_cyclomatic() -> u16 {
    20
}

const fn default_max_cognitive() -> u16 {
    15
}

/// Savoia and Evans (2007) canonical CRAP threshold: CC=5 untested gives
/// exactly `5^2 + 5 = 30`, marking the boundary where refactoring or test
/// coverage becomes recommended.
const fn default_max_crap() -> f64 {
    30.0
}

const fn default_crap_refactor_band() -> u16 {
    5
}

/// SIG unit-size "very high risk" boundary: functions over 60 lines of code.
/// This is the default line-count threshold above which a function is reported
/// as an oversized "large function".
const fn default_max_unit_size() -> u32 {
    60
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes a reference"
)]
const fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// Default for `suggest_inline_suppression`: emit `suppress-line` actions
/// alongside health findings unless a baseline is active or the team has
/// opted out via config.
const fn default_suggest_inline_suppression() -> bool {
    true
}

/// Default for `inline_threshold_overrides`: the comment form applies.
const fn default_inline_threshold_overrides() -> bool {
    true
}

/// Default bot/service-account author patterns filtered from ownership metrics.
///
/// Matches common CI bot signatures and service-account naming conventions.
/// Users can extend via `health.ownership.botPatterns` in config.
///
/// Note on `[bot]` matching: globset treats `[abc]` as a character class.
/// To match the literal `[bot]` substring (used by GitHub App bots), escape
/// the brackets as `\[bot\]`.
///
/// `*noreply*` is intentionally NOT a default. Most human GitHub contributors
/// commit from `<id>+<handle>@users.noreply.github.com` addresses (GitHub's
/// privacy default). Filtering on `noreply` would silently exclude the
/// majority of real authors. The actual bot accounts already match via the
/// `\[bot\]` literal (e.g., `github-actions[bot]@users.noreply.github.com`).
fn default_bot_patterns() -> Vec<String> {
    vec![
        r"*\[bot\]*".to_string(),
        "dependabot*".to_string(),
        "renovate*".to_string(),
        "github-actions*".to_string(),
        "svc-*".to_string(),
        "*-service-account*".to_string(),
    ]
}

const fn default_email_mode() -> EmailMode {
    EmailMode::Handle
}

/// Privacy mode for author emails in ownership output.
///
/// Defaults to `handle` (local part only, without domain) so SARIF and JSON
/// reports do not expose raw email addresses in CI logs or artifacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum EmailMode {
    /// Show the raw email address from git history. Suitable for public
    /// repositories where history is already public.
    Raw,
    /// Show only the local part before `@`, resolved through `.mailmap` where
    /// possible (default).
    Handle,
    /// Show a stable `xxh3:<16hex>` pseudonym derived from the raw email.
    ///
    /// This hash is non-cryptographic. It keeps raw emails out of SARIF and
    /// code-scanning uploads, but it is not a cryptographic anonymizer because
    /// a known list of organization emails can be hashed and matched against
    /// it. Use it in regulated environments where even local parts are
    /// sensitive.
    Anonymized,
    /// Alias for `anonymized`, kept for compatibility.
    Hash,
}

/// Configuration for ownership analysis (`fallow health --hotspots --ownership`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OwnershipConfig {
    /// Glob patterns for bot and service-account commits to exclude from
    /// ownership metrics. Each pattern matches either the email local part or
    /// the full author value. Setting this replaces the built-in defaults.
    #[serde(default = "default_bot_patterns")]
    pub bot_patterns: Vec<String>,

    /// Privacy mode for author emails in ownership output (default: `handle`).
    /// Override on the CLI with `--ownership-emails=raw|handle|anonymized`. The
    /// `hash` alias is also accepted.
    #[serde(default = "default_email_mode")]
    pub email_mode: EmailMode,
}

impl Default for OwnershipConfig {
    fn default() -> Self {
        Self {
            bot_patterns: default_bot_patterns(),
            email_mode: default_email_mode(),
        }
    }
}

/// Thresholds for change coupling (`change_coupling` in `fallow health`).
///
/// Defaults match Code Maat. Two files count as hidden coupling if each file
/// has at least `minRevisions` commits, both files change together in at least
/// `minSharedRevisions` commits, their coupling degree is at least `minDegree`,
/// and no import or re-export chain connects them.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChangeCouplingConfig {
    /// Skip commits that touch more analyzed files than this limit (default:
    /// `30`, range `2` to `1000`). Excludes bulk commits such as renames or
    /// formatting passes that create false pairs and keeps per-commit pair
    /// counts bounded.
    #[serde(default = "default_coupling_max_files_per_commit")]
    #[cfg_attr(feature = "schema", schemars(range(min = 2, max = 1000)))]
    pub max_files_per_commit: usize,
    /// Minimum number of commits for each file in a pair (default: `5`).
    #[serde(default = "default_coupling_min_revisions")]
    pub min_revisions: u32,
    /// Minimum number of commits that change both files in a pair (default:
    /// `5`).
    #[serde(default = "default_coupling_min_shared_revisions")]
    pub min_shared_revisions: u32,
    /// Minimum coupling degree between `0` and `1` (default: `0.3`), calculated
    /// as shared commits divided by the mean commit count of the two files.
    #[serde(default = "default_coupling_min_degree")]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 1.0)))]
    pub min_degree: f64,
}

const fn default_coupling_max_files_per_commit() -> usize {
    30
}

const fn default_coupling_min_revisions() -> u32 {
    5
}

const fn default_coupling_min_shared_revisions() -> u32 {
    5
}

const fn default_coupling_min_degree() -> f64 {
    0.3
}

/// Smallest `maxFilesPerCommit`: a commit needs two files to form a pair.
const MIN_COUPLING_FILES_PER_COMMIT: usize = 2;

/// Largest `maxFilesPerCommit`. A commit with `n` files gives `n * (n - 1) / 2`
/// pairs, so a higher value lets one bulk commit dominate the run time.
const MAX_COUPLING_FILES_PER_COMMIT: usize = 1000;

impl ChangeCouplingConfig {
    /// Validate the ranges that serde cannot express.
    #[must_use]
    pub fn errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if !(MIN_COUPLING_FILES_PER_COMMIT..=MAX_COUPLING_FILES_PER_COMMIT)
            .contains(&self.max_files_per_commit)
        {
            errors.push(format!(
                "health.changeCoupling.maxFilesPerCommit must be from {MIN_COUPLING_FILES_PER_COMMIT} to {MAX_COUPLING_FILES_PER_COMMIT}, found {}",
                self.max_files_per_commit
            ));
        }
        if !(0.0..=1.0).contains(&self.min_degree) {
            errors.push(format!(
                "health.changeCoupling.minDegree must be from 0 to 1, found {}",
                self.min_degree
            ));
        }
        errors
    }
}

impl Default for ChangeCouplingConfig {
    fn default() -> Self {
        Self {
            max_files_per_commit: default_coupling_max_files_per_commit(),
            min_revisions: default_coupling_min_revisions(),
            min_shared_revisions: default_coupling_min_shared_revisions(),
            min_degree: default_coupling_min_degree(),
        }
    }
}

/// Settings for shallow directory detection
/// (`fallow health --shallow-directories`).
///
/// A directory is reported as shallow if external files use at least as many of
/// its exported interface items as it keeps internal, and its external
/// interface has at least `minInterface` items.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ShallowDirectoriesConfig {
    /// Minimum number of exported interface items used by files outside the
    /// directory before it is reported as shallow (default: `8`, minimum: `1`).
    #[serde(default = "default_shallow_min_interface")]
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub min_interface: u32,
    /// Project-root-relative glob patterns for directories to exclude from
    /// shallow directory detection (for example, `src/generated` or
    /// `src/api/**`). Patterns match directory paths, not individual files.
    #[serde(default)]
    pub ignore: Vec<String>,
}

const fn default_shallow_min_interface() -> u32 {
    8
}

impl Default for ShallowDirectoriesConfig {
    fn default() -> Self {
        Self {
            min_interface: default_shallow_min_interface(),
            ignore: Vec::new(),
        }
    }
}

impl ShallowDirectoriesConfig {
    /// Validate the ranges that serde cannot express.
    #[must_use]
    pub fn errors(&self) -> Vec<String> {
        if self.min_interface == 0 {
            return vec![
                "health.shallowDirectories.minInterface must be at least 1, found 0".to_string(),
            ];
        }
        Vec::new()
    }
}

/// How `fallow health` counts cyclomatic complexity for its gates.
///
/// Applies to the `maxCyclomatic` gate and to CRAP scores. The health score,
/// complexity density, and hotspot ranking always use the standard count so
/// grades stay comparable across projects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CyclomaticPolicy {
    /// Count every decision point, including `&&`, `||`, and `??` operators
    /// (standard McCabe count).
    #[default]
    Standard,
    /// Count a literal membership chain as a single predicate.
    ///
    /// Chains like `kind === "a" || kind === "b" || kind === "c"` do not add
    /// cyclomatic increments for their `||` operators. Only strict equality
    /// checks comparing one identifier against string, number, bigint, boolean,
    /// or `null` literals qualify. Member accesses, calls, mixed operators, and
    /// comparisons on different operands use the standard count.
    LiteralMembership,
}

/// Which coverage evidence can raise a CRAP finding.
///
/// Applies when a coverage map is loaded (`--coverage`, `FALLOW_COVERAGE`,
/// `health.coverage`, or an auto-detected file). Without a map, every CRAP
/// score is a static estimate and this setting has no effect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CrapCoverage {
    /// A function that the coverage map does not match uses the static
    /// estimate, and can raise a CRAP finding.
    #[default]
    Estimate,
    /// Only a function that the coverage map matches can raise a CRAP
    /// finding. The report lists the other functions in `crap_unmatched`.
    Measured,
}

impl CrapCoverage {
    /// Whether this is the default `estimate` setting.
    #[must_use]
    pub const fn is_estimate(&self) -> bool {
        matches!(self, Self::Estimate)
    }
}

impl CyclomaticPolicy {
    /// Whether this is the default `standard` policy.
    #[must_use]
    pub const fn is_standard(&self) -> bool {
        matches!(self, Self::Standard)
    }
}

/// Configuration for complexity health metrics (`fallow health`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HealthConfig {
    /// Maximum cyclomatic complexity per function before it is reported
    /// (default: `20`). Applies to findings only; the health score uses fixed
    /// calibration (use `health.ignore` to exclude files from the score).
    #[serde(default = "default_max_cyclomatic")]
    pub max_cyclomatic: u16,

    /// How the cyclomatic gate counts complexity (default: `standard`).
    ///
    /// Setting `literal-membership` counts a chain of strict equality checks
    /// comparing one identifier against primitive literals (such as
    /// `kind === "a" || kind === "b"`) as a single predicate. This policy
    /// applies to `maxCyclomatic` and to CRAP scores (including `maxCrap`),
    /// while findings still include the standard value as
    /// `standard_cyclomatic`.
    ///
    /// The health score, complexity density, and hotspots always use the
    /// standard count. Older fallow versions reject this key as unknown, so
    /// pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "CyclomaticPolicy::is_standard")]
    pub cyclomatic_policy: CyclomaticPolicy,

    /// Maximum cognitive complexity per function before it is reported
    /// (default: `15`). Applies to findings only, not the health score.
    #[serde(default = "default_max_cognitive")]
    pub max_cognitive: u16,

    /// Maximum CRAP (Change Risk Anti-Patterns) score per function before it is
    /// reported (default: `30.0`). CRAP combines cyclomatic complexity with
    /// test coverage; functions at or above this threshold are reported. Use
    /// `--coverage` with Istanbul or V8 data for exact per-function coverage;
    /// otherwise fallow estimates coverage from the module graph.
    ///
    /// Controls findings and threshold-relative file signals
    /// (`crap_above_threshold`, the `risk` triage tag, and `add_test_coverage`
    /// refactoring targets). Measured values like `crap_max` and the overall
    /// health score do not change with this threshold.
    ///
    /// Set to `0` to disable CRAP enforcement entirely: fallow emits no CRAP
    /// findings, counts nothing above threshold, and marks baseline breaches in
    /// file-score rows as exempt. By contrast, the `complexity-crap` rule
    /// controls whether findings fail the run; setting that rule to `off` hides
    /// findings while keeping file-score signals.
    #[serde(default = "default_max_crap")]
    pub max_crap: f64,

    /// Cyclomatic complexity margin below `maxCyclomatic` within which
    /// CRAP-only findings also suggest a secondary `refactor-function` action
    /// (default: `5`). Set to `0` to suggest refactoring only when cyclomatic
    /// complexity already meets `maxCyclomatic`.
    #[serde(default = "default_crap_refactor_band")]
    pub crap_refactor_band: u16,

    /// Maximum function length in lines of code before it is reported as a
    /// large function (default: `60`).
    ///
    /// Raise this globally, or per file via `thresholdOverrides[].maxUnitSize`,
    /// to relax the limit for generated or test files (where `describe()`
    /// blocks can span hundreds of lines) without disabling complexity checks.
    /// Filters the large-functions findings list only; the unit-size profile
    /// and health score keep fixed calibration (the `unit_size` penalty keeps
    /// its `>60` LOC threshold so grades stay comparable across projects). Use
    /// `health.ignore` to exclude files from the health score.
    #[serde(default = "default_max_unit_size")]
    pub max_unit_size: u32,

    /// Maximum physical line count per file before reporting a complexity
    /// finding with `exceeded: "file_lines"` (default: `0`, disabled).
    ///
    /// Counts every line, including blank lines and comments; a trailing
    /// newline does not add a line. Set a positive limit (such as `500`) to
    /// enable the check, and override it per file with
    /// `thresholdOverrides[].maxFileLines`. The `complexity-file-lines` rule
    /// controls whether findings fail the run. In `fallow audit`, an already
    /// long file that did not grow stays inherited. Older fallow versions
    /// reject this key as unknown, so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub max_file_lines: u32,

    /// Path to Istanbul coverage data (`coverage-final.json`) or raw V8
    /// coverage (a `NODE_V8_COVERAGE` directory or single V8 JSON file) for
    /// exact per-function CRAP scores.
    ///
    /// Relative paths resolve from the project root, and configured paths must
    /// stay inside the project scope base (the git top level); pass
    /// `--coverage` on the CLI for a file outside the project. Both
    /// `--coverage` and `FALLOW_COVERAGE` override this setting. Read by
    /// `fallow health`, bare `fallow`, `fallow audit`, `fallow viz`, and the
    /// MCP `audit` and `check_health` tools.
    #[serde(default)]
    pub coverage: Option<PathBuf>,

    /// Absolute path prefix to strip from Istanbul or V8 coverage file paths
    /// before matching them to project files for CRAP scoring.
    ///
    /// Use this when coverage was generated under a different checkout path in
    /// CI or Docker. Both `--coverage-root` and `FALLOW_COVERAGE_ROOT` override
    /// this setting. Read by `fallow health`, bare `fallow`, `fallow audit`,
    /// `fallow viz`, and the MCP `audit` and `check_health` tools.
    #[serde(default)]
    pub coverage_root: Option<PathBuf>,

    /// Which coverage evidence can raise a CRAP finding when a coverage map
    /// is loaded (default: `estimate`).
    ///
    /// With `measured`, a function that the coverage map does not match gets
    /// no CRAP finding. Its cyclomatic and cognitive checks stay. The JSON
    /// report lists each skipped function in `crap_unmatched`. Without a
    /// coverage map, this setting has no effect and fallow prints a warning.
    /// `--crap-coverage` overrides this setting. `fallow audit` ignores it.
    /// Older fallow versions reject this key as unknown, so pair it with
    /// `minimumVersion`.
    #[serde(default, skip_serializing_if = "CrapCoverage::is_estimate")]
    pub crap_coverage: CrapCoverage,

    /// Fail `fallow health` when the coverage map does not match a function
    /// whose estimated CRAP score reaches `maxCrap` (default: `false`).
    ///
    /// The run also fails when no coverage map is loaded. The
    /// `--fail-on-unmatched-coverage` flag sets the same gate. `fallow audit`
    /// ignores this setting. Older fallow versions reject this key as unknown,
    /// so pair it with `minimumVersion`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fail_on_unmatched_coverage: bool,

    /// Glob patterns for files to exclude from complexity analysis and the
    /// health score. A single `*` matches within one path segment; use `**` to
    /// match across directories.
    #[serde(default)]
    pub ignore: Vec<String>,

    /// Regular expressions for Tailwind arbitrary-value utilities to exclude
    /// from token-drift findings and analytics, including CVA variants
    /// (default: `[]`).
    ///
    /// Patterns match the normalized `prefix-[value]` token without variants,
    /// leading negative signs, or suffix modifiers: both `-mt-[7px]` and
    /// `mt-[7px]` match as `mt-[7px]`, and `bg-[#abc]/50` matches as
    /// `bg-[#abc]`, so those spellings cannot be excluded separately. For
    /// example, use `^icon-\[` to exclude Iconify tokens and their variants.
    /// Invalid regexes fail config load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tailwind_ignore_patterns: Vec<String>,

    /// Per-file or per-function threshold overrides that raise numeric ceilings
    /// for specific functions instead of hiding them with suppressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threshold_overrides: Vec<HealthThresholdOverride>,

    /// Ownership analysis settings for bot filtering and email privacy in
    /// `--ownership` output.
    #[serde(default)]
    pub ownership: OwnershipConfig,

    /// Thresholds for the `change_coupling` section and hidden-coupling
    /// refactoring targets. Older fallow versions reject this key as unknown,
    /// so pair it with `minimumVersion`.
    #[serde(default)]
    pub change_coupling: ChangeCouplingConfig,

    /// Settings for the shallow directories section
    /// (`fallow health --shallow-directories`). Older fallow versions reject
    /// this key as unknown, so pair it with `minimumVersion`.
    #[serde(default)]
    pub shallow_directories: ShallowDirectoriesConfig,

    /// Include `suppress-line` action hints alongside complexity findings in
    /// health JSON output (default: `true`).
    ///
    /// Set to `false` if your team manages suppressions through hand-authored
    /// `// fallow-ignore-*` comments or the `fallow.suppress` LSP code action
    /// and does not want CI JSON output to suggest inline suppressions.
    /// Passing `--baseline` omits these hints regardless of this setting.
    #[serde(default = "default_suggest_inline_suppression")]
    pub suggest_inline_suppression: bool,

    /// Apply `fallow-override-threshold-next-line` comments in source files
    /// (default: `true`).
    ///
    /// These comments set health ceilings for the function on the next line,
    /// for example
    /// `// fallow-override-threshold-next-line maxCognitive=40 -- reason`. Set
    /// to `false` to require all exceptions in `thresholdOverrides`; inline
    /// override comments then have no effect and appear in the report as
    /// `disabled`.
    #[serde(default = "default_inline_threshold_overrides")]
    pub inline_threshold_overrides: bool,

    /// Fail `fallow health` when a `thresholdOverrides` entry is out of date
    /// (default: `false`).
    ///
    /// `true` or `"no-match"` fails the run when an entry matches no analyzed
    /// file or function. `"stale"` also fails the run when an entry changes
    /// no result for a threshold dimension: on every unit that it matches, the
    /// unit gives the same result with the global thresholds. The
    /// `stale-threshold-override` entry of `gate_outcomes` reports the result.
    /// A run that analyzes part of the project (`--changed-since`,
    /// `--workspace`, a diff, or production mode) skips the gate. Inline
    /// `fallow-override-threshold-next-line` comments are not checked. The
    /// `--fail-on-stale-threshold-override` and
    /// `--no-fail-on-stale-threshold-override` flags override this key. Older
    /// fallow versions reject this key as unknown, so pair it with
    /// `minimumVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_on_stale_threshold_override: Option<FailOnStaleThresholdOverride>,
}

/// Value of `health.failOnStaleThresholdOverride`: `true` is the same as
/// `"no-match"`, and `false` turns the gate off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum FailOnStaleThresholdOverride {
    /// `true` for the `no-match` level, `false` for no gate.
    Enabled(bool),
    /// The level of the gate.
    Level(StaleThresholdOverrideLevel),
}

impl FailOnStaleThresholdOverride {
    /// The level that this value arms, `None` when the gate is off.
    #[must_use]
    pub const fn level(self) -> Option<StaleThresholdOverrideLevel> {
        match self {
            Self::Enabled(true) => Some(StaleThresholdOverrideLevel::NoMatch),
            Self::Enabled(false) => None,
            Self::Level(level) => Some(level),
        }
    }
}

/// Which `thresholdOverrides` entries fail the `stale-threshold-override`
/// gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum StaleThresholdOverrideLevel {
    /// An entry that matches no analyzed file or function.
    NoMatch,
    /// An entry that matches no analyzed file or function, or that changes no
    /// result for one of its threshold dimensions.
    Stale,
}

impl StaleThresholdOverrideLevel {
    /// The kebab-case spelling of this level, as the config and the CLI
    /// write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoMatch => "no-match",
            Self::Stale => "stale",
        }
    }
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self {
            max_cyclomatic: default_max_cyclomatic(),
            cyclomatic_policy: CyclomaticPolicy::Standard,
            max_cognitive: default_max_cognitive(),
            max_crap: default_max_crap(),
            crap_refactor_band: default_crap_refactor_band(),
            max_unit_size: default_max_unit_size(),
            max_file_lines: 0,
            coverage: None,
            coverage_root: None,
            crap_coverage: CrapCoverage::Estimate,
            fail_on_unmatched_coverage: false,
            ignore: vec![],
            tailwind_ignore_patterns: vec![],
            threshold_overrides: vec![],
            ownership: OwnershipConfig::default(),
            change_coupling: ChangeCouplingConfig::default(),
            shallow_directories: ShallowDirectoriesConfig::default(),
            suggest_inline_suppression: default_suggest_inline_suppression(),
            inline_threshold_overrides: default_inline_threshold_overrides(),
            fail_on_stale_threshold_override: None,
        }
    }
}

/// Per-file or per-function health threshold override.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HealthThresholdOverride {
    /// Project-root-relative file globs this override applies to. A single `*`
    /// matches within one path segment; use `**` to match across directories.
    pub files: Vec<String>,
    /// Exact reported function names this override applies to. Leave empty to
    /// match every function in the matching files.
    ///
    /// Synthetic units match by their reported name, so `"<template>"` and
    /// `"<snippet:NAME>"` are valid. `"<module>"` is not valid because
    /// module-scope decision points feed only into aggregate file metrics and
    /// never produce a function finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
    /// Local cyclomatic complexity ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cyclomatic: Option<u16>,
    /// Local cognitive complexity ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cognitive: Option<u16>,
    /// Local CRAP score ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_crap: Option<f64>,
    /// Local unit-size ceiling in lines of code before reporting a function as
    /// a large function. Leave `functions` empty to relax the limit for every
    /// function in the matching files, including both `describe()` wrappers and
    /// `it()` blocks in test suites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_unit_size: Option<u32>,
    /// Local file-length ceiling in physical lines. Set to `0` to disable the
    /// file-length check for matching files. Applies to whole files, so
    /// `functions` must be empty when this field is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_lines: Option<u32>,
    /// Human-readable reason for the override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl HealthThresholdOverride {
    /// Return true when the override configures at least one local ceiling.
    #[must_use]
    pub const fn has_any_threshold(&self) -> bool {
        self.max_cyclomatic.is_some()
            || self.max_cognitive.is_some()
            || self.max_crap.is_some()
            || self.max_unit_size.is_some()
            || self.max_file_lines.is_some()
    }
}

impl HealthConfig {
    /// Whether the file-length check can report a finding: the global
    /// `maxFileLines` is above `0`, or an override sets a `maxFileLines`.
    #[must_use]
    pub fn file_lines_check_enabled(&self) -> bool {
        self.max_file_lines > 0
            || self
                .threshold_overrides
                .iter()
                .any(|entry| entry.max_file_lines.is_some_and(|max| max > 0))
    }

    /// Validate semantic constraints that serde cannot express.
    #[must_use]
    pub fn threshold_override_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (index, override_entry) in self.threshold_overrides.iter().enumerate() {
            if override_entry.files.is_empty() {
                errors.push(format!(
                    "health.thresholdOverrides[{index}].files must contain at least one pattern"
                ));
            }
            if !override_entry.has_any_threshold() {
                errors.push(format!(
                    "health.thresholdOverrides[{index}] must set at least one of maxCyclomatic, maxCognitive, maxCrap, maxUnitSize, or maxFileLines"
                ));
            }
            if override_entry.max_file_lines.is_some() && !override_entry.functions.is_empty() {
                errors.push(format!(
                    "health.thresholdOverrides[{index}].maxFileLines applies to whole files; move it to an entry without functions"
                ));
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_coupling_ranges_are_validated() {
        assert!(ChangeCouplingConfig::default().errors().is_empty());
        let at_bounds = ChangeCouplingConfig {
            max_files_per_commit: 1000,
            min_degree: 1.0,
            ..ChangeCouplingConfig::default()
        };
        assert!(at_bounds.errors().is_empty());

        for (max_files_per_commit, min_degree) in [(1, 0.3), (1001, 0.3), (30, -0.1), (30, 1.5)] {
            let config = ChangeCouplingConfig {
                max_files_per_commit,
                min_degree,
                ..ChangeCouplingConfig::default()
            };
            assert_eq!(
                config.errors().len(),
                1,
                "maxFilesPerCommit {max_files_per_commit}, minDegree {min_degree}"
            );
        }
        let nan = ChangeCouplingConfig {
            min_degree: f64::NAN,
            ..ChangeCouplingConfig::default()
        };
        assert_eq!(nan.errors().len(), 1);
    }

    #[test]
    fn health_config_defaults() {
        let config = HealthConfig::default();
        assert_eq!(config.max_cyclomatic, 20);
        assert_eq!(config.max_cognitive, 15);
        assert!((config.max_crap - 30.0).abs() < f64::EPSILON);
        assert_eq!(config.crap_refactor_band, 5);
        assert_eq!(config.max_unit_size, 60);
        assert!(config.coverage.is_none());
        assert!(config.coverage_root.is_none());
        assert!(config.ignore.is_empty());
        assert!(config.threshold_overrides.is_empty());
        assert_eq!(config.change_coupling.max_files_per_commit, 30);
        assert_eq!(config.change_coupling.min_revisions, 5);
        assert_eq!(config.change_coupling.min_shared_revisions, 5);
        assert!((config.change_coupling.min_degree - 0.3).abs() < f64::EPSILON);
        let ownership = OwnershipConfig::default();
        assert_eq!(config.ownership.bot_patterns, ownership.bot_patterns);
        assert_eq!(config.ownership.email_mode, ownership.email_mode);
    }

    #[test]
    fn health_config_json_all_fields() {
        let json = r#"{
            "maxCyclomatic": 30,
            "maxCognitive": 25,
            "maxCrap": 50.0,
            "crapRefactorBand": 3,
            "coverage": "coverage/coverage-final.json",
            "coverageRoot": "/ci/workspace",
            "ignore": ["**/generated/**", "vendor/**"],
            "thresholdOverrides": [{
                "files": ["components/auth/src/index.ts"],
                "functions": ["createAuthModule"],
                "maxCognitive": 25,
                "reason": "linear module assembly; agreed 2026-06"
            }]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.max_cyclomatic, 30);
        assert_eq!(config.max_cognitive, 25);
        assert!((config.max_crap - 50.0).abs() < f64::EPSILON);
        assert_eq!(config.crap_refactor_band, 3);
        assert_eq!(
            config.coverage,
            Some(PathBuf::from("coverage/coverage-final.json"))
        );
        assert_eq!(config.coverage_root, Some(PathBuf::from("/ci/workspace")));
        assert_eq!(config.ignore, vec!["**/generated/**", "vendor/**"]);
        assert_eq!(config.threshold_overrides.len(), 1);
        assert_eq!(
            config.threshold_overrides[0].files,
            vec!["components/auth/src/index.ts"]
        );
        assert_eq!(
            config.threshold_overrides[0].functions,
            vec!["createAuthModule"]
        );
        assert_eq!(config.threshold_overrides[0].max_cognitive, Some(25));
    }

    #[test]
    fn health_config_json_roundtrip() {
        let config = HealthConfig {
            max_cyclomatic: 50,
            cyclomatic_policy: CyclomaticPolicy::LiteralMembership,
            max_cognitive: 40,
            max_crap: 75.0,
            crap_refactor_band: 4,
            max_unit_size: 120,
            max_file_lines: 500,
            ignore: vec!["test/**".to_string()],
            tailwind_ignore_patterns: Vec::new(),
            threshold_overrides: vec![HealthThresholdOverride {
                files: vec!["src/auth.ts".to_string()],
                functions: Vec::new(),
                max_cyclomatic: Some(30),
                max_cognitive: None,
                max_crap: Some(45.0),
                max_unit_size: None,
                max_file_lines: None,
                reason: Some("framework assembly".to_string()),
            }],
            coverage: None,
            coverage_root: None,
            crap_coverage: CrapCoverage::Measured,
            fail_on_unmatched_coverage: true,
            ownership: OwnershipConfig::default(),
            change_coupling: ChangeCouplingConfig {
                min_degree: 0.4,
                ..ChangeCouplingConfig::default()
            },
            shallow_directories: ShallowDirectoriesConfig::default(),
            suggest_inline_suppression: false,
            inline_threshold_overrides: false,
            fail_on_stale_threshold_override: Some(FailOnStaleThresholdOverride::Level(
                StaleThresholdOverrideLevel::Stale,
            )),
        };
        let json = serde_json::to_string(&config).unwrap();
        let restored: HealthConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.max_cyclomatic, 50);
        assert_eq!(restored.crap_coverage, CrapCoverage::Measured);
        assert!(restored.fail_on_unmatched_coverage);
        assert_eq!(
            restored.cyclomatic_policy,
            CyclomaticPolicy::LiteralMembership
        );
        assert!((restored.change_coupling.min_degree - 0.4).abs() < f64::EPSILON);
        assert_eq!(restored.max_cognitive, 40);
        assert!((restored.max_crap - 75.0).abs() < f64::EPSILON);
        assert_eq!(restored.crap_refactor_band, 4);
        assert_eq!(restored.max_unit_size, 120);
        assert_eq!(restored.max_file_lines, 500);
        assert_eq!(restored.ignore, vec!["test/**"]);
        assert_eq!(restored.threshold_overrides.len(), 1);
        assert_eq!(restored.threshold_overrides[0].max_cyclomatic, Some(30));
        assert_eq!(restored.threshold_overrides[0].max_crap, Some(45.0));
        assert!(!restored.suggest_inline_suppression);
        assert!(!restored.inline_threshold_overrides);
        assert!(HealthConfig::default().inline_threshold_overrides);
        assert_eq!(
            restored.fail_on_stale_threshold_override,
            Some(FailOnStaleThresholdOverride::Level(
                StaleThresholdOverrideLevel::Stale
            ))
        );
    }

    #[test]
    fn fail_on_stale_threshold_override_values_arm_the_expected_level() {
        let level = |json: &str| {
            serde_json::from_str::<HealthConfig>(&format!(
                r#"{{"failOnStaleThresholdOverride": {json}}}"#
            ))
            .map(|config| {
                config
                    .fail_on_stale_threshold_override
                    .and_then(FailOnStaleThresholdOverride::level)
            })
        };
        assert_eq!(
            level("true").unwrap(),
            Some(StaleThresholdOverrideLevel::NoMatch)
        );
        assert_eq!(level("false").unwrap(), None);
        assert_eq!(
            level(r#""no-match""#).unwrap(),
            Some(StaleThresholdOverrideLevel::NoMatch)
        );
        assert_eq!(
            level(r#""stale""#).unwrap(),
            Some(StaleThresholdOverrideLevel::Stale)
        );
        assert!(level(r#""unused""#).is_err());
        assert_eq!(
            HealthConfig::default().fail_on_stale_threshold_override,
            None
        );
    }

    #[test]
    fn health_config_threshold_override_omitted_functions_matches_all() {
        let json = r#"{
            "thresholdOverrides": [{
                "files": ["src/auth.ts"],
                "maxCognitive": 25
            }]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        let override_entry = &config.threshold_overrides[0];
        assert!(override_entry.functions.is_empty());
        assert_eq!(override_entry.max_cognitive, Some(25));
        assert!(config.threshold_override_errors().is_empty());
    }

    #[test]
    fn health_config_threshold_override_validation_requires_files() {
        let json = r#"{
            "thresholdOverrides": [{
                "files": [],
                "maxCognitive": 25
            }]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.threshold_override_errors(),
            vec!["health.thresholdOverrides[0].files must contain at least one pattern"]
        );
    }

    #[test]
    fn health_config_threshold_override_validation_requires_threshold() {
        let json = r#"{
            "thresholdOverrides": [{
                "files": ["src/auth.ts"],
                "reason": "temporary"
            }]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.threshold_override_errors(),
            vec![
                "health.thresholdOverrides[0] must set at least one of maxCyclomatic, maxCognitive, maxCrap, maxUnitSize, or maxFileLines"
            ]
        );
    }

    #[test]
    fn health_config_threshold_override_max_unit_size_only_is_valid() {
        let json = r#"{
            "thresholdOverrides": [{
                "files": ["**/*.test.*"],
                "maxUnitSize": 500
            }]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        let override_entry = &config.threshold_overrides[0];
        assert_eq!(override_entry.max_unit_size, Some(500));
        assert!(override_entry.max_cyclomatic.is_none());
        assert!(override_entry.has_any_threshold());
        assert!(config.threshold_override_errors().is_empty());
    }

    #[test]
    fn health_config_threshold_override_max_file_lines() {
        let json = r#"{
            "maxFileLines": 500,
            "thresholdOverrides": [
                {"files": ["src/generated/**"], "maxFileLines": 0},
                {"files": ["src/a.ts"], "functions": ["f"], "maxFileLines": 900}
            ]
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.max_file_lines, 500);
        assert_eq!(config.threshold_overrides[0].max_file_lines, Some(0));
        assert!(config.threshold_overrides[0].has_any_threshold());
        assert_eq!(
            config.threshold_override_errors(),
            vec![
                "health.thresholdOverrides[1].maxFileLines applies to whole files; move it to an entry without functions"
            ]
        );
        assert_eq!(HealthConfig::default().max_file_lines, 0);
    }

    #[test]
    fn health_config_threshold_override_rejects_unknown_keys() {
        let err = serde_json::from_str::<HealthConfig>(
            r#"{"thresholdOverrides":[{"files":["src/auth.ts"],"maxCogntive":25}]}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("maxCogntive"));
    }

    #[test]
    fn ownership_config_default_has_bot_patterns() {
        let cfg = OwnershipConfig::default();
        assert!(cfg.bot_patterns.iter().any(|p| p == r"*\[bot\]*"));
        assert!(cfg.bot_patterns.iter().any(|p| p == "dependabot*"));
        assert!(cfg.bot_patterns.iter().any(|p| p == "github-actions*"));
        assert!(
            !cfg.bot_patterns.iter().any(|p| p == "*noreply*"),
            "*noreply* must not be a default bot pattern (filters real human \
             contributors using GitHub's privacy default email)"
        );
        assert_eq!(cfg.email_mode, EmailMode::Handle);
    }

    #[test]
    fn ownership_config_json_overrides_defaults() {
        let json = r#"{
            "ownership": {
                "botPatterns": ["custom-bot*"],
                "emailMode": "raw"
            }
        }"#;
        let config: HealthConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.ownership.bot_patterns, vec!["custom-bot*"]);
        assert_eq!(config.ownership.email_mode, EmailMode::Raw);
    }

    #[test]
    fn ownership_config_email_mode_kebab_case() {
        for (mode, repr) in [
            (EmailMode::Raw, "\"raw\""),
            (EmailMode::Handle, "\"handle\""),
            (EmailMode::Anonymized, "\"anonymized\""),
            (EmailMode::Hash, "\"hash\""),
        ] {
            let s = serde_json::to_string(&mode).unwrap();
            assert_eq!(s, repr);
            let back: EmailMode = serde_json::from_str(repr).unwrap();
            assert_eq!(back, mode);
        }
    }
}
