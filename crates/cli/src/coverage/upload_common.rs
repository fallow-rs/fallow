use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use crate::report::colorize::Colorize as _;
#[cfg(test)]
use fallow_config::{OutputFormat, ProductionAnalysis, ResolvedConfig};
#[cfg(test)]
use fallow_engine::project_config::{self, ProductionFlags};

use crate::api::{
    NETWORK_EXIT_CODE, ParsedErrorEnvelope, ResponseBodyReader as _, actionable_error_hint,
    api_url, parse_error_envelope, response_message_suffix, sanitize_network_error,
};
use crate::api_retry::{
    AttemptFailure, body_error_delivery, retry_after_header, status_delivery,
    transport_error_delivery,
};
use crate::coverage::{
    COVERAGE_UPLOAD_AUTH_REJECTED_EXIT_CODE as EXIT_AUTH_REJECTED,
    COVERAGE_UPLOAD_PAYLOAD_TOO_LARGE_EXIT_CODE as EXIT_PAYLOAD_TOO_LARGE,
    COVERAGE_UPLOAD_SERVER_ERROR_EXIT_CODE as EXIT_SERVER_ERROR,
    COVERAGE_UPLOAD_VALIDATION_EXIT_CODE as EXIT_VALIDATION,
};

const GIT_SHA_MAX_LEN: usize = 64;

/// Outcome of a git-SHA keyed upload (`upload-inventory` and
/// `upload-static-findings`). Each variant carries its exit code class, and
/// the CLI dispatch changes transient errors to a warning when the user
/// opts in.
#[derive(Debug)]
pub(super) enum UploadError {
    /// User-fixable input error (missing key, unresolvable project-id,
    /// analysis/config failure, a 4xx status that a retry cannot fix, ...).
    Validation(String),
    /// The payload exceeds the server cap; the user must scope the upload.
    PayloadTooLarge(String),
    /// 401 / 403: auth rejected, the user needs to rotate or scope the key.
    AuthRejected(String),
    /// 5xx, 408, 429, malformed success body; transient.
    ServerError(String),
    /// Transport-level failure before response (DNS, TLS, connect).
    Network(String),
}

impl UploadError {
    pub(super) fn into_exit(self, log_prefix: &str, ignore_upload_errors: bool) -> ExitCode {
        let soft_fail =
            ignore_upload_errors && matches!(&self, Self::ServerError(_) | Self::Network(_));
        let (code, body) = match self {
            Self::Validation(m) => (EXIT_VALIDATION, m),
            Self::PayloadTooLarge(m) => (EXIT_PAYLOAD_TOO_LARGE, m),
            Self::AuthRejected(m) => (EXIT_AUTH_REJECTED, m),
            Self::ServerError(m) => (EXIT_SERVER_ERROR, m),
            Self::Network(m) => (NETWORK_EXIT_CODE, m),
        };
        let severity = if soft_fail {
            "warning".yellow().bold()
        } else {
            "error".red().bold()
        };
        eprintln!("{log_prefix}: {severity}: {body}");
        if soft_fail {
            eprintln!("  -> --ignore-upload-errors set, continuing with exit 0");
            return ExitCode::SUCCESS;
        }
        ExitCode::from(code)
    }
}

/// Reject a dirty working tree for a git-SHA keyed upload, unless the run is
/// a dry run or the user passed `--allow-dirty`.
///
/// When `git status` fails, the state is unknown. With an explicit
/// `--git-sha` the upload continues with a warning, because a build without a
/// git checkout can name its commit. Without it the upload stops.
///
/// `working_copy_subject` completes the warning sentence, for example
/// `"the inventory comes"`.
/// The flags of an upload that decide how [`enforce_clean_worktree`] treats
/// the working tree.
#[derive(Debug, Clone, Copy)]
pub(super) struct WorktreeFlags {
    pub dry_run: bool,
    pub allow_dirty: bool,
    pub explicit_git_sha: bool,
}

