//! Low-signal test findings.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::serde_path;

/// Category of a low-signal test finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
}

impl LowSignalTestCategory {
    /// All valid category variants in canonical order.
    pub const ALL: &'static [Self] = &[
        Self::Smoke,
        Self::MockCallMirror,
        Self::RealTimerWait,
        Self::WallClockPerf,
        Self::DuplicateTableCase,
    ];

    /// All valid kebab-case category names.
    pub const ALL_NAMES: &'static [&'static str] = &[
        "smoke",
        "mock-call-mirror",
        "real-timer-wait",
        "wall-clock-perf",
        "duplicate-table-case",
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
}

impl LowSignalTest {
    /// Human-readable message for this finding.
    #[must_use]
    pub fn message(&self) -> String {
        format!("low-signal test ({}): {}", self.category, self.evidence)
    }

    /// Joined title path for stable finding and audit keys.
    ///
    /// Includes the line number when any title in `title_path` is `None`.
    #[must_use]
    pub fn identity_title_key(&self) -> String {
        let mut has_null = false;
        let joined = self
            .title_path
            .iter()
            .map(|part| match part {
                Some(title) => title.as_str(),
                None => {
                    has_null = true;
                    "<null>"
                }
            })
            .collect::<Vec<_>>()
            .join(" > ");
        if has_null {
            format!("{joined}@{}", self.line)
        } else {
            joined
        }
    }
}
