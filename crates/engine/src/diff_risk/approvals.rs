//! Scoped maintainer approvals for config-locked guardrail weakenings.
//!
//! Each approval authorizes one exact config weakening at one normalized config
//! path, with a required non-empty reason and a recorded provenance source.
//! Matching is exact on `(path, key, normalized_transition)` so approving one
//! change never allows a second weakening in the same diff.

use fallow_output::{ApprovalSource, ApprovedRuleChange, WeakenedTestKind};
use serde::Deserialize;

/// Policy-witnessed rules that emit `policy-relaxed` signals in addition to
/// `weakened-test`. Excluding them from config-change approvals avoids a
/// two-gate deadlock where `audit-verdict` clears while `policy-relaxed` still
/// blocks the run.
const POLICY_WITNESSED_RULES: [&str; 4] = [
    "boundary-violation",
    "boundary-coverage",
    "boundary-call-violation",
    "policy-violation",
];

/// One parsed, validated scoped approval for a config-locked guardrail change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedConfigApproval {
    /// Normalized root-relative config path, using forward slashes.
    pub path: String,
    /// Exact rule code or config key (for example `css-token-drift` or
    /// `health.maxFileLines`).
    pub key: String,
    /// Canonical normalized transition (for example `warn -> off`,
    /// `300 -> 500`, `+ lodash`, or `- !src/keep.ts`).
    pub transition: String,
    /// Non-empty human-authored reason for approving the change.
    pub reason: String,
    /// Provenance of the approval (`cli`, `pr-review`, or `action-input`).
    pub source: ApprovalSource,
    /// Verified approver login when supplied by a trusted review source.
    pub approver: Option<String>,
}

impl ScopedConfigApproval {
    /// Whether this approval matches a config-locked weakening at `path` with
    /// `evidence`.
    #[must_use]
    pub fn matches(&self, path: &str, evidence: &str) -> bool {
        let Some((ev_key, ev_transition)) = split_evidence(evidence) else {
            return false;
        };
        if self.path != normalize_config_path(path) || self.key != ev_key {
            return false;
        }
        self.transition == normalize_transition(&self.key, ev_transition)
    }

    /// Build the visible output record for a matched config weakening.
    #[must_use]
    pub fn to_record(
        &self,
        path: String,
        line: Option<u32>,
        kind: WeakenedTestKind,
        evidence: String,
    ) -> ApprovedRuleChange {
        ApprovedRuleChange {
            path,
            line,
            kind,
            evidence,
            reason: self.reason.clone(),
            source: self.source,
            approver: self.approver.clone(),
        }
    }

    /// Canonical display form of the approval target (`<path> <key> <transition>`).
    #[must_use]
    pub fn target_display(&self) -> String {
        format!(
            "{} {} {}",
            format_spec_path(&self.path),
            self.key,
            self.transition
        )
    }
}

/// Format a config path and finding evidence into a ready-to-paste approval
/// target (`<path> <key> <transition>`), returning `None` if `evidence` does
/// not have a `<key>: <transition>` shape.
#[must_use]
pub fn format_approval_target(path: &str, evidence: &str) -> Option<String> {
    let (key, transition) = split_evidence(evidence)?;
    let norm_path = normalize_config_path(path);
    let norm_transition = normalize_transition(key, transition);
    Some(format!(
        "{} {key} {norm_transition}",
        format_spec_path(&norm_path)
    ))
}