pub(super) fn enforce_clean_worktree(
    log_prefix: &str,
    command: &str,
    working_copy_subject: &str,
    flags: WorktreeFlags,
    root: &Path,
) -> Result<(), UploadError> {
    let WorktreeFlags {
        dry_run,
        allow_dirty,
        explicit_git_sha,
    } = flags;
    if dry_run {
        return Ok(());
    }
    let state = worktree_state(root);
    if state == WorktreeState::Clean {
        return Ok(());
    }
    if state == WorktreeState::Unknown {
        if allow_dirty || explicit_git_sha {
            eprintln!(
                "{log_prefix}: {}: could not check the working tree with `git status`. Proceeding because --git-sha or --allow-dirty was set, but {working_copy_subject} from the working copy and may not match the uploaded git SHA.",
                "warning".yellow().bold(),
            );
            return Ok(());
        }
        return Err(UploadError::Validation(format!(
            "could not check the working tree with `git status`. `{command}` is keyed to a git SHA, so an unchecked working copy can drift from that commit. Check that `git status` works in the project, pass --git-sha <sha> to name the commit, or pass --allow-dirty to intentionally upload the working copy."
        )));
    }
    if allow_dirty {
        eprintln!(
            "{log_prefix}: {}: working tree has uncommitted changes. Proceeding because --allow-dirty was set, but {working_copy_subject} from the working copy and may not match the uploaded git SHA.",
            "warning".yellow().bold(),
        );
        return Ok(());
    }
    Err(UploadError::Validation(format!(
        "working tree has uncommitted changes. `{command}` is keyed to a git SHA, so uploading the working copy would drift from that commit. Commit or stash first, or pass --allow-dirty to intentionally upload the working copy."
    )))
}

pub(super) fn format_upload_error_message(
    command: &str,
    status: u16,
    body: &str,
    code: Option<&str>,
    envelope: &ParsedErrorEnvelope,
) -> String {
    if let Some(code) = code
        && let Some(hint) = actionable_error_hint(command, code)
    {
        return format!("{hint} (HTTP {status}, code {code})");
    }
    let body_suffix = response_message_suffix(body, envelope);
    format!("{command} request failed with HTTP {status}{body_suffix}")
}

/// Maps an error status of an upload endpoint to an [`UploadError`].
pub(super) type ClassifyUploadError = fn(u16, Option<&str>, String) -> Result<(), UploadError>;

/// Send one attempt of a git-SHA keyed upload and read its success envelope.
///
/// A transient transport error, a status that [`status_delivery`] accepts,
/// and a success body that breaks off become [`AttemptFailure::Transient`].
/// Every other failure is permanent. `classify` keeps the exit code class of
/// each status.
pub(super) fn send_upload_attempt<T: serde::de::DeserializeOwned>(
    command: &str,
    send: impl FnOnce() -> Result<http::Response<ureq::Body>, ureq::Error>,
    classify: ClassifyUploadError,
) -> Result<T, AttemptFailure<UploadError>> {
    let mut response = match send() {
        Ok(response) => response,
        Err(err) => {
            let message = sanitize_network_error(&format!("network error: {err}"));
            let error = UploadError::Network(message.clone());
            return Err(match transport_error_delivery(&err) {
                Some(delivery) => AttemptFailure::Transient {
                    reason: message,
                    delivery,
                    retry_after: None,
                    error,
                },
                None => AttemptFailure::Permanent(error),
            });
        }
    };

    let status = response.status().as_u16();
    if matches!(status, 200 | 201) {
        return response.read_json().map_err(|err| {
            let message = sanitize_network_error(&format!("malformed response body: {err}"));
            let error = UploadError::ServerError(message.clone());
            match body_error_delivery(&err) {
                Some(delivery) => AttemptFailure::Transient {
                    reason: message,
                    delivery,
                    retry_after: None,
                    error,
                },
                None => AttemptFailure::Permanent(error),
            }
        });
    }

    let retry_after = retry_after_header(&response);
    let body = response.read_to_string().unwrap_or_default();
    let envelope = parse_error_envelope(&body);
    let code = envelope.code();
    let message = format_upload_error_message(command, status, &body, code, &envelope);
    let error = classify(status, code, message).err().unwrap_or_else(|| {
        UploadError::ServerError(format!("{command} received unexpected HTTP {status}"))
    });
    Err(match status_delivery(status) {
        Some(delivery) => AttemptFailure::Transient {
            reason: format!("HTTP {status}"),
            delivery,
            retry_after,
            error,
        },
        None => AttemptFailure::Permanent(error),
    })
}

