use std::fmt;
use std::path::PathBuf;

use fallow_types::serde_path;

/// Runtime coverage JSON contract version. This is scoped to the
/// `runtime_coverage` block and is independent of the top-level fallow
/// JSON `schema_version`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum RuntimeCoverageSchemaVersion {
    /// First release of the runtime coverage block contract.
    #[default]
    #[serde(rename = "1")]
    V1,
}

/// Top-level verdict for the whole runtime-coverage report. Mirrors
/// `fallow_cov_protocol::ReportVerdict`. The verdict is the single most
/// actionable finding; for the full set of findings see
/// [`RuntimeCoverageReport::signals`]. The verdict promotes `hot-path-touched`
/// above `cold-code-detected` in PR-review context (when the CLI was
/// given a change-scope: `--diff-file` or `--changed-since`) because the
/// touched-hot-path is event-tied to the current diff and reviewers need
/// it to be the top-line signal. In standalone analysis (no change
/// scope), `cold-code-detected` remains primary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeCoverageReportVerdict {
    /// No actionable runtime-coverage signal.
    Clean,
    /// The current change touches a runtime hot path.
    HotPathTouched,
    /// Runtime-cold code was detected.
    ColdCodeDetected,
    /// The license expired; output is in grace mode.
    LicenseExpiredGrace,
    /// No verdict could be derived.
    #[default]
    Unknown,
}

/// Discrete signal captured during runtime-coverage post-processing.
/// `verdict` collapses to one summary value; `signals` enumerates ALL
/// findings the report carries so JSON consumers, CI dashboards, and
/// agents can reason about them independently of the headline. Order is
/// stable: severity-descending so the first entry mirrors a sensible
/// non-PR-context verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeCoverageSignal {
    /// The license expired; output is in grace mode.
    LicenseExpiredGrace,
    /// Runtime-cold code was detected.
    ColdCodeDetected,
    /// The current change touches a runtime hot path.
    HotPathTouched,
}

impl RuntimeCoverageSignal {
    /// Kebab-case wire value of the signal.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LicenseExpiredGrace => "license-expired-grace",
            Self::ColdCodeDetected => "cold-code-detected",
            Self::HotPathTouched => "hot-path-touched",
        }
    }
}

impl fmt::Display for RuntimeCoverageSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl RuntimeCoverageReportVerdict {
    /// Kebab-case wire value of the verdict.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::HotPathTouched => "hot-path-touched",
            Self::ColdCodeDetected => "cold-code-detected",
            Self::LicenseExpiredGrace => "license-expired-grace",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for RuntimeCoverageReportVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Protocol-level per-function runtime coverage verdict derived from the
/// decision table in fallow-cov-protocol. The CLI's `runtime_coverage.findings`
/// array omits `active` entries even though the underlying enum still includes
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCoverageVerdict {
    /// Statically unused and never invoked; delete candidate.
    SafeToDelete,
    /// Signals conflict; a human should review before acting.
    ReviewRequired,
    /// The function could not be tracked, so no runtime verdict exists.
    CoverageUnavailable,
    /// Tracked and invoked, but below the low-traffic threshold.
    LowTraffic,
    /// Tracked and actively invoked; omitted from `findings`.
    Active,
    /// No verdict could be derived.
    Unknown,
}

impl RuntimeCoverageVerdict {
    /// Snake-case wire value of the verdict.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SafeToDelete => "safe_to_delete",
            Self::ReviewRequired => "review_required",
            Self::CoverageUnavailable => "coverage_unavailable",
            Self::LowTraffic => "low_traffic",
            Self::Active => "active",
            Self::Unknown => "unknown",
        }
    }

    /// Space-separated label for human-readable output.
    #[must_use]
    pub const fn human_label(self) -> &'static str {
        match self {
            Self::SafeToDelete => "safe to delete",
            Self::ReviewRequired => "review required",
            Self::CoverageUnavailable => "coverage unavailable",
            Self::LowTraffic => "low traffic",
            Self::Active => "active",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for RuntimeCoverageVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
/// Confidence level for a runtime coverage finding.
pub enum RuntimeCoverageConfidence {
    /// All evidence agrees and the observation volume is deep.
    VeryHigh,
    /// Strong evidence with adequate observation volume.
    High,
    /// Evidence is consistent but the observation volume is limited.
    Medium,
    /// Sparse or conflicting evidence.
    Low,
    /// No usable evidence for this finding.
    None,
    /// Confidence could not be derived.
    Unknown,
}

impl RuntimeCoverageConfidence {
    /// Snake-case wire value of the confidence level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VeryHigh => "very_high",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }

    /// Cap this confidence level at `max`, never raising a lower confidence.
    /// Returns `self` unchanged when either level is `Unknown`.
    #[must_use]
    pub const fn cap_at(self, max: Self) -> Self {
        let (Some(current_rank), Some(max_rank)) = (self.rank(), max.rank()) else {
            return self;
        };
        if current_rank > max_rank { max } else { self }
    }

    const fn rank(self) -> Option<u8> {
        match self {
            Self::None => Some(0),
            Self::Low => Some(1),
            Self::Medium => Some(2),
            Self::High => Some(3),
            Self::VeryHigh => Some(4),
            Self::Unknown => None,
        }
    }
}

/// Confidence ceiling applied to cold-code verdicts by Fallow Cloud when
/// production evidence is still thin (for example, a fresh deployment or
/// low trace count).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageConfidenceCap {
    /// Highest confidence level allowed for cold-code verdicts in this report.
    pub max: RuntimeCoverageConfidence,
    /// Machine-readable reasons that explain why confidence is capped
    /// (for example `deployment_younger_than_6h`, `trace_count_below_minimum`).
    #[serde(default)]
    pub reasons: Vec<String>,
}

