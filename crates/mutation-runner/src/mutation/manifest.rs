//! The runner protocol manifest, embedded at compile time and validated
//! before the first spawn.

use std::sync::OnceLock;

use serde::Deserialize;
use serde::de::IgnoredAny;

const MANIFEST_SOURCE: &str = include_str!("../../mutation-runner-protocol.json");

/// The request types that the scheduler sends.
const REQUIRED_REQUESTS: &[&str] = &["init", "dry_run", "run", "reload", "replay", "shutdown"];
/// The response types that the transport decodes.
const REQUIRED_RESPONSES: &[&str] = &[
    "ready",
    "dry_run_progress",
    "dry_run_result",
    "run_result",
    "reloaded",
    "replay_result",
    "error",
];
/// The run statuses that the scheduler maps.
const REQUIRED_RUN_STATUSES: &[&str] = &[
    "killed",
    "survived",
    "timeout",
    "runtime_error",
    "host_failure",
];
/// The failure kinds that a run result can carry.
const REQUIRED_FAILURE_KINDS: &[&str] = &["assertion", "error", "timeout"];
/// The reload methods that the scheduler maps.
const REQUIRED_RELOAD_METHODS: &[&str] = &["invalidate", "noop", "restart_required"];
/// The capabilities that the scheduler reads.
const REQUIRED_CAPABILITIES: &[&str] = &[
    "per_test_attribution",
    "test_filter",
    "hot_switch",
    "bail",
    "fresh_modules_per_run",
    "batch_mutants",
    "replay",
];
/// The `ready` notes that the report reads.
pub const TYPECHECK_NOT_RUN_NOTE: &str = "typecheck-not-run";
/// The `ready` notes that the report reads.
const REQUIRED_READY_NOTES: &[&str] = &[TYPECHECK_NOT_RUN_NOTE];
/// The test statuses that the scheduler reads.
const REQUIRED_TEST_STATUSES: &[&str] = &["pass", "fail", "skip", "todo"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub wire_protocol_version: u32,
    pub runtime_semantics_version: u32,
    /// The environment variable that carries the session token of a
    /// companion. Each protocol line starts with the token (`protocol.md`
    /// section 2).
    pub session_token_env: String,
    pub request_types: Vec<String>,
    pub response_types: Vec<String>,
    pub test_statuses: Vec<String>,
    pub run_statuses: Vec<String>,
    pub failure_kinds: Vec<String>,
    pub reload_methods: Vec<String>,
    pub capabilities: Vec<String>,
    /// The facts that a `ready` response can state in `notes`.
    pub ready_notes: Vec<String>,
    // The companion owns these values. The API never reads them, but the
    // manifest still names them, so `deny_unknown_fields` must accept them.
    #[serde(rename = "error_codes")]
    _error_codes: IgnoredAny,
    #[serde(rename = "isolation_modes")]
    _isolation_modes: IgnoredAny,
    #[serde(rename = "in_band_markers")]
    _in_band_markers: IgnoredAny,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the drift test reads the runtime names")
    )]
    pub runtime: RuntimeNames,
    /// The versioned contract of the `replay` request.
    pub replay: ReplayContract,
    pub runners: Vec<RunnerRange>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the drift test reads the runtime names")
)]
pub struct RuntimeNames {
    #[serde(rename = "global_name")]
    _global_name: IgnoredAny,
    pub active_function: String,
    pub hit_function: String,
}

/// The replay contract: one function called on the original and on one
/// mutant. The version changes when the meaning of a call record changes.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayContract {
    pub contract_version: u32,
    pub sides: Vec<String>,
    pub outcomes: Vec<String>,
}