/// Parse a public CLI `--approve-config-change` specification:
/// `<path> <key> <transition> -- <reason>`.
///
/// The public CLI flag always records `source: ApprovalSource::Cli` and
/// `approver: None` so callers cannot forge review provenance.
///
/// # Errors
///
/// Returns an actionable error string when the specification is malformed,
/// contains wildcards in the path or key, targets a policy-witnessed rule, or
/// omits a non-empty reason.
pub fn parse_cli_approval(raw: &str) -> Result<ScopedConfigApproval, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "--approve-config-change requires `<path> <key> <transition> -- <reason>`".to_owned(),
        );
    }
    let (head, reason) = split_spec_reason(trimmed)?;
    let (raw_path, rest) = take_path_token(head)?;
    let rest = rest.trim_start();
    let Some((raw_key, raw_transition)) = split_first_whitespace(rest) else {
        return Err(format!(
            "invalid --approve-config-change `{trimmed}`: expected `<path> <key> <transition> -- <reason>`"
        ));
    };
    build_validated_approval(
        &raw_path,
        raw_key,
        raw_transition,
        reason,
        ApprovalSource::Cli,
        None,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApprovalEntry {
    path: String,
    key: String,
    transition: String,
    reason: String,
    source: ApprovalSource,
    #[serde(default)]
    approver: Option<String>,
}

/// Parse a JSON array of structured approvals produced by the GitHub Action
/// for the hidden `--approve-config-change-file` handoff.
///
/// # Errors
///
/// Returns an error if the JSON is invalid or any entry fails validation.
pub fn parse_approval_file_json(json: &str) -> Result<Vec<ScopedConfigApproval>, String> {
    let entries: Vec<RawApprovalEntry> =
        serde_json::from_str(json).map_err(|err| format!("invalid approval file JSON: {err}"))?;
    let mut parsed = Vec::with_capacity(entries.len());
    for entry in entries {
        let approver = entry
            .approver
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        match entry.source {
            ApprovalSource::Cli => {
                return Err(
                    "approval file entries cannot use source `cli`; use `--approve-config-change` for CLI approvals"
                        .to_owned(),
                );
            }
            ApprovalSource::PrReview => {
                let Some(login) = approver.as_deref() else {
                    return Err(
                        "approval file entry with source `pr-review` requires a non-empty `approver` login"
                            .to_owned(),
                    );
                };
                if !is_valid_approver_login(login) {
                    return Err(format!(
                        "approval file entry has invalid `approver` login `{login}`"
                    ));
                }
            }
            ApprovalSource::ActionInput => {
                if approver.is_some() {
                    return Err(
                        "approval file entry with source `action-input` must not set `approver`"
                            .to_owned(),
                    );
                }
            }
        }
        parsed.push(build_validated_approval(
            &entry.path,
            &entry.key,
            &entry.transition,
            &entry.reason,
            entry.source,
            approver,
        )?);
    }
    Ok(parsed)
}

fn is_valid_approver_login(login: &str) -> bool {
    !login.is_empty()
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn build_validated_approval(
    raw_path: &str,
    raw_key: &str,
    raw_transition: &str,
    raw_reason: &str,
    source: ApprovalSource,
    approver: Option<String>,
) -> Result<ScopedConfigApproval, String> {
    let path = normalize_config_path(raw_path.trim());
    if path.is_empty() {
        return Err("config approval path must not be empty".to_owned());
    }
    if contains_wildcard(&path) {
        return Err(format!(
            "config approval path `{path}` must be an exact config path, not a wildcard"
        ));
    }
    if path.chars().any(char::is_control) {
        return Err("config approval path must not contain control characters".to_owned());
    }

    let key = raw_key.trim().trim_end_matches(':');
    if key.is_empty() {
        return Err("config approval key must not be empty".to_owned());
    }
    if contains_wildcard(key) {
        return Err(format!(
            "config approval key `{key}` must be an exact rule or config key, not a wildcard"
        ));
    }
    if POLICY_WITNESSED_RULES.contains(&key) {
        return Err(format!(
            "config approval cannot waive policy-witnessed rule `{key}`; architecture and policy rules are governed by the `policy-relaxed` gate"
        ));
    }

    let transition = normalize_transition(key, raw_transition);
    if transition.is_empty() {
        return Err(format!(
            "config approval for `{path}` `{key}` requires an exact transition"
        ));
    }

    let reason = raw_reason.trim();
    if reason.is_empty() {
        return Err(format!(
            "config approval for `{path}` `{key}` requires a non-empty reason after ` -- `"
        ));
    }
    if reason.chars().any(|ch| ch.is_control() && ch != '\t') {
        return Err("config approval reason must not contain control characters".to_owned());
    }

    Ok(ScopedConfigApproval {
        path,
        key: key.to_owned(),
        transition,
        reason: reason.to_owned(),
        source,
        approver,
    })
}

/// Split `<head> -- <reason>` on the first ` -- ` separator outside quoted
/// strings or JSON object literals, so object entries containing ` -- ` remain
/// intact.
fn split_spec_reason(input: &str) -> Result<(&str, &str), String> {
    let bytes = input.as_bytes();
    let mut in_double_quote = false;
    let mut escaped = false;
    let mut brace_depth: usize = 0;

    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_double_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_double_quote = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_double_quote = true,
            b'{' => brace_depth = brace_depth.saturating_add(1),
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b' ' if brace_depth == 0 && input[i..].starts_with(" -- ") => {
                let head = input[..i].trim();
                let reason = input[i + 4..].trim();
                return Ok((head, reason));
            }
            _ => {}
        }
        i += 1;
    }

    Err(format!(
        "invalid --approve-config-change `{input}`: missing ` -- <reason>` separator"
    ))
}