impl fmt::Display for RuntimeCoverageConfidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
/// License or trial watermark applied to runtime coverage output.
pub enum RuntimeCoverageWatermark {
    /// The trial period ended.
    TrialExpired,
    /// The license expired but grace-mode output continues.
    LicenseExpiredGrace,
    /// Watermark state could not be derived.
    Unknown,
}

impl RuntimeCoverageWatermark {
    /// Kebab-case wire value of the watermark.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TrialExpired => "trial-expired",
            Self::LicenseExpiredGrace => "license-expired-grace",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for RuntimeCoverageWatermark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Runtime coverage source used to produce the summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCoverageDataSource {
    /// Locally supplied runtime coverage artifact.
    #[default]
    Local,
    /// Runtime context pulled from fallow.cloud after explicit opt-in.
    Cloud,
}

impl RuntimeCoverageDataSource {
    /// Snake-case wire value of the data source.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
        }
    }
}

impl fmt::Display for RuntimeCoverageDataSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capture policy of the runtime evidence behind a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCoverageCapturePolicy {
    /// The capture records only functions that ran. A function without a call
    /// is unknown, never "never called", so the tracked and unhit totals and
    /// the coverage percent are null.
    PositiveOnly,
}

/// Summary block mirroring `fallow_cov_protocol::Summary` (0.3 shape).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageSummary {
    /// Runtime evidence source used for this report. Local mode reads a
    /// supplied runtime coverage artifact; cloud mode pulls the latest
    /// fallow.cloud runtime context after explicit opt-in.
    pub data_source: RuntimeCoverageDataSource,
    /// Timestamp of the newest runtime payload included in the report. Null for
    /// local single-capture artifacts that do not carry cloud receipt metadata.
    pub last_received_at: Option<String>,
    /// Number of functions the runtime coverage add-on could observe in the V8 or Istanbul
    /// dump. Null for a positive-only capture, which cannot observe a
    /// function that did not run.
    pub functions_tracked: Option<usize>,
    /// Tracked functions that received at least one invocation.
    pub functions_hit: usize,
    /// Tracked functions that were never invoked. Null for a positive-only
    /// capture.
    pub functions_unhit: Option<usize>,
    /// Functions the runtime coverage add-on could not track (lazy-parsed, worker thread,
    /// dynamic code, unresolved source map).
    pub functions_untracked: usize,
    /// Ratio of functions_hit / functions_tracked, expressed as a percent.
    /// Null for a positive-only capture.
    pub coverage_percent: Option<f64>,
    /// Total number of observed invocations across all functions. Denominator
    /// for low-traffic classification.
    pub trace_count: u64,
    /// Days of observation covered by the supplied dump (Phase 2 local analysis
    /// emits 0, set by the beacon/cloud in Phase 3+).
    pub period_days: u32,
    /// Distinct deployments in the coverage window. For Fallow Cloud this is
    /// the deployment that the coverage state comes from, usually 1. Local
    /// analysis emits 0.
    pub deployments_seen: u32,
    /// Deployments with production runtime in the whole requested period.
    /// Fallow Cloud only; absent for local analysis and for an older cloud.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub deployments_in_period: Option<u32>,
    /// Capture-quality telemetry. An add-on of protocol 0.2 omits it; protocol
    /// 0.3 and later always fill it. Fuels the human-output short-window warning
    /// and the quantified trial CTA, and is passed through to JSON consumers so
    /// agent pipelines can surface the same signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_quality: Option<RuntimeCoverageCaptureQuality>,
    /// Capture policy of the runtime evidence. Absent for a full capture.
    /// `positive_only` means the tracked and unhit totals and the coverage
    /// percent are null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_policy: Option<RuntimeCoverageCapturePolicy>,
    /// Confidence ceiling applied to cold-code verdicts by Fallow Cloud when
    /// production evidence is still thin. Absent when uncapped or in local mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub confidence_cap: Option<RuntimeCoverageConfidenceCap>,
}

/// Untracked share of all functions, in percent, above which the coverage
/// percent of the tracked functions misleads a reader.
pub const HIGH_UNTRACKED_RATIO_PERCENT: f64 = 30.0;

/// Warning code for an untracked share above [`HIGH_UNTRACKED_RATIO_PERCENT`].
pub const HIGH_UNTRACKED_RATIO_WARNING: &str = "high_untracked_ratio";

impl RuntimeCoverageSummary {
    /// Functions the capture observed: the tracked total, or for a
    /// positive-only capture (no tracked total) the functions that ran.
    #[must_use]
    pub fn observed_functions(&self) -> usize {
        self.functions_tracked.unwrap_or(self.functions_hit)
    }

    /// Tracked plus untracked functions. `None` for a positive-only capture,
    /// which has no tracked total.
    #[must_use]
    pub fn total_functions(&self) -> Option<usize> {
        self.functions_tracked
            .map(|tracked| tracked.saturating_add(self.functions_untracked))
    }