/// The sides of a replay that the API reads.
const REQUIRED_REPLAY_SIDES: &[&str] = &["original", "mutant"];
/// The call outcomes of a replay that the API reads.
const REQUIRED_REPLAY_OUTCOMES: &[&str] = &["returned", "threw", "timed_out", "not_callable"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerRange {
    pub name: String,
    pub package: String,
    pub min_version: String,
    pub max_version_exclusive: String,
}

impl RunnerRange {
    /// True when `version` is in `[min_version, max_version_exclusive)`. A
    /// version that does not parse is outside the range.
    pub fn contains(&self, version: &str) -> bool {
        let (Some(version), Some(min), Some(max)) = (
            parse_version(version),
            parse_version(&self.min_version),
            parse_version(&self.max_version_exclusive),
        ) else {
            return false;
        };
        min <= version && version < max
    }

    /// True when an npm dependency range string (such as `"^5.1.0"`,
    /// `">=4.1.0 <6.0.0"`, or `"catalog:"`) can resolve to a version inside
    /// `[min_version, max_version_exclusive)`.
    ///
    /// Returns `false` only when every `||`-separated comparator set parses as
    /// a concrete semver constraint and none intersects the supported range.
    /// Indirect or non-semver specs (such as `"catalog:"`, `"workspace:*"`, or
    /// `"latest"`) return `true` so callers install dependencies and recheck
    /// the resolved version instead of overwriting the manifest range.
    #[must_use]
    pub fn declared_spec_may_satisfy(&self, spec: &str) -> bool {
        let (Some(min), Some(max)) = (
            parse_version(&self.min_version),
            parse_version(&self.max_version_exclusive),
        ) else {
            return true;
        };
        let trimmed = spec.trim();
        let trimmed = strip_npm_alias_spec(trimmed, &self.package);
        if trimmed.is_empty() {
            return true;
        }
        trimmed
            .split("||")
            .any(|set| comparator_set_may_overlap(set.trim(), min, max))
    }
}

type Version = (u64, u64, u64);

fn strip_npm_alias_spec<'a>(spec: &'a str, package: &str) -> &'a str {
    let Some(rest) = spec.strip_prefix("npm:") else {
        return spec;
    };
    let Some(after_pkg) = rest.strip_prefix(package) else {
        return spec;
    };
    after_pkg.strip_prefix('@').unwrap_or(spec)
}

fn comparator_set_may_overlap(set: &str, min: Version, max: Version) -> bool {
    if set.is_empty() {
        return true;
    }
    if let Some((left, right)) = set.split_once(" - ") {
        let (Some((lo, _)), Some((_, hi))) = (
            parse_partial_version(left.trim()),
            parse_partial_version(right.trim()),
        ) else {
            return true;
        };
        return intervals_overlap((lo, Some(hi)), (min, Some(max)));
    }

    let mut lo: Version = (0, 0, 0);
    let mut hi: Option<Version> = None;
    let mut tokens = set.split_whitespace();
    while let Some(token) = tokens.next() {
        let combined;
        let part = if matches!(token, ">=" | "<=" | ">" | "<" | "=" | "^" | "~" | "~>") {
            let Some(next) = tokens.next() else {
                return true;
            };
            combined = format!("{token}{next}");
            combined.as_str()
        } else {
            token
        };
        let Some((c_lo, c_hi)) = parse_comparator(part) else {
            return true;
        };
        if c_lo > lo {
            lo = c_lo;
        }
        hi = match (hi, c_hi) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, b) => b,
            (a, None) => a,
        };
    }
    intervals_overlap((lo, hi), (min, Some(max)))
}

fn intervals_overlap(a: (Version, Option<Version>), b: (Version, Option<Version>)) -> bool {
    let lo = a.0.max(b.0);
    let hi = match (a.1, b.1) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (None, y) => y,
        (x, None) => x,
    };
    hi.is_none_or(|upper| lo < upper)
}

