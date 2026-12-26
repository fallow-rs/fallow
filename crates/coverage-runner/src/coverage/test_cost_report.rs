//! `fallow coverage test-cost-report` - fetch the Test Cost vs Protection
//! report from Fallow Cloud.

use std::fmt;
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_connect::http::api_url;
use fallow_types::cloud::CloudCommand;
use serde::Deserialize;
use serde_json::Value;

use super::RunContext;
use super::analyze::{emit_cloud_error, resolve_api_key, resolve_repo};
use super::cloud_client::{CloudError, map_http_failure, url_encode_query_value};
use super::cloud_transport::{self, CloudAuth, CloudBody, CloudOutcome, detected_agent_source};
use super::upload_common::{format_count, url_encode_path_segment};
use crate::report::colorize::Colorize as _;

const MAX_SHA_LEN: usize = 64;
const MAX_LIMIT: u16 = 5000;

/// Valid quadrant filter values accepted by `GET /v1/coverage/:repo/test-cost-report`.
const TEST_COST_QUADRANTS: &[&str] = &[
    "zero_reach",
    "high_cost_low_protection",
    "high_cost_high_protection",
    "low_cost_high_protection",
    "low_cost_low_protection",
];

/// Arguments for `fallow coverage test-cost-report`.
#[derive(Clone, Default)]
pub struct TestCostReportArgs {
    pub(crate) api_key: Option<String>,
    pub(crate) api_endpoint: Option<String>,
    pub(crate) repo: Option<String>,
    pub(crate) commit_sha: Option<String>,
    pub(crate) quadrant: Option<String>,
    pub(crate) limit: Option<u16>,
}

impl fmt::Debug for TestCostReportArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestCostReportArgs")
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("api_endpoint", &self.api_endpoint)
            .field("repo", &self.repo)
            .field("commit_sha", &self.commit_sha)
            .field("quadrant", &self.quadrant)
            .field("limit", &self.limit)
            .finish()
    }
}

/// Dispatch `fallow coverage test-cost-report`.
pub(super) fn run(args: &TestCostReportArgs, ctx: &RunContext<'_>) -> ExitCode {
    match fetch_report(args, ctx.root) {
        Ok(value) => {
            if matches!(ctx.output, OutputFormat::Json) {
                crate::report::emit_report_json(value, "test cost report JSON", ctx.json_style)
            } else {
                render_human(&value);
                ExitCode::SUCCESS
            }
        }
        Err(err) => emit_cloud_error(&err, ctx.output),
    }
}

fn fetch_report(args: &TestCostReportArgs, root: &Path) -> Result<Value, CloudError> {
    let commit_sha = args
        .commit_sha
        .as_deref()
        .map(|sha| validate_sha(sha, "--commit-sha"))
        .transpose()?;
    if let Some(quadrant) = args.quadrant.as_deref()
        && !TEST_COST_QUADRANTS.contains(&quadrant)
    {
        return Err(CloudError::Validation(format!(
            "--quadrant must be one of {}, got {quadrant}",
            TEST_COST_QUADRANTS.join(", ")
        )));
    }
    if let Some(limit) = args.limit
        && (limit == 0 || limit > MAX_LIMIT)
    {
        return Err(CloudError::Validation(format!(
            "--limit must be between 1 and {MAX_LIMIT}, got {limit}"
        )));
    }

    let endpoint_override = args
        .api_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let auth = CloudAuth {
        api_key: resolve_api_key(
            args.api_key.as_deref(),
            endpoint_override,
            CloudCommand::TestCostReport,
        )?,
        agent_source: detected_agent_source(),
    };
    let repo = resolve_repo(args.repo.as_deref(), root)?;
    let url = build_report_url(
        endpoint_override,
        &repo,
        commit_sha.as_deref(),
        args.quadrant.as_deref(),
        args.limit,
    );

    match cloud_transport::send(&auth, &url, &CloudBody::None, "test-cost-report")? {
        CloudOutcome::Success(response) => parse_report_response(&response.body),
        CloudOutcome::Http(failure) => Err(map_http_failure(&failure, "test-cost-report", &repo)),
    }
}