    /// Untracked functions as a percent of all functions. `None` when the
    /// total is not known or zero.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "function counts stay far below 2^52"
    )]
    pub fn untracked_percent(&self) -> Option<f64> {
        self.total_functions()
            .filter(|total| *total > 0)
            .map(|total| self.functions_untracked as f64 * 100.0 / total as f64)
    }

    /// The coverage text of a human headline. With untracked functions, the
    /// coverage percent covers only the tracked functions, so the text also
    /// names the share of all functions: `98.0% of tracked; 52.7% of 186
    /// total, 46.2% untracked`. `total` is the formatted total.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "function counts stay far below 2^52"
    )]
    pub fn coverage_qualifier(&self, total: &str) -> String {
        let covered = self.coverage_percent.unwrap_or_default();
        match (self.untracked_percent(), self.total_functions()) {
            (Some(untracked), Some(all)) if self.functions_untracked > 0 => {
                let hit = self.functions_hit as f64 * 100.0 / all as f64;
                format!(
                    "{covered:.1}% of tracked; {hit:.1}% of {total} total, {untracked:.1}% untracked"
                )
            }
            _ => format!("{covered:.1}% covered"),
        }
    }

    /// The `high_untracked_ratio` warning when more than 30% of the
    /// functions are untracked, compared on the one-decimal value that the
    /// text shows. The text names no cause, because V8 lazy parsing explains
    /// untracked functions only for a V8 capture. A positive-only capture
    /// has no tracked total and no coverage percent, so it gets no warning.
    #[must_use]
    pub fn high_untracked_warning(&self) -> Option<RuntimeCoverageMessage> {
        let untracked = self
            .untracked_percent()
            .map(|percent| (percent * 10.0).round() / 10.0)
            .filter(|percent| *percent > HIGH_UNTRACKED_RATIO_PERCENT)?;
        Some(RuntimeCoverageMessage {
            code: HIGH_UNTRACKED_RATIO_WARNING.to_owned(),
            message: format!(
                "{untracked:.1}% of the functions are untracked, so the coverage percent covers only the tracked functions. An untracked function has no runtime verdict."
            ),
        })
    }

    /// Appends [`Self::high_untracked_warning`] to `warnings` unless a
    /// warning with that code is already there.
    pub fn push_high_untracked_warning(&self, warnings: &mut Vec<RuntimeCoverageMessage>) {
        if warnings
            .iter()
            .any(|warning| warning.code == HIGH_UNTRACKED_RATIO_WARNING)
        {
            return;
        }
        warnings.extend(self.high_untracked_warning());
    }
}

/// Quality-of-capture signals emitted by the runtime coverage add-on so the CLI can explain
/// short-window captures honestly instead of letting users blame the tool.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageCaptureQuality {
    /// Total observation window in seconds. Finer-grained than period_days
    /// (which rounds up to whole days).
    pub window_seconds: u64,
    /// Number of distinct production instances that contributed to the dump.
    /// Absent when the source has no instance count (Fallow Cloud).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub instances_observed: Option<u32>,
    /// True when the untracked share exceeds the lazy-parse threshold (30%)
    /// and lazy parsing can explain it: many untracked functions then likely
    /// reflect lazy-parsed code rather than unreachable code. False for a
    /// cloud capture whose `provenance.coverage_source` is `istanbul`, which
    /// instruments every function when the module loads.
    pub lazy_parse_warning: bool,
    /// Untracked functions as a percentage of the tracked plus untracked
    /// functions, rounded to 2 decimal places.
    pub untracked_ratio_percent: f64,
}

/// Supporting evidence for a finding (mirrors `fallow_cov_protocol::Evidence`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageEvidence {
    /// `used` when the function is reachable in the module graph, `unused`
    /// otherwise.
    pub static_status: String,
    /// Local analysis: `covered` when the local test signal hits this
    /// function, `not_covered` otherwise. Fallow Cloud: `covered` when a test
    /// called it, `not_covered` when a test tracked it with zero calls,
    /// `unknown` when the cloud has no test evidence for it.
    pub test_coverage: String,
    /// `true` when the function is unreachable in the production module graph
    /// but still referenced from a file that production mode excludes (test,
    /// spec, story, fixture, or benchmark). Such a function is not dead code:
    /// removing it breaks the referencing test. `false` when the production
    /// graph was compared against the full tree and no such reference exists.
    /// `null` when the report was produced without a production filter, or by
    /// a surface that carries no second reachability answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub test_only_reference: Option<bool>,
    /// `tracked` when V8 observed the function, `untracked` otherwise.
    pub v8_tracking: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Reason the function is untracked. Populated only when v8_tracking is
    /// `untracked`. Values: `lazy_parsed`, `worker_thread`, `dynamic_eval`,
    /// `unknown`.
    pub untracked_reason: Option<String>,
    /// Days of observation backing this finding.
    pub observation_days: u32,
    /// Distinct deployments that observed this function. For Fallow Cloud:
    /// the deployments of the coverage window plus the earlier deployments in
    /// the cloud deployment history.
    pub deployments_observed: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
/// Suggested follow-up action for a runtime coverage finding.
pub struct RuntimeCoverageAction {
    /// Action identifier, normalized to `type` in JSON output. Known values
    /// emitted by `fallow coverage analyze`: `delete-cold-code`
    /// (verdict=safe_to_delete), `review-runtime` (verdict=review_required).
    /// The runtime coverage add-on can emit other protocol-specific
    /// identifiers; consumers should accept unknown values.
    #[serde(rename = "type")]
    pub kind: String,
    /// Human-readable action description.
    pub description: String,
    /// Whether fallow can apply this action automatically.
    pub auto_fixable: bool,
}

/// Non-fatal diagnostic emitted while merging runtime coverage.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageMessage {
    /// Stable machine-readable warning code.
    pub code: String,
    /// Human-readable warning message.
    pub message: String,
}