/// Take the first token of a spec as the config path, supporting double-quoted
/// paths with spaces (for example `"my config/.fallowrc.json"`).
fn take_path_token(head: &str) -> Result<(String, &str), String> {
    let head = head.trim_start();
    if let Some(after_open) = head.strip_prefix('"') {
        let mut out = String::new();
        let mut escaped = false;
        for (idx, ch) in after_open.char_indices() {
            if escaped {
                out.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                let rest = &after_open[idx + 1..];
                if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                    return Err(format!(
                        "invalid quoted path in --approve-config-change `{head}`: expected whitespace after closing quote"
                    ));
                }
                return Ok((out, rest));
            }
            out.push(ch);
        }
        return Err(format!(
            "unterminated quoted path in --approve-config-change `{head}`"
        ));
    }
    let Some((path, rest)) = split_first_whitespace(head) else {
        return Err(format!(
            "invalid --approve-config-change `{head}`: expected `<path> <key> <transition> -- <reason>`"
        ));
    };
    Ok((path.to_owned(), rest))
}

fn split_first_whitespace(text: &str) -> Option<(&str, &str)> {
    let idx = text.find(char::is_whitespace)?;
    Some((&text[..idx], text[idx..].trim_start()))
}

fn contains_wildcard(value: &str) -> bool {
    value.contains('*') || value.contains('?')
}

/// Normalize a root-relative config path to forward slashes without leading
/// `./` segments. Leading `../` segments are preserved so parent-directory
/// configs match `config_change::rel_path`.
#[must_use]
pub fn normalize_config_path(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    let mut trimmed = slash.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

fn format_spec_path(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        path.to_owned()
    }
}

/// Split a config-weakening evidence string (`<key>: <transition>`) into its
/// key and transition parts.
#[must_use]
pub fn split_evidence(evidence: &str) -> Option<(&str, &str)> {
    let (key, transition) = evidence.split_once(": ")?;
    let key = key.trim();
    let transition = transition.trim();
    (!key.is_empty() && !transition.is_empty()).then_some((key, transition))
}

