//! Shared language-neutral finding, location, and action types.
//!
//! These types define the Phase 0 target shape for language-neutral findings.
//! No existing v1 analyzer report emits [`Finding`] yet, and [`Finding`] does
//! not parse legacy v1 `findings[]` rows directly.

use serde::{Deserialize, Serialize};

/// Severity level of a finding.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// A finding that fails an error-level gate.
    Error,
    /// A finding that warns without failing an error-only gate.
    Warn,
    /// An informational finding.
    Info,
}

/// Analysis category that produced a finding or report.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AnalysisKind {
    /// Dead-code and unused-symbol analysis.
    DeadCode,
    /// Code-duplication analysis.
    Duplication,
    /// Code-health and complexity analysis.
    Health,
    /// Architecture boundary and cycle analysis.
    Architecture,
    /// Security candidate analysis.
    Security,
    /// Mutation testing analysis.
    Mutation,
    /// Runtime coverage analysis.
    Coverage,
    /// Feature-flag analysis.
    Flags,
}

/// Source language of a finding.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// TypeScript source code.
    TypeScript,
    /// JavaScript source code.
    JavaScript,
    /// Rust source code.
    Rust,
    /// Another source language not listed as a dedicated variant.
    #[serde(other)]
    Other,
}

/// Source location of a finding.
///
/// Line numbers are 1-based and column numbers are 0-based UTF-8 byte offsets.
/// When end coordinates are present, `(line, col)..(end_line, end_col)` forms a
/// half-open range with an exclusive end column.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Location {
    /// File path relative to the project root, with `/` separators.
    pub path: String,
    /// One-based start line number, when the finding points to a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Zero-based UTF-8 byte column offset on `line`, when the finding points to a column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// One-based end line number, when the finding spans a range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    /// Zero-based exclusive UTF-8 byte column offset on `end_line`, when the finding spans a range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_col: Option<u32>,
}

impl Location {
    /// Build a file-level location with no line or column numbers.
    #[must_use]
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            line: None,
            col: None,
            end_line: None,
            end_col: None,
        }
    }

    /// Build a point location with a line and column.
    #[must_use]
    pub fn line_col(path: impl Into<String>, line: u32, col: u32) -> Self {
        Self {
            path: path.into(),
            line: Some(line),
            col: Some(col),
            end_line: None,
            end_col: None,
        }
    }

    /// Attach an end line and column to form a range location.
    #[must_use]
    pub const fn with_end(mut self, end_line: u32, end_col: u32) -> Self {
        self.end_line = Some(end_line);
        self.end_col = Some(end_col);
        self
    }

    /// Check the path and the range. A consumer calls this before it uses a
    /// location of a report that it did not write. The path `"."` stands for
    /// the whole project.
    ///
    /// # Errors
    ///
    /// Returns the reason when the path can leave the project root, a line
    /// number is zero, or the range ends before it starts.
    pub fn validate(&self) -> Result<(), String> {
        if self.path != "." {
            validate_relative_path(&self.path)?;
        }
        if self.line == Some(0) || self.end_line == Some(0) {
            return Err("line numbers start at 1".to_owned());
        }
        let (Some(line), Some(end_line)) = (self.line, self.end_line) else {
            return Ok(());
        };
        let columns = self.col.zip(self.end_col).unwrap_or_default();
        validate_range((line, columns.0), (end_line, columns.1))
    }
}

/// Refuse a path that is not relative to the project root with `/`
/// separators, or that can leave the root on any platform.
fn validate_relative_path(path: &str) -> Result<(), String> {
    let has_drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    let reason = if path.is_empty() {
        "is empty"
    } else if path.contains('\0') {
        "contains a NUL byte"
    } else if path.contains('\\') {
        "contains a backslash"
    } else if path.starts_with('/') || has_drive {
        "is absolute"
    } else if path == "." {
        "names no file"
    } else if path.split('/').any(|segment| segment == "..") {
        "contains a `..` segment"
    } else {
        return Ok(());
    };
    Err(format!("path {path:?} {reason}"))
}

/// Refuse a range whose end is before its start. An empty range is valid.
fn validate_range(start: (u32, u32), end: (u32, u32)) -> Result<(), String> {
    if end < start {
        return Err(format!(
            "range ends at {}:{}, before its start at {}:{}",
            end.0, end.1, start.0, start.1
        ));
    }
    Ok(())
}

/// A line-and-column text replacement in a single file.
///
/// Line numbers are 1-based and column numbers are 0-based UTF-8 byte offsets.
/// The range `(start_line, start_col)..(end_line, end_col)` is half-open: the
/// start position is inclusive and the end position is exclusive. Equal start
/// and end coordinates represent an insertion.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TextEdit {
    /// File path relative to the project root, with `/` separators.
    pub path: String,
    /// One-based start line of the range to replace.
    pub start_line: u32,
    /// Zero-based inclusive UTF-8 byte column offset on `start_line`.
    pub start_col: u32,
    /// One-based end line of the range to replace.
    pub end_line: u32,
    /// Zero-based exclusive UTF-8 byte column offset on `end_line`.
    pub end_col: u32,
    /// Replacement text to write over the range.
    pub replacement: String,
}

