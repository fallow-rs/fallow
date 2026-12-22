//! The structured error envelope emitted on stdout for `--format json`.

use serde::Serialize;

/// Structured JSON error that a tool writes to stdout when `--format json` is
/// active and a command fails. It has no `kind` discriminator. The required
/// `error: true` member separates it from a success envelope, which carries a
/// `kind`. The error document is one of the root branches of the output
/// schema. A consumer that passes `--format json` and sees a non-zero exit
/// code parses this shape from stdout.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ErrorOutput {
    /// Shared Fallow protocol version.
    pub protocol_version: u32,
    /// Version of the error envelope.
    pub schema_version: u32,
    /// Type analysis status.
    pub type_aware: TypeAwareStatus,
    /// Always `true`. The discriminator that separates an error document from a
    /// success envelope (which instead carries a `kind`).
    pub error: bool,
    /// Human-readable error message.
    pub message: String,
    /// The process exit code the CLI returns alongside this document.
    pub exit_code: u8,
    /// Stable machine-readable code such as `FALLOW_INVALID_COVERAGE_PATH`,
    /// when the failure has one. Present so an agent can branch on the reason
    /// without pattern-matching the human message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Remediation hint for the caller, when the failure has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

impl ErrorOutput {
    /// Build an error envelope for the given message and exit code.
    #[must_use]
    pub fn new(message: impl Into<String>, exit_code: u8) -> Self {
        Self {
            protocol_version: crate::REPORT_PROTOCOL_VERSION,
            schema_version: 1,
            type_aware: TypeAwareStatus::default(),
            error: true,
            message: message.into(),
            exit_code,
            code: None,
            help: None,
        }
    }

    /// Attach a stable machine-readable code.
    #[must_use]
    pub fn with_code(mut self, code: Option<String>) -> Self {
        self.code = code;
        self
    }

    /// Attach a remediation hint.
    #[must_use]
    pub fn with_help(mut self, help: Option<String>) -> Self {
        self.help = help;
        self
    }
}

/// The `kind` of an `InfoOutput` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum InfoKind {
    /// The text of `--help`.
    Help,
    /// The text of `--version`.
    Version,
}

/// The JSON document that a tool writes to stdout for `--help` and
/// `--version` when `--format json` is active. It is a success document: it
/// has a `kind`, `exit_code` 0 and no `error` member.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfoOutput {
    /// The discriminator of the document.
    pub kind: InfoKind,
    /// Shared Fallow protocol version.
    pub protocol_version: u32,
    /// Version of this document.
    pub schema_version: u32,
    /// Type analysis status.
    pub type_aware: TypeAwareStatus,
    /// The text that the option prints in human output.
    pub message: String,
    /// The process exit code, which is always 0.
    pub exit_code: u8,
}

impl InfoOutput {
    /// Build the document for the given text.
    #[must_use]
    pub fn new(kind: InfoKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            protocol_version: crate::REPORT_PROTOCOL_VERSION,
            schema_version: 1,
            type_aware: TypeAwareStatus::default(),
            message: message.into(),
            exit_code: 0,
        }
    }
}

/// Type analysis status on the report root.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TypeAwareStatus {
    /// Whether this report uses type analysis.
    pub enabled: bool,
    /// Version of the analysis backend, when available.
    pub version: Option<String>,
}