fn parse_comparator(token: &str) -> Option<(Version, Option<Version>)> {
    if matches!(token, "*" | "x" | "X" | "latest" | "next") {
        return Some(((0, 0, 0), None));
    }
    if let Some(rest) = token.strip_prefix(">=") {
        let (lo, _) = parse_partial_version(rest)?;
        return Some((lo, None));
    }
    if let Some(rest) = token.strip_prefix("<=") {
        let (_, hi) = parse_partial_version(rest)?;
        return Some(((0, 0, 0), Some(hi)));
    }
    if let Some(rest) = token.strip_prefix('>') {
        let (lo, hi) = parse_partial_version(rest)?;
        // A prerelease `X.Y.Z-pre` is strictly less than stable `X.Y.Z`, so
        // `>X.Y.Z-pre` accepts `X.Y.Z` rather than starting at `X.Y.(Z+1)`.
        let lower = if has_prerelease(rest) { lo } else { hi };
        return Some((lower, None));
    }
    if let Some(rest) = token.strip_prefix('<') {
        let (lo, _) = parse_partial_version(rest)?;
        return Some(((0, 0, 0), Some(lo)));
    }
    if let Some(rest) = token.strip_prefix('^') {
        let (lo, _) = parse_partial_version(rest)?;
        let upper = if lo.0 > 0 {
            (lo.0.saturating_add(1), 0, 0)
        } else if lo.1 > 0 {
            (0, lo.1.saturating_add(1), 0)
        } else {
            (0, 0, lo.2.saturating_add(1))
        };
        return Some((lo, Some(upper)));
    }
    if let Some(rest) = token.strip_prefix("~>").or_else(|| token.strip_prefix('~')) {
        let (lo, is_major_only) = parse_tilde_version(rest)?;
        let upper = if is_major_only {
            (lo.0.saturating_add(1), 0, 0)
        } else {
            (lo.0, lo.1.saturating_add(1), 0)
        };
        return Some((lo, Some(upper)));
    }
    let exact = token.strip_prefix('=').unwrap_or(token);
    let (lo, hi) = parse_partial_version(exact)?;
    Some((lo, Some(hi)))
}

fn has_prerelease(text: &str) -> bool {
    let without_build = text
        .trim()
        .trim_start_matches('v')
        .split('+')
        .next()
        .unwrap_or("");
    without_build
        .split_once('-')
        .is_some_and(|(_, pre)| !pre.is_empty())
}

fn parse_tilde_version(text: &str) -> Option<(Version, bool)> {
    let core = text
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()?;
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let major: u64 = parts[0].parse().ok()?;
    let minor = match parts.get(1).copied() {
        None | Some("x" | "X" | "*") => return Some(((major, 0, 0), true)),
        Some(part) => part.parse().ok()?,
    };
    let patch = match parts.get(2).copied() {
        None | Some("x" | "X" | "*") => 0,
        Some(part) => part.parse().ok()?,
    };
    Some(((major, minor, patch), false))
}

/// Parses a full or partial version (`M`, `M.x`, `M.m`, `M.m.x`, `M.m.p`) into
/// its half-open `[lower, upper)` bounds.
fn parse_partial_version(text: &str) -> Option<(Version, Version)> {
    let core = text
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()?;
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let major: u64 = parts[0].parse().ok()?;
    let Some(minor_part) = parts.get(1).copied() else {
        return Some(((major, 0, 0), (major.saturating_add(1), 0, 0)));
    };
    if matches!(minor_part, "x" | "X" | "*") {
        return Some(((major, 0, 0), (major.saturating_add(1), 0, 0)));
    }
    let minor: u64 = minor_part.parse().ok()?;
    let Some(patch_part) = parts.get(2).copied() else {
        return Some(((major, minor, 0), (major, minor.saturating_add(1), 0)));
    };
    if matches!(patch_part, "x" | "X" | "*") {
        return Some(((major, minor, 0), (major, minor.saturating_add(1), 0)));
    }
    let patch: u64 = patch_part.parse().ok()?;
    Some((
        (major, minor, patch),
        (major, minor, patch.saturating_add(1)),
    ))
}

/// Parses the `major.minor.patch` prefix of a version. A pre-release suffix
/// is ignored.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text
        .trim()
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

impl Manifest {
    pub fn runner(&self, name: &str) -> Option<&RunnerRange> {
        self.runners.iter().find(|runner| runner.name == name)
    }
}

fn require_all(field: &str, values: &[String], required: &[&str]) -> Result<(), String> {
    for name in required {
        if !values.iter().any(|value| value == name) {
            return Err(format!("the manifest field `{field}` has no `{name}`"));
        }
    }
    Ok(())
}

/// True for an uppercase environment variable name, such as `FALLOW_X`.
fn is_env_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_uppercase())
        && name
            .chars()
            .all(|char| char.is_ascii_uppercase() || char.is_ascii_digit() || char == '_')
}

