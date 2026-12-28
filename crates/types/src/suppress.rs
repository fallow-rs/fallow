//! Inline suppression comment types and rule definitions.

pub use crate::finding_meta::{DEAD_CODE_FILTER_FLAGS, KNOWN_FINDING_KIND_NAMES};

pub use crate::rules::Rule;
use crate::rules::{RULE_GROUPS, RuleSet};

impl Rule {
    /// Whether dead-code stale-suppression detection skips this kind.
    ///
    /// Non-core kinds are checked by other commands (`fallow duplication`,
    /// `fallow health`, `fallow flags`, `fallow audit`) or are manifest-level
    /// rules with no file-scoped core detector consuming them via
    /// `SuppressionContext`.
    #[must_use]
    pub fn is_non_core_stale_kind(self) -> bool {
        NON_CORE_KINDS.contains(&self)
    }

    /// Each token selects exactly the rule with this report code.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        Self::from_code(token)
    }

    /// One-based index for versioned caches. Zero means suppress all rules.
    #[must_use]
    pub const fn cache_index(self) -> u8 {
        self as u8 + 1
    }

    /// Decode an index from the current cache version.
    #[must_use]
    pub fn from_cache_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index.checked_sub(1)?)).copied()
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
    /// A regular finding-kind token such as `unused-export` or bare
    /// `policy-violation`.
    Finding(Rule),
    /// A single marker for the members of a registered group.
    Group(RuleGroup),
    /// A scoped rule-pack policy token such as
    /// `policy-violation:team-policy/no-child-process`.
    PolicyRule(PolicyRuleSuppression),
}

/// Index in the group table, stored with the versioned suppression cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleGroup(u8);

const _: () = assert!(Rule::COUNT + RULE_GROUPS.len() <= u8::MAX as usize);

impl RuleGroup {
    /// Resolve groups containing a suppressible rule.
    pub fn parse(token: &str) -> Option<Self> {
        let index = RULE_GROUPS.iter().position(|(name, rules)| {
            *name == token
                && rules
                    .iter()
                    .any(|rule| rule.descriptor().suppress.is_some())
        })?;
        Some(Self(index as u8))
    }
    /// Rules covered by this marker.
    pub const fn members(self) -> RuleSet {
        RULE_GROUPS[self.0 as usize].1
    }
    /// Canonical group token.
    pub const fn name(self) -> &'static str {
        RULE_GROUPS[self.0 as usize].0
    }
    /// Stable within one suppression cache version.
    pub const fn cache_index(self) -> u8 {
        Rule::COUNT as u8 + 1 + self.0
    }
}

impl SuppressionTarget {
    /// Decode an individual code or a group in a suppression cache.
    pub fn from_cache_index(index: u8) -> Option<Self> {
        if let Some(rule) = Rule::from_cache_index(index) {
            return Some(Self::Finding(rule));
        }
        let group = index.checked_sub(Rule::COUNT as u8 + 1)?;
        RULE_GROUPS
            .get(group as usize)
            .map(|_| Self::Group(RuleGroup(group)))
    }

    /// Return the regular rule when this target is a bare finding-kind
    /// token.
    #[must_use]
    pub const fn finding_kind(&self) -> Option<Rule> {
        match self {
            Self::Finding(kind) => Some(*kind),
            Self::PolicyRule(_) | Self::Group(_) => None,
        }
    }

    /// Canonical suppression token for output and active-suppression capture.
    #[must_use]
    pub fn token(&self) -> String {
        match self {
            Self::Finding(kind) => finding_kind_to_kebab(*kind).to_owned(),
            Self::PolicyRule(rule) => rule.token(),
            Self::Group(group) => group.name().to_owned(),
        }
    }
}