fn parse_report_response(body: &str) -> Result<Value, CloudError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| CloudError::Server(format!("malformed test-cost-report response: {err}")))?;
    serde_json::from_value::<ReportEnvelope>(value.clone()).map_err(|err| {
        CloudError::Server(format!(
            "malformed test-cost-report response envelope: {err}"
        ))
    })?;
    Ok(value)
}

fn build_report_url(
    endpoint_override: Option<&str>,
    repo: &str,
    commit_sha: Option<&str>,
    quadrant: Option<&str>,
    limit: Option<u16>,
) -> String {
    let path = format!(
        "/v1/coverage/{}/test-cost-report",
        url_encode_path_segment(repo)
    );
    let mut url = match endpoint_override
        .map(str::trim)
        .filter(|base| !base.is_empty())
    {
        Some(base) => format!("{}{path}", base.trim_end_matches('/')),
        None => api_url(&path),
    };

    let mut query = Vec::new();
    if let Some(sha) = commit_sha {
        query.push(format!("commitSha={}", url_encode_query_value(sha)));
    }
    if let Some(q) = quadrant {
        query.push(format!("quadrant={q}"));
    }
    if let Some(l) = limit {
        query.push(format!("limit={l}"));
    }
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.join("&"));
    }
    url
}

fn validate_sha(raw: &str, flag: &str) -> Result<String, CloudError> {
    let sha = raw.trim();
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let valid = !sha.is_empty()
        && sha.len() <= MAX_SHA_LEN
        && sha.chars().all(allowed)
        && !sha.chars().all(|c| c == '.');
    if !valid {
        return Err(CloudError::Validation(format!(
            "{flag} must be a commit SHA of 1 to {MAX_SHA_LEN} letters, digits, dots, underscores or hyphens (not only dots), got {raw}"
        )));
    }
    Ok(sha.to_owned())
}

#[derive(Debug, Deserialize)]
struct ReportEnvelope {
    data: ReportData,
    #[serde(default)]
    meta: Option<ReportMeta>,
}