pub(super) fn format_count(n: usize) -> String {
    let mut s = n.to_string();
    let mut i = s.len();
    while i > 3 {
        i -= 3;
        s.insert(i, ',');
    }
    s
}

/// Endpoint URL for dry-run output. The project id stays unencoded so the
/// user reads it as typed.
pub(super) fn display_endpoint_url(
    override_endpoint: Option<&str>,
    project_id: &str,
    path_suffix: &str,
) -> String {
    let base = override_endpoint.map_or_else(
        || {
            std::env::var("FALLOW_API_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map_or_else(
                    || "https://api.fallow.cloud".to_owned(),
                    |v| v.trim().trim_end_matches('/').to_owned(),
                )
        },
        |v| v.trim().trim_end_matches('/').to_owned(),
    );
    format!("{base}/v1/coverage/{project_id}/{path_suffix}")
}

pub(super) fn to_posix_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(super) fn resolve_project_id(
    explicit_project_id: Option<&str>,
    root: &Path,
) -> Result<String, String> {
    if let Some(explicit) = explicit_project_id {
        return validate_project_id(explicit.trim()).map(str::to_owned);
    }
    if let Ok(github_repo) = std::env::var("GITHUB_REPOSITORY") {
        let trimmed = github_repo.trim();
        if !trimmed.is_empty() {
            return validate_project_id(trimmed).map(str::to_owned);
        }
    }
    if let Ok(gitlab_path) = std::env::var("CI_PROJECT_PATH") {
        let trimmed = gitlab_path.trim();
        if !trimmed.is_empty() {
            return validate_project_id(trimmed).map(str::to_owned);
        }
    }
    if let Some(from_remote) = git_origin_project_id(root) {
        return Ok(from_remote);
    }
    Err(
        "could not determine project id. Pass --project-id <project-id>, or set \
         $GITHUB_REPOSITORY / $CI_PROJECT_PATH, or ensure `git remote get-url origin` \
         returns a recognizable URL."
            .to_owned(),
    )
}

/// Validate the project identifier used as the `{repo}` URL segment.
///
/// The server accepts any non-empty string without path-traversal, whether
/// bare (`fallow-cloud-api`) or slash-scoped (`acme/widgets`). Keep validation
/// minimal: reject only what the server or filesystem would reject (empty,
/// `..`, and a lone `.`, which URL normalization collapses to another route).
fn validate_project_id(id: &str) -> Result<&str, String> {
    if id.is_empty() {
        return Err("project id is empty".to_owned());
    }
    if id.contains("..") {
        return Err("project id must not contain '..' path segments".to_owned());
    }
    if id == "." {
        return Err("project id must not be '.', which addresses a different URL route".to_owned());
    }
    Ok(id)
}

fn git_origin_project_id(root: &Path) -> Option<String> {
    let output = fallow_engine::changed_files::git_command_in(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&output.stdout).trim().to_string();
    parse_git_remote_to_project_id(&url)
}

/// Parse common git remote URL shapes into `owner/repo`. Covers HTTPS
/// (`https://github.com/owner/repo(.git)?`), SSH
/// (`git@github.com:owner/repo(.git)?`), and `ssh://` / `git://` variants.
/// The userinfo part (`user:password@`) is dropped first, so a credential in
/// the remote URL never becomes part of the project id.
pub(super) fn parse_git_remote_to_project_id(url: &str) -> Option<String> {
    let url = strip_url_userinfo(url.trim());
    let stripped_suffix = url.trim_end_matches(".git");
    if let Some((_, path)) = stripped_suffix.split_once(':')
        && let Some(project_id) = take_last_two_segments(path)
    {
        return Some(project_id);
    }
    if let Some(path_part) = stripped_suffix.split("://").nth(1)
        && let Some((_, tail)) = path_part.split_once('/')
        && let Some(project_id) = take_last_two_segments(tail)
    {
        return Some(project_id);
    }
    None
}