/// rules whose staleness dead-code analysis does not check.
///
/// Covers kinds checked outside dead-code detection (`fallow duplication`,
/// `fallow health`, `fallow flags`, `fallow audit`) and manifest-level rules
/// with no file-scoped core detector. Both core stale-suppression filtering
/// and `fallow project suppressions` inventory reporting read this list so they stay
/// in sync.
pub const NON_CORE_KINDS: &[Rule] = &[
    Rule::MissingSuppressionReason,
    Rule::UnusedOptionalDependency,
    Rule::SharedState,
    Rule::HighCyclomaticComplexity,
    Rule::HighCognitiveComplexity,
    Rule::HighCrapScore,
    Rule::LongFile,
    Rule::UntestedFile,
    Rule::UntestedExport,
    Rule::FeatureFlag,
    Rule::CodeDuplication,
    Rule::InvalidSuppressionMarker,
    Rule::InvalidThresholdOverride,
    Rule::CssTokenDrift,
    Rule::CssDuplicateBlock,
    Rule::CssSelectorComplexity,
    Rule::CssDeadSurface,
    Rule::CssBrokenReference,
    Rule::UnusedDependency,
    Rule::UnconsumedWorkspaceExport,
    Rule::UnusedPackageImport,
    Rule::MissingPackageTarget,
    Rule::UnusedDevDependency,
    Rule::UnlistedDependency,
    Rule::UnlistedBinary,
    Rule::TypeOnlyDependency,
    Rule::TestOnlyDependency,
    Rule::DevDependencyInProduction,
    Rule::UnusedCatalogEntry,
    Rule::EmptyCatalogGroup,
    Rule::UnresolvedCatalogReference,
    Rule::UnusedDependencyOverride,
    Rule::MisconfiguredDependencyOverride,
    Rule::StaleSuppression,
    // Diff-risk rules: `fallow audit` consumes these tokens from the head
    // text of changed files, so no core detector checks them.
    Rule::WeakenedTest,
    Rule::AddedSuppression,
    Rule::TestOnlyBranch,
    Rule::DivergedCloneSibling,
    Rule::AddedDependency,
    Rule::DroppedMappedColumn,
];

/// Convert a [`Rule`] to its canonical suppression token.
#[must_use]
pub fn finding_kind_to_kebab(kind: Rule) -> &'static str {
    kind.descriptor().code
}

/// Parse a suppression token into a structured target.
#[must_use]
pub fn parse_suppression_target(token: &str) -> Option<SuppressionTarget> {
    parse_policy_rule_suppression_token(token)
        .map(SuppressionTarget::PolicyRule)
        .or_else(|| Rule::parse(token).map(SuppressionTarget::Finding))
        .or_else(|| RuleGroup::parse(token).map(SuppressionTarget::Group))
}

/// Reserved policy pack name for top-level `bannedDependencies` config rules.
pub const BANNED_DEPENDENCIES_PACK: &str = "banned-dependencies";