/// Discriminator inputs that produced a finding's verdict,
/// emitted alongside the verdict so an agent can reproduce it and see the
/// minimum-observation confidence cap instead of re-deriving them from scratch.
/// F4: these make the existing Fallow-owned discriminators legible; they are not
/// a new or external signal and gate nothing. Pairs with `evidence.static_status`
/// (the static half of the discriminator set).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageDiscriminators {
    /// Three-state runtime tracking: `called` (invocations > 0), `never_called`
    /// (V8 tracked it, invocations == 0), or `untracked` (V8 never saw it). The
    /// only signal that can issue a deletion verdict.
    pub tracking_state: String,
    /// `invocations / trace_count` for this function; `null` when untracked (no
    /// invocation count). The per-function value behind the low-traffic split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub invocation_ratio: Option<f64>,
    /// Active/low_traffic split ratio in effect (CLI default 0.001). A tracked
    /// function whose `invocation_ratio` is below this reads `low_traffic`, else
    /// `active`.
    pub low_traffic_threshold: f64,
    /// Total observed invocations across all functions (the `invocation_ratio`
    /// denominator), echoed per finding so the verdict is self-contained.
    pub trace_count: u64,
    /// High-confidence verdict floor (CLI default 5000). When `trace_count` is
    /// below it, confidence is capped regardless of the per-function signal.
    pub min_observation_volume: u32,
    /// `trace_count >= min_observation_volume`: whether the dump cleared the
    /// confidence floor. `false` means this verdict's confidence is capped.
    pub meets_observation_volume: bool,
}

/// Fields of a Fallow Cloud row that the CLI does not read itself, copied as
/// the cloud sent them. See `RuntimeCoverageFinding::cloud_context`.
pub type RuntimeCoverageCloudContext = serde_json::Map<String, serde_json::Value>;

/// One per-function runtime-coverage finding in `runtime_coverage.findings`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageFinding {
    /// Per-finding suppression key of the form `fallow:prod:<hash>` (first 8 hex
    /// of SHA-256(file + function + line + 'prod')). Hashes the current line, so
    /// it changes when the function moves. Use this to suppress one finding.
    pub id: String,
    /// Cross-surface join key of the form `fallow:fn:<hash>`
    /// (`fallow_cov_protocol::function_identity_id`, hashes file + name +
    /// start_line). The same function shares ONE value across findings, hot
    /// paths, blast-radius, and importance entries (the per-finding `id` uses a
    /// per-surface salt, so it differs by surface), and across V8, Istanbul,
    /// and oxc producers (columns are excluded from the hash). Like `id`, it
    /// changes when the function's file, name, or start line changes; it is a
    /// cross-surface / cross-producer join key, not a line-move-immune one.
    /// `null` when the producing surface (or an un-migrated cloud) supplied no
    /// `FunctionIdentity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub stable_id: Option<String>,
    /// Content digest of the function's full-span source slice
    /// (`fallow_cov_protocol::source_hash_for`: first 8 bytes of SHA-256 as 16
    /// lowercase hex). Unlike `stable_id`, this is stable across line moves: a
    /// moved-but-unedited function keeps the same value, so baselines can
    /// suppress it after a pure line shift. `null` when the producing surface
    /// supplied no `source_hash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub source_hash: Option<String>,
    /// File path relative to the project root.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Static function name as reported in the merged coverage result.
    pub function: String,
    /// 1-indexed line number the function starts on.
    pub line: u32,
    /// Per-function runtime verdict from the protocol decision table.
    pub verdict: RuntimeCoverageVerdict,
    /// Raw V8 invocation count. `None` when the function was untracked
    /// (lazy-parsed, worker thread, or dynamic code).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocations: Option<u64>,
    /// Confidence in the verdict.
    pub confidence: RuntimeCoverageConfidence,
    /// Static, test, and tracking evidence behind the verdict.
    pub evidence: RuntimeCoverageEvidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    /// Suggested actions for this finding. Omitted when empty.
    pub actions: Vec<RuntimeCoverageAction>,
    /// The discriminator inputs that produced this verdict (#321), emitted so an
    /// agent can reproduce it and see the confidence cap. `None` for findings
    /// not built from the merge pipeline (e.g. baseline round-trips). Omitted
    /// from JSON when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub discriminators: Option<RuntimeCoverageDiscriminators>,
    /// Production signals of the function from the Fallow Cloud runtime-context
    /// row, as the cloud sent them: for example `errors`, `performance` (with
    /// `cpu` and `browser`), `branches`, `covered_by_test` and
    /// `test_hit_count`. The block holds only the row fields that the CLI does
    /// not read for the verdict, and a newer cloud can add keys. Cloud mode
    /// only; omitted in local mode. Context only: these signals never change
    /// the verdict, the confidence or the actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub cloud_context: Option<RuntimeCoverageCloudContext>,
}

/// One hot function in `runtime_coverage.hot_paths`, ranked by invocations.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageHotPath {
    /// Stable content-hash ID of the form `fallow:hot:<hash>`.
    pub id: String,
    /// The file+line ID of the recipe before the line-independent `id`, for a
    /// transition window. Present only in `coverage analyze --cloud`, where
    /// `id` does not change when the function moves to another line. Match a
    /// stored ID against `id` or `legacy_id`. The field goes away after the
    /// window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub legacy_id: Option<String>,
    /// Cross-surface join key (`fallow:fn:<hash>`) for the hot function. Stable
    /// across line moves; shared with the same function's findings / blast /
    /// importance entries. `null` when no `FunctionIdentity` was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub stable_id: Option<String>,
    /// File path relative to the project root.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Function name for the hot path.
    pub function: String,
    /// 1-indexed line number the function starts on.
    pub line: u32,
    /// 1-indexed line the function ends on (inclusive). Mirrors
    /// `fallow_cov_protocol::HotPath::end_line` (added in protocol 0.5).
    /// An add-on of protocol 0.4 omits the field on the wire; serde defaults
    /// to `0`, which the line-overlap filter must treat as a single-line
    /// range (`line..=line`) rather than a span.
    pub end_line: u32,
    /// Observed invocation count for the hot path.
    pub invocations: u64,
    /// Percentile rank over this response's hot-path distribution. `100`
    /// means the busiest, `0` means the quietest function that qualified.
    pub percentile: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    /// Suggested actions for this hot path (e.g., review-on-change). Omitted
    /// when empty.
    pub actions: Vec<RuntimeCoverageAction>,
    /// Per-call cost inputs and the speed-work score for this hot function.
    /// Omitted when the hot path has no `stable_id` or no static counterpart
    /// in this checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub optimization_target: Option<RuntimeCoverageOptimizationTarget>,
    /// Production signals of the hot function from the Fallow Cloud
    /// runtime-context row, in the shape of `RuntimeCoverageFinding::cloud_context`.
    /// Cloud mode only; omitted in local mode. Context only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub cloud_context: Option<RuntimeCoverageCloudContext>,
}