/// Drop the `user[:password]@` part of a URL or an scp-like git remote
/// (`user@host:path`). Only the authority part is checked, so an `@` in the
/// path stays.
pub(super) fn strip_url_userinfo(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, url),
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let rest = rest[..authority_end]
        .rfind('@')
        .map_or(rest, |at| &rest[at + 1..]);
    match scheme {
        Some(scheme) => format!("{scheme}://{rest}"),
        None => rest.to_owned(),
    }
}

pub(super) fn take_last_two_segments(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = path
        .trim_end_matches('/')
        .split('/')
        .filter(|segment| !segment.trim().is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let repo = parts.pop()?.trim();
    let owner = parts.pop()?.trim();
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("{owner}/{repo}"))
}

pub(super) fn resolve_api_key(explicit: Option<&str>) -> Result<String, String> {
    crate::coverage::credentials::resolve_write_api_key(explicit)
        .map(|resolved| resolved.key)
        .ok_or_else(|| MISSING_WRITE_KEY.to_owned())
}

/// The refusal of an upload without a live key. The key that `fallow cloud
/// login` stores is read-only, so it does not count here.
const MISSING_WRITE_KEY: &str = "no API key. Set $FALLOW_API_KEY or pass --api-key <KEY> with a live key. \
     Generate at https://fallow.cloud/settings#api-keys. The read-only key of \
     `fallow cloud login` cannot upload.";

pub(super) fn endpoint_url(
    override_endpoint: Option<&str>,
    project_id: &str,
    path_suffix: &str,
) -> String {
    let path = format!(
        "/v1/coverage/{}/{path_suffix}",
        url_encode_path_segment(project_id)
    );
    match override_endpoint {
        Some(base) => format!("{}{path}", base.trim().trim_end_matches('/')),
        None => api_url(&path),
    }
}

/// URL-encode a single URL path segment (RFC 3986 unreserved set).
///
/// Project IDs can be bare (`fallow-cloud-api`) or slash-scoped
/// (`acme/widgets`), but the server receives them as a single percent-encoded
/// segment under `/v1/coverage/{repo}/...`, so `/` must be encoded too.
#[expect(
    clippy::expect_used,
    reason = "formatting percent-encoded bytes into String is infallible"
)]
pub fn url_encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                write!(out, "%{byte:02X}").expect("writing to String never fails");
            }
        }
    }
    out
}

/// Build the dashboard URL for a repository page.
///
/// The dashboard serves a repository at `/repo/{repo}`, and the project id is a
/// single route segment, so a slash-scoped id such as `owner/my-service` must be
/// percent-encoded (`owner%2Fmy-service`) or the link resolves to a 404.
pub(super) fn dashboard_repo_url(project_id: &str) -> String {
    format!(
        "https://fallow.cloud/repo/{}",
        url_encode_path_segment(project_id)
    )
}

pub(super) fn resolve_git_sha(
    explicit_git_sha: Option<&str>,
    root: &Path,
) -> Result<String, String> {
    let sha = if let Some(explicit) = explicit_git_sha {
        explicit.trim().to_owned()
    } else {
        fallow_engine::repo_refs::head_sha(root)
            .map_err(|err| {
                format!("could not resolve git SHA: {err}. Pass --git-sha <sha> explicitly.")
            })?
            .ok_or_else(|| {
                "`git rev-parse HEAD` failed. Pass --git-sha <sha> explicitly.".to_owned()
            })?
    };

    if sha.is_empty() {
        return Err("git sha is empty".to_owned());
    }
    if sha.len() > GIT_SHA_MAX_LEN {
        return Err(format!(
            "git sha is {} chars, server limit is {}",
            sha.len(),
            GIT_SHA_MAX_LEN
        ));
    }
    if !sha
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!(
            "git sha '{sha}' contains characters outside [A-Za-z0-9._-]"
        ));
    }
    Ok(sha)
}

/// The state of the working tree as `git status` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorktreeState {
    Clean,
    Dirty,
    /// `git status` did not start or failed, for example outside a checkout.
    Unknown,
}

