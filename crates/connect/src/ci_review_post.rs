use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use serde::Serialize;
use serde_json::Value;

use crate::error::{emit_coded_error_with_style, emit_input_error_with_style};
use crate::exit_codes::NETWORK_FAILURE;
use crate::http::try_api_agent;

use super::{
    ApplyResult, CiProvider, PlannedReconcile, ReconcileOptions, apply_provider_reconcile,
    emit_ci_command_json, envelope_comments_len, envelope_fingerprints,
    envelope_legacy_fingerprints, github_create_json, github_repo, github_token, gitlab_api_url,
    gitlab_create_json, gitlab_project_id, gitlab_token, load_provider_state, read_envelope,
    require_target, url_encode_path_segment, validate_envelope_review_scope,
};

#[derive(Clone, Copy)]
pub(super) struct PostReviewInput<'a> {
    pub provider: CiProvider,
    pub target: Option<&'a str>,
    pub envelope: &'a Path,
    pub repo: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub api_url: Option<&'a str>,
    pub dry_run: bool,
}

#[derive(Debug, Default, Serialize)]
struct PostReviewResult {
    action: &'static str,
    provider: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    dry_run: bool,
    comments_total: usize,
    comments_posted: usize,
    comments_skipped: usize,
    summary_posted: bool,
    summary_updated: bool,
    stale_fingerprints: usize,
    resolution_comments_posted: usize,
    threads_resolved: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    apply_hint: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    apply_errors: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failed_fingerprints: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unapplied_fingerprints: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    post_errors: Vec<String>,
}

pub(super) fn post_review(
    input: PostReviewInput<'_>,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let envelope = match read_envelope(input.envelope) {
        Ok(value) => value,
        Err(e) => return emit_input_error_with_style(&e, output, json_style),
    };
    let review_id = match validate_envelope_review_scope(&envelope) {
        Ok(review_id) => review_id,
        Err(error) => return emit_input_error_with_style(&error, output, json_style),
    };
    let opts = ReconcileOptions {
        repo: input.repo,
        project_id: input.project_id,
        api_url: input.api_url,
        dry_run: input.dry_run,
        review_id: review_id.as_ref(),
    };
    let provider_state = match load_provider_state(input.provider, input.target, opts) {
        Ok(state) => state,
        Err(e) => {
            return emit_coded_error_with_style(
                e.message(),
                e.code(),
                NETWORK_FAILURE,
                output,
                json_style,
            );
        }
    };
    let current = envelope_fingerprints(&envelope);
    let legacy = envelope_legacy_fingerprints(&envelope);
    let planned = PlannedReconcile::new(&current, &legacy, &provider_state);

    let mut result = match input.provider {
        CiProvider::Github => post_github_review(input, &envelope, &provider_state.fingerprints),
        CiProvider::Gitlab => post_gitlab_review(input, &envelope, &provider_state.fingerprints),
    };
    let applied = if input.dry_run {
        ApplyResult::default()
    } else {
        apply_provider_reconcile(input.provider, &planned, input.target, opts)
    };
    attach_reconcile_result(&mut result, &planned.plan.stale, applied);
    emit_post_review_result(&result, output, json_style)
}

fn post_github_review(
    input: PostReviewInput<'_>,
    envelope: &Value,
    existing_fingerprints: &BTreeSet<String>,
) -> PostReviewResult {
    let pr = match require_target("GitHub pull request", input.target) {
        Ok(pr) => pr,
        Err(e) => return result_with_error(input, e),
    };
    let repo = match github_repo(input.repo, "review") {
        Ok(repo) => repo,
        Err(e) => return result_with_error(input, e),
    };
    let token = match github_token() {
        Ok(token) => token,
        Err(e) => return result_with_error(input, e),
    };
    let api = input
        .api_url
        .unwrap_or("https://api.github.com")
        .trim_end_matches('/');
    let agent = match try_api_agent() {
        Ok(agent) => agent,
        Err(e) => return result_with_error(input, e.to_string()),
    };
    let comments = new_comments(envelope, existing_fingerprints);
    let mut result = base_result(input, "github", comments.len());
    if envelope_comments_len(envelope) == 0 {
        result.action = "skip";
        return result;
    }
    result.comments_skipped = envelope_comments_len(envelope).saturating_sub(comments.len());
    if comments.is_empty() {
        result.action = "skip";
        return result;
    }
    if input.dry_run {
        result.action = "post_review";
        result.comments_posted = comments.len();
        return result;
    }
    let payload = github_review_payload(envelope, &comments);
    let url = format!("{api}/repos/{repo}/pulls/{pr}/reviews");
    match github_create_json(&agent, &url, &token, &payload)
        .and_then(|value| validate_github_review_response(&value))
    {
        Ok(()) => {
            result.action = "post_review";
            result.comments_posted = comments.len();
        }
        Err(e) => result.post_errors.push(e),
    }
    result
}