/// Speed-work inputs for one hot function: how often it runs and how much
/// work each call does. `importance` ranks the risk of a change; this block
/// ranks where speed work gives the largest gain.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageOptimizationTarget {
    /// `invocations` multiplied by the per-call cost that `cost_basis` names.
    /// Uncapped integer. Compare it only between hot paths with the same
    /// `cost_basis`: sort by `cost_basis` first, then by `cost_score`
    /// descending. On the `cognitive` basis the per-call cost is at least 1.
    pub cost_score: u64,
    /// Which per-call cost the score uses.
    pub cost_basis: RuntimeCoverageCostBasis,
    /// Static cognitive complexity of the function. A static proxy for the
    /// work per call, not a measurement.
    pub cognitive: u16,
    /// Static cyclomatic complexity of the function.
    pub cyclomatic: u16,
    /// Number of lines in the function body.
    pub line_count: u32,
    /// Peak executions of one block inside the function per call, from V8
    /// block coverage. `1.0` means no block ran more than once per call. A
    /// loop body that runs 3 times per call gives `3.0`. Calls to other
    /// functions do not change the value.
    /// Omitted when the coverage input has no block counts for the function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub inner_iterations_per_call: Option<f64>,
}

/// The per-call cost that `optimization_target.cost_score` multiplies with
/// `invocations`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCoverageCostBasis {
    /// Measured: peak block executions per call from V8 block coverage.
    InnerIterations,
    /// Static proxy: cognitive complexity (minimum 1), used when the function
    /// has no usable block counts.
    Cognitive,
}

impl RuntimeCoverageCostBasis {
    /// Snake-case wire value of the cost basis.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InnerIterations => "inner_iterations",
            Self::Cognitive => "cognitive",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
/// Blast-radius risk band from the count of importer files (`caller_count`)
/// only: high at 20 or more, medium at 5 or more, low otherwise. Traffic does
/// not move the band; read `caller_count_weighted_by_traffic` for traffic.
/// `unknown` when the caller count is not known. Context only: the band never
/// changes a verdict, a confidence or an action.
pub enum RuntimeCoverageRiskBand {
    /// Small caller footprint.
    Low,
    /// Moderate caller footprint.
    Medium,
    /// Wide caller footprint; changes ripple far.
    High,
    /// The caller count is not known: Fallow Cloud has no caller graph for
    /// the function and the local AST has no match for it.
    Unknown,
}

impl RuntimeCoverageRiskBand {
    /// Snake-case wire value of the risk band.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for RuntimeCoverageRiskBand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One blast-radius entry in `runtime_coverage.blast_radius`: how far a
/// change to the function would ripple.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
// `caller_count_weighted_by_traffic` is always in the JSON, as a number or
// `null`, so it stays required although its type is an `Option`.
#[cfg_attr(
    feature = "schema",
    schemars(extend(
        "required" = [
            "id",
            "file",
            "function",
            "line",
            "caller_count",
            "caller_count_weighted_by_traffic",
            "risk_band"
        ]
    ))
)]
pub struct RuntimeCoverageBlastRadiusEntry {
    /// Stable content-hash ID of the form `fallow:blast:<hash>`.
    pub id: String,
    /// The file+line ID of the recipe before the line-independent `id`, for a
    /// transition window. Present only in `coverage analyze --cloud`, where
    /// `id` does not change when the function moves to another line. Match a
    /// stored ID against `id` or `legacy_id`. The field goes away after the
    /// window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub legacy_id: Option<String>,
    /// Cross-surface join key (`fallow:fn:<hash>`) for the function. Stable
    /// across line moves; shared with the same function's findings / hot-path /
    /// importance entries. `null` when no `FunctionIdentity` was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub stable_id: Option<String>,
    /// File path relative to the project root.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// Function name for the blast-radius entry.
    pub function: String,
    /// 1-indexed line number the function starts on.
    pub line: u32,
    /// Count of the production files that import the function: files that
    /// import the export that binds the function. A test file does not count:
    /// a `.test`, `.spec` or `.stories` file, or a file in a `__tests__`,
    /// `__mocks__`, `test`, `tests` or `e2e` folder. A file outside the
    /// function inventory also does not count, for example a script with no
    /// function or a Vue file. Fallow Cloud counts the same files. `0` when
    /// `risk_band` is `unknown`: the count is then not known.
    pub caller_count: u32,
    /// Production runtime hits in the importer files of the function: the sum
    /// of the hits of the functions in the files that import it. `null` when
    /// it is not measured: no importer file has runtime data, or a local run
    /// (`health --runtime-coverage`), which has no measure for it.
    pub caller_count_weighted_by_traffic: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Distinct deploy SHAs that touched the function in the observation
    /// window. Cloud mode only; omitted in local mode.
    pub deploys_touched: Option<u32>,
    /// Risk band from the count of importer files. See `RuntimeCoverageRiskBand`.
    pub risk_band: RuntimeCoverageRiskBand,
    /// Fields of the Fallow Cloud blast-radius row that the CLI does not read,
    /// as the cloud sent them: for example `production_callers`,
    /// `caller_sites`, `test_caller_count`, `non_runtime_caller_count` and
    /// `context_unavailable_reason`. Cloud mode only, and only when the cloud
    /// sent the blast-radius rows. Context only: the risk band does not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub cloud_context: Option<RuntimeCoverageCloudContext>,
}