fn worktree_state(root: &Path) -> WorktreeState {
    let mut command = fallow_engine::changed_files::git_command_in(root);
    command.args(["status", "--porcelain"]);
    let Ok(output) = command.output() else {
        return WorktreeState::Unknown;
    };
    if !output.status.success() {
        return WorktreeState::Unknown;
    }
    if output.stdout.iter().any(|b| !b.is_ascii_whitespace()) {
        WorktreeState::Dirty
    } else {
        WorktreeState::Clean
    }
}

/// Whether an HTTP error status can pass on a retry. Only these statuses
/// become [`UploadError::ServerError`], which `--ignore-upload-errors` turns
/// into a warning. Any other status is a permanent error of the request.
pub(super) const fn is_transient_status(status: u16) -> bool {
    status >= 500 || matches!(status, 408 | 429)
}

/// Resolves the run of an upload. The upload calls it after its own checks.
pub type UploadRun<'a> = &'a dyn Fn() -> Result<fallow_engine::resolved_run::ResolvedRun, String>;

/// The dead-code analysis of the run of an upload.
pub(super) fn dead_code(
    run: &fallow_engine::resolved_run::ResolvedRun,
) -> Result<fallow_engine::resolved_run::Runnable<'_>, UploadError> {
    crate::cli_production::runnable(run, fallow_config::PlannedAnalysis::DeadCode)
        .ok_or_else(|| UploadError::Validation("the run skips the dead-code analysis".to_owned()))
}

/// The run of an upload in a unit test.
#[cfg(test)]
pub(super) fn test_run(root: &Path) -> Result<fallow_engine::resolved_run::ResolvedRun, String> {
    let inputs = crate::cli_production::benchmark_inputs(
        root,
        fallow_config::CommandKind::CoverageUpload,
        1,
    );
    fallow_engine::resolved_run::resolve_run(&inputs).map_err(|err| err.message())
}

#[cfg(test)]
pub(super) fn load_resolved_config(root: &Path) -> Result<ResolvedConfig, String> {
    load_resolved_config_with_options(root, crate::runtime_support::ConfigFlags::default())
}