/// Parse canonical scoped policy suppression tokens.
#[must_use]
pub fn parse_policy_rule_suppression_token(token: &str) -> Option<PolicyRuleSuppression> {
    let identity = token.strip_prefix("policy-violation:")?;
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
/// use fallow_types::suppress::{Suppression, Rule};
///
/// // File-wide suppression (line 0, no specific kind)
/// let file_wide = Suppression::all(0, 1);
/// assert_eq!(file_wide.line, 0);
///
/// // Line-specific suppression for unused exports
/// let line_suppress = Suppression::finding(42, 41, Rule::UnusedExport);
/// assert_eq!(line_suppress.finding_kind_target(), Some(Rule::UnusedExport));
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
    /// None = suppress all rules on this line or file.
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

    /// Build a regular finding-kind suppression.
    #[must_use]
    pub const fn finding(line: u32, comment_line: u32, kind: Rule) -> Self {
        Self {
            line,
            comment_line,
            target: Some(SuppressionTarget::Finding(kind)),
            reason: None,
            scope: SuppressionScope::for_line(line),
        }
    }

    /// Build a range suppression for one rule.
    ///
    /// `first_line` is the first line inside the range, `comment_line` the
    /// line of the `fallow-ignore-start` comment, and `end_line` the line of
    /// the `fallow-ignore-end` comment.
    #[must_use]
    pub const fn range(first_line: u32, comment_line: u32, end_line: u32, kind: Rule) -> Self {
        Self {
            line: first_line,
            comment_line,
            target: Some(SuppressionTarget::Finding(kind)),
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

    /// The bare rule if this suppression targets one.
    #[must_use]
    pub const fn finding_kind_target(&self) -> Option<Rule> {
        match &self.target {
            Some(SuppressionTarget::Finding(kind)) => Some(*kind),
            _ => None,
        }
    }

    /// The scoped policy target if this suppression targets one rule-pack rule.
    #[must_use]
    pub const fn policy_rule_target(&self) -> Option<&PolicyRuleSuppression> {
        match &self.target {
            Some(SuppressionTarget::PolicyRule(rule)) => Some(rule),
            _ => None,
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

    /// Whether this suppression covers a regular rule on a line.
    ///
    /// Scoped policy-rule targets intentionally do not match this generic
    /// predicate. Policy detection uses [`Self::matches_policy_rule`] so the
    /// exact pack and rule id are available.
    #[must_use]
    pub fn matches_finding_kind(&self, line: u32, kind: Rule) -> bool {
        self.applies_to_line(line)
            && match &self.target {
                None => true,
                Some(SuppressionTarget::Finding(target_kind)) => *target_kind == kind,
                Some(SuppressionTarget::Group(group)) => {
                    group.members().contains(kind)
                        && kind.descriptor().suppress.is_some()
                        && (self.scope == SuppressionScope::File
                            || !kind.descriptor().suppress_file_level())
                }
                Some(SuppressionTarget::PolicyRule(_)) => false,
            }
    }

    /// Whether this suppression hides a stale-suppression finding for the
    /// suppression comment on `comment_line`.
    ///
    /// An explicit rule or group covering `stale-suppression` hides the finding. A
    /// marker with no kind does not, so a chain of markers cannot hide each
    /// other. A `stale-suppression` comment is never stale itself.
    #[must_use]
    pub fn hides_stale_finding_on(&self, comment_line: u32) -> bool {
        self.target.is_some() && self.matches_finding_kind(comment_line, Rule::StaleSuppression)
    }

    /// Whether this suppression covers a policy finding on a line.
    #[must_use]
    pub fn matches_policy_rule(&self, line: u32, pack: &str, rule_id: &str) -> bool {
        self.applies_to_line(line)
            && match &self.target {
                None | Some(SuppressionTarget::Finding(Rule::PolicyViolation)) => true,
                Some(SuppressionTarget::Finding(_) | SuppressionTarget::Group(_)) => false,
                Some(SuppressionTarget::PolicyRule(target)) => {
                    target.pack == pack && target.rule_id == rule_id
                }
            }
    }
}

/// Check if a specific finding at a given line should be suppressed.
#[must_use]
pub fn is_suppressed(suppressions: &[Suppression], line: u32, kind: Rule) -> bool {
    suppressions
        .iter()
        .any(|suppression| suppression.matches_finding_kind(line, kind))
}

/// Check if the entire file is suppressed for rules that do not have line numbers.
#[must_use]
pub fn is_file_suppressed(suppressions: &[Suppression], kind: Rule) -> bool {
    suppressions.iter().any(|suppression| {
        suppression.scope == SuppressionScope::File && suppression.matches_finding_kind(0, kind)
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
    /// A range marker without a rule. A range needs
    /// `code-duplication`.
    MissingKind,
    /// A range marker names a rule other than `code-duplication`.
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

impl RangeMarkerProblem {
    /// Name the unsupported token when one marker has more than one problem.
    #[must_use]
    pub fn description(&self) -> String {
        let message = self.kind.description();
        match &self.token {
            Some(token) => format!("{message} (`{token}`)"),
            None => message.to_owned(),
        }
    }
}

/// A suppression token that did not parse to any known `Rule`.
///
/// Emitted alongside `Suppression` when a `// fallow-ignore-*` marker contains
/// a typo or an obsolete finding-kind name. The known tokens on the same marker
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

/// Retired aliases mapped to their current suppression target names.
const RETIRED_NAME_ALIASES: &[(&str, &str)] = &[
    ("complexity-cyclomatic", "high-cyclomatic-complexity"),
    ("complexity-cognitive", "high-cognitive-complexity"),
    ("complexity-crap", "high-crap-score"),
    ("complexity-file-lines", "long-file"),
    ("file-lines", "long-file"),
    ("coverage-gap", "coverage-gaps"),
    ("security-sink", "security-sinks"),
    ("security-client-server-leak", "server-leaks"),
];

/// Retired aliases mapped to their current `Rule` variants.
const RETIRED_RULE_ALIASES: &[(&str, Rule)] = &[
    ("unused-dev-deps", Rule::UnusedDevDependency),
    ("unused-optional-deps", Rule::UnusedOptionalDependency),
    ("boundary-calls", Rule::BoundaryCallViolation),
    ("boundary-coverage-violations", Rule::BoundaryCoverage),
    ("catalog", Rule::UnusedCatalogEntry),
    ("empty-catalog", Rule::EmptyCatalogGroup),
    ("unresolved-catalog", Rule::UnresolvedCatalogReference),
    ("unused-override", Rule::UnusedDependencyOverride),
    ("unused-overrides", Rule::UnusedDependencyOverride),
    (
        "misconfigured-override",
        Rule::MisconfiguredDependencyOverride,
    ),
    (
        "misconfigured-overrides",
        Rule::MisconfiguredDependencyOverride,
    ),
];

/// Suggest a report code when an unknown token is a retired alias, a plural
/// spelling, or a close typo. Distant tokens return `None` so callers stay
/// silent instead of recommending an unrelated rule.
#[must_use]
pub fn closest_known_kind_name(input: &str) -> Option<&'static str> {
    if input.is_empty() || Rule::from_code(input).is_some() || RuleGroup::parse(input).is_some() {
        return None;
    }
    if let Some((_, target)) = RETIRED_NAME_ALIASES.iter().find(|(old, _)| *old == input) {
        return Some(target);
    }
    if let Some((_, rule)) = RETIRED_RULE_ALIASES.iter().find(|(old, _)| *old == input) {
        return Some(rule.descriptor().code);
    }
    let normalized = input.to_ascii_lowercase().replace('_', "-");
    if let Some(rule) = Rule::from_code(&normalized) {
        return Some(rule.descriptor().code);
    }
    if let Some(group) = RuleGroup::parse(&normalized) {
        return Some(group.name());
    }
    if let Some(stem) = normalized.strip_suffix("ies") {
        let singular = format!("{stem}y");
        if let Some(rule) = Rule::from_code(&singular) {
            return Some(rule.descriptor().code);
        }
    }
    crate::levenshtein::closest_match(
        &normalized,
        KNOWN_FINDING_KIND_NAMES.iter().copied().chain(
            RULE_GROUPS
                .iter()
                .filter_map(|(name, _)| RuleGroup::parse(name).map(|g| g.name())),
        ),
    )
}

/// Keep the pack and rule ID when a scoped policy token uses the old prefix.
#[must_use]
pub fn suppression_suggestion(token: &str) -> Option<String> {
    if let Some(target) = token.strip_prefix("policy-violations:") {
        let corrected = format!("policy-violation:{target}");
        if parse_policy_rule_suppression_token(&corrected).is_some() {
            return Some(corrected);
        }
    }
    closest_known_kind_name(token).map(str::to_owned)
}

/// Explain an invalid target independently of the other tokens in its comment.
#[must_use]
pub fn unknown_suppression_message(token: &str) -> String {
    let hint = suppression_suggestion(token)
        .map_or_else(String::new, |code| format!(" Did you mean '{code}'?"));
    format!("Unknown suppression rule '{token}'.{hint} Other tokens on this line still apply.")
}

const _: () = assert!(std::mem::size_of::<Rule>() == 1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_tokens_are_report_codes() {
        for meta in &crate::rules::RULES {
            assert_eq!(Rule::parse(meta.code), Some(meta.rule));
            assert_eq!(finding_kind_to_kebab(meta.rule), meta.code);
        }
        for retired in [
            "circular-dependencies",
            "boundary-calls",
            "catalog",
            "policy-violations",
        ] {
            assert_eq!(Rule::parse(retired), None);
        }
    }

    #[test]
    fn finding_kind_parse_accepts_diff_risk_tokens() {
        let cases = [
            ("weakened-test", Rule::WeakenedTest),
            ("added-suppression", Rule::AddedSuppression),
            ("test-only-branch", Rule::TestOnlyBranch),
            ("diverged-clone-sibling", Rule::DivergedCloneSibling),
            ("added-dependency", Rule::AddedDependency),
            ("dropped-mapped-column", Rule::DroppedMappedColumn),
        ];
        for (token, kind) in cases {
            assert_eq!(Rule::parse(token), Some(kind), "{token}");
            assert_eq!(finding_kind_to_kebab(kind), token);
        }
    }

    #[test]
    fn finding_kind_from_str_unknown() {
        assert_eq!(Rule::parse("foo"), None);
        assert_eq!(Rule::parse(""), None);
    }

    #[test]
    fn finding_kind_from_str_near_misses() {
        assert_eq!(Rule::parse("Unused-File"), None);
        assert_eq!(Rule::parse("UNUSED-EXPORT"), None);
        assert_eq!(Rule::parse("unused_file"), None);
        assert_eq!(Rule::parse("unused-files"), None);
    }

    #[test]
    fn cache_indices_reserve_zero_for_blanket_suppressions() {
        for &rule in Rule::ALL {
            assert_eq!(Rule::from_cache_index(rule.cache_index()), Some(rule));
        }
        assert_eq!(Rule::from_cache_index(0), None);
        assert_eq!(Rule::from_cache_index(u8::MAX), None);
    }

    #[test]
    fn suppression_predicates_match_lines_and_file_wide_markers() {
        let suppressions = vec![
            Suppression::finding(42, 41, Rule::UnusedExport),
            Suppression::all(0, 1),
        ];

        assert!(is_suppressed(&suppressions, 42, Rule::UnusedExport));
        assert!(is_suppressed(&suppressions, 10, Rule::UnusedType));
        assert!(is_file_suppressed(&suppressions, Rule::UnusedFile));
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
        assert!(!suppression.matches_finding_kind(7, Rule::PolicyViolation));
    }

    #[test]
    fn banned_dependency_pattern_rejects_comma() {
        assert!(banned_dependency_pattern_error("a,b").is_some());
        assert!(banned_dependency_pattern_error("@scope/a,b").is_some());
    }

    #[test]
    fn known_finding_kind_names_parses_each_entry() {
        for &name in KNOWN_FINDING_KIND_NAMES.iter() {
            assert!(
                Rule::parse(name).is_some(),
                "KNOWN_FINDING_KIND_NAMES contains '{name}' but Rule::parse rejects it"
            );
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: edit distance over every rule in safe code"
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
        ignore = "too slow under Miri: edit distance over every rule in safe code"
    )]
    fn closest_known_kind_name_withholds_distant_tokens_and_maps_retired_aliases() {
        assert_eq!(closest_known_kind_name("COMPLEXITY"), Some("complexity"));
        assert_eq!(
            closest_known_kind_name("coverage_gaps"),
            Some("coverage-gaps")
        );
        assert_eq!(closest_known_kind_name("xyzzy"), None);
        assert_eq!(closest_known_kind_name("dupes"), None);
        assert_eq!(closest_known_kind_name("typo-code"), None);
        assert_eq!(
            closest_known_kind_name("circular-dependencies"),
            Some("circular-dependency")
        );
        assert_eq!(
            closest_known_kind_name("unused_dependencies"),
            Some("unused-dependency")
        );
        assert_eq!(
            closest_known_kind_name("boundary-calls"),
            Some("boundary-call-violation")
        );
        assert_eq!(
            suppression_suggestion("policy-violations:pack/id").as_deref(),
            Some("policy-violation:pack/id")
        );
        assert_eq!(closest_known_kind_name(""), None);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "too slow under Miri: edit distance over every rule in safe code"
    )]
    fn closest_known_kind_name_skips_exact_match() {
        assert_eq!(closest_known_kind_name("unused-export"), None);
    }
}