/// One production-importance entry in `runtime_coverage.importance`, scoring
/// how much a function matters in production.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageImportanceEntry {
    /// Stable content-hash ID of the form `fallow:importance:<hash>`.
    pub id: String,
    /// The file+line ID of the recipe before the line-independent `id`, for a
    /// transition window. Present only in `coverage analyze --cloud`, where
    /// `id` does not change when the function moves to another line. Match a
    /// stored ID against `id` or `legacy_id`. The field goes away after the
    /// window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub legacy_id: Option<String>,
    /// Cross-surface join key (`fallow:fn:<hash>`) for the function. Stable
    /// across line moves; shared with the same function's findings / hot-path /
    /// blast-radius entries. `null` when no `FunctionIdentity` was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub stable_id: Option<String>,
    /// File path relative to the project root.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// Function name for the importance entry.
    pub function: String,
    /// 1-indexed line number the function starts on.
    pub line: u32,
    /// Observed invocation count for this function.
    pub invocations: u64,
    /// Cyclomatic complexity from the static health pipeline.
    pub cyclomatic: u32,
    /// Number of CODEOWNERS owners matched for this file. Zero means no owner
    /// was resolved.
    pub owner_count: u32,
    /// 0-100 explainable score from log-scaled traffic, capped complexity
    /// weight, and ownership-risk weight.
    pub importance_score: f64,
    /// Templated one-sentence explanation for the score.
    pub reason: String,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
/// Runtime coverage findings merged into the health report or emitted by
/// `fallow coverage analyze`. Present in health output when --runtime-coverage
/// is used. Shape mirrors the runtime coverage JSON contract; cloud mode
/// fetches runtime facts explicitly and merges them locally with AST/static
/// analysis.
pub struct RuntimeCoverageReport {
    /// Runtime coverage JSON contract version. This is scoped to the
    /// `runtime_coverage` block and is independent of the top-level fallow
    /// JSON `schema_version`.
    pub schema_version: RuntimeCoverageSchemaVersion,
    /// Single most actionable runtime-coverage signal under the current
    /// context. In PR-review context (CLI saw `--diff-file` or
    /// `--changed-since`) the verdict is `hot-path-touched` whenever a hot
    /// function was touched, regardless of cold-code findings; in standalone
    /// analysis `cold-code-detected` remains primary. For the full set of
    /// findings the report carries, see `signals`.
    pub verdict: RuntimeCoverageReportVerdict,
    /// All signals captured by post-processing. Independent of `verdict`,
    /// which is the single most actionable signal under the current
    /// context. Empty when the report is `Clean` and not under license
    /// grace. Order is stable severity-descending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub signals: Vec<RuntimeCoverageSignal>,
    /// Aggregate tracked / hit / unhit / untracked counts for the analyzed
    /// runtime coverage input.
    pub summary: RuntimeCoverageSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    /// Surfaced runtime coverage findings (`safe_to_delete`, `review_required`,
    /// `low_traffic`, `coverage_unavailable`). Omitted when empty. `active`
    /// functions stay out of this list so the CLI output remains actionable.
    pub findings: Vec<RuntimeCoverageFinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    /// Top runtime functions by invocation count. Omitted when empty.
    pub hot_paths: Vec<RuntimeCoverageHotPath>,
    /// First-class blast-radius entries for runtime-observed functions. Present
    /// whenever runtime coverage analysis runs.
    pub blast_radius: Vec<RuntimeCoverageBlastRadiusEntry>,
    /// First-class production-importance entries for runtime-observed
    /// functions. Present whenever runtime coverage analysis runs.
    pub importance: Vec<RuntimeCoverageImportanceEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// License/trial watermark for grace-mode output. Omitted when not
    /// applicable.
    pub watermark: Option<RuntimeCoverageWatermark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(default))]
    /// Non-fatal merge or coverage diagnostics. Omitted when empty.
    pub warnings: Vec<RuntimeCoverageMessage>,
    /// Whether an autonomous agent may act on this report (mirrors
    /// the cloud runtime-context contract). `false` when the capture
    /// carries no usable runtime evidence (no tracked functions); then
    /// `actionability_verdict` is `insufficient_evidence` and
    /// `actionability_reason` explains. F4: a non-action floor, never a gate on a
    /// positive verdict.
    pub actionable: bool,
    /// Why the report is non-actionable; `null` when `actionable` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub actionability_reason: Option<String>,
    /// First-class non-action verdict (`insufficient_evidence`) when not
    /// actionable; `null` otherwise. Mirrors the cloud runtime-context `verdict`;
    /// named distinctly from the report-context `verdict` above to avoid a
    /// collision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub actionability_verdict: Option<String>,
    /// Provenance an agent reads to self-attenuate confidence (mirrors
    /// the cloud runtime-context `provenance`). F4: context only.
    pub provenance: RuntimeCoverageProvenance,
    /// Fields of the Fallow Cloud runtime-context answer that the CLI does not
    /// read, as the cloud sent them: for example `capabilities`, `page`,
    /// `context_unavailable` and `commit_shas`. Cloud mode only; omitted in
    /// local mode. Context only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub cloud_context: Option<RuntimeCoverageCloudContext>,
}

/// Warning code for hot paths that have no `optimization_target`: the hot
/// path has no `stable_id`, or no static function matches its `stable_id`.
pub const OPTIMIZATION_TARGET_UNMATCHED_WARNING: &str = "optimization_target_unmatched";