/// The resolved config of a unit test, without a resolved run.
#[cfg(test)]
fn load_resolved_config_with_options(
    root: &Path,
    input: crate::runtime_support::ConfigFlags<'_>,
) -> Result<ResolvedConfig, String> {
    // The upload pipeline runs dead-code analysis, and resolve() reads only
    // the global production flag, so the file is flattened for dead code
    // first.
    let config = project_config::load_config_file(root, input.path, input.file_options())
        .map_err(|err| format!("config load failed: {}", err.message()))?
        .for_analysis(ProductionAnalysis::DeadCode, ProductionFlags::default())
        .config;
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    Ok(config.resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        threads,
        /* no_cache */ true,
        /* quiet */ true,
        /* cache_max_size_mb */ None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn into_exit_maps_variants_and_soft_fails_transient_when_opted_in() {
        let exit = |err: UploadError, ignore: bool| err.into_exit("fallow coverage test", ignore);
        assert_eq!(
            exit(UploadError::Validation("v".to_owned()), false),
            ExitCode::from(EXIT_VALIDATION)
        );
        assert_eq!(
            exit(UploadError::PayloadTooLarge("p".to_owned()), false),
            ExitCode::from(EXIT_PAYLOAD_TOO_LARGE)
        );
        assert_eq!(
            exit(UploadError::AuthRejected("a".to_owned()), false),
            ExitCode::from(EXIT_AUTH_REJECTED)
        );
        assert_eq!(
            exit(UploadError::ServerError("s".to_owned()), false),
            ExitCode::from(EXIT_SERVER_ERROR)
        );
        assert_eq!(
            exit(UploadError::Network("n".to_owned()), false),
            ExitCode::from(NETWORK_EXIT_CODE)
        );

        // With --ignore-upload-errors, only transient (server/network) failures
        // change to exit 0; auth rejection and payload size stay fatal.
        assert_eq!(
            exit(UploadError::ServerError("s".to_owned()), true),
            ExitCode::SUCCESS
        );
        assert_eq!(
            exit(UploadError::Network("n".to_owned()), true),
            ExitCode::SUCCESS
        );
        assert_eq!(
            exit(UploadError::AuthRejected("a".to_owned()), true),
            ExitCode::from(EXIT_AUTH_REJECTED)
        );
        assert_eq!(
            exit(UploadError::PayloadTooLarge("p".to_owned()), true),
            ExitCode::from(EXIT_PAYLOAD_TOO_LARGE)
        );
    }

    fn enforce(dry_run: bool, allow_dirty: bool, root: &Path) -> Result<(), UploadError> {
        enforce_with_sha(dry_run, allow_dirty, false, root)
    }

    fn enforce_with_sha(
        dry_run: bool,
        allow_dirty: bool,
        explicit_git_sha: bool,
        root: &Path,
    ) -> Result<(), UploadError> {
        enforce_clean_worktree(
            "fallow coverage upload-inventory",
            "upload-inventory",
            "the inventory comes",
            WorktreeFlags {
                dry_run,
                allow_dirty,
                explicit_git_sha,
            },
            root,
        )
    }

    #[test]
    fn dirty_worktree_is_rejected_by_default() {
        let repo = create_dirty_git_repo();
        let err = enforce(false, false, repo.path())
            .expect_err("dirty repo should fail without --allow-dirty");
        let UploadError::Validation(message) = err else {
            panic!("expected validation error, got {err:?}");
        };
        assert!(message.contains("working tree has uncommitted changes"));
        assert!(message.contains("`upload-inventory` is keyed to a git SHA"));
        assert!(message.contains("--allow-dirty"));
    }

    #[test]
    fn dirty_worktree_is_allowed_with_explicit_opt_in() {
        let repo = create_dirty_git_repo();
        assert!(enforce(false, true, repo.path()).is_ok());
    }

    #[test]
    fn a_failed_worktree_probe_is_rejected_by_default() {
        let dir = tempfile::tempdir().expect("create non-repo dir");
        let err = enforce(false, false, dir.path())
            .expect_err("a failed git status must not read as a clean checkout");
        let UploadError::Validation(message) = err else {
            panic!("expected validation error, got {err:?}");
        };
        assert!(message.contains("could not check the working tree"));
        assert!(message.contains("--allow-dirty"));
    }

    #[test]
    fn a_failed_worktree_probe_is_allowed_with_explicit_opt_in() {
        let dir = tempfile::tempdir().expect("create non-repo dir");
        assert!(enforce(false, true, dir.path()).is_ok());
    }

    #[test]
    fn a_failed_worktree_probe_is_allowed_with_an_explicit_git_sha() {
        let dir = tempfile::tempdir().expect("create non-repo dir");
        assert!(enforce_with_sha(false, false, true, dir.path()).is_ok());
    }

    #[test]
    fn an_explicit_git_sha_does_not_skip_the_dirty_check() {
        let repo = create_dirty_git_repo();
        assert!(enforce_with_sha(false, false, true, repo.path()).is_err());
    }

    #[test]
    fn dry_run_skips_dirty_worktree_validation() {
        let repo = create_dirty_git_repo();
        assert!(enforce(true, false, repo.path()).is_ok());
    }

    fn create_dirty_git_repo() -> TempDir {
        let dir = tempfile::tempdir().expect("create temp repo");
        run_git(dir.path(), &["init", "-q"]);
        run_git(dir.path(), &["config", "commit.gpgsign", "false"]);
        run_git(dir.path(), &["config", "user.email", "review@example.com"]);
        run_git(dir.path(), &["config", "user.name", "Reviewer"]);
        std::fs::write(dir.path().join("a.js"), "function committed() {}\n")
            .expect("write committed file");
        run_git(dir.path(), &["add", "a.js"]);
        run_git(dir.path(), &["commit", "-qm", "init"]);
        std::fs::write(
            dir.path().join("a.js"),
            "function committed() {}\nfunction dirty() {}\n",
        )
        .expect("write dirty file");
        dir
    }

    use fallow_engine::git_fixture::fixture_git as run_git;

    #[test]
    fn resolve_git_sha_validates_explicit_value() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        assert_eq!(resolve_git_sha(Some("abcdef1"), root).unwrap(), "abcdef1");
        assert!(resolve_git_sha(Some(""), root).is_err(), "empty sha");
        assert!(
            resolve_git_sha(Some(&"a".repeat(GIT_SHA_MAX_LEN + 1)), root).is_err(),
            "over-length sha"
        );
        assert!(
            resolve_git_sha(Some("bad sha!"), root).is_err(),
            "illegal characters"
        );
    }

    #[test]
    fn format_count_groups_thousands() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(14_280), "14,280");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn display_endpoint_url_uses_override_unencoded() {
        let url = display_endpoint_url(Some("http://127.0.0.1:3000/"), "a/b", "static-findings");
        assert_eq!(url, "http://127.0.0.1:3000/v1/coverage/a/b/static-findings");
    }

    #[test]
    fn to_posix_string_normalizes_windows_separators() {
        let p = Path::new("src\\foo\\bar.ts");
        assert_eq!(to_posix_string(p), "src/foo/bar.ts");
    }

    #[test]
    fn load_resolved_config_flattens_per_analysis_production() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".fallowrc.json"),
            r#"{"production": {"deadCode": true}}"#,
        )
        .unwrap();

        let resolved = load_resolved_config_with_options(
            dir.path(),
            crate::runtime_support::ConfigFlags::default(),
        )
        .unwrap();
        assert!(
            resolved.production,
            "per-analysis deadCode production must survive resolve"
        );
    }

    #[test]
    fn load_resolved_config_reports_a_discovered_load_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        for body in [
            r#"{ "production": "yes" }"#,
            r#"{ "extends": "https://example.com/fallow.json" }"#,
        ] {
            std::fs::write(dir.path().join(".fallowrc.json"), body).unwrap();
            let cause = fallow_config::FallowConfig::find_and_load(dir.path()).unwrap_err();
            assert_eq!(
                load_resolved_config_with_options(
                    dir.path(),
                    crate::runtime_support::ConfigFlags::default()
                )
                .unwrap_err(),
                format!("config load failed: {cause}"),
                "{body}"
            );
        }
    }

    #[test]
    fn parse_git_remote_https_without_dot_git() {
        assert_eq!(
            parse_git_remote_to_project_id("https://gitlab.com/acme/widgets"),
            Some("acme/widgets".to_owned())
        );
    }

    #[test]
    fn parse_git_remote_ssh_colon_shape() {
        assert_eq!(
            parse_git_remote_to_project_id("git@github.com:fallow-rs/fallow.git"),
            Some("fallow-rs/fallow".to_owned())
        );
    }

    #[test]
    fn parse_git_remote_ssh_scheme_shape() {
        assert_eq!(
            parse_git_remote_to_project_id("ssh://git@github.com/fallow-rs/fallow.git"),
            Some("fallow-rs/fallow".to_owned())
        );
    }

    #[test]
    fn parse_git_remote_nested_group_uses_last_two_segments() {
        assert_eq!(
            parse_git_remote_to_project_id("https://gitlab.com/acme/team/widgets.git"),
            Some("team/widgets".to_owned())
        );
        assert_eq!(
            parse_git_remote_to_project_id("ssh://git@gitlab.com/group/subgroup/repo.git"),
            Some("subgroup/repo".to_owned())
        );
    }

    #[test]
    fn parse_git_remote_rejects_incomplete_urls() {
        assert_eq!(parse_git_remote_to_project_id("https://example.com/"), None);
        assert_eq!(parse_git_remote_to_project_id(""), None);
        assert_eq!(parse_git_remote_to_project_id("not-a-remote"), None);
        assert_eq!(parse_git_remote_to_project_id("git@github.com:owner"), None);
        assert_eq!(parse_git_remote_to_project_id("https://github.com"), None);
        assert_eq!(parse_git_remote_to_project_id("not a remote"), None);
    }

    #[test]
    fn parse_git_remote_drops_userinfo() {
        for (with_userinfo, plain) in [
            (
                "https://ci-user:abc123@example.com/app.git",
                "https://example.com/app.git",
            ),
            (
                "https://ci-user:abc123@gitlab.com/acme/widgets.git",
                "https://gitlab.com/acme/widgets.git",
            ),
            (
                "ssh://ci-user:abc123@example.com/app.git",
                "ssh://example.com/app.git",
            ),
            (
                "ci-user@example.com:acme/app.git",
                "example.com:acme/app.git",
            ),
        ] {
            let parsed = parse_git_remote_to_project_id(with_userinfo);
            assert_eq!(
                parsed,
                parse_git_remote_to_project_id(plain),
                "{with_userinfo}"
            );
            assert!(
                !parsed.as_deref().unwrap_or_default().contains("abc123")
                    && !parsed.as_deref().unwrap_or_default().contains("ci-user"),
                "{with_userinfo} gave {parsed:?}"
            );
        }
    }

    #[test]
    fn take_last_two_segments_needs_two_nonempty_segments() {
        assert_eq!(take_last_two_segments("widgets"), None);
        assert_eq!(
            take_last_two_segments("acme/widgets"),
            Some("acme/widgets".to_owned())
        );
        // Trailing slashes and empty interior segments are ignored.
        assert_eq!(
            take_last_two_segments("group/acme/widgets/"),
            Some("acme/widgets".to_owned())
        );
    }

    #[test]
    fn validate_project_id_accepts_owner_repo_and_bare() {
        assert!(validate_project_id("fallow-rs/fallow").is_ok());
        assert!(validate_project_id("fallow-cloud-api").is_ok());
    }

    #[test]
    fn validate_project_id_rejects_path_traversal_and_empty() {
        assert!(validate_project_id("../etc/passwd").is_err());
        assert!(validate_project_id("acme/../secret").is_err());
        assert!(validate_project_id("").is_err());
        assert!(validate_project_id(".").is_err());
        assert!(validate_project_id("acme/.github").is_ok());
    }

    #[test]
    fn dashboard_repo_url_encodes_a_slash_scoped_project_id() {
        assert_eq!(
            dashboard_repo_url("owner/my-service"),
            "https://fallow.cloud/repo/owner%2Fmy-service"
        );
    }

    #[test]
    fn url_encode_path_segment_passthrough_for_unreserved_chars() {
        assert_eq!(
            url_encode_path_segment("abc-123_foo.bar~"),
            "abc-123_foo.bar~"
        );
        assert_eq!(url_encode_path_segment("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn url_encode_path_segment_encodes_reserved_bytes() {
        assert_eq!(url_encode_path_segment("/"), "%2F");
        assert_eq!(url_encode_path_segment("@"), "%40");
        assert_eq!(url_encode_path_segment("a b"), "a%20b");
        assert_eq!(
            url_encode_path_segment("fallow-rs/fallow"),
            "fallow-rs%2Ffallow"
        );
        assert_eq!(url_encode_path_segment("a/b@c"), "a%2Fb%40c");
    }

    #[test]
    fn url_encode_path_segment_percent_encodes_utf8() {
        assert_eq!(url_encode_path_segment("caf\u{e9}"), "caf%C3%A9");
    }

    #[test]
    fn endpoint_url_uses_override_and_encodes_project_id() {
        assert_eq!(
            endpoint_url(Some("http://127.0.0.1:3000"), "a/b", "inventory"),
            "http://127.0.0.1:3000/v1/coverage/a%2Fb/inventory"
        );
        assert_eq!(
            endpoint_url(Some("http://127.0.0.1:3000/"), "a/b", "static-findings"),
            "http://127.0.0.1:3000/v1/coverage/a%2Fb/static-findings"
        );
        assert_eq!(
            endpoint_url(Some("http://localhost:3000"), "owner/repo", "source-maps"),
            "http://localhost:3000/v1/coverage/owner%2Frepo/source-maps"
        );
    }

    #[test]
    fn resolve_api_key_trims_explicit_value() {
        assert_eq!(
            resolve_api_key(Some("  fallow_key_123  ")).unwrap(),
            "fallow_key_123"
        );
    }
}