impl TextEdit {
    /// Build a text edit over a line-and-column range.
    #[must_use]
    pub fn new(
        path: impl Into<String>,
        start_line: u32,
        start_col: u32,
        end_line: u32,
        end_col: u32,
        replacement: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            start_line,
            start_col,
            end_line,
            end_col,
            replacement: replacement.into(),
        }
    }

    /// Check the path and the range. A consumer calls this before it applies
    /// an edit of a report that it did not write. An insertion with an empty
    /// range is valid.
    ///
    /// # Errors
    ///
    /// Returns the reason when the path can leave the project root or names no
    /// file, a line number is zero, or the range ends before it starts.
    pub fn validate(&self) -> Result<(), String> {
        validate_relative_path(&self.path)?;
        if self.start_line == 0 || self.end_line == 0 {
            return Err("line numbers start at 1".to_owned());
        }
        validate_range(
            (self.start_line, self.start_col),
            (self.end_line, self.end_col),
        )
    }
}

/// A remediation or suppression action attached to a finding.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Action {
    /// Kebab-case action identifier, serialized as `"type"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// True when the tool can apply this action automatically.
    pub auto_fixable: bool,
    /// Human-readable description of the action.
    pub description: String,
    /// Optional context note explaining caveats or manual steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Optional inline suppression comment to insert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Concrete source edits that apply this action, when available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<TextEdit>,
}

impl Action {
    /// Build an action with its type identifier, auto-fix flag, and description.
    #[must_use]
    pub fn new(
        kind: impl Into<String>,
        auto_fixable: bool,
        description: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            auto_fixable,
            description: description.into(),
            note: None,
            comment: None,
            edits: Vec::new(),
        }
    }

    /// Attach a context note to this action.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Attach an inline suppression comment to this action.
    #[must_use]
    pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
        self.comment = Some(comment.into());
        self
    }

    /// Attach source text edits to this action.
    #[must_use]
    pub fn with_edits(mut self, edits: Vec<TextEdit>) -> Self {
        self.edits = edits;
        self
    }
}

/// A language-neutral finding emitted by a fallow analyzer.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Finding {
    /// Stable identifier for this finding.
    pub finding_id: String,
    /// Canonical rule identifier, such as `"unused-export"`.
    pub rule: String,
    /// Effective severity of this finding.
    pub severity: Severity,
    /// Analysis category that produced this finding.
    pub analysis: AnalysisKind,
    /// Source language of the analyzed file, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<Language>,
    /// Human-readable message describing the finding.
    pub message: String,
    /// Primary source location of the finding.
    pub location: Location,
    /// Remediation and suppression actions for this finding.
    #[serde(default)]
    pub actions: Vec<Action>,
    /// True when the finding was introduced by the current change set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<bool>,
}

impl Finding {
    /// Build a finding with its required identity, rule, severity, analysis
    /// kind, message, and source location.
    #[must_use]
    pub fn new(
        finding_id: impl Into<String>,
        rule: impl Into<String>,
        severity: Severity,
        analysis: AnalysisKind,
        message: impl Into<String>,
        location: Location,
    ) -> Self {
        Self {
            finding_id: finding_id.into(),
            rule: rule.into(),
            severity,
            analysis,
            language: None,
            message: message.into(),
            location,
            actions: Vec::new(),
            introduced: None,
        }
    }

    /// Set the source language of this finding.
    #[must_use]
    pub const fn with_language(mut self, language: Language) -> Self {
        self.language = Some(language);
        self
    }

    /// Attach remediation or suppression actions to this finding.
    #[must_use]
    pub fn with_actions(mut self, actions: Vec<Action>) -> Self {
        self.actions = actions;
        self
    }

    /// Mark whether this finding was introduced by the current change set.
    #[must_use]
    pub const fn with_introduced(mut self, introduced: bool) -> Self {
        self.introduced = Some(introduced);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_can_leave_the_root_is_not_valid() {
        for path in [
            "",
            "/etc/a",
            "C:/a",
            "c:a",
            "src\\a.ts",
            "../a",
            "src/../a",
            "a/..",
            "a\0b",
        ] {
            assert!(Location::file(path).validate().is_err(), "{path:?}");
            assert!(
                TextEdit::new(path, 1, 0, 1, 0, "").validate().is_err(),
                "{path:?}"
            );
        }
        for path in ["src/a.ts", "a..b/...c", ".github/a.yml", "src/[id].ts"] {
            assert_eq!(Location::file(path).validate(), Ok(()), "{path}");
        }
        assert_eq!(Location::file(".").validate(), Ok(()));
        assert!(TextEdit::new(".", 1, 0, 1, 0, "").validate().is_err());
    }

    #[test]
    fn a_range_starts_at_line_one_and_does_not_end_before_its_start() {
        for (range, valid) in [
            ((1, 0, 1, 0), true),
            ((1, 4, 2, 0), true),
            ((0, 0, 1, 0), false),
            ((1, 0, 0, 0), false),
            ((2, 0, 1, 9), false),
            ((2, 5, 2, 4), false),
        ] {
            let (line, col, end_line, end_col) = range;
            let edit = TextEdit::new("a.ts", line, col, end_line, end_col, "x");
            assert_eq!(edit.validate().is_ok(), valid, "{range:?}");
            let location = Location::line_col("a.ts", line, col).with_end(end_line, end_col);
            assert_eq!(location.validate().is_ok(), valid, "{range:?}");
        }
        assert_eq!(Location::line_col("a.ts", 3, 7).validate(), Ok(()));
    }
}