#[derive(Debug, Deserialize)]
struct ReportMeta {
    #[serde(default)]
    repo: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReportData {
    git_sha: String,
    uploaded_at: String,
    summary: ReportSummary,
    #[serde(default)]
    tests: Vec<ReportTestEntry>,
}

#[derive(Debug, Deserialize)]
struct ReportSummary {
    total_tests: usize,
    total_duration_ms: f64,
    zero_reach_count: usize,
    high_cost_low_protection_count: usize,
    high_cost_low_protection_duration_ms: f64,
    high_cost_low_protection_duration_share: f64,
    mutation_data_available: bool,
}

#[derive(Debug, Deserialize)]
struct ReportTestEntry {
    test_file: String,
    duration_ms: f64,
    duration_share: f64,
    reached_production_files_count: usize,
    unique_production_files_count: usize,
    #[serde(default)]
    mutation_score: Option<f64>,
    protection_score: u64,
    quadrant: String,
    #[serde(default)]
    reasons: Vec<String>,
}

fn render_human(value: &Value) {
    let Ok(report) = serde_json::from_value::<ReportEnvelope>(value.clone()) else {
        fallow_output::stdoutln!(
            "{}",
            serde_json::to_string_pretty(value).unwrap_or_default()
        );
        return;
    };
    let repo_label = report
        .meta
        .as_ref()
        .and_then(|m| m.repo.as_deref())
        .unwrap_or("repository");
    let data = &report.data;
    let summary = &data.summary;

    fallow_output::stdoutln!(
        "{} ({repo_label} @ {}, uploaded {})",
        "Test Cost vs Protection".bold(),
        data.git_sha,
        data.uploaded_at
    );
    fallow_output::stdoutln!(
        "  total tests:                {} ({:.1} ms)",
        format_count(summary.total_tests),
        summary.total_duration_ms
    );
    fallow_output::stdoutln!(
        "  zero-reach tests:           {}",
        format_count(summary.zero_reach_count)
    );
    fallow_output::stdoutln!(
        "  high-cost low-protection:   {} ({:.1} ms, {:.1}% of suite)",
        format_count(summary.high_cost_low_protection_count),
        summary.high_cost_low_protection_duration_ms,
        summary.high_cost_low_protection_duration_share * 100.0
    );
    fallow_output::stdoutln!(
        "  mutation data available:    {}",
        if summary.mutation_data_available {
            "yes"
        } else {
            "no"
        }
    );

    if data.tests.is_empty() {
        return;
    }
    fallow_output::stdoutln!("");
    fallow_output::stdoutln!("{} ({}):", "Tests".bold(), format_count(data.tests.len()));
    for entry in &data.tests {
        render_test_entry(entry);
    }
}

fn render_test_entry(entry: &ReportTestEntry) {
    let mutation_part = match entry.mutation_score {
        Some(score) => format!(", mutation {:.0}%", score * 100.0),
        None => String::new(),
    };
    fallow_output::stdoutln!(
        "  [{}] {}  {:.1} ms ({:.1}%)  score {}  reach {} (unique {}){}",
        entry.quadrant,
        entry.test_file,
        entry.duration_ms,
        entry.duration_share * 100.0,
        entry.protection_score,
        entry.reached_production_files_count,
        entry.unique_production_files_count,
        mutation_part
    );
    for reason in &entry.reasons {
        fallow_output::stdoutln!("      - {reason}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_report_url_encodes_repo_and_query_params() {
        let url = build_report_url(
            Some("http://127.0.0.1:4000/"),
            "acme/web",
            Some("abc1234"),
            Some("high_cost_low_protection"),
            Some(25),
        );
        assert_eq!(
            url,
            "http://127.0.0.1:4000/v1/coverage/acme%2Fweb/test-cost-report?commitSha=abc1234&quadrant=high_cost_low_protection&limit=25"
        );
    }

    #[test]
    fn build_report_url_omits_query_when_no_params() {
        let url = build_report_url(Some("http://127.0.0.1:4000"), "acme/web", None, None, None);
        assert_eq!(
            url,
            "http://127.0.0.1:4000/v1/coverage/acme%2Fweb/test-cost-report"
        );
    }

    #[test]
    fn debug_masks_api_key() {
        let args = TestCostReportArgs {
            api_key: Some("fallow_live_secret".to_owned()),
            ..TestCostReportArgs::default()
        };
        assert!(!format!("{args:?}").contains("fallow_live_secret"));
    }

    #[test]
    fn validate_sha_rejects_invalid_values() {
        assert!(validate_sha("abc123", "--commit-sha").is_ok());
        assert!(validate_sha("", "--commit-sha").is_err());
        assert!(validate_sha("..", "--commit-sha").is_err());
        assert!(validate_sha("bad/sha", "--commit-sha").is_err());
    }

    #[test]
    fn parse_report_response_rejects_empty_object_missing_envelope() {
        assert!(parse_report_response("{}").is_err());
        let valid = r#"{
            "data": {
                "git_sha": "abc1234",
                "uploaded_at": "2026-01-01T00:00:00Z",
                "summary": {
                    "total_tests": 1,
                    "total_duration_ms": 10.0,
                    "zero_reach_count": 0,
                    "high_cost_low_protection_count": 0,
                    "high_cost_low_protection_duration_ms": 0.0,
                    "high_cost_low_protection_duration_share": 0.0,
                    "mutation_data_available": false
                },
                "tests": []
            }
        }"#;
        assert!(parse_report_response(valid).is_ok());
    }
}