impl RuntimeCoverageReport {
    /// Whether this report contains only positive execution evidence.
    #[must_use]
    pub fn has_positive_only_capture(&self) -> bool {
        self.summary.capture_policy == Some(RuntimeCoverageCapturePolicy::PositiveOnly)
    }

    /// Set the `optimization_target_unmatched` warning from the hot paths that
    /// this report shows. Call it after the last filter that removes hot
    /// paths, so that the count agrees with the output.
    pub fn set_optimization_target_warning(&mut self) {
        self.warnings
            .retain(|warning| warning.code != OPTIMIZATION_TARGET_UNMATCHED_WARNING);
        let unmatched = self
            .hot_paths
            .iter()
            .filter(|hot_path| hot_path.optimization_target.is_none())
            .count();
        if unmatched == 0 {
            return;
        }
        self.warnings.push(RuntimeCoverageMessage {
            code: OPTIMIZATION_TARGET_UNMATCHED_WARNING.to_owned(),
            message: format!(
                "Optimization targets are missing for {unmatched} of {total} hot paths. Each of these hot paths has no stable_id, or no static function in this checkout matches its stable_id.",
                total = self.hot_paths.len(),
            ),
        });
    }

    /// Count the unmatched hot paths again after a filter removed hot paths.
    /// Does nothing when the report has no `optimization_target_unmatched`
    /// warning, because only the local merge computes optimization targets.
    pub fn refresh_optimization_target_warning(&mut self) {
        if self
            .warnings
            .iter()
            .any(|warning| warning.code == OPTIMIZATION_TARGET_UNMATCHED_WARNING)
        {
            self.set_optimization_target_warning();
        }
    }
}

/// Provenance of a runtime-coverage report, mirroring
/// the cloud runtime-context `provenance` block so the local-capture and cloud
/// surfaces present one portable shape. F4: provenance is context only; it never
/// gates a verdict or confidence.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeCoverageProvenance {
    /// `local` for a local capture, `cloud` for the cloud read path.
    pub data_source: RuntimeCoverageDataSource,
    /// `true` / `false` / `unknown`. Always `unknown` for a local capture: the
    /// local path has no deployment-origin signal (the cloud may resolve it).
    pub is_production: String,
    /// Age in whole days of the most recent evidence; `0` for a fresh local
    /// capture, `null` when no runtime data is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub freshness_days: Option<u32>,
    /// `functions_untracked / (functions_tracked + functions_untracked)`, in
    /// `[0, 1]`. High ratios mark a thin / partial capture.
    pub untracked_ratio: f64,
    /// Fraction of resolution-attempted functions whose position could not be
    /// mapped to source, in `[0, 1]`. `0` for a local capture (positions resolve
    /// natively or via the sidecar).
    pub unresolved_ratio: f64,
    /// Whether `freshness_days` exceeds `stale_after_days`.
    pub stale: bool,
    /// The coverage format of the cloud capture: `istanbul`, `v8` or
    /// `mixed`. Absent for a local capture and for an older cloud.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(default))]
    pub coverage_source: Option<String>,
    /// The documented staleness cutoff (days), echoed so the rule travels in-band.
    pub stale_after_days: u32,
}

impl Default for RuntimeCoverageProvenance {
    fn default() -> Self {
        Self {
            data_source: RuntimeCoverageDataSource::Local,
            is_production: "unknown".to_owned(),
            freshness_days: Some(0),
            untracked_ratio: 0.0,
            unresolved_ratio: 0.0,
            stale: false,
            stale_after_days: RUNTIME_STALE_AFTER_DAYS,
            coverage_source: None,
        }
    }
}

/// Staleness cutoff in days, mirrored from the cloud runtime-context
/// (`RUNTIME_STALE_AFTER_DAYS`) so the local and cloud contracts agree.
pub const RUNTIME_STALE_AFTER_DAYS: u32 = 14;

#[cfg(test)]
mod tests {

    fn summary(tracked: usize, hit: usize, untracked: usize) -> RuntimeCoverageSummary {
        RuntimeCoverageSummary {
            functions_tracked: Some(tracked),
            functions_hit: hit,
            functions_unhit: Some(tracked - hit),
            functions_untracked: untracked,
            coverage_percent: Some(hit as f64 * 100.0 / tracked as f64),
            ..Default::default()
        }
    }

    #[test]
    fn coverage_qualifier_names_the_untracked_share() {
        assert_eq!(
            summary(100, 98, 0).coverage_qualifier("100"),
            "98.0% covered"
        );
        assert_eq!(
            summary(100, 98, 86).coverage_qualifier("186"),
            "98.0% of tracked; 52.7% of 186 total, 46.2% untracked"
        );
    }

    #[test]
    fn high_untracked_warning_starts_above_the_threshold() {
        // 30.0% does not warn; 30.1% does. 3,001 of 10,000 is 30.01%, which
        // shows as 30.0%, so it does not warn either.
        assert!(summary(70, 68, 30).high_untracked_warning().is_none());
        assert!(summary(7_000, 68, 3_001).high_untracked_warning().is_none());
        assert!(summary(6_990, 68, 3_010).high_untracked_warning().is_some());
        let warning = summary(100, 98, 86)
            .high_untracked_warning()
            .expect("46% untracked warns");
        assert_eq!(warning.code, "high_untracked_ratio");
        assert!(warning.message.contains("46.2%"), "{}", warning.message);
        assert!(!warning.message.contains("lazy"), "{}", warning.message);
    }

    #[test]
    fn positive_only_capture_gets_no_untracked_warning() {
        let positive_only = RuntimeCoverageSummary {
            functions_tracked: None,
            functions_hit: 1,
            functions_untracked: 3,
            capture_quality: Some(RuntimeCoverageCaptureQuality {
                window_seconds: 60,
                instances_observed: None,
                lazy_parse_warning: true,
                untracked_ratio_percent: 50.0,
            }),
            ..Default::default()
        };
        assert!(positive_only.high_untracked_warning().is_none());
    }

