//! HTTP client for explicit cloud runtime coverage pulls.
//!
//! This is intentionally the only runtime-coverage module that talks to the
//! network. Local `health --runtime-coverage` analysis stays disk-only.

use std::fmt;

use fallow_output::{RuntimeCoverageConfidence, RuntimeCoverageConfidenceCap};
use fallow_types::cloud::{CloudCommand, cloud_api_key_missing_message};
use serde::Deserialize;
use serde_json::{Map, Value};

use super::cloud_transport::{self, CloudAuth, CloudBody, CloudHttpFailure, CloudOutcome};
use crate::exit_codes::{ErrorExitCode, INVALID_INPUT, NETWORK_FAILURE, RESOURCE_UNAVAILABLE};
use crate::http::url_encode_path_segment;
use crate::http::{ErrorCandidate, api_url};

const RUNTIME_CONTEXT_FORMAT: &str = "fallow-cloud-runtime-v1";
const RUNTIME_CONTEXT_OPERATION: &str = "runtime-context";

#[derive(Clone)]
pub struct CloudRequest {
    pub api_key: String,
    pub api_endpoint: Option<String>,
    pub repo: String,
    pub project_id: Option<String>,
    pub period_days: u16,
    pub environment: Option<String>,
    pub commit_sha: Option<String>,
    /// Allowlisted `x-fallow-agent-source` value, or `None` for no header.
    pub agent_source: Option<String>,
}

impl fmt::Debug for CloudRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloudRequest")
            .field("api_key", &"***")
            .field("api_endpoint", &self.api_endpoint)
            .field("repo", &self.repo)
            .field("project_id", &self.project_id)
            .field("period_days", &self.period_days)
            .field("environment", &self.environment)
            .field("commit_sha", &self.commit_sha)
            .field("agent_source", &self.agent_source)
            .finish()
    }
}

#[derive(Debug)]
pub enum CloudError {
    Validation(String),
    Auth(String),
    TierRequired(String),
    NotFound(String),
    Network(String),
    Server(String),
}

impl CloudError {
    pub const fn exit_code(&self) -> ErrorExitCode {
        match self {
            Self::Validation(_) => INVALID_INPUT,
            Self::Auth(_) | Self::TierRequired(_) | Self::NotFound(_) => RESOURCE_UNAVAILABLE,
            Self::Network(_) | Self::Server(_) => NETWORK_FAILURE,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Validation(message)
            | Self::Auth(message)
            | Self::TierRequired(message)
            | Self::NotFound(message)
            | Self::Network(message)
            | Self::Server(message) => message,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RuntimeContextEnvelope {
    data: CloudRuntimeContext,
}

struct IsJsonObject(bool);

impl<'de> Deserialize<'de> for IsJsonObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = IsJsonObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                while map
                    .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(IsJsonObject(true))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(IsJsonObject(false))
            }

            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                IsJsonObject::deserialize(deserializer)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(IsJsonObject(false))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Deserialize)]
struct EnvelopeProbe {
    #[serde(default)]
    data: Option<IsJsonObject>,
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeContext {
    #[serde(default, rename = "capturePolicy", alias = "capture_policy")]
    pub capture_policy: Option<CloudCapturePolicy>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub actionable: Option<bool>,
    #[serde(default)]
    pub actionability_reason: Option<String>,
    #[serde(default)]
    pub verdict: Option<String>,
    #[serde(default)]
    pub provenance: Option<CloudRuntimeProvenance>,
    #[serde(default)]
    pub window: CloudRuntimeWindow,
    /// Real evidence span of the current deployment. `None` for an older
    /// cloud; `window` stays the nominal requested period.
    #[serde(default)]
    pub evidence_window: Option<CloudEvidenceWindow>,
    pub summary: CloudRuntimeSummary,
    #[serde(default)]
    pub functions: Vec<CloudRuntimeFunction>,
    #[serde(default)]
    pub blast_radius: Vec<CloudRuntimeBlastRadiusEntry>,
    #[serde(default)]
    pub importance: Vec<CloudRuntimeImportanceEntry>,
    #[serde(default)]
    pub warnings: Vec<CloudRuntimeWarning>,
    /// Every top-level field that this struct does not name, for example
    /// `capabilities` and `page`. `coverage analyze --cloud` emits them as the
    /// report `cloud_context`, so a newer cloud field reaches the output.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A managed runtime capture that restricts coverage to positive execution evidence.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudCapturePolicy {
    PositiveOnly,
    #[serde(other)]
    Unknown,
}

impl CloudRuntimeContext {
    /// Parse the optional `confidence_cap` header from `extra` without removing
    /// the raw value from `cloud_context`, so existing JSON and MCP readers keep
    /// the exact server payload (including explicit `null` and extension keys).
    ///
    /// A cap that does not parse has the `Unknown` ceiling: the cloud set a
    /// limit, and this version cannot read it. The cap must be an object with a
    /// text `max`, because serde also reads the list `["high"]` as this struct
    /// and the object `{"high": null}` as a level.
    pub(crate) fn confidence_cap(&self) -> Option<CloudConfidenceCap> {
        let value = self.raw_confidence_cap()?;
        let has_cap_shape =
            value.is_object() && value.get("max").is_some_and(serde_json::Value::is_string);
        let cap = has_cap_shape.then(|| serde_json::from_value(value.clone()).ok());
        Some(cap.flatten().unwrap_or_default())
    }