/// Parses and validates a manifest text.
pub fn parse_manifest(source: &str) -> Result<Manifest, String> {
    let manifest: Manifest = serde_json::from_str(source)
        .map_err(|error| format!("the mutation runner manifest does not parse: {error}"))?;
    if manifest.schema_version != 1 {
        return Err(format!(
            "unsupported mutation runner manifest schema {}",
            manifest.schema_version
        ));
    }
    if manifest.wire_protocol_version == 0 || manifest.runtime_semantics_version == 0 {
        return Err("the wire and runtime semantics versions must be positive".to_owned());
    }
    if !is_env_name(&manifest.session_token_env) {
        return Err(format!(
            "the session token variable `{}` is not an environment variable name",
            manifest.session_token_env
        ));
    }
    require_all("request_types", &manifest.request_types, REQUIRED_REQUESTS)?;
    require_all(
        "response_types",
        &manifest.response_types,
        REQUIRED_RESPONSES,
    )?;
    require_all(
        "run_statuses",
        &manifest.run_statuses,
        REQUIRED_RUN_STATUSES,
    )?;
    require_all(
        "test_statuses",
        &manifest.test_statuses,
        REQUIRED_TEST_STATUSES,
    )?;
    require_all(
        "failure_kinds",
        &manifest.failure_kinds,
        REQUIRED_FAILURE_KINDS,
    )?;
    require_all(
        "reload_methods",
        &manifest.reload_methods,
        REQUIRED_RELOAD_METHODS,
    )?;
    require_all(
        "capabilities",
        &manifest.capabilities,
        REQUIRED_CAPABILITIES,
    )?;
    require_all("ready_notes", &manifest.ready_notes, REQUIRED_READY_NOTES)?;
    if manifest.replay.contract_version == 0 {
        return Err("the replay contract version must be positive".to_owned());
    }
    require_all(
        "replay.sides",
        &manifest.replay.sides,
        REQUIRED_REPLAY_SIDES,
    )?;
    require_all(
        "replay.outcomes",
        &manifest.replay.outcomes,
        REQUIRED_REPLAY_OUTCOMES,
    )?;
    if manifest.runners.is_empty() {
        return Err("the manifest names no runner".to_owned());
    }
    for runner in &manifest.runners {
        let (Some(min), Some(max)) = (
            parse_version(&runner.min_version),
            parse_version(&runner.max_version_exclusive),
        ) else {
            return Err(format!(
                "runner `{}` has a version that does not parse",
                runner.name
            ));
        };
        if min >= max {
            return Err(format!(
                "runner `{}` has an empty version range",
                runner.name
            ));
        }
    }
    Ok(manifest)
}

/// The embedded manifest.
///
/// # Errors
///
/// Returns the validation error of the embedded manifest. A build with an
/// invalid manifest cannot start a companion.
pub fn manifest() -> Result<&'static Manifest, String> {
    static MANIFEST: OnceLock<Result<Manifest, String>> = OnceLock::new();
    MANIFEST
        .get_or_init(|| parse_manifest(MANIFEST_SOURCE))
        .as_ref()
        .map_err(Clone::clone)
}

#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
#[cfg(test)]
mod tests {
    use super::*;

    fn embedded() -> serde_json::Value {
        serde_json::from_str(MANIFEST_SOURCE).expect("the manifest is JSON")
    }

    fn parse_value(value: &serde_json::Value) -> Result<Manifest, String> {
        parse_manifest(&value.to_string())
    }

    #[test]
    fn the_embedded_manifest_validates_and_names_vitest_4_1_and_5() {
        let manifest = manifest().expect("valid manifest");
        assert_eq!(manifest.wire_protocol_version, 2);
        let vitest = manifest.runner("vitest").expect("vitest runner");
        assert!(vitest.contains("4.1.0"));
        assert!(vitest.contains("5.0.4"));
        assert!(vitest.contains("v4.1.11"));
        assert!(!vitest.contains("3.2.4"));
        // Vitest 4.0 reads the test-id filter of a test specification as test
        // lines, so each run fails and each mutant looks killed.
        assert!(!vitest.contains("4.0.0"));
        assert!(!vitest.contains("4.0.18"));
        assert!(!vitest.contains("6.0.0"));
        assert!(!vitest.contains("not-a-version"));
        assert!(manifest.runner("jest").is_none());
    }

    #[test]
    fn the_runtime_names_match_the_instrumentation_crate() {
        let manifest = manifest().expect("valid manifest");
        assert_eq!(
            manifest.runtime.active_function,
            fallow_mutation::ACTIVE_FUNCTION
        );
        assert_eq!(manifest.runtime.hit_function, fallow_mutation::HIT_FUNCTION);
    }