fn post_gitlab_review(
    input: PostReviewInput<'_>,
    envelope: &Value,
    existing_fingerprints: &BTreeSet<String>,
) -> PostReviewResult {
    let mr = match require_target("GitLab merge request", input.target) {
        Ok(mr) => mr,
        Err(e) => return result_with_error(input, e),
    };
    let project_id = match gitlab_project_id(input.project_id, "review") {
        Ok(project_id) => project_id,
        Err(e) => return result_with_error(input, e),
    };
    let token = match gitlab_token("review") {
        Ok(token) => token,
        Err(e) => return result_with_error(input, e),
    };
    let api = gitlab_api_url(input.api_url);
    let encoded_project = url_encode_path_segment(&project_id);
    let agent = match try_api_agent() {
        Ok(agent) => agent,
        Err(e) => return result_with_error(input, e.to_string()),
    };
    let comments = new_comments(envelope, existing_fingerprints);
    let mut result = base_result(input, "gitlab", comments.len());
    if envelope_comments_len(envelope) == 0 {
        result.action = "skip";
        return result;
    }
    result.comments_skipped = envelope_comments_len(envelope).saturating_sub(comments.len());
    if comments.is_empty() {
        result.action = "skip";
        return result;
    }
    result.action = "post_review";
    if input.dry_run {
        result.comments_posted = comments.len();
        return result;
    }
    for comment in &comments {
        match post_gitlab_inline_comment(&agent, &api, &encoded_project, mr, &token, comment) {
            Ok(()) => result.comments_posted += 1,
            Err(e) => result.post_errors.push(e),
        }
    }
    result
}

fn github_review_payload(envelope: &Value, comments: &[Value]) -> Value {
    let comments = comments
        .iter()
        .map(|comment| {
            serde_json::json!({
                "path": comment.get("path").cloned().unwrap_or(Value::Null),
                "line": comment.get("line").cloned().unwrap_or(Value::Null),
                "side": comment.get("side").cloned().unwrap_or(Value::Null),
                "body": comment.get("body").cloned().unwrap_or(Value::Null),
            })
        })
        .collect::<Vec<_>>();
    // The envelope can come from an earlier job. Its `event` field is not
    // trusted: the review step never approves or requests changes.
    serde_json::json!({
        "event": "COMMENT",
        "body": envelope.get("body").and_then(Value::as_str).unwrap_or(""),
        "comments": comments,
    })
}

fn post_gitlab_inline_comment(
    agent: &ureq::Agent,
    api: &str,
    encoded_project: &str,
    mr: &str,
    token: &str,
    comment: &Value,
) -> Result<(), String> {
    let position = comment.get("position").cloned().unwrap_or(Value::Null);
    let body = comment
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if position.get("base_sha").and_then(Value::as_str).is_some()
        && position.get("head_sha").and_then(Value::as_str).is_some()
    {
        let payload = serde_json::json!({ "body": body, "position": position });
        let url = format!("{api}/projects/{encoded_project}/merge_requests/{mr}/discussions");
        return gitlab_create_json(agent, &url, token, &payload)
            .and_then(|value| validate_gitlab_discussion_response(&value));
    }
    let fallback_body = gitlab_fallback_body(&position, &body);
    let payload = serde_json::json!({ "body": fallback_body });
    let url = format!("{api}/projects/{encoded_project}/merge_requests/{mr}/discussions");
    gitlab_create_json(agent, &url, token, &payload)
        .and_then(|value| validate_gitlab_discussion_response(&value))
}

/// The body of a discussion that GitLab cannot anchor to a diff line. The
/// location goes into the first line of the body.
fn gitlab_fallback_body(position: &Value, body: &str) -> String {
    let path = position
        .get("new_path")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let line = position
        .get("new_line")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let path = escape_control_characters(path);
    format!("Warning: **{path}:{line}**\n\n{body}")
}

/// Replace each control character with its Rust escape (`\n`, `\u{1b}`), so a
/// value stays on one line of a provider note.
fn escape_control_characters(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn validate_github_review_response(value: &Value) -> Result<(), String> {
    value
        .get("id")
        .and_then(Value::as_u64)
        .map(|_| ())
        .ok_or_else(|| {
            format!("GitHub review response did not confirm a numeric review id: {value}")
        })
}

fn validate_gitlab_discussion_response(value: &Value) -> Result<(), String> {
    value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(|_| ())
        .ok_or_else(|| {
            format!("GitLab discussion response did not confirm a discussion id: {value}")
        })
}

fn attach_reconcile_result(result: &mut PostReviewResult, stale: &[String], applied: ApplyResult) {
    result.stale_fingerprints = stale.len();
    result.resolution_comments_posted = applied.resolution_comments_posted;
    result.threads_resolved = applied.threads_resolved;
    result.apply_hint = applied.hint();
    result.failed_fingerprints = applied.failed_fingerprints.into_iter().collect();
    result.unapplied_fingerprints = applied.unapplied_fingerprints.into_iter().collect();
    result.apply_errors = applied.errors;
}

/// The envelope comments that have no open lifecycle on the provider.
///
/// A comment is open when its `fingerprint` is open, or, for one release,
/// when its `legacy_fingerprint` is open in a thread that an older release
/// wrote with a v2 marker.
fn new_comments(envelope: &Value, existing: &BTreeSet<String>) -> Vec<Value> {
    let is_open = |comment: &Value, field: &str| {
        comment
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|fingerprint| existing.contains(fingerprint))
    };
    envelope
        .get("comments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|comment| {
            !is_open(comment, "fingerprint") && !is_open(comment, "legacy_fingerprint")
        })
        .cloned()
        .collect()
}