/// Canonicalize a transition string so human forms (`warn->off`, `300->0`,
/// `+lodash`, `-!src/keep.ts`) match Fallow's emitted evidence strings
/// (`warn -> off`, `300 -> 0 (disabled)`, `+ lodash`, `- !src/keep.ts`).
#[must_use]
pub fn normalize_transition(key: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // List additions (`+ entry` or `+entry`) and exception removals (`- !entry` or `-!entry`).
    if let Some(rest) = trimmed.strip_prefix('+') {
        let entry = rest.trim();
        let entry = normalize_list_entry(entry);
        return format!("+ {entry}");
    }
    if let Some(rest) = trimmed.strip_prefix('-')
        && !rest.starts_with('>')
    {
        let entry = rest.trim();
        let entry = normalize_list_entry(entry);
        return format!("- {entry}");
    }

    // Arrow transitions (`from -> to` or `from->to`, with optional ` for <globs>`).
    if let Some((from_raw, to_raw)) = trimmed.split_once("->") {
        let from = from_raw.trim();
        let to_trimmed = to_raw.trim();
        let (to_val, scope_suffix) = match to_trimmed.split_once(" for ") {
            Some((val, globs)) => (val.trim(), Some(normalize_glob_list(globs))),
            None => (to_trimmed, None),
        };
        let to_norm = if key == "health.maxFileLines" && to_val == "0" {
            "0 (disabled)"
        } else {
            to_val
        };
        return match scope_suffix {
            Some(globs) => format!("{from} -> {to_norm} for {globs}"),
            None => format!("{from} -> {to_norm}"),
        };
    }

    trimmed.to_owned()
}

fn normalize_list_entry(entry: &str) -> String {
    if entry.starts_with('{') || entry.starts_with('[') {
        return entry.to_owned();
    }
    if let Some(body) = entry.strip_prefix('!') {
        let normalized_body = body.strip_prefix("./").unwrap_or(body);
        format!("!{normalized_body}")
    } else {
        entry.strip_prefix("./").unwrap_or(entry).to_owned()
    }
}