    fn raw_confidence_cap(&self) -> Option<&Value> {
        self.extra
            .get("confidence_cap")
            .filter(|value| !value.is_null())
    }

    /// The ceiling, or the whole cap, that this version cannot read.
    #[must_use]
    pub fn unrecognized_confidence_cap(&self) -> Option<&Value> {
        let raw = self.raw_confidence_cap()?;
        (self.confidence_cap()?.max == CloudConfidenceLevel::Unknown)
            .then(|| raw.get("max").unwrap_or(raw))
    }

    /// Whether the cap is too low for a delete verdict.
    #[must_use]
    pub fn confidence_cap_blocks_delete(&self) -> bool {
        self.confidence_cap().is_some_and(|cap| {
            matches!(
                cap.max,
                CloudConfidenceLevel::Low
                    | CloudConfidenceLevel::None
                    | CloudConfidenceLevel::Unknown
            )
        })
    }
}

/// Confidence ceiling sent in the runtime-context response header.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
pub struct CloudConfidenceCap {
    pub max: CloudConfidenceLevel,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub reasons: Vec<String>,
}

impl CloudConfidenceCap {
    /// The cap that applies to the findings, as `summary.confidence_cap`
    /// reports it.
    pub(crate) fn to_applied_output(&self) -> RuntimeCoverageConfidenceCap {
        RuntimeCoverageConfidenceCap {
            max: self.max.to_output(),
            reasons: self.reasons.clone(),
        }
    }
}

/// Wire confidence level in [`CloudConfidenceCap`]. Unknown values from newer
/// servers deserialize as `Unknown`, which caps finding confidence at `low`.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudConfidenceLevel {
    VeryHigh,
    High,
    Medium,
    Low,
    None,
    #[default]
    #[serde(other)]
    Unknown,
}