fn base_result(
    input: PostReviewInput<'_>,
    provider: &'static str,
    comments_total: usize,
) -> PostReviewResult {
    PostReviewResult {
        action: "skip",
        provider,
        target: input.target.map(str::to_owned),
        dry_run: input.dry_run,
        comments_total,
        ..PostReviewResult::default()
    }
}

fn result_with_error(input: PostReviewInput<'_>, error: String) -> PostReviewResult {
    let mut result = base_result(
        input,
        match input.provider {
            CiProvider::Github => "github",
            CiProvider::Gitlab => "gitlab",
        },
        0,
    );
    result.post_errors.push(error);
    result
}

fn emit_post_review_result(
    result: &PostReviewResult,
    output: OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    emit_ci_command_json(result, "review post result", output, json_style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope() -> Value {
        serde_json::json!({
            "event": "COMMENT",
            "body": "body",
            "comments": [
                { "path": "src/a.ts", "line": 1, "side": "RIGHT", "body": "A", "fingerprint": "a" },
                { "path": "src/b.ts", "line": 2, "side": "RIGHT", "body": "B", "fingerprint": "b" }
            ]
        })
    }

    /// After an upgrade, an open thread carries the v2 marker with the legacy
    /// fingerprint. The comment for the same finding is not posted again.
    #[test]
    fn new_comments_skips_a_comment_whose_legacy_fingerprint_is_open() {
        let envelope = serde_json::json!({
            "comments": [
                {
                    "path": "src/a.ts", "line": 9, "side": "RIGHT", "body": "A",
                    "fingerprint": "0123456789abcdef",
                    "legacy_fingerprint": "fedcba9876543210"
                },
                {
                    "path": "src/b.ts", "line": 2, "side": "RIGHT", "body": "B",
                    "fingerprint": "1111111111111111",
                    "legacy_fingerprint": "2222222222222222"
                }
            ]
        });
        let existing = BTreeSet::from(["fedcba9876543210".to_owned()]);

        let comments = new_comments(&envelope, &existing);

        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["fingerprint"], "1111111111111111");
    }

    #[test]
    fn new_comments_filters_existing_fingerprints() {
        let existing = BTreeSet::from(["a".to_owned()]);

        let comments = new_comments(&envelope(), &existing);

        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0]["fingerprint"], "b");
    }

    #[test]
    fn github_review_payload_keeps_retryable_input_body() {
        let comments = new_comments(&envelope(), &BTreeSet::new());

        let payload = github_review_payload(&envelope(), &comments);

        assert_eq!(payload["event"], "COMMENT");
        assert_eq!(payload["comments"][0]["path"], "src/a.ts");
        assert_eq!(payload["comments"][0]["side"], "RIGHT");
    }

    /// The review step only comments. An envelope cannot make it approve or
    /// request changes.
    #[test]
    fn github_review_sends_the_comment_event_for_any_envelope_event() {
        for event in ["APPROVE", "REQUEST_CHANGES", "PENDING", ""] {
            let mut envelope = envelope();
            envelope["event"] = Value::from(event);
            let comments = new_comments(&envelope, &BTreeSet::new());

            let review = github_review_payload(&envelope, &comments);

            assert_eq!(review["event"], "COMMENT", "envelope event {event:?}");
        }
    }

    /// A newline in a path must not start a new line in the note, where
    /// GitLab reads a line that starts with `/` as a quick action.
    #[test]
    fn gitlab_fallback_body_escapes_control_characters_in_the_path() {
        let position = serde_json::json!({
            "new_path": "src/a.ts\n/approve\r\u{1b}[0m",
            "new_line": 4
        });

        let body = gitlab_fallback_body(&position, "finding");

        assert_eq!(
            body,
            "Warning: **src/a.ts\\n/approve\\r\\u{1b}[0m:4**\n\nfinding"
        );
        assert!(!body.lines().any(|line| line.starts_with('/')));
    }

    #[test]
    fn create_response_validation_requires_provider_identity() {
        assert!(validate_github_review_response(&serde_json::json!({})).is_err());
        assert!(validate_gitlab_discussion_response(&serde_json::json!({})).is_err());
        assert!(validate_github_review_response(&serde_json::json!({ "id": 7 })).is_ok());
        assert!(
            validate_gitlab_discussion_response(&serde_json::json!({ "id": "thread-7" })).is_ok()
        );
    }
}