fn normalize_glob_list(globs: &str) -> String {
    globs
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rule_severity_and_matches_evidence() {
        let approval =
            parse_cli_approval(".fallowrc.jsonc css-token-drift warn->off -- noisy color tokens")
                .expect("valid approval");
        assert_eq!(approval.path, ".fallowrc.jsonc");
        assert_eq!(approval.key, "css-token-drift");
        assert_eq!(approval.transition, "warn -> off");
        assert_eq!(approval.reason, "noisy color tokens");
        assert_eq!(approval.source, ApprovalSource::Cli);
        assert_eq!(approval.approver, None);

        assert!(approval.matches(".fallowrc.jsonc", "css-token-drift: warn -> off"));
        assert!(approval.matches("./.fallowrc.jsonc", "css-token-drift: warn -> off"));
        assert!(!approval.matches(".fallowrc.jsonc", "css-token-drift: error -> off"));
        assert!(!approval.matches(".fallowrc.jsonc", "css-broken-reference: warn -> off"));
        assert!(!approval.matches("other/.fallowrc.jsonc", "css-token-drift: warn -> off"));
    }

    #[test]
    fn round_trips_every_real_evidence_shape() {
        let cases = [
            (".fallowrc.jsonc", "css-token-drift: warn -> off"),
            (
                ".fallowrc.jsonc",
                "css-token-drift: warn -> off for a/**, b/**",
            ),
            (
                ".fallowrc.jsonc",
                "health.maxFileLines: 300 -> 0 (disabled)",
            ),
            (
                ".fallowrc.jsonc",
                "health.maxFileLines: 300 -> 500 for src/**",
            ),
            (".fallowrc.jsonc", "duplication.threshold: 5 -> off"),
            (".fallowrc.jsonc", "duplication.minTokens: 50 -> 80"),
            (".fallowrc.jsonc", "audit.approvedDependencies: + lodash"),
            (
                ".fallowrc.jsonc",
                "ignorePatterns: + !x (hides every other path)",
            ),
            (".fallowrc.jsonc", "ignoreWorkspaces: - !@app/api"),
            (
                ".fallowrc.jsonc",
                "ignoreExportsUsedInFile: + unusedExports, type",
            ),
            (".fallowrc.jsonc", "ignoreExportsUsedInFile: false -> true"),
            (
                ".fallowrc.jsonc",
                r#"audit.approvedDependencies: + {"package":"foo","reason":"a -- b"}"#,
            ),
            ("../.fallowrc.json", "css-token-drift: warn -> off"),
            ("my config/.fallowrc.json", "css-token-drift: warn -> off"),
        ];

        for (path, evidence) in cases {
            let target = format_approval_target(path, evidence).expect("target formats");
            let spec = format!("{target} -- approved for test");
            let approval =
                parse_cli_approval(&spec).unwrap_or_else(|err| panic!("failed on `{spec}`: {err}"));
            assert!(
                approval.matches(path, evidence),
                "approval from `{spec}` did not match ({path}, {evidence})"
            );
        }
    }

    #[test]
    fn supports_shorthand_forms_for_zero_ceiling_and_list_entries() {
        let zero = parse_cli_approval(".fallowrc.json health.maxFileLines 300->0 -- generated")
            .expect("zero shorthand");
        assert!(zero.matches(".fallowrc.json", "health.maxFileLines: 300 -> 0 (disabled)"));

        let added =
            parse_cli_approval(".fallowrc.json audit.approvedDependencies +lodash -- needed")
                .expect("plus shorthand");
        assert!(added.matches(".fallowrc.json", "audit.approvedDependencies: + lodash"));

        let removed_exc =
            parse_cli_approval(".fallowrc.json ignorePatterns -!./src/keep.ts -- retired")
                .expect("minus shorthand");
        assert!(removed_exc.matches(".fallowrc.json", "ignorePatterns: - !src/keep.ts"));
    }

    #[test]
    fn rejects_wildcards_empty_reason_and_policy_witnessed_rules() {
        assert!(parse_cli_approval("*.json css-token-drift warn->off -- nope").is_err());
        assert!(parse_cli_approval(".fallowrc.json css-* warn->off -- nope").is_err());
        assert!(parse_cli_approval(".fallowrc.json css-token-drift warn->off --   ").is_err());
        assert!(parse_cli_approval(".fallowrc.json css-token-drift warn->off").is_err());

        for policy_rule in POLICY_WITNESSED_RULES {
            let spec = format!(".fallowrc.json {policy_rule} error->warn -- nope");
            let err = parse_cli_approval(&spec).expect_err("policy rule must be rejected");
            assert!(
                err.contains("policy-relaxed"),
                "unexpected error for {policy_rule}: {err}"
            );
        }
    }

    #[test]
    fn parses_structured_approval_file_json() {
        let json = r#"[
            {
                "path": ".fallowrc.jsonc",
                "key": "css-token-drift",
                "transition": "warn->off",
                "reason": "noisy color tokens",
                "source": "pr-review",
                "approver": "octocat"
            }
        ]"#;
        let approvals = parse_approval_file_json(json).expect("valid json");
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].source, ApprovalSource::PrReview);
        assert_eq!(approvals[0].approver.as_deref(), Some("octocat"));
        assert!(approvals[0].matches(".fallowrc.jsonc", "css-token-drift: warn -> off"));

        assert!(
            parse_approval_file_json(
                r#"[{"path":".fallowrc.json","key":"css-token-drift","transition":"warn->off","reason":"ok","source":"cli","approver":"alice"}]"#
            )
            .is_err()
        );
        assert!(
            parse_approval_file_json(
                r#"[{"path":".fallowrc.json","key":"css-token-drift","transition":"warn->off","reason":"ok","source":"pr-review"}]"#
            )
            .is_err()
        );
        assert!(
            parse_approval_file_json(
                r#"[{"path":".fallowrc.json","key":"css-token-drift","transition":"warn->off","reason":"ok","source":"pr-review","approver":"alice/bob"}]"#
            )
            .is_err()
        );
        assert!(
            parse_approval_file_json(
                r#"[{"path":".fallowrc.json","key":"css-token-drift","transition":"warn->off","reason":"ok","source":"action-input","approver":"alice"}]"#
            )
            .is_err()
        );
    }
}