    #[test]
    fn untracked_warning_is_not_pushed_twice() {
        let summary = summary(100, 98, 86);
        let mut warnings = Vec::new();
        summary.push_high_untracked_warning(&mut warnings);
        summary.push_high_untracked_warning(&mut warnings);
        assert_eq!(warnings.len(), 1);
    }

    use super::*;

    #[test]
    fn report_verdict_display_matches_kebab_case_serde() {
        assert_eq!(RuntimeCoverageReportVerdict::Clean.to_string(), "clean");
        assert_eq!(
            RuntimeCoverageReportVerdict::HotPathTouched.to_string(),
            "hot-path-touched",
        );
        assert_eq!(
            RuntimeCoverageReportVerdict::ColdCodeDetected.to_string(),
            "cold-code-detected",
        );
        assert_eq!(
            RuntimeCoverageReportVerdict::LicenseExpiredGrace.to_string(),
            "license-expired-grace",
        );
        assert_eq!(RuntimeCoverageReportVerdict::Unknown.to_string(), "unknown",);
    }

    #[test]
    fn verdict_display_matches_snake_case_serde() {
        assert_eq!(
            RuntimeCoverageVerdict::SafeToDelete.to_string(),
            "safe_to_delete",
        );
        assert_eq!(
            RuntimeCoverageVerdict::ReviewRequired.to_string(),
            "review_required",
        );
        assert_eq!(
            RuntimeCoverageVerdict::CoverageUnavailable.to_string(),
            "coverage_unavailable",
        );
        assert_eq!(
            RuntimeCoverageVerdict::LowTraffic.to_string(),
            "low_traffic",
        );
        assert_eq!(RuntimeCoverageVerdict::Active.to_string(), "active");
    }

    #[test]
    fn confidence_display_matches_snake_case_serde() {
        assert_eq!(RuntimeCoverageConfidence::VeryHigh.to_string(), "very_high",);
        assert_eq!(RuntimeCoverageConfidence::High.to_string(), "high");
        assert_eq!(RuntimeCoverageConfidence::Medium.to_string(), "medium");
        assert_eq!(RuntimeCoverageConfidence::Low.to_string(), "low");
        assert_eq!(RuntimeCoverageConfidence::None.to_string(), "none");
        assert_eq!(RuntimeCoverageConfidence::Unknown.to_string(), "unknown");
    }

    #[test]
    fn watermark_display_matches_kebab_case_serde() {
        assert_eq!(
            RuntimeCoverageWatermark::TrialExpired.to_string(),
            "trial-expired",
        );
        assert_eq!(
            RuntimeCoverageWatermark::LicenseExpiredGrace.to_string(),
            "license-expired-grace",
        );
    }

    #[test]
    fn action_serializes_kind_as_type() {
        let action = RuntimeCoverageAction {
            kind: "review-deletion".to_owned(),
            description: "Remove the function.".to_owned(),
            auto_fixable: false,
        };
        let value = serde_json::to_value(&action).expect("action should serialize");
        assert_eq!(value["type"], "review-deletion");
        assert!(
            value.get("kind").is_none(),
            "kind should be renamed to type"
        );
    }

    fn hot_path(matched: bool) -> RuntimeCoverageHotPath {
        RuntimeCoverageHotPath {
            cloud_context: None,
            id: "fallow:hot:test".to_owned(),
            legacy_id: None,
            stable_id: None,
            path: PathBuf::from("src/app.js"),
            function: "resolve".to_owned(),
            line: 1,
            end_line: 7,
            invocations: 600,
            percentile: 100,
            actions: Vec::new(),
            optimization_target: matched.then_some(RuntimeCoverageOptimizationTarget {
                cost_score: 600,
                cost_basis: RuntimeCoverageCostBasis::Cognitive,
                cognitive: 1,
                cyclomatic: 1,
                line_count: 7,
                inner_iterations_per_call: None,
            }),
        }
    }

    fn unmatched_messages(report: &RuntimeCoverageReport) -> Vec<&str> {
        report
            .warnings
            .iter()
            .filter(|warning| warning.code == OPTIMIZATION_TARGET_UNMATCHED_WARNING)
            .map(|warning| warning.message.as_str())
            .collect()
    }

    #[test]
    fn unmatched_warning_counts_the_hot_paths_left_after_filters() {
        let mut report = RuntimeCoverageReport {
            hot_paths: vec![hot_path(false), hot_path(true), hot_path(false)],
            ..RuntimeCoverageReport::default()
        };
        report.set_optimization_target_warning();
        assert_eq!(
            unmatched_messages(&report),
            [
                "Optimization targets are missing for 2 of 3 hot paths. Each of these hot paths has no stable_id, or no static function in this checkout matches its stable_id."
            ]
        );

        report.hot_paths.truncate(2);
        report.refresh_optimization_target_warning();
        assert_eq!(
            unmatched_messages(&report),
            [
                "Optimization targets are missing for 1 of 2 hot paths. Each of these hot paths has no stable_id, or no static function in this checkout matches its stable_id."
            ]
        );

        report.hot_paths.clear();
        report.refresh_optimization_target_warning();
        assert!(unmatched_messages(&report).is_empty());
    }

    #[test]
    fn refresh_does_not_add_the_unmatched_warning() {
        let mut report = RuntimeCoverageReport {
            hot_paths: vec![hot_path(false)],
            ..RuntimeCoverageReport::default()
        };
        report.refresh_optimization_target_warning();
        assert!(report.warnings.is_empty());
    }
}