    #[test]
    fn validation_rejects_a_zero_wire_version() {
        let mut value = embedded();
        value["wire_protocol_version"] = serde_json::json!(0);
        assert!(parse_value(&value).unwrap_err().contains("positive"));
    }

    #[test]
    fn validation_requires_the_ready_notes_that_the_report_reads() {
        let mut value = embedded();
        value["ready_notes"] = serde_json::json!([]);
        assert_eq!(
            parse_value(&value).unwrap_err(),
            "the manifest field `ready_notes` has no `typecheck-not-run`"
        );
    }

    #[test]
    fn validation_rejects_a_missing_run_status() {
        let mut value = embedded();
        value["run_statuses"] =
            serde_json::json!(["killed", "timeout", "runtime_error", "host_failure"]);
        assert_eq!(
            parse_value(&value).unwrap_err(),
            "the manifest field `run_statuses` has no `survived`"
        );
    }

    #[test]
    fn validation_rejects_an_unknown_field_and_an_empty_range() {
        let mut value = embedded();
        value["extra"] = serde_json::json!(true);
        assert!(parse_value(&value).unwrap_err().contains("does not parse"));

        let mut value = embedded();
        value["runners"][0]["max_version_exclusive"] = serde_json::json!("4.0.0");
        assert!(
            parse_value(&value)
                .unwrap_err()
                .contains("empty version range")
        );
    }

    #[test]
    fn validation_rejects_a_session_token_variable_that_is_not_a_name() {
        for name in ["", "fallow_token", "1TOKEN", "FALLOW TOKEN"] {
            let mut value = embedded();
            value["session_token_env"] = serde_json::json!(name);
            assert!(
                parse_value(&value)
                    .unwrap_err()
                    .contains("not an environment variable name"),
                "{name:?}"
            );
        }
        let mut value = embedded();
        value["session_token_env"] = serde_json::json!("FALLOW_TOKEN_2");
        assert_eq!(
            parse_value(&value).unwrap().session_token_env,
            "FALLOW_TOKEN_2"
        );
    }

    #[test]
    fn a_pre_release_parses_as_its_core_version() {
        assert_eq!(parse_version("5.1.0-beta.2"), Some((5, 1, 0)));
        assert_eq!(parse_version("5.1"), None);
        assert_eq!(parse_version("5.1.0.1"), None);
    }

    #[test]
    fn declared_spec_overlap_distinguishes_supported_and_unsupported_ranges() {
        let vitest = manifest()
            .expect("valid manifest")
            .runner("vitest")
            .expect("vitest runner");
        for supported in [
            "^5.1.0",
            "^5.0.0",
            "5.1.0",
            "5.x",
            "^4.1.0",
            "^4.0.0",
            "~4.1.2",
            "~>4.1.0",
            "~> 5.1.0",
            ">=4.1.0 <6.0.0",
            ">5.1.0-beta.1 <5.1.1",
            ">4.1.0-rc.1 <4.1.1",
            "^3.2.0 || ^5.0.0",
            "4.0.0 - 5.2.0",
            "npm:vitest@^5.1.0",
            "catalog:",
            "workspace:*",
            "latest",
            "*",
        ] {
            assert!(
                vitest.declared_spec_may_satisfy(supported),
                "{supported} should be treated as potentially satisfying >=4.1.0 <6.0.0"
            );
        }
        for unsupported in [
            "3.2.4",
            "^3.2.4",
            "~3.2.4",
            "~>3.2.0",
            "~> 3.2.0",
            "~>4.0.18",
            "3.x",
            "4.0.18",
            "~4.0.18",
            ">=4.0.0 <4.1.0",
            ">5.1.0 <5.1.1",
            ">3.2.4-beta.1 <3.2.5",
            ">6.0.0-beta.1 <6.0.1",
            "3.0.0 - 4.0.18",
            "6.0.0",
            "^6.0.0",
            "^3.0.0 || ^6.0.0",
            "npm:vitest@^3.2.4",
        ] {
            assert!(
                !vitest.declared_spec_may_satisfy(unsupported),
                "{unsupported} should be rejected as outside >=4.1.0 <6.0.0"
            );
        }
    }
}