impl CloudConfidenceLevel {
    const fn to_output(self) -> RuntimeCoverageConfidence {
        match self {
            Self::VeryHigh => RuntimeCoverageConfidence::VeryHigh,
            Self::High => RuntimeCoverageConfidence::High,
            Self::Medium => RuntimeCoverageConfidence::Medium,
            Self::Low | Self::Unknown => RuntimeCoverageConfidence::Low,
            Self::None => RuntimeCoverageConfidence::None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeProvenance {
    #[serde(default)]
    pub is_production: Option<CloudRuntimeProductionStatus>,
    #[serde(default)]
    pub freshness_days: Option<u32>,
    #[serde(default)]
    pub untracked_ratio: Option<f64>,
    #[serde(default)]
    pub unresolved_ratio: Option<f64>,
    #[serde(default)]
    pub stale: Option<bool>,
    #[serde(default)]
    pub stale_after_days: Option<u32>,
    /// The coverage format of the capture: `istanbul`, `v8` or `mixed`.
    /// `None` for an older cloud that does not send it.
    #[serde(default)]
    pub coverage_source: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CloudRuntimeProductionStatus {
    Known(bool),
    Unknown(String),
}

impl CloudRuntimeProductionStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Known(value) => value.to_string(),
            Self::Unknown(value) => value.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CloudRuntimeWindow {
    #[serde(default)]
    pub period_days: u32,
}

/// The real evidence span of the current deployment, next to the nominal
/// `window`. The cloud also sends `first_observed_at` and `last_observed_at`;
/// the CLI reads only the fields it uses.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CloudEvidenceWindow {
    #[serde(default)]
    pub observed_hours: f64,
    /// Deployment SHAs with production runtime inside the nominal `window`.
    /// `None` for an older cloud that does not send it.
    #[serde(default)]
    pub deployments_in_period: Option<u32>,
}

/// Fallow Cloud stores no environment label on runtime coverage, so it
/// refuses an environment filter. Local runtime coverage is one capture from
/// one environment. The flag has nothing to narrow on either source.
pub const ENVIRONMENT_UNSUPPORTED: &str = "--environment is not supported: Fallow Cloud stores no environment label on runtime coverage, and the runtime-context read already covers every origin except test and ci. A local --runtime-coverage capture comes from one environment. Remove --environment.";

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeSummary {
    #[serde(default)]
    pub trace_count: u64,
    /// Deployment SHAs of the coverage window: the deployment that the
    /// coverage state comes from, usually 1. Not an instance count.
    #[serde(default)]
    pub deployments_seen: u32,
    #[serde(default)]
    pub functions_tracked: usize,
    #[serde(default)]
    pub functions_hit: usize,
    #[serde(default)]
    pub functions_unhit: usize,
    #[serde(default)]
    pub functions_untracked: usize,
    #[serde(default)]
    pub coverage_percent: f64,
    #[serde(default)]
    pub last_received_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudNeverCalledSource {
    RuntimeObserved,
    InventoryBackfill,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeFunction {
    pub file_path: String,
    /// `file_path` with the proven runtime prefix removed: repo-relative,
    /// forward slashes, no leading slash. `None` for an older cloud that does
    /// not send it, or when the cloud proved no prefix for an absolute path.
    #[serde(default)]
    pub repo_path: Option<String>,
    pub function_name: String,
    /// Cross-surface `FunctionIdentity` join key (`fallow:fn:<hash>`), emitted by
    /// the cloud as snake_case `stable_id` (consistent with every other field on
    /// this struct). `None` for an older cloud that omits it, in which case the
    /// join falls back to `(file_path, function_name, line)` and the fuzzy line
    /// tier.
    #[serde(default)]
    pub stable_id: Option<String>,
    #[serde(default)]
    pub line_number: Option<u32>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub hit_count: Option<u64>,
    #[serde(default)]
    pub tracking_state: CloudTrackingState,
    #[serde(default)]
    pub never_called_source: CloudNeverCalledSource,
    #[serde(default)]
    pub deployments_observed: u32,
    #[serde(default)]
    pub untracked_reason: Option<String>,
    /// Tracking state over the whole period, earlier deployments included:
    /// `called` when the function ran in any deployment of the period.
    /// `None` for an older cloud. `tracking_state` keeps its meaning for the
    /// current deployment.
    #[serde(default)]
    pub period_tracking_state: Option<CloudTrackingState>,
    /// Every row field that this struct does not name, for example `errors`,
    /// `performance`, `branches`, `covered_by_test` and `test_hit_count`. The
    /// output copies them to the `cloud_context` of the finding or hot path.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeBlastRadiusEntry {
    pub id: String,
    /// The file+line ID that the cloud emitted before its line-independent
    /// `id`, for a transition window. `None` for an older cloud.
    #[serde(default)]
    pub legacy_id: Option<String>,
    /// Cross-surface `FunctionIdentity` join key, read as snake_case `stable_id`
    /// when the cloud emits it on blast-radius entries. `None` until then.
    #[serde(default)]
    pub stable_id: Option<String>,
    pub file: String,
    pub function: String,
    pub line: u32,
    /// `None` when the caller-graph is not uploaded: the cloud emits `null`
    /// instead of a placeholder `0`. Also `None` for older clouds that omit
    /// the field. `#[serde(default)]` keeps both wire shapes deserializable.
    #[serde(default)]
    pub caller_count: Option<u32>,
    #[serde(default)]
    pub caller_count_weighted_by_traffic: Option<u64>,
    #[serde(default)]
    pub deploys_touched: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub risk_band: CloudRuntimeRiskBand,
    /// Every row field that this struct does not name, for example
    /// `production_callers` and `caller_sites`. The output copies them to the
    /// `cloud_context` of the blast-radius entry.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudRuntimeRiskBand {
    Low,
    Medium,
    High,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CloudRuntimeImportanceEntry {
    pub id: String,
    /// The file+line ID that the cloud emitted before its line-independent
    /// `id`, for a transition window. `None` for an older cloud.
    #[serde(default)]
    pub legacy_id: Option<String>,
    /// Cross-surface `FunctionIdentity` join key, read as snake_case `stable_id`
    /// when the cloud emits it on importance entries. `None` until then.
    #[serde(default)]
    pub stable_id: Option<String>,
    pub file: String,
    pub function: String,
    pub line: u32,
    pub invocations: u64,
    /// `None` when complexity / CODEOWNERS inputs are not available: the cloud
    /// emits `null` instead of a placeholder `1`/`0`. Also `None` for older
    /// clouds that omit the field. `#[serde(default)]` keeps both deserializable.
    #[serde(default)]
    pub cyclomatic: Option<u32>,
    #[serde(default)]
    pub owner_count: Option<u32>,
    pub importance_score: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudTrackingState {
    Called,
    NeverCalled,
    Untracked,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CloudRuntimeWarning {
    Message(String),
    Object {
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
}

pub fn fetch_runtime_context(request: &CloudRequest) -> Result<CloudRuntimeContext, CloudError> {
    validate_request(request)?;
    let url = runtime_context_url(request);
    let auth = CloudAuth {
        api_key: request.api_key.clone(),
        agent_source: request.agent_source.clone(),
    };
    match cloud_transport::send(&auth, &url, &CloudBody::None, RUNTIME_CONTEXT_OPERATION)? {
        CloudOutcome::Success(response) => parse_runtime_context(&response.body),
        CloudOutcome::Http(failure) => Err(map_http_failure_with_project(
            &failure,
            RUNTIME_CONTEXT_OPERATION,
            &request.repo,
            request
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty()),
        )),
    }
}

fn parse_runtime_context(body: &str) -> Result<CloudRuntimeContext, CloudError> {
    let parsed = match serde_json::from_str::<EnvelopeProbe>(body) {
        Ok(EnvelopeProbe {
            data: Some(IsJsonObject(true)),
        }) => match serde_json::from_str::<RuntimeContextEnvelope>(body) {
            Ok(envelope) => Ok(envelope.data),
            Err(envelope_err) => {
                serde_json::from_str::<CloudRuntimeContext>(body).map_err(|_| envelope_err)
            }
        },
        _ => serde_json::from_str::<CloudRuntimeContext>(body),
    };
    parsed
        .map(|mut context| {
            super::partial_capture::apply_capture_policy(&mut context);
            context
        })
        .map_err(|err| CloudError::Server(format!("malformed runtime-context response: {err}")))
}

/// Map a non-2xx cloud answer to a [`CloudError`]. The 5xx statuses never
/// reach this function: the transport reports them as an outage.
pub fn map_http_failure(failure: &CloudHttpFailure, operation: &str, repo: &str) -> CloudError {
    map_http_failure_with_project(failure, operation, repo, None)
}

fn map_http_failure_with_project(
    failure: &CloudHttpFailure,
    operation: &str,
    repo: &str,
    project_id: Option<&str>,
) -> CloudError {
    let message = failure.message.as_str();
    match (failure.status, failure.code.as_deref()) {
        (401, _) => CloudError::Auth("Fallow API key is invalid or revoked.".to_owned()),
        (403, Some("tier_required")) => CloudError::TierRequired(
            "cloud-pull is a Team-tier feature. Start a free trial:\n\n  fallow license activate --trial --email <addr>".to_owned(),
        ),
        (403, _) => {
            if message.trim().is_empty() {
                CloudError::Auth(format!("Access denied for {operation}."))
            } else {
                CloudError::Auth(format!("Access denied for {operation}: {message}"))
            }
        }
        (404, Some("unknown_project" | "repo_not_found")) => CloudError::NotFound(
            format_unknown_project_error(repo, project_id, message, &failure.candidates),
        ),
        (404, _) => CloudError::NotFound(format!("{operation}: {message}")),
        (400 | 413, _) => CloudError::Validation(format!("Cloud rejected the request: {message}")),
        (429, _) => CloudError::Server(format_rate_limited_error(
            operation,
            message,
            failure.retry_after.as_deref(),
        )),
        (status, _) => CloudError::Server(format!(
            "{operation} request failed with HTTP {status}: {message}"
        )),
    }
}

fn format_rate_limited_error(operation: &str, message: &str, retry_after: Option<&str>) -> String {
    let base = if message.trim().is_empty() {
        format!("{operation} request failed with HTTP 429")
    } else {
        format!("{operation} request failed with HTTP 429: {message}")
    };
    let Some(advice) = retry_after_advice(retry_after, std::time::SystemTime::now()) else {
        return base;
    };
    if base.ends_with('.') {
        format!("{base} {advice}")
    } else {
        format!("{base}. {advice}")
    }
}

fn retry_after_advice(retry_after: Option<&str>, now: std::time::SystemTime) -> Option<String> {
    let value = retry_after?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(format!("Retry after {seconds}s."));
    }
    if let Ok(date) = httpdate::parse_http_date(value) {
        let seconds = date.duration_since(now).map_or(0, |delay| {
            if delay.subsec_nanos() > 0 {
                delay.as_secs().saturating_add(1)
            } else {
                delay.as_secs()
            }
        });
        return Some(format!("Retry after {seconds}s ({value})."));
    }
    Some(format!("Retry-After: {value}."))
}

fn format_unknown_project_error(
    repo: &str,
    project_id: Option<&str>,
    server_message: &str,
    candidates: &[ErrorCandidate],
) -> String {
    let headline = match project_id {
        Some(id) if !server_message.trim().is_empty() => {
            format!("Project not accessible to your org (--project-id {id}): {server_message}")
        }
        Some(id) => format!("Project not accessible to your org (--project-id {id})"),
        None => format!("Repo not accessible to your org: {repo}"),
    };
    let known: Vec<&ErrorCandidate> = candidates
        .iter()
        .filter(|candidate| !candidate.repo.trim().is_empty())
        .collect();
    if known.is_empty() {
        return headline;
    }
    let mut lines = Vec::with_capacity(known.len() + 4);
    lines.push(headline);
    lines.push(String::new());
    lines.push("Known projects in your organization:".to_owned());
    for candidate in known {
        let name = candidate.repo.trim();
        match candidate
            .last_received_at
            .as_deref()
            .map(str::trim)
            .filter(|ts| !ts.is_empty())
        {
            Some(ts) => lines.push(format!("  {name} (last received {ts})")),
            None => lines.push(format!("  {name}")),
        }
    }
    lines.push(String::new());
    if project_id.is_some() {
        lines.push(
            "Pass the exact name with --repo <name> and update or remove --project-id.".to_owned(),
        );
    } else {
        lines.push("Pass the exact name with --repo <name>.".to_owned());
    }
    lines.join("\n")
}

fn validate_request(request: &CloudRequest) -> Result<(), CloudError> {
    if request.api_key.trim().is_empty() {
        return Err(CloudError::Auth(cloud_api_key_missing_message(
            CloudCommand::Analyze,
        )));
    }
    if request.repo.trim().is_empty() {
        return Err(CloudError::Validation(
            "repository is empty; pass --repo owner/repo".to_owned(),
        ));
    }
    if request.period_days == 0 || request.period_days > 90 {
        return Err(CloudError::Validation(
            "--coverage-period must be between 1 and 90 days".to_owned(),
        ));
    }
    Ok(())
}

fn runtime_context_url(request: &CloudRequest) -> String {
    let path = format!(
        "/v1/coverage/{}/runtime-context",
        url_encode_path_segment(request.repo.trim())
    );
    let base = match request.api_endpoint.as_deref() {
        Some(base) => format!("{}{}", base.trim().trim_end_matches('/'), path),
        None => api_url(&path),
    };
    let mut query = vec![
        ("periodDays", request.period_days.to_string()),
        ("format", RUNTIME_CONTEXT_FORMAT.to_owned()),
    ];
    if let Some(project_id) = request
        .project_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        query.push(("projectId", url_encode_query_value(project_id.trim())));
    }
    if let Some(environment) = request
        .environment
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        query.push(("environment", url_encode_query_value(environment.trim())));
    }
    if let Some(commit_sha) = request
        .commit_sha
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        query.push(("commitSha", url_encode_query_value(commit_sha.trim())));
    }
    format!(
        "{base}?{}",
        query
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("&")
    )
}

pub fn url_encode_query_value(value: &str) -> String {
    url_encode_path_segment(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(repo: &str) -> CloudRequest {
        CloudRequest {
            api_key: "fallow_live_test".to_owned(),
            api_endpoint: Some("http://127.0.0.1:3000/".to_owned()),
            repo: repo.to_owned(),
            project_id: None,
            period_days: 30,
            environment: None,
            commit_sha: None,
            agent_source: None,
        }
    }

    #[test]
    fn runtime_context_url_percent_encodes_repo_as_single_segment() {
        let url = runtime_context_url(&request("acme/web"));
        assert!(url.starts_with("http://127.0.0.1:3000/v1/coverage/acme%2Fweb/runtime-context?"));
        assert!(url.contains("periodDays=30"));
        assert!(url.contains("format=fallow-cloud-runtime-v1"));
    }

    #[test]
    fn runtime_context_url_encodes_optional_query_values() {
        let mut req = request("acme/web");
        req.project_id = Some("app one".to_owned());
        req.environment = Some("prod/eu".to_owned());
        req.commit_sha = Some("abc123".to_owned());
        let url = runtime_context_url(&req);
        assert!(url.contains("projectId=app%20one"));
        assert!(url.contains("environment=prod%2Feu"));
        assert!(url.contains("commitSha=abc123"));
    }

    #[test]
    fn validate_request_rejects_invalid_period() {
        let mut req = request("acme/web");
        req.period_days = 91;
        assert!(matches!(
            validate_request(&req),
            Err(CloudError::Validation(_))
        ));
    }

    #[test]
    fn cloud_request_debug_masks_api_key() {
        let req = CloudRequest {
            api_key: "fallow_live_secret_token_value".to_owned(),
            api_endpoint: Some("https://api.fallow.cloud".to_owned()),
            repo: "acme/web".to_owned(),
            project_id: None,
            period_days: 30,
            environment: None,
            commit_sha: None,
            agent_source: None,
        };
        let formatted = format!("{req:?}");
        assert!(
            !formatted.contains("fallow_live_secret_token_value"),
            "api_key leaked through Debug: {formatted}"
        );
        assert!(
            formatted.contains("api_key: \"***\""),
            "expected explicit redaction marker, got: {formatted}"
        );
        assert!(formatted.contains("repo: \"acme/web\""));
        assert!(formatted.contains("period_days: 30"));
    }

    #[test]
    fn cloud_error_exit_code_for_validation_is_two() {
        assert_eq!(
            CloudError::Validation("any".to_owned()).exit_code().get(),
            2
        );
    }

    #[test]
    fn blast_radius_entry_tolerates_null_and_absent_caller_fields() {
        // The cloud emits `null` for caller_count once the caller-graph is not
        // uploaded (instead of a placeholder 0). Before this was Option, serde
        // failed to deserialize null into u32 and broke `analyze --cloud`.
        let with_null: CloudRuntimeBlastRadiusEntry = serde_json::from_str(
            r#"{"id":"fallow:blast:1","file":"src/a.ts","function":"a","line":1,"caller_count":null,"caller_count_weighted_by_traffic":null,"risk_band":"unknown"}"#,
        )
        .expect("null caller fields must deserialize");
        assert_eq!(with_null.caller_count, None);
        assert_eq!(with_null.caller_count_weighted_by_traffic, None);
        assert_eq!(with_null.risk_band, CloudRuntimeRiskBand::Unknown);

        // Older clouds omit the fields entirely.
        let absent: CloudRuntimeBlastRadiusEntry = serde_json::from_str(
            r#"{"id":"fallow:blast:1","file":"src/a.ts","function":"a","line":1,"risk_band":"low"}"#,
        )
        .expect("absent caller fields must deserialize");
        assert_eq!(absent.caller_count, None);
        assert_eq!(absent.caller_count_weighted_by_traffic, None);

        // Legacy numeric values still parse.
        let numeric: CloudRuntimeBlastRadiusEntry = serde_json::from_str(
            r#"{"id":"fallow:blast:1","file":"src/a.ts","function":"a","line":1,"caller_count":5,"caller_count_weighted_by_traffic":1000,"risk_band":"high"}"#,
        )
        .expect("numeric caller fields must deserialize");
        assert_eq!(numeric.caller_count, Some(5));
        assert_eq!(numeric.caller_count_weighted_by_traffic, Some(1000));
    }

    #[test]
    fn importance_entry_tolerates_null_and_absent_metric_fields() {
        // The cloud emits `null` for cyclomatic/owner_count when complexity and
        // CODEOWNERS inputs are not available (instead of placeholder 1/0).
        let with_null: CloudRuntimeImportanceEntry = serde_json::from_str(
            r#"{"id":"fallow:importance:1","file":"src/a.ts","function":"a","line":1,"invocations":42,"cyclomatic":null,"owner_count":null,"importance_score":12.5,"reason":"Moderate traffic"}"#,
        )
        .expect("null importance metrics must deserialize");
        assert_eq!(with_null.cyclomatic, None);
        assert_eq!(with_null.owner_count, None);

        let absent: CloudRuntimeImportanceEntry = serde_json::from_str(
            r#"{"id":"fallow:importance:1","file":"src/a.ts","function":"a","line":1,"invocations":42,"importance_score":12.5,"reason":"Moderate traffic"}"#,
        )
        .expect("absent importance metrics must deserialize");
        assert_eq!(absent.cyclomatic, None);
        assert_eq!(absent.owner_count, None);
    }

    #[test]
    fn runtime_function_preserves_never_called_source_conservatively() {
        let runtime_observed: CloudRuntimeFunction = serde_json::from_str(
            r#"{"file_path":"src/a.ts","function_name":"a","tracking_state":"never_called","never_called_source":"runtime_observed"}"#,
        )
        .expect("runtime-observed provenance must deserialize");
        assert_eq!(
            runtime_observed.never_called_source,
            CloudNeverCalledSource::RuntimeObserved
        );

        let inventory_backfill: CloudRuntimeFunction = serde_json::from_str(
            r#"{"file_path":"src/a.ts","function_name":"a","tracking_state":"never_called","never_called_source":"inventory_backfill"}"#,
        )
        .expect("inventory-backfill provenance must deserialize");
        assert_eq!(
            inventory_backfill.never_called_source,
            CloudNeverCalledSource::InventoryBackfill
        );

        let legacy: CloudRuntimeFunction = serde_json::from_str(
            r#"{"file_path":"src/a.ts","function_name":"a","tracking_state":"never_called"}"#,
        )
        .expect("legacy cloud responses must remain deserializable");
        assert_eq!(legacy.never_called_source, CloudNeverCalledSource::Unknown);

        let future: CloudRuntimeFunction = serde_json::from_str(
            r#"{"file_path":"src/a.ts","function_name":"a","tracking_state":"never_called","never_called_source":"future_source"}"#,
        )
        .expect("future provenance values must remain deserializable");
        assert_eq!(future.never_called_source, CloudNeverCalledSource::Unknown);
    }

    #[test]
    fn full_envelope_with_new_cloud_fields_deserializes() {
        // Mirrors the fallow-cloud Wave 1 runtime-context response: the
        // `{ "data": ... }` envelope, null measurement fields, risk_band
        // "unknown", plus new top-level fields (actionable / verdict /
        // provenance) and per-entry fields (context_unavailable_reason). Unknown
        // fields remain forward-compatible because the structs do not deny them.
        let body = r#"{
          "data": {
            "schema_version": "fallow-cloud-runtime-v1",
            "repo": "owner/repo",
            "project_id": null,
            "actionable": true,
            "actionability_reason": null,
            "verdict": null,
            "provenance": {
              "data_source": "cloud", "is_production": "unknown",
              "freshness_days": 2, "untracked_ratio": 0.1,
              "stale": false, "stale_after_days": 14
            },
            "window": { "period_days": 30 },
            "summary": {
              "trace_count": 1000, "deployments_seen": 1,
              "functions_tracked": 10, "functions_hit": 6, "functions_unhit": 4,
              "functions_untracked": 2, "coverage_percent": 60.0,
              "last_received_at": "2026-06-15T00:00:00Z"
            },
            "functions": [],
            "blast_radius": [{
              "id": "fallow:blast:1", "file": "src/a.ts", "function": "a", "line": 1,
              "caller_count": null, "caller_count_weighted_by_traffic": null,
              "risk_band": "unknown",
              "context_unavailable_reason": "caller-graph not uploaded"
            }],
            "importance": [{
              "id": "fallow:importance:1", "file": "src/a.ts", "function": "a", "line": 1,
              "invocations": 42, "cyclomatic": null, "owner_count": null,
              "importance_score": 12.5, "reason": "Moderate traffic",
              "context_unavailable_reason": "complexity and CODEOWNERS data not available"
            }],
            "warnings": []
          }
        }"#;

        let context = parse_runtime_context(body)
            .expect("new-cloud runtime-context envelope must deserialize");
        assert_eq!(context.repo, "owner/repo");
        assert_eq!(context.actionable, Some(true));
        assert_eq!(context.actionability_reason, None);
        assert_eq!(context.verdict, None);
        let provenance = context
            .provenance
            .as_ref()
            .expect("cloud provenance must be retained");
        assert_eq!(
            provenance
                .is_production
                .as_ref()
                .map(CloudRuntimeProductionStatus::label)
                .as_deref(),
            Some("unknown")
        );
        assert_eq!(provenance.freshness_days, Some(2));
        assert_eq!(provenance.untracked_ratio, Some(0.1));
        assert_eq!(provenance.unresolved_ratio, None);
        assert_eq!(provenance.stale, Some(false));
        assert_eq!(provenance.stale_after_days, Some(14));
        assert_eq!(context.blast_radius[0].caller_count, None);
        assert_eq!(
            context.blast_radius[0].caller_count_weighted_by_traffic,
            None
        );
        assert_eq!(
            context.blast_radius[0].risk_band,
            CloudRuntimeRiskBand::Unknown
        );
        assert_eq!(context.importance[0].cyclomatic, None);
        assert_eq!(context.importance[0].owner_count, None);
    }

    #[test]
    fn fields_without_a_struct_field_stay_in_extra() {
        let body = r#"{
          "data": {
            "repo": "owner/repo",
            "capabilities": ["function_errors"],
            "page": { "next_cursor": "abc", "total": 3 },
            "summary": { "functions_tracked": 1 },
            "functions": [{
              "file_path": "src/a.ts", "function_name": "a", "hit_count": 4,
              "tracking_state": "called", "covered_by_test": null,
              "errors": { "state": "tracked", "groups": 1, "events": 2, "top": [] }
            }],
            "blast_radius": [{
              "id": "fallow:blast:1", "file": "src/a.ts", "function": "a", "line": 1,
              "risk_band": "low", "production_callers": null
            }]
          }
        }"#;
        let context = parse_runtime_context(body).expect("parse");
        assert_eq!(context.extra["page"]["total"], 3);
        assert_eq!(context.extra["capabilities"][0], "function_errors");
        assert!(!context.extra.contains_key("repo"), "named fields stay out");
        let function = &context.functions[0];
        assert_eq!(function.hit_count, Some(4));
        assert_eq!(function.extra["errors"]["groups"], 1);
        assert_eq!(function.extra["covered_by_test"], Value::Null);
        assert!(!function.extra.contains_key("hit_count"));
        assert!(context.blast_radius[0].extra["production_callers"].is_null());
    }

    #[test]
    fn map_http_failure_displays_unknown_project_candidates() {
        let failure = CloudHttpFailure {
            status: 404,
            code: Some("unknown_project".to_owned()),
            message: "No project \"wrong\" in this organization.".to_owned(),
            candidates: vec![
                ErrorCandidate {
                    repo: "my-service-api".to_owned(),
                    last_received_at: Some("2026-12-13T12:40:11Z".to_owned()),
                },
                ErrorCandidate {
                    repo: "my-web-app".to_owned(),
                    last_received_at: None,
                },
            ],
            retry_after: None,
        };
        let err = map_http_failure(&failure, RUNTIME_CONTEXT_OPERATION, "wrong");
        assert!(matches!(err, CloudError::NotFound(_)));
        let message = err.message();
        assert!(message.contains("Repo not accessible to your org: wrong"));
        assert!(message.contains("my-service-api (last received 2026-12-13T12:40:11Z)"));
        assert!(message.contains("my-web-app"));
        assert!(message.contains("--repo <name>"));
    }

    #[test]
    fn map_http_failure_names_project_id_when_supplied() {
        let failure = CloudHttpFailure {
            status: 404,
            code: Some("unknown_project".to_owned()),
            message: "No project \"missing-id\" in this organization.".to_owned(),
            candidates: vec![ErrorCandidate {
                repo: "my-service-api".to_owned(),
                last_received_at: None,
            }],
            retry_after: None,
        };
        let err = map_http_failure_with_project(
            &failure,
            RUNTIME_CONTEXT_OPERATION,
            "acme/web",
            Some("missing-id"),
        );
        let message = err.message();
        assert!(message.contains("--project-id missing-id"), "{message}");
        assert!(message.contains("No project \"missing-id\""), "{message}");
        assert!(
            message.contains("update or remove --project-id"),
            "{message}"
        );
        assert!(
            !message.contains("Repo not accessible to your org: acme/web"),
            "{message}"
        );
    }

    #[test]
    fn map_http_failure_does_not_overwrite_ambiguous_project_with_legacy_fallback() {
        let envelope = crate::http::parse_error_envelope(
            r#"{"code":"ambiguous_project","legacy_code":"repo_not_found","message":"Multiple projects match repo acme/web; pass --project-id."}"#,
        );
        let failure = CloudHttpFailure {
            status: 404,
            code: envelope.code().map(str::to_owned),
            message: envelope.message().unwrap_or_default().to_owned(),
            candidates: envelope.candidates().to_vec(),
            retry_after: None,
        };
        let err = map_http_failure(&failure, RUNTIME_CONTEXT_OPERATION, "acme/web");
        assert!(matches!(err, CloudError::NotFound(_)));
        assert!(
            err.message()
                .contains("Multiple projects match repo acme/web"),
            "{}",
            err.message()
        );
        assert!(
            !err.message().contains("Repo not accessible"),
            "{}",
            err.message()
        );
    }

    #[test]
    fn map_http_failure_handles_legacy_repo_not_found_without_candidates() {
        let failure = CloudHttpFailure {
            status: 404,
            code: Some("repo_not_found".to_owned()),
            message: "Not found".to_owned(),
            candidates: Vec::new(),
            retry_after: None,
        };
        let err = map_http_failure(&failure, RUNTIME_CONTEXT_OPERATION, "acme/missing");
        assert!(matches!(err, CloudError::NotFound(_)));
        assert_eq!(
            err.message(),
            "Repo not accessible to your org: acme/missing"
        );
    }

    #[test]
    fn forward_compatible_enums_and_missing_risk_band_deserialize() {
        let body = r#"{
          "data": {
            "capturePolicy": "future_restricted_policy",
            "repo": "acme/web",
            "summary": { "functions_tracked": 2, "functions_hit": 1, "functions_unhit": 1 },
            "functions": [{
              "file_path": "src/a.ts",
              "function_name": "a",
              "tracking_state": "future_state",
              "period_tracking_state": "future_period_state"
            }],
            "blast_radius": [
              { "id": "fallow:blast:1", "file": "src/a.ts", "function": "a", "line": 1, "risk_band": "extreme" },
              { "id": "fallow:blast:2", "file": "src/b.ts", "function": "b", "line": 2 }
            ]
          }
        }"#;
        let context = parse_runtime_context(body).expect("future enum values must deserialize");
        assert_eq!(context.capture_policy, Some(CloudCapturePolicy::Unknown));
        assert_eq!(context.actionable, Some(false));
        assert_eq!(
            context.functions[0].tracking_state,
            CloudTrackingState::Untracked,
            "unknown capture policy stays conservative and rewrites non-called rows to untracked"
        );
        assert_eq!(
            context.blast_radius[0].risk_band,
            CloudRuntimeRiskBand::Unknown
        );
        assert_eq!(
            context.blast_radius[1].risk_band,
            CloudRuntimeRiskBand::Unknown
        );
    }

    #[test]
    fn future_tracking_and_period_states_deserialize_as_unknown() {
        let body = r#"{
          "data": {
            "repo": "acme/web",
            "summary": { "functions_tracked": 1 },
            "functions": [{
              "file_path": "src/a.ts",
              "function_name": "a",
              "tracking_state": "sampled_zero",
              "period_tracking_state": "partially_observed"
            }]
          }
        }"#;
        let context = parse_runtime_context(body).expect("future tracking states must deserialize");
        assert_eq!(
            context.functions[0].tracking_state,
            CloudTrackingState::Unknown
        );
        assert_eq!(
            context.functions[0].period_tracking_state,
            Some(CloudTrackingState::Unknown)
        );
    }

    fn cap_of(cap: &serde_json::Value) -> Option<CloudConfidenceCap> {
        let body = serde_json::json!({
            "data": { "summary": {}, "confidence_cap": cap }
        });
        parse_runtime_context(&body.to_string())
            .expect("a cap of any shape parses")
            .confidence_cap()
    }

    #[test]
    fn confidence_cap_accepts_null_reasons() {
        assert_eq!(
            cap_of(&serde_json::json!({ "max": "low", "reasons": null })),
            Some(CloudConfidenceCap {
                max: CloudConfidenceLevel::Low,
                reasons: Vec::new(),
            })
        );
        assert_eq!(cap_of(&serde_json::Value::Null), None);
    }

    #[test]
    fn unreadable_confidence_cap_applies_as_low() {
        for cap in [
            serde_json::json!({ "max": "very_low" }),
            serde_json::json!({ "max": 1 }),
            serde_json::json!({ "max": "high", "reasons": 5 }),
            serde_json::json!({}),
            serde_json::json!("low"),
            // Serde reads a list as the fields of a struct in order, and an
            // object with one key as an enum variant.
            serde_json::json!(["high"]),
            serde_json::json!({ "max": { "high": null } }),
        ] {
            let applied = cap_of(&cap).map(|cap| cap.to_applied_output());
            assert_eq!(
                applied.map(|cap| cap.max),
                Some(RuntimeCoverageConfidence::Low),
                "{cap}"
            );
        }
    }

    #[test]
    fn malformed_runtime_context_names_the_failing_field() {
        let err = parse_runtime_context(r#"{"data":{"repo":"acme/web"}}"#)
            .expect_err("missing summary must fail");
        assert!(
            err.message().contains("summary"),
            "error should name the missing field, got: {}",
            err.message()
        );
        assert!(
            !err.message().contains("CloudRuntimeContextResponse"),
            "error must not hide behind untagged enum name: {}",
            err.message()
        );
    }

    #[test]
    fn envelope_data_takes_precedence_over_top_level_summary() {
        let body = r#"{"summary":{},"data":{"summary":{"trace_count":5,"functions_tracked":1,"functions_hit":1}}}"#;
        let context = parse_runtime_context(body).expect("envelope must win over outer summary");
        assert_eq!(context.summary.trace_count, 5);
        assert_eq!(context.summary.functions_tracked, 1);
        assert_eq!(context.summary.functions_hit, 1);
    }

    #[test]
    fn map_http_failure_classifies_generic_400_403_and_429_retry_after() {
        let bad_request = CloudHttpFailure {
            status: 400,
            code: Some("bad_request".to_owned()),
            message: "periodDays is out of range".to_owned(),
            candidates: Vec::new(),
            retry_after: None,
        };
        let err = map_http_failure(&bad_request, RUNTIME_CONTEXT_OPERATION, "acme/web");
        assert!(matches!(err, CloudError::Validation(_)));
        assert_eq!(err.exit_code().get(), 2);

        let forbidden = CloudHttpFailure {
            status: 403,
            code: Some("forbidden".to_owned()),
            message: "token lacks runtime:read scope".to_owned(),
            candidates: Vec::new(),
            retry_after: None,
        };
        let err = map_http_failure(&forbidden, RUNTIME_CONTEXT_OPERATION, "acme/web");
        assert!(matches!(err, CloudError::Auth(_)));
        assert_eq!(err.exit_code().get(), 3);
        assert!(err.message().contains("token lacks runtime:read scope"));

        let rate_limited = CloudHttpFailure {
            status: 429,
            code: None,
            message: "Too many requests".to_owned(),
            candidates: Vec::new(),
            retry_after: Some("120".to_owned()),
        };
        let err = map_http_failure(&rate_limited, RUNTIME_CONTEXT_OPERATION, "acme/web");
        assert!(matches!(err, CloudError::Server(_)));
        assert_eq!(err.exit_code().get(), 7);
        assert!(
            err.message().contains("Retry after 120s."),
            "got: {}",
            err.message()
        );
    }
}
