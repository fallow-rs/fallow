//! Per-test facts for the `low-signal-test` rule.

use crate::results::LowSignalTestCategory;

/// The test cases of one JavaScript or TypeScript file that match a
/// low-signal pattern, for every category. The detector selects the enabled
/// categories, so the facts do not depend on the configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct TestSignalFacts {
    /// The matches, in visit order.
    pub signals: Vec<TestSignal>,
    /// 1-based line and 0-based byte column of the first test case that the
    /// file does not skip.
    pub first_active_test: Option<(u32, u32)>,
    /// Whether the file contains an `import(expr)` or `require(expr)` whose
    /// specifier is not a string literal, including a discarded load.
    pub has_opaque_load: bool,
    /// Whether the file uses type-level assertions (`expectTypeOf`,
    /// `assertType`, or `@ts-expect-error`). They need no runtime import of a
    /// production module.
    pub has_type_assertions: bool,
}

/// One test case that matches a low-signal pattern.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct TestSignal {
    /// 1-based line number of the match.
    pub line: u32,
    /// 0-based byte column of the match.
    pub col: u32,
    /// The matched category.
    pub category: LowSignalTestCategory,
    /// A category that already reports this test. The match counts only when
    /// that category is off.
    pub covered_by: Option<LowSignalTestCategory>,
    /// Short evidence text.
    pub evidence: String,
    /// Enclosing suite titles from outside in, then the test title.
    pub title_path: Vec<Option<String>>,
    /// The name that a test runner gives the test, without the file part.
    pub test_name: Option<TestSignalName>,
    /// 1-based row of a `duplicate-table-case` match.
    pub table_row: Option<u32>,
}

impl TestSignal {
    /// Whether a run with the categories that `is_enabled` accepts reports
    /// this match.
    pub fn is_reported(&self, is_enabled: impl Fn(LowSignalTestCategory) -> bool) -> bool {
        is_enabled(self.category) && !self.covered_by.is_some_and(is_enabled)
    }
}

/// The name of one test, without the file part.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct TestSignalName {
    /// The full name with its ` (n)` suffix.
    pub name: String,
    /// `false` when the runner name can differ, or when the match covers
    /// more than one test.
    pub exact: bool,
}
