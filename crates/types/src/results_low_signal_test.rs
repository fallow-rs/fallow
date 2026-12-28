//! Low-signal test findings.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// Category of a low-signal test finding.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum LowSignalTestCategory {
    /// Test has no assertion, or only weak existence or non-throw assertions.
    Smoke,
    /// Test only asserts mock calls and never checks a value or state.
    MockCallMirror,
    /// Test awaits a real timer without fake timers.
    RealTimerWait,
    /// Test asserts elapsed wall-clock time with an ordering matcher.
    WallClockPerf,
    /// Parameterized `.each` table repeats an earlier row.
    DuplicateTableCase,
    /// Test callback body has no statements.
    EmptyTestBody,
    /// Test discards an assertion chain or an async assertion promise.
    DiscardedTestResult,
    /// Test file reaches zero production modules through runtime imports.
    NoProductionReach,
    /// Test runs assertions only inside a loop without a non-empty guard.
    UnguardedAssertionLoop,
}

impl LowSignalTestCategory {
    /// All valid category variants in canonical order.
    pub const ALL: &'static [Self] = &[
        Self::Smoke,
        Self::MockCallMirror,
        Self::RealTimerWait,
        Self::WallClockPerf,
        Self::DuplicateTableCase,
        Self::EmptyTestBody,
        Self::DiscardedTestResult,
        Self::NoProductionReach,
        Self::UnguardedAssertionLoop,
    ];

    /// All valid kebab-case category names.
    pub const ALL_NAMES: &'static [&'static str] = &[
        "smoke",
        "mock-call-mirror",
        "real-timer-wait",
        "wall-clock-perf",
        "duplicate-table-case",
        "empty-test-body",
        "discarded-test-result",
        "no-production-reach",
        "unguarded-assertion-loop",
    ];

    /// Canonical kebab-case name of this category.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Smoke => "smoke",
            Self::MockCallMirror => "mock-call-mirror",
            Self::RealTimerWait => "real-timer-wait",
            Self::WallClockPerf => "wall-clock-perf",
            Self::DuplicateTableCase => "duplicate-table-case",
            Self::EmptyTestBody => "empty-test-body",
            Self::DiscardedTestResult => "discarded-test-result",
            Self::NoProductionReach => "no-production-reach",
            Self::UnguardedAssertionLoop => "unguarded-assertion-loop",
        }
    }

    /// Parse a kebab-case category name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "smoke" => Some(Self::Smoke),
            "mock-call-mirror" => Some(Self::MockCallMirror),
            "real-timer-wait" => Some(Self::RealTimerWait),
            "wall-clock-perf" => Some(Self::WallClockPerf),
            "duplicate-table-case" => Some(Self::DuplicateTableCase),
            "empty-test-body" => Some(Self::EmptyTestBody),
            "discarded-test-result" => Some(Self::DiscardedTestResult),
            "no-production-reach" => Some(Self::NoProductionReach),
            "unguarded-assertion-loop" => Some(Self::UnguardedAssertionLoop),
            _ => None,
        }
    }
}

impl fmt::Display for LowSignalTestCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A test case that provides weak or noisy verification signal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LowSignalTest {
    /// Test file that contains the finding.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// 1-based line number of the test call or duplicate row.
    pub line: u32,
    /// 0-based byte column offset.
    pub col: u32,
    /// Low-signal test category.
    pub category: LowSignalTestCategory,
    /// Short evidence string describing why the test matched.
    pub evidence: String,
    /// Enclosing suite titles from outside in, then the test title.
    /// Non-literal titles are `null`.
    pub title_path: Vec<Option<String>>,
    /// The test ID in the format of mutation testing, with
    /// `test_id_exact`. Both fields are absent when a title in the path is
    /// not a literal and not a template literal.
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    pub test_id: Option<LowSignalTestId>,
    /// 1-based row of the `.each` table that repeats an earlier row, as in
    /// `evidence`. Only on `duplicate-table-case`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_row: Option<u32>,
}

/// The test ID of a low-signal test finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LowSignalTestId {
    /// `<file>::<suite> > <test>`, the test ID that `fallow mutation`
    /// reports for the test. `<file>` is relative to the project root. A
    /// repeated full name gets a ` (n)` suffix in source order. With more
    /// than one Vitest project, mutation adds a `<project>::` prefix that
    /// this ID does not have. A finding on a `.each` test gives the ID of
    /// its first row. A `duplicate-table-case` finding gives the ID of the
    /// repeated row, and no ID for a row of a `describe.each` table.
    #[serde(rename = "test_id")]
    pub id: String,
    /// `false` when the ID can differ from the runner ID (apart from the
    /// Vitest project prefix), or when the finding covers more than one
    /// test: a title that the runner formats (an `.each` placeholder such
    /// as `%s` or `$name`, or a template literal, given as source text), a
    /// `.each` test, a test in a `.each` suite, a test in a loop, a branch,
    /// a skipped suite or a function that is not a test or suite callback,
    /// or a ` (n)` number that such a test or a computed title before it
    /// can change.
    #[serde(rename = "test_id_exact")]
    pub exact: bool,
}

impl LowSignalTest {
    /// Human-readable message for this finding.
    #[must_use]
    pub fn message(&self) -> String {
        format!("low-signal test ({}): {}", self.category, self.evidence)
    }

    /// The title path as a stable key for finding identity and audit keys.
    ///
    /// The key encodes the path as a JSON array, so the segment boundaries
    /// stay distinct: `["checkout > saves"]` and `["checkout", "saves"]`
    /// give different keys. When a title is not a literal (`null`), the key
    /// also holds the line, because the path alone cannot tell such tests
    /// apart.
    #[must_use]
    pub fn identity_title_key(&self) -> String {
        let encoded = serde_json::to_string(&self.title_path).unwrap_or_default();
        if self.title_path.iter().any(Option::is_none) {
            format!("{encoded}@{}", self.line)
        } else {
            encoded
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{LowSignalTest, LowSignalTestCategory};

    fn finding(title_path: Vec<Option<&str>>, line: u32) -> LowSignalTest {
        LowSignalTest {
            path: PathBuf::from("src/a.test.ts"),
            line,
            col: 0,
            category: LowSignalTestCategory::Smoke,
            evidence: "no assertion".to_string(),
            title_path: title_path
                .into_iter()
                .map(|t| t.map(str::to_string))
                .collect(),
            test_id: None,
            table_row: None,
        }
    }

    #[test]
    fn title_key_keeps_segment_boundaries() {
        let flat = finding(vec![Some("checkout > saves")], 3);
        let nested = finding(vec![Some("checkout"), Some("saves")], 3);
        assert_ne!(flat.identity_title_key(), nested.identity_title_key());
    }

    #[test]
    fn title_key_ignores_the_line_of_a_literal_path() {
        let before = finding(vec![Some("checkout"), Some("saves")], 3);
        let after = finding(vec![Some("checkout"), Some("saves")], 30);
        assert_eq!(before.identity_title_key(), after.identity_title_key());
        let dynamic = finding(vec![Some("checkout"), None], 3);
        let moved = finding(vec![Some("checkout"), None], 30);
        assert_ne!(dynamic.identity_title_key(), moved.identity_title_key());
    }
}
