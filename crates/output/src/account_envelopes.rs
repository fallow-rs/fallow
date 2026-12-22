//! Reports of the license, cloud, telemetry and feedback commands.

use serde::Serialize;

/// The state of the license.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LicenseState {
    /// The license is active.
    Valid,
    /// The license expired, and the paid features still run.
    ExpiredWarning,
    /// The license expired, and the output has a watermark.
    ExpiredWatermark,
    /// The license expired, and the paid features are blocked.
    HardFail,
    /// There is no license.
    Missing,
}

/// The report of `fallow license status`, `activate`, `refresh` and
/// `deactivate`. It never holds the license token.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow license status|activate|refresh|deactivate --format json")
)]
pub struct LicenseStatusOutput {
    /// Version of the license report. The report header replaces it.
    pub schema_version: u32,
    /// The state of the license.
    pub state: LicenseState,
    /// The license tier. `null` when there is no license.
    pub tier: Option<String>,
    /// The number of seats. `null` when there is no license.
    pub seats: Option<u32>,
    /// The licensed features.
    pub features: Vec<String>,
    /// The days until the license expires. `null` when it is not active.
    pub days_until_expiry: Option<i64>,
    /// The days since the license expired. `null` when it did not expire.
    pub days_since_expiry: Option<u64>,
    /// Whether to run `fallow license refresh` now.
    pub refresh_suggested: bool,
    /// Whether the license permits runtime coverage.
    pub runtime_coverage_enabled: bool,
    /// The license file, or a marker for an inline token.
    pub license_path: String,
    /// The state as one sentence for a person.
    pub message: String,
    /// Whether the command removed a file. Present only for `license-deactivate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

/// The report of `fallow cloud login`. It never holds the key.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow cloud login --format json")
)]
pub struct CloudLoginOutput {
    /// The result: always `logged_in`.
    pub status: &'static str,
    /// The API that issued the key.
    pub api_url: String,
    /// The type of the key.
    pub key_type: &'static str,
    /// The first characters of the key.
    pub key_prefix: String,
    /// The name of the key, when the API returned one.
    pub key_name: Option<String>,
    /// Where the command saved the key: `keychain`, `credentials_file` or `key_out`.
    pub store: &'static str,
    /// The file of `--key-out`.
    pub key_out: Option<String>,
}

/// The report of `fallow cloud logout`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow cloud logout --format json")
)]
pub struct CloudLogoutOutput {
    /// The API of the removed key.
    pub api_url: String,
    /// Whether the command removed a key from the keychain.
    pub removed_from_keychain: bool,
    /// Whether the command removed a key from the credentials file.
    pub removed_from_credentials_file: bool,
}

/// The commands that change or show telemetry.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TelemetryCommands {
    /// The command that enables telemetry.
    pub enable: &'static str,
    /// The command that disables telemetry.
    pub disable: &'static str,
    /// The command that prints an example event.
    pub inspect_example: &'static str,
    /// The command that prints the event of a real run.
    pub inspect_command: &'static str,
}

impl TelemetryCommands {
    /// The commands of this version.
    pub const CURRENT: Self = Self {
        enable: "fallow telemetry enable",
        disable: "fallow telemetry disable",
        inspect_example: "fallow telemetry inspect --example",
        inspect_command: "FALLOW_TELEMETRY=inspect fallow audit --format json --quiet",
    };
}

/// The telemetry setting and its source.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TelemetryStatusSection {
    /// The effective mode.
    pub state: &'static str,
    /// The input that set the mode.
    pub source: &'static str,
    /// The telemetry config file.
    pub config_path: Option<String>,
    /// Whether an administrator setting disables telemetry.
    pub admin_disabled: bool,
    /// Whether the user made an explicit choice.
    pub explicit_decision: bool,
    /// Whether an anonymous install token exists. The report never holds the token.
    pub install_grouping_token: bool,
    /// The commands that change or show telemetry.
    pub commands: TelemetryCommands,
    /// The telemetry documentation.
    pub docs: &'static str,
}

/// The report of `fallow telemetry status`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow telemetry status --format json")
)]
pub struct TelemetryStatusOutput {
    /// The telemetry setting.
    pub telemetry: TelemetryStatusSection,
}

/// The setting that `fallow telemetry enable` or `disable` wrote.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TelemetrySettingSection {
    /// The new setting: `on` or `off`.
    pub state: &'static str,
    /// The telemetry config file.
    pub config_path: String,
}

/// The report of `fallow telemetry enable` and `disable`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow telemetry enable|disable --format json")
)]
pub struct TelemetrySettingOutput {
    /// The new telemetry setting.
    pub telemetry: TelemetrySettingSection,
}

impl TelemetrySettingOutput {
    /// The root kind and the report of a new telemetry setting.
    #[must_use]
    pub const fn for_setting(enabled: bool, config_path: String) -> (&'static str, Self) {
        let (kind, state) = if enabled {
            ("telemetry-enable", "on")
        } else {
            ("telemetry-disable", "off")
        };
        let telemetry = TelemetrySettingSection { state, config_path };
        (kind, Self { telemetry })
    }
}

/// How to inspect telemetry events.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TelemetryInspectSection {
    /// The effective mode.
    pub state: &'static str,
    /// The command that prints the event of a real run.
    pub inspect_real_command: &'static str,
    /// The command that prints an example event.
    pub example_command: &'static str,
}

/// The report of `fallow telemetry inspect`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow telemetry inspect --format json")
)]
pub struct TelemetryInspectOutput {
    /// How to inspect telemetry events.
    pub telemetry: TelemetryInspectSection,
}

/// One private request header of the telemetry transport.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TelemetryTransportHeader {
    /// The header name.
    pub header: &'static str,
    /// Why the transport sends the header.
    pub purpose: &'static str,
}

/// The report of `fallow telemetry inspect --example`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow telemetry inspect --example --format json")
)]
pub struct TelemetryInspectExampleOutput<Event> {
    /// An example event. `docs/telemetry.md` is the contract of the event
    /// fields, and the event has its own `schema_version`.
    pub example: Event,
    /// Pairs of an event field and its purpose.
    pub field_purposes: Vec<(&'static str, &'static str)>,
    /// The private request headers. An event never holds them.
    pub transport_headers: Vec<TelemetryTransportHeader>,
}

/// The result of a feedback report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FeedbackStatus {
    /// The command sent nothing.
    Preview,
    /// The GitHub CLI created the issue.
    Created,
    /// The command could not create the issue; use `new_issue_url`.
    Manual,
}

/// The feedback issue and what happened to it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedbackSection {
    /// The result.
    pub status: FeedbackStatus,
    /// The GitHub repository of the issue.
    pub repository: &'static str,
    /// Whether the issue is public. Always `true`.
    pub public: bool,
    /// The issue title.
    pub title: String,
    /// The issue text.
    pub body: String,
    /// The digest of the report for `--confirm`.
    pub digest: String,
    /// Whether the text holds diagnostics.
    pub diagnostics_included: bool,
    /// The created issue.
    pub issue_url: Option<String>,
    /// A link that opens the issue form with the report.
    pub new_issue_url: String,
    /// Whether the link holds a shortened report.
    pub new_issue_url_truncated: bool,
    /// Why the command did not create the issue.
    pub reason: Option<String>,
    /// How to create the issue after a preview.
    pub submit_command: Option<&'static str>,
}

/// The report of `fallow feedback`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(title = "fallow feedback --format json"))]
pub struct FeedbackOutput {
    /// The feedback issue.
    pub feedback: FeedbackSection,
}
