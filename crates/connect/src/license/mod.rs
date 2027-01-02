//! `fallow license` subcommand: activate, status, refresh, deactivate.
//!
//! All entry points are dispatched from `run`. Network-bound flows
//! (`refresh`, `activate --trial`) fetch a JWT from `api.fallow.cloud` and
//! then pass it through the same offline verifier used by the local activation
//! path. Local flows (`activate <jwt>`, `status`, `deactivate`) are fully
//! wired against [`fallow_license`].
//!
//! # Public key
//!
//! The Ed25519 verification key is compiled in at `PUBLIC_KEY_BYTES`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::VerifyingKey;
use fallow_config::OutputFormat;
use fallow_license::{
    DEFAULT_HARD_FAIL_DAYS, Feature, LicenseClaims, LicenseError, LicenseStatus, MAX_RAW_JWT_BYTES,
    current_unix_seconds, default_license_path, normalize_jwt, skew_tolerance_seconds_from_env,
    verify_jwt_with_skew,
};
use fallow_output::{LicenseState, LicenseStatusOutput};
use serde::Deserialize;

use crate::exit_codes::{
    ErrorExitCode, INVALID_INPUT, NETWORK_FAILURE, RESOURCE_UNAVAILABLE,
    RESOURCE_UNAVAILABLE_EXIT_CODE as LICENSE_UNAVAILABLE_EXIT_CODE,
};
use crate::http::{
    LICENSE_API_KEY_RECOVERY, SendCompactJson, TOKEN_STALE_CODE, api_url, http_status_failure,
    http_status_message, sanitize_network_error, try_api_agent_for_url, without_redirects,
};
use crate::json_style::JsonStyle;
use crate::server_text::redact_server_text;

/// Ed25519 verification key for fallow license JWT validation.
#[cfg(not(feature = "test-sidecar-key"))]
const PUBLIC_KEY_BYTES: [u8; 32] = [
    179, 203, 218, 13, 98, 63, 103, 172, 91, 108, 23, 122, 27, 101, 200, 182, 174, 117, 160, 41,
    167, 151, 66, 171, 13, 61, 148, 65, 181, 144, 24, 120,
];

/// Test-only license JWT verification key, derived from the deterministic seed
/// `[0xBB; 32]`. Enabled only by the `test-sidecar-key` cargo feature. The
/// crate rejects this feature in release builds.
#[cfg(feature = "test-sidecar-key")]
const TEST_VERIFY_KEY: [u8; 32] = [
    0x7d, 0x59, 0xc5, 0x62, 0x3d, 0xd4, 0x0a, 0x74, 0xaa, 0x4d, 0x5a, 0x32, 0xac, 0x64, 0x5d, 0x3b,
    0x3f, 0x95, 0xda, 0xea, 0xe4, 0xc2, 0x2b, 0xe2, 0x54, 0x76, 0xdd, 0x6a, 0x48, 0x6f, 0x73, 0x82,
];
/// Subcommands for `fallow license`.
#[derive(Debug)]
pub enum LicenseSubcommand {
    /// Install a license JWT into `~/.fallow/license.jwt`.
    Activate(ActivateArgs),
    /// Print active license tier, seats, features, days remaining.
    Status,
    /// Fetch a fresh JWT from `api.fallow.cloud`, verify it offline, and
    /// persist it to the active license path.
    Refresh(RefreshArgs),
    /// Remove the local license file.
    Deactivate,
}

/// Arguments for `fallow license activate`.
#[derive(Clone, Default)]
pub struct ActivateArgs {
    /// JWT passed directly as a positional argument.
    pub raw_jwt: Option<String>,
    /// Path to a file containing the JWT.
    pub from_file: Option<PathBuf>,
    /// Read JWT from stdin.
    pub from_stdin: bool,
    /// Issue a 30-day email-gated trial via `api.fallow.cloud` and persist
    /// the returned JWT in one step.
    pub trial: bool,
    /// Email used for the trial flow (required when `trial = true`).
    pub email: Option<String>,
}

// Manual `Debug` masks the raw license JWT in logs.
impl std::fmt::Debug for ActivateArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivateArgs")
            .field("raw_jwt", &self.raw_jwt.as_ref().map(|_| "***"))
            .field("from_file", &self.from_file)
            .field("from_stdin", &self.from_stdin)
            .field("trial", &self.trial)
            .field("email", &self.email)
            .finish()
    }
}

/// Arguments for `fallow license refresh`.
#[derive(Clone, Default)]
pub struct RefreshArgs {
    /// Full-access API key used as the bearer when the stored license JWT is
    /// missing or too stale to refresh. Overrides `$FALLOW_API_KEY`.
    pub api_key: Option<String>,
}

// Manual `Debug` masks the API key in logs.
impl std::fmt::Debug for RefreshArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshArgs")
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .finish()
    }
}

#[derive(serde::Serialize)]
struct TrialRequest<'a> {
    email: &'a str,
}

#[derive(Deserialize)]
struct JwtResponse {
    jwt: String,
    /// Optional ISO-8601 trial expiry timestamp returned by the backend for
    /// `/v1/auth/license/trial`. Present only on the trial flow; `refresh`
    /// responses omit it. We surface it to the user on trial activation so
    /// they do not need to parse the JWT to see the trial end date.
    #[serde(default, rename = "trialEndsAt")]
    trial_ends_at: Option<String>,
}

/// The `kind` discriminator on the JSON envelope each subcommand emits under
/// `--format json`. Lets a consumer (e.g. the VS Code extension) tell a status
/// probe apart from a post-activation / post-refresh result.
#[derive(Clone, Copy)]
enum LicenseKind {
    Status,
    Activate,
    Refresh,
    Deactivate,
}

impl LicenseKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Status => "license-status",
            Self::Activate => "license-activate",
            Self::Refresh => "license-refresh",
            Self::Deactivate => "license-deactivate",
        }
    }
}

/// Dispatch a `fallow license <sub>` invocation.
///
/// `output` is the globally-resolved [`OutputFormat`]; the human path is
/// byte-for-byte unchanged from before, and `--format json` switches every
/// subcommand to the machine-readable `LicenseStatusOutput` / error envelope.
pub fn run(
    subcommand: &LicenseSubcommand,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    let json = matches!(output, OutputFormat::Json);
    match subcommand {
        LicenseSubcommand::Activate(args) => run_activate(args, json, json_style),
        LicenseSubcommand::Status => run_status(json, json_style),
        LicenseSubcommand::Refresh(args) => run_refresh(args, json, json_style),
        LicenseSubcommand::Deactivate => run_deactivate(json, json_style),
    }
}

/// Surface a setup / input error: JSON envelope on stdout under `--format json`
/// (so the extension parses one stream), plain stderr otherwise.
fn fail(message: &str, exit_code: ErrorExitCode, json: bool, json_style: JsonStyle) -> ExitCode {
    if json {
        emit_error_json(message, exit_code.get(), json_style);
    } else {
        errln!("fallow license: {message}");
    }
    ExitCode::from(exit_code)
}

fn emit_error_json(message: &str, exit_code: u8, json_style: JsonStyle) {
    let error_obj = serde_json::json!({
        "error": true,
        "message": message,
        "exit_code": exit_code,
    });
    if let Ok(json) = json_style.serialize(&error_obj) {
        fallow_output::stdoutln!("{json}");
    }
}

/// Refuse to store a license past its grace window. It gives no paid feature,
/// and it would replace a license that still works.
fn refuse_hard_fail(status: &LicenseStatus) -> Result<(), String> {
    match status {
        LicenseStatus::HardFail {
            days_since_expiry, ..
        } => Err(format!(
            "the license expired {days_since_expiry} days ago, so fallow did not store it. Run: fallow license refresh, or fallow license activate --trial --email <addr>"
        )),
        _ => Ok(()),
    }
}

/// Exit code for a verified `fallow license status` result.
const fn status_exit_code(status: &LicenseStatus) -> u8 {
    match status {
        LicenseStatus::HardFail { .. } | LicenseStatus::Missing => LICENSE_UNAVAILABLE_EXIT_CODE,
        LicenseStatus::Valid { .. }
        | LicenseStatus::ExpiredWarning { .. }
        | LicenseStatus::ExpiredWatermark { .. } => 0,
    }
}

/// Render a verified status either as the existing human lines or as the JSON
/// envelope, depending on `json`, and return the matching process exit code.
fn emit_status_with_exit(
    status: &LicenseStatus,
    kind: LicenseKind,
    exit_code: u8,
    json: bool,
    json_style: JsonStyle,
) -> ExitCode {
    if json {
        let payload = build_status_payload(status, active_license_path());
        emit_json_payload(&payload, kind.as_str(), json_style, exit_code)
    } else {
        print_status(status);
        ExitCode::from(exit_code)
    }
}

fn run_activate(args: &ActivateArgs, json: bool, json_style: JsonStyle) -> ExitCode {
    if args.trial {
        return run_trial(args.email.as_deref(), json, json_style);
    }
    let jwt = match read_jwt(args) {
        Ok(jwt) => jwt,
        Err(msg) => return fail(&msg, INVALID_INPUT, json, json_style),
    };
    let key = match verifying_key() {
        Ok(k) => k,
        Err(msg) => return fail(&msg, INVALID_INPUT, json, json_style),
    };
    match verify_jwt_with_skew(
        &jwt,
        &key,
        current_unix_seconds(),
        DEFAULT_HARD_FAIL_DAYS,
        skew_tolerance_seconds_from_env(),
    ) {
        Ok(status) => {
            if let Err(msg) = refuse_hard_fail(&status) {
                return fail(&msg, RESOURCE_UNAVAILABLE, json, json_style);
            }
            if let Err(msg) = persist_jwt(&jwt, json) {
                return fail(&msg, INVALID_INPUT, json, json_style);
            }
            emit_status_with_exit(&status, LicenseKind::Activate, 0, json, json_style)
        }
        Err(LicenseError::Truncated { .. }) => fail(
            &format!("{}", LicenseError::Truncated { actual: jwt.len() }),
            RESOURCE_UNAVAILABLE,
            json,
            json_style,
        ),
        Err(err) => fail(
            &format!("failed to verify JWT: {err}"),
            RESOURCE_UNAVAILABLE,
            json,
            json_style,
        ),
    }
}

fn run_status(json: bool, json_style: JsonStyle) -> ExitCode {
    let key = match verifying_key() {
        Ok(k) => k,
        Err(msg) => return fail(&msg, INVALID_INPUT, json, json_style),
    };
    match fallow_license::load_and_verify(&key, DEFAULT_HARD_FAIL_DAYS) {
        Ok(status) => {
            let exit_code = status_exit_code(&status);
            emit_status_with_exit(&status, LicenseKind::Status, exit_code, json, json_style)
        }
        Err(err) => fail(&format!("{err}"), RESOURCE_UNAVAILABLE, json, json_style),
    }
}

fn run_refresh(args: &RefreshArgs, json: bool, json_style: JsonStyle) -> ExitCode {
    match refresh_active_license(args.api_key.as_deref(), json) {
        Ok(status) => emit_status_with_exit(&status, LicenseKind::Refresh, 0, json, json_style),
        Err(error) => fail(error.message(), error.exit_code(), json, json_style),
    }
}

fn run_trial(email: Option<&str>, json: bool, json_style: JsonStyle) -> ExitCode {
    let Some(email) = email else {
        return fail(
            "activate --trial requires --email <addr>",
            INVALID_INPUT,
            json,
            json_style,
        );
    };
    match activate_trial(email, json) {
        Ok(status) => emit_status_with_exit(&status, LicenseKind::Activate, 0, json, json_style),
        Err(message) => fail(&message, NETWORK_FAILURE, json, json_style),
    }
}

fn run_deactivate(json: bool, json_style: JsonStyle) -> ExitCode {
    let path = configured_license_file_path().ok();
    deactivate_at_path(path.as_deref(), json, json_style)
}

fn deactivate_at_path(path: Option<&Path>, json: bool, json_style: JsonStyle) -> ExitCode {
    let Some(path) = path else {
        return if json {
            emit_deactivate_json(Path::new(""), false, json_style)
        } else {
            fallow_output::host::sink::outln!("fallow license: no license file to remove");
            ExitCode::SUCCESS
        };
    };
    match std::fs::remove_file(path) {
        Ok(()) => {
            if json {
                emit_deactivate_json(path, true, json_style)
            } else {
                fallow_output::host::sink::outln!("fallow license: removed {}", path.display());
                ExitCode::SUCCESS
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if json {
                emit_deactivate_json(path, false, json_style)
            } else {
                fallow_output::host::sink::outln!(
                    "fallow license: no license file at {}",
                    path.display()
                );
                ExitCode::SUCCESS
            }
        }
        Err(err) => fail(
            &format!("failed to remove {}: {err}", path.display()),
            INVALID_INPUT,
            json,
            json_style,
        ),
    }
}

fn read_jwt(args: &ActivateArgs) -> Result<String, String> {
    let sources = usize::from(args.raw_jwt.is_some())
        + usize::from(args.from_file.is_some())
        + usize::from(args.from_stdin);
    if sources > 1 {
        return Err(
            "pass only one JWT source: a positional argument, --from-file <path>, or --stdin."
                .to_owned(),
        );
    }
    if let Some(jwt) = args.raw_jwt.as_deref() {
        return Ok(normalize_jwt(jwt));
    }
    if let Some(path) = args.from_file.as_deref() {
        let raw = fallow_io::read_guard::read_to_string_bounded(path, MAX_RAW_JWT_BYTES as u64)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        return Ok(normalize_jwt(&raw));
    }
    if args.from_stdin {
        return read_piped_jwt(std::io::stdin());
    }
    Err(
        "no JWT provided. Pass it as a positional argument, --from-file <path>, or pipe it to `fallow license activate --stdin`.".to_owned(),
    )
}

/// Read a JWT from `input`. The limit applies before the decode, so the error
/// names the size and not a character that the limit cut in two.
fn read_piped_jwt(input: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    input
        .take(MAX_RAW_JWT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read stdin: {err}"))?;
    if bytes.len() > MAX_RAW_JWT_BYTES {
        return Err(format!(
            "failed to read stdin: it is larger than {MAX_RAW_JWT_BYTES} bytes"
        ));
    }
    let text = String::from_utf8(bytes).map_err(|err| format!("failed to read stdin: {err}"))?;
    Ok(normalize_jwt(&text))
}

fn persist_jwt(jwt: &str, json: bool) -> Result<(), String> {
    let path = write_jwt(jwt)?;
    if !json {
        fallow_output::host::sink::outln!("fallow license: stored at {}", path.display());
    }
    Ok(())
}

/// Resolve the configured license file path (`$FALLOW_LICENSE_PATH`, else
/// `$HOME/.fallow/license.jwt`), failing closed when no home directory is set.
pub fn configured_license_file_path() -> Result<PathBuf, String> {
    resolve_configured_license_file_path(
        std::env::var("FALLOW_LICENSE_PATH").ok().as_deref(),
        fallow_license::user_home_dir(),
    )
}

fn resolve_configured_license_file_path(
    path: Option<&str>,
    home: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(explicit) = path.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(explicit));
    }
    home.map(|h| h.join(".fallow").join("license.jwt"))
        .ok_or_else(|| {
            "cannot locate home directory for license file; set HOME or FALLOW_LICENSE_PATH"
                .to_owned()
        })
}

fn write_jwt(jwt: &str) -> Result<PathBuf, String> {
    let path = configured_license_file_path()?;
    write_jwt_creating_parent(&path, jwt)?;
    Ok(path)
}

fn write_jwt_creating_parent(path: &Path, jwt: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    write_jwt_to_path(path, jwt)
}

/// Write the license to `path`. A link at the file or at its directory is
/// refused, so the token does not go to a place that the link chooses.
fn write_jwt_to_path(path: &Path, jwt: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for entry in [parent, path] {
        if entry
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(format!(
                "refusing to write the license through the link {}",
                entry.display()
            ));
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|err| format!("failed to create private license file: {err}"))?;
    restrict_license_permissions(temp.path())?;
    temp.write_all(jwt.as_bytes())
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    temp.persist(path)
        .map_err(|err| format!("failed to replace {}: {}", path.display(), err.error))?;
    Ok(())
}

/// Restrict the license file to owner-only read/write on Unix platforms.
///
/// The JWT is a bearer token; anyone who can read the file can use the
/// license. Home directories are typically 0700/0750 already, but setting
/// 0600 on the file itself is defense-in-depth for shared environments. No-op
/// on Windows (NTFS ACLs follow the parent directory).
#[cfg(unix)]
fn restrict_license_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let perms = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(path, perms)
        .map_err(|err| format!("failed to set permissions on {}: {err}", path.display()))
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "mirrors Unix variant's Result signature for API consistency"
)]
fn restrict_license_permissions(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Construct the compiled-in Ed25519 verification key.
///
/// Crate-internal so other CLI subcommands (e.g. `fallow coverage setup`)
/// can also detect license state without re-implementing key construction.
pub fn verifying_key() -> Result<VerifyingKey, String> {
    #[cfg(feature = "test-sidecar-key")]
    let key = TEST_VERIFY_KEY;
    #[cfg(not(feature = "test-sidecar-key"))]
    let key = PUBLIC_KEY_BYTES;
    VerifyingKey::from_bytes(&key).map_err(|err| format!("invalid compiled-in public key: {err}"))
}

pub fn activate_trial(email: &str, json: bool) -> Result<LicenseStatus, String> {
    let url = api_url("/v1/auth/license/trial");
    let agent = try_api_agent_for_url(&url).map_err(|err| err.to_string())?;
    let mut response = without_redirects(agent.post(&url))
        .send_compact_json(&TrialRequest { email })
        .map_err(|err| sanitize_network_error(&format!("failed to request a trial: {err}")))?;
    if !response.status().is_success() {
        return Err(http_status_message(&mut response, "trial"));
    }
    store_verified_jwt(&mut response, "trial", json)
}

/// Outcome of a single refresh call, seen from the credential that was sent.
enum RefreshAttempt<T> {
    /// The cloud accepted the credential and returned a fresh license.
    Accepted(T),
    /// The credential is too stale to exchange; another credential may still
    /// work, so the caller may retry.
    Stale(String),
    /// The cloud refused the credential with HTTP 401 or 403.
    Refused(String),
    /// The attempt failed for a reason no other credential can fix.
    Failed(String),
}

/// Why `fallow license refresh` did not store a fresh license.
#[derive(Debug, PartialEq, Eq)]
enum RefreshError {
    /// The machine has no license and no API key, so no request was sent.
    NoCredential(String),
    /// The cloud refused each credential that the machine has.
    CredentialRefused(String),
    /// A request or a local step failed.
    Failed(String),
}

impl RefreshError {
    fn message(&self) -> &str {
        match self {
            Self::NoCredential(message)
            | Self::CredentialRefused(message)
            | Self::Failed(message) => message,
        }
    }

    const fn exit_code(&self) -> ErrorExitCode {
        match self {
            Self::NoCredential(_) | Self::CredentialRefused(_) => RESOURCE_UNAVAILABLE,
            Self::Failed(_) => NETWORK_FAILURE,
        }
    }
}

/// Exchange the machine's credentials for a fresh license JWT.
///
/// The stored license JWT is the primary identity proof. It stops working once
/// the cloud considers it stale, and it is absent on a machine that never
/// activated, so both cases fall back to a full-access API key (`--api-key`,
/// otherwise `$FALLOW_API_KEY`) which the refresh endpoint accepts as an
/// equivalent bearer.
fn refresh_active_license(
    api_key: Option<&str>,
    json: bool,
) -> Result<LicenseStatus, RefreshError> {
    let stored = load_stored_jwt().map_err(RefreshError::Failed)?;
    let api_key = resolve_refresh_api_key(api_key);
    refresh_with_credentials(stored.as_deref(), api_key.as_deref(), |bearer| {
        attempt_refresh(bearer, json)
    })
}

/// Drive the credential order: stored JWT first, API key second.
///
/// Split from the transport so the order and the terminal error text are unit
/// testable without a network round-trip.
fn refresh_with_credentials<T>(
    stored_jwt: Option<&str>,
    api_key: Option<&str>,
    mut attempt: impl FnMut(&str) -> RefreshAttempt<T>,
) -> Result<T, RefreshError> {
    let stale = match stored_jwt {
        Some(jwt) => match attempt(jwt) {
            RefreshAttempt::Accepted(status) => return Ok(status),
            RefreshAttempt::Refused(message) => {
                return Err(RefreshError::CredentialRefused(message));
            }
            RefreshAttempt::Failed(message) => return Err(RefreshError::Failed(message)),
            RefreshAttempt::Stale(message) => Some(message),
        },
        None => None,
    };
    let Some(api_key) = api_key else {
        return Err(match stale {
            Some(message) => RefreshError::CredentialRefused(message),
            None => {
                RefreshError::NoCredential(format!("no license found: {LICENSE_API_KEY_RECOVERY}"))
            }
        });
    };
    match attempt(api_key) {
        RefreshAttempt::Accepted(status) => Ok(status),
        RefreshAttempt::Stale(message) | RefreshAttempt::Refused(message) => {
            Err(RefreshError::CredentialRefused(message))
        }
        RefreshAttempt::Failed(message) => Err(RefreshError::Failed(message)),
    }
}

/// Send one refresh request with `bearer` as the credential.
fn attempt_refresh(bearer: &str, json: bool) -> RefreshAttempt<LicenseStatus> {
    let url = api_url("/v1/auth/license/refresh");
    let agent = match try_api_agent_for_url(&url) {
        Ok(agent) => agent,
        Err(err) => return RefreshAttempt::Failed(err.to_string()),
    };
    let sent = without_redirects(agent.post(&url))
        .header("Authorization", &format!("Bearer {bearer}"))
        .send_empty();
    let mut response = match sent {
        Ok(response) => response,
        Err(err) => return RefreshAttempt::Failed(refresh_transport_error(&err)),
    };
    if !response.status().is_success() {
        let failure = http_status_failure(&mut response, "refresh");
        let message = redact_server_text(&failure.message, bearer);
        return if failure.code.as_deref() == Some(TOKEN_STALE_CODE) {
            RefreshAttempt::Stale(message)
        } else if matches!(response.status().as_u16(), 401 | 403) {
            RefreshAttempt::Refused(message)
        } else {
            RefreshAttempt::Failed(message)
        };
    }
    match store_verified_jwt(&mut response, "refresh", json) {
        Ok(status) => RefreshAttempt::Accepted(status),
        Err(message) => RefreshAttempt::Failed(redact_server_text(&message, bearer)),
    }
}

/// Render a refresh transport failure with any bearer token redacted.
fn refresh_transport_error(err: &ureq::Error) -> String {
    sanitize_network_error(&format!("failed to refresh the current license: {err}"))
}

/// Read the stored license JWT. A machine with no license at all is a
/// recoverable absence (the API key can still refresh), while an unreadable
/// license file is a local problem no credential fixes.
fn load_stored_jwt() -> Result<Option<String>, String> {
    fallow_license::load_raw_jwt()
        .map_err(|err| format!("failed to read the current license: {err}"))
}

/// Resolve the fallback API key: `--api-key` first, then `$FALLOW_API_KEY`.
fn resolve_refresh_api_key(explicit: Option<&str>) -> Option<String> {
    select_api_key(explicit, std::env::var("FALLOW_API_KEY").ok().as_deref())
}

/// [`resolve_refresh_api_key`] over injected values, so the precedence and the
/// blank-value handling are testable without mutating the process environment.
fn select_api_key(explicit: Option<&str>, from_env: Option<&str>) -> Option<String> {
    [explicit, from_env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_owned)
}

fn store_verified_jwt(
    response: &mut impl crate::http::ResponseBodyReader,
    operation: &str,
    json: bool,
) -> Result<LicenseStatus, String> {
    let payload: JwtResponse = response
        .read_json()
        .map_err(|err| format!("failed to parse {operation} response: {err}"))?;

    let jwt = normalize_jwt(&payload.jwt);
    let status = verify_downloaded_jwt(&jwt)?;
    refuse_hard_fail(&status)?;
    let path = write_jwt(&jwt)?;
    if !json {
        fallow_output::host::sink::outln!("fallow license: stored at {}", path.display());
        if let Some(trial_ends_at) = payload.trial_ends_at.as_deref() {
            let trimmed = trial_ends_at.trim();
            if !trimmed.is_empty() {
                fallow_output::host::sink::outln!("fallow license: trial ends at {trimmed}");
            }
        }
    }
    Ok(status)
}

fn verify_downloaded_jwt(jwt: &str) -> Result<LicenseStatus, String> {
    let key = verifying_key()?;
    match verify_jwt_with_skew(
        jwt,
        &key,
        current_unix_seconds(),
        DEFAULT_HARD_FAIL_DAYS,
        skew_tolerance_seconds_from_env(),
    ) {
        Ok(status) => Ok(status),
        Err(LicenseError::Truncated { .. }) => {
            Err(format!("{}", LicenseError::Truncated { actual: jwt.len() }))
        }
        Err(err) => Err(format!("failed to verify JWT: {err}")),
    }
}

fn print_status(status: &LicenseStatus) {
    match status {
        LicenseStatus::Valid {
            claims,
            days_until_expiry,
        } => {
            fallow_output::host::sink::outln!(
                "license: VALID, tier={} seats={} features={} days_until_expiry={}",
                claims.tier,
                claims.seats,
                claims.features.join(","),
                days_until_expiry
            );
            if let Some(refresh_after) = claims.refresh_after
                && current_unix_seconds() >= refresh_after
            {
                fallow_output::host::sink::outln!(
                    "  refresh suggested now: fallow license refresh (prevents CI breakage before expiry)"
                );
            }
        }
        LicenseStatus::ExpiredWarning {
            claims,
            days_since_expiry,
        } => {
            fallow_output::host::sink::outln!(
                "license: EXPIRED ({days_since_expiry} days ago), analysis still runs in the warning window. \
                 Refresh: fallow license refresh"
            );
            print_license_claims(claims);
        }
        LicenseStatus::ExpiredWatermark {
            claims,
            days_since_expiry,
        } => {
            fallow_output::host::sink::outln!(
                "license: EXPIRED ({days_since_expiry} days ago), output will show a watermark until refreshed. \
                 Refresh: fallow license refresh"
            );
            print_license_claims(claims);
        }
        LicenseStatus::HardFail {
            days_since_expiry, ..
        } => {
            fallow_output::host::sink::outln!(
                "license: EXPIRED ({days_since_expiry} days ago, past grace window), paid features blocked. \
                 Refresh: fallow license refresh, or fallow license activate --trial --email <addr>"
            );
        }
        LicenseStatus::Missing => {
            fallow_output::host::sink::outln!(
                "license: NOT FOUND. Start a 30-day trial: fallow license activate --trial --email you@company.com"
            );
        }
    }
    print_runtime_coverage_status(status);
}

fn print_license_claims(claims: &LicenseClaims) {
    fallow_output::host::sink::outln!(
        "  tier={} seats={} features={}",
        claims.tier,
        claims.seats,
        claims.features.join(",")
    );
}

fn print_runtime_coverage_status(status: &LicenseStatus) {
    if status.permits(&Feature::RuntimeCoverage) {
        fallow_output::host::sink::outln!("  → runtime_coverage: ENABLED");
    } else {
        fallow_output::host::sink::outln!("  → runtime_coverage: disabled (upgrade or refresh)");
    }
}

/// Schema version for `LicenseStatusOutput`. Bump on any breaking field change.
const LICENSE_STATUS_SCHEMA_VERSION: u32 = 1;

/// True when the license is in `Valid` state and its `refresh_after` claim has
/// already passed (the human path prints a proactive-refresh hint here).
fn refresh_suggested(status: &LicenseStatus) -> bool {
    match status {
        LicenseStatus::Valid { claims, .. } => claims
            .refresh_after
            .is_some_and(|after| current_unix_seconds() >= after),
        _ => false,
    }
}

/// Borrow the `LicenseClaims` for the states that carry them.
fn status_claims(status: &LicenseStatus) -> Option<&LicenseClaims> {
    match status {
        LicenseStatus::Valid { claims, .. }
        | LicenseStatus::ExpiredWarning { claims, .. }
        | LicenseStatus::ExpiredWatermark { claims, .. }
        | LicenseStatus::HardFail { claims, .. } => Some(claims),
        LicenseStatus::Missing => None,
    }
}

/// The machine discriminant for a status. Kept in lockstep with the union the
/// VS Code extension hand-types in `license-types.ts`.
fn status_state(status: &LicenseStatus) -> LicenseState {
    match status {
        LicenseStatus::Valid { .. } => LicenseState::Valid,
        LicenseStatus::ExpiredWarning { .. } => LicenseState::ExpiredWarning,
        LicenseStatus::ExpiredWatermark { .. } => LicenseState::ExpiredWatermark,
        LicenseStatus::HardFail { .. } => LicenseState::HardFail,
        LicenseStatus::Missing => LicenseState::Missing,
    }
}

/// Compose the single human-facing sentence for a status. Distinct from
/// [`print_status`]'s multi-line, hint-laden output: this is the one line a UI
/// shows verbatim (status bar tooltip, info toast), so it states the fact
/// plainly without embedding CLI remediation commands.
fn status_message(status: &LicenseStatus) -> String {
    match status {
        LicenseStatus::Valid {
            claims,
            days_until_expiry,
        } => format!(
            "License active ({}, {} seat{}), {} day{} until expiry.",
            claims.tier,
            claims.seats,
            plural(u64::from(claims.seats)),
            days_until_expiry,
            plural(days_until_expiry.unsigned_abs()),
        ),
        LicenseStatus::ExpiredWarning {
            days_since_expiry, ..
        } => format!(
            "License expired {} day{} ago. Analysis still runs; refresh to clear the warning.",
            days_since_expiry,
            plural(*days_since_expiry),
        ),
        LicenseStatus::ExpiredWatermark {
            days_since_expiry, ..
        } => format!(
            "License expired {} day{} ago. Output is watermarked until you refresh.",
            days_since_expiry,
            plural(*days_since_expiry),
        ),
        LicenseStatus::HardFail {
            days_since_expiry, ..
        } => format!(
            "License expired {} day{} ago, past the grace window. Paid features are blocked until you refresh or start a trial.",
            days_since_expiry,
            plural(*days_since_expiry),
        ),
        LicenseStatus::Missing => {
            "No license active. Start a 30-day trial or activate a license token.".to_owned()
        }
    }
}

const fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Sentinel reported for the inline-JWT source: `$FALLOW_LICENSE` carries the
/// JWT string directly, so there is no file path to point at.
const INLINE_LICENSE_SENTINEL: &str = "<inline FALLOW_LICENSE>";

/// Resolve the license source the loader would actually use, mirroring the
/// precedence in `fallow_license::load_raw_jwt`: `$FALLOW_LICENSE` (inline JWT)
/// wins over `$FALLOW_LICENSE_PATH` (file), which wins over the canonical
/// default path. The inline case has no file to point at, so it reports the
/// [`INLINE_LICENSE_SENTINEL`] rather than a misleading default file path.
fn active_license_path() -> String {
    resolve_active_license_path(
        std::env::var("FALLOW_LICENSE").ok().as_deref(),
        std::env::var("FALLOW_LICENSE_PATH").ok().as_deref(),
    )
}

/// Pure core of [`active_license_path`], split out so the env precedence is
/// unit-testable without mutating process-wide environment (which is racy under
/// parallel tests and `unsafe` in edition 2024).
fn resolve_active_license_path(inline: Option<&str>, path: Option<&str>) -> String {
    if inline.is_some_and(|raw| !raw.trim().is_empty()) {
        return INLINE_LICENSE_SENTINEL.to_owned();
    }
    if let Some(trimmed) = path.map(str::trim).filter(|s| !s.is_empty()) {
        return trimmed.to_owned();
    }
    default_license_path().display().to_string()
}

/// Build the `LicenseStatusOutput` payload for a verified status. Shared by the
/// status / activate / refresh path and the deactivate path so every envelope
/// carries the same field set (the VS Code extension force-casts every license
/// envelope to `LicenseStatusJson`, so a missing field would be a silent
/// contract break).
fn build_status_payload(status: &LicenseStatus, license_path: String) -> LicenseStatusOutput {
    let claims = status_claims(status);
    let (days_until_expiry, days_since_expiry) = match status {
        LicenseStatus::Valid {
            days_until_expiry, ..
        } => (Some(*days_until_expiry), None),
        LicenseStatus::ExpiredWarning {
            days_since_expiry, ..
        }
        | LicenseStatus::ExpiredWatermark {
            days_since_expiry, ..
        }
        | LicenseStatus::HardFail {
            days_since_expiry, ..
        } => (None, Some(*days_since_expiry)),
        LicenseStatus::Missing => (None, None),
    };

    LicenseStatusOutput {
        schema_version: LICENSE_STATUS_SCHEMA_VERSION,
        state: status_state(status),
        tier: claims.map(|c| c.tier.clone()),
        seats: claims.map(|c| c.seats),
        features: claims.map_or_default(|c| c.features.clone()),
        days_until_expiry,
        days_since_expiry,
        refresh_suggested: refresh_suggested(status),
        runtime_coverage_enabled: status.permits(&Feature::RuntimeCoverage),
        license_path,
        message: status_message(status),
        removed: None,
    }
}

/// JSON envelope for `fallow license deactivate --format json`.
///
/// Deactivation leaves no active license, so the payload reuses the full
/// `LicenseStatusOutput` shape for the `Missing` state (every documented field is
/// present, not just the six the previous hand-rolled `json!` literal emitted)
/// and overrides `message` plus the deactivate-only `removed` flag.
fn emit_deactivate_json(path: &Path, removed: bool, json_style: JsonStyle) -> ExitCode {
    let message = if removed {
        format!("License removed from {}.", path.display())
    } else if path.as_os_str().is_empty() {
        "No license file to remove.".to_owned()
    } else {
        format!("No license file at {} to remove.", path.display())
    };
    let mut payload = build_status_payload(&LicenseStatus::Missing, path.display().to_string());
    payload.message = message;
    payload.removed = Some(removed);
    emit_json_payload(&payload, LicenseKind::Deactivate.as_str(), json_style, 0)
}

/// Serialize a `LicenseStatusOutput` envelope through the host sink with the
/// matching `exit_code` field and process exit status.
fn emit_json_payload(
    payload: &LicenseStatusOutput,
    kind: &'static str,
    json_style: JsonStyle,
    exit_code: u8,
) -> ExitCode {
    fallow_output::host::emit_kind_json(payload, kind, json_style, exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::{NETWORK_EXIT_CODE, exit_invalid_input};

    #[test]
    fn activate_args_debug_masks_raw_jwt() {
        let args = ActivateArgs {
            raw_jwt: Some("eyJhbGciOiJFZERTQSJ9.secret_payload.sig".to_owned()),
            email: Some("alice@example.com".to_owned()),
            ..ActivateArgs::default()
        };
        let formatted = format!("{args:?}");
        assert!(
            !formatted.contains("secret_payload"),
            "raw_jwt leaked through Debug: {formatted}"
        );
        assert!(
            formatted.contains("raw_jwt: Some(\"***\")"),
            "expected explicit redaction marker, got: {formatted}"
        );
        let bare = ActivateArgs::default();
        assert!(format!("{bare:?}").contains("raw_jwt: None"));
        assert!(formatted.contains("email: Some(\"alice@example.com\")"));
    }

    #[test]
    fn refresh_args_debug_masks_the_api_key() {
        let args = RefreshArgs {
            api_key: Some("fallow_live_secret".to_owned()),
        };
        let formatted = format!("{args:?}");
        assert!(
            !formatted.contains("fallow_live_secret"),
            "api_key leaked through Debug: {formatted}"
        );
        assert!(formatted.contains("api_key: Some(\"***\")"));
        assert!(format!("{:?}", RefreshArgs::default()).contains("api_key: None"));
    }

    #[test]
    fn refresh_sends_the_stored_jwt_first() {
        let mut sent = Vec::new();
        let result = refresh_with_credentials(Some("stored-jwt"), Some("api-key"), |bearer| {
            sent.push(bearer.to_owned());
            RefreshAttempt::Accepted("fresh")
        });

        assert_eq!(result, Ok("fresh"));
        assert_eq!(sent, ["stored-jwt"], "the API key must stay unused");
    }

    #[test]
    fn refresh_falls_back_to_the_api_key_when_the_stored_jwt_is_stale() {
        let mut sent = Vec::new();
        let result = refresh_with_credentials(Some("stored-jwt"), Some("api-key"), |bearer| {
            sent.push(bearer.to_owned());
            if bearer == "stored-jwt" {
                RefreshAttempt::Stale("stale".to_owned())
            } else {
                RefreshAttempt::Accepted("fresh")
            }
        });

        assert_eq!(result, Ok("fresh"));
        assert_eq!(sent, ["stored-jwt", "api-key"]);
    }

    #[test]
    fn refresh_uses_the_api_key_when_no_license_is_stored() {
        let mut sent = Vec::new();
        let result = refresh_with_credentials(None, Some("api-key"), |bearer| {
            sent.push(bearer.to_owned());
            RefreshAttempt::Accepted("fresh")
        });

        assert_eq!(result, Ok("fresh"));
        assert_eq!(sent, ["api-key"]);
    }

    #[test]
    fn only_a_stale_token_earns_a_retry() {
        for refused in [false, true] {
            let mut sent = Vec::new();
            let result = refresh_with_credentials(Some("stored-jwt"), Some("api-key"), |bearer| {
                sent.push(bearer.to_owned());
                let message = "no".to_owned();
                if refused {
                    RefreshAttempt::<&str>::Refused(message)
                } else {
                    RefreshAttempt::Failed(message)
                }
            });
            let expected = if refused {
                RefreshError::CredentialRefused("no".to_owned())
            } else {
                RefreshError::Failed("no".to_owned())
            };
            assert_eq!(result, Err(expected));
            assert_eq!(sent, ["stored-jwt"]);
        }
    }

    #[test]
    fn refresh_without_a_license_or_an_api_key_names_the_api_key_route() {
        let result =
            refresh_with_credentials(None, None, |_| RefreshAttempt::Accepted("unreachable"));

        let error = result.expect_err("no credential can refresh");
        assert_eq!(error.exit_code().get(), LICENSE_UNAVAILABLE_EXIT_CODE);
        let error = error.message();
        assert!(
            error.contains(LICENSE_API_KEY_RECOVERY),
            "expected the API-key recovery route, got: {error}"
        );
        assert!(
            !error.contains("--trial"),
            "the trial flow does not recover a paid license, got: {error}"
        );
    }

    #[test]
    fn refresh_reports_the_stale_response_when_no_api_key_is_available() {
        let stale = format!("too stale: {LICENSE_API_KEY_RECOVERY}");
        let result = refresh_with_credentials(Some("stored-jwt"), None, |_| {
            RefreshAttempt::<&str>::Stale(stale.clone())
        });

        assert_eq!(result, Err(RefreshError::CredentialRefused(stale)));
    }

    #[test]
    fn api_key_selection_prefers_the_flag_over_the_environment() {
        assert_eq!(
            select_api_key(Some("from-flag"), Some("from-env")).as_deref(),
            Some("from-flag")
        );
    }

    #[test]
    fn api_key_selection_falls_through_blank_values() {
        assert_eq!(
            select_api_key(Some("  "), Some(" from-env ")).as_deref(),
            Some("from-env")
        );
        assert_eq!(select_api_key(None, Some("   ")), None);
        assert_eq!(select_api_key(None, None), None);
    }

    #[test]
    fn read_jwt_prefers_raw_arg() {
        let args = ActivateArgs {
            raw_jwt: Some("a.b.c".into()),
            ..Default::default()
        };
        assert_eq!(read_jwt(&args).unwrap(), "a.b.c");
    }

    #[test]
    fn read_jwt_normalizes_whitespace() {
        let args = ActivateArgs {
            raw_jwt: Some("a  .b\nc".into()),
            ..Default::default()
        };
        assert_eq!(read_jwt(&args).unwrap(), "a.bc");
    }

    #[test]
    fn read_jwt_reads_from_file_and_normalizes() {
        let dir = tempfile::TempDir::new().expect("temp dir should be created");
        let path = dir.path().join("license.jwt");
        std::fs::write(&path, " a.\nb . c \n").expect("license file should be written");
        let args = ActivateArgs {
            from_file: Some(path),
            ..Default::default()
        };

        assert_eq!(read_jwt(&args).unwrap(), "a.b.c");
    }

    #[test]
    fn read_jwt_reports_file_read_error() {
        let dir = tempfile::TempDir::new().expect("temp dir should be created");
        let path = dir.path().join("missing.jwt");
        let args = ActivateArgs {
            from_file: Some(path.clone()),
            ..Default::default()
        };

        let error = read_jwt(&args).expect_err("missing file should fail");

        assert!(
            error.contains(&format!("failed to read {}", path.display())),
            "got: {error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_jwt_to_path_replaces_broad_file_with_private_atomic_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temp dir should be created");
        let path = dir.path().join("license.jwt");
        std::fs::write(&path, "old-token").expect("broad fixture should be written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("fixture permissions should be set");

        write_jwt_to_path(&path, "new-token").expect("private JWT write should succeed");

        assert_eq!(
            std::fs::read_to_string(&path).expect("JWT should be readable"),
            "new-token"
        );
        assert_eq!(
            std::fs::metadata(&path)
                .expect("JWT metadata should exist")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn read_jwt_errors_when_no_source() {
        let args = ActivateArgs::default();
        assert!(
            read_jwt(&args)
                .unwrap_err()
                .contains("fallow license activate --stdin")
        );
    }

    #[test]
    fn run_trial_without_email_errors() {
        let exit = run_trial(None, false, JsonStyle::Compact);
        assert_eq!(format!("{exit:?}"), format!("{:?}", exit_invalid_input()));
    }

    #[test]
    fn run_trial_without_email_errors_in_json_mode() {
        let exit = run_trial(None, true, JsonStyle::Compact);
        assert_eq!(format!("{exit:?}"), format!("{:?}", exit_invalid_input()));
    }

    #[test]
    fn activate_without_jwt_source_errors_before_verification() {
        let exit = run_activate(&ActivateArgs::default(), true, JsonStyle::Compact);
        assert_eq!(format!("{exit:?}"), format!("{:?}", exit_invalid_input()));
    }

    #[test]
    fn json_failures_return_requested_exit_code() {
        let exit = fail(
            "synthetic failure",
            NETWORK_FAILURE,
            true,
            JsonStyle::Compact,
        );
        assert_eq!(
            format!("{exit:?}"),
            format!("{:?}", ExitCode::from(NETWORK_EXIT_CODE))
        );
    }

    fn sample_claims(features: &[&str]) -> LicenseClaims {
        LicenseClaims {
            iss: "https://api.fallow.cloud".to_owned(),
            sub: "org_1".to_owned(),
            tid: "tenant_1".to_owned(),
            seats: 5,
            tier: "pro".to_owned(),
            features: features.iter().map(|s| (*s).to_owned()).collect(),
            iat: 1_700_000_000,
            exp: 1_800_000_000,
            jti: "jti_1".to_owned(),
            refresh_after: None,
        }
    }

    fn json_value(status: &LicenseStatus, kind: LicenseKind) -> serde_json::Value {
        let payload = build_status_payload(status, active_license_path());
        fallow_output::render_model(&payload, kind.as_str()).unwrap()
    }

    #[test]
    fn license_json_respects_explicit_style() {
        let payload = build_status_payload(&LicenseStatus::Missing, active_license_path());
        let render = |style: JsonStyle| {
            style.serialize_report(fallow_output::render_model(
                &payload,
                LicenseKind::Status.as_str(),
            )?)
        };
        let compact = render(JsonStyle::Compact).expect("compact license status should serialize");
        let pretty = render(JsonStyle::Pretty).expect("pretty license status should serialize");

        assert!(
            !compact.contains('\n'),
            "compact JSON must stay on one line"
        );
        assert!(pretty.contains("\n  \""), "pretty JSON must be indented");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&compact).unwrap(),
            serde_json::from_str::<serde_json::Value>(&pretty).unwrap(),
        );
    }

    /// The non-optional keys the VS Code extension's `LicenseStatusJson`
    /// interface (`editors/vscode/src/license-types.ts`) reads off every license
    /// envelope. The deactivate path force-casts its JSON to this interface, so
    /// it MUST carry the full set (the previous hand-rolled `json!` literal only
    /// emitted six of them).
    const TS_LICENSE_STATUS_KEYS: &[&str] = &[
        "kind",
        "schema_version",
        "state",
        "tier",
        "seats",
        "features",
        "days_until_expiry",
        "days_since_expiry",
        "refresh_suggested",
        "runtime_coverage_enabled",
        "license_path",
        "message",
    ];

    #[test]
    fn deactivate_json_matches_ts_interface_keys() {
        for removed in [true, false] {
            let path = std::path::Path::new("/tmp/license.jwt");
            let message = if removed {
                format!("License removed from {}.", path.display())
            } else {
                format!("No license file at {} to remove.", path.display())
            };
            let mut payload =
                build_status_payload(&LicenseStatus::Missing, path.display().to_string());
            payload.message = message;
            payload.removed = Some(removed);
            let value =
                fallow_output::render_model(&payload, LicenseKind::Deactivate.as_str()).unwrap();
            let obj = value.as_object().unwrap();

            // Every non-optional field the extension dereferences is present.
            for key in TS_LICENSE_STATUS_KEYS {
                assert!(
                    obj.contains_key(*key),
                    "deactivate envelope missing key the TS interface reads: {key} (removed={removed})"
                );
            }
            // The deactivate-only flag is emitted with the expected value.
            assert_eq!(value["kind"], "license-deactivate");
            assert_eq!(value["state"], "missing");
            assert_eq!(value["removed"], removed);
            assert!(value["tier"].is_null());
            assert!(value["seats"].is_null());
            assert_eq!(value["features"].as_array().unwrap().len(), 0);
            assert_eq!(value["runtime_coverage_enabled"], false);
            assert!(value["days_until_expiry"].is_null());
            assert!(value["days_since_expiry"].is_null());
        }
    }

    #[test]
    fn active_license_path_reports_inline_sentinel_over_file_and_default() {
        // Inline JWT wins, even when a path is also set (loader precedence).
        assert_eq!(
            resolve_active_license_path(Some("eyJ.payload.sig"), Some("/etc/fallow/license.jwt")),
            INLINE_LICENSE_SENTINEL
        );
        // Whitespace-only inline value is ignored; the path is reported.
        assert_eq!(
            resolve_active_license_path(Some("   "), Some("/etc/fallow/license.jwt")),
            "/etc/fallow/license.jwt"
        );
        // No env override falls back to the canonical default path.
        assert_eq!(
            resolve_active_license_path(None, None),
            default_license_path().display().to_string()
        );
    }

    #[test]
    fn status_envelope_omits_deactivate_only_removed_flag() {
        // `removed` is deactivate-only; status / activate / refresh envelopes
        // stay byte-identical to before (no `removed` key) via
        // `skip_serializing_if`.
        let value = json_value(&LicenseStatus::Missing, LicenseKind::Status);
        assert!(
            !value.as_object().unwrap().contains_key("removed"),
            "status envelope leaked the deactivate-only removed flag: {value}"
        );
    }

    #[test]
    fn status_json_valid_has_all_documented_keys() {
        let status = LicenseStatus::Valid {
            claims: sample_claims(&["runtime_coverage"]),
            days_until_expiry: 12,
        };
        let value = json_value(&status, LicenseKind::Status);
        let obj = value.as_object().unwrap();
        for key in [
            "kind",
            "schema_version",
            "state",
            "tier",
            "seats",
            "features",
            "days_until_expiry",
            "days_since_expiry",
            "refresh_suggested",
            "runtime_coverage_enabled",
            "license_path",
            "message",
        ] {
            assert!(obj.contains_key(key), "missing key: {key}");
        }
        assert_eq!(value["kind"], "license-status");
        assert_eq!(value["state"], "valid");
        assert_eq!(value["tier"], "pro");
        assert_eq!(value["seats"], 5);
        assert_eq!(value["days_until_expiry"], 12);
        assert!(value["days_since_expiry"].is_null());
        assert_eq!(value["runtime_coverage_enabled"], true);
        assert_eq!(value["refresh_suggested"], false);
        assert!(
            value["message"]
                .as_str()
                .unwrap()
                .contains("License active")
        );
    }

    #[test]
    fn status_json_missing_nulls_claims() {
        let value = json_value(&LicenseStatus::Missing, LicenseKind::Status);
        assert_eq!(value["state"], "missing");
        assert!(value["tier"].is_null());
        assert!(value["seats"].is_null());
        assert_eq!(value["features"].as_array().unwrap().len(), 0);
        assert_eq!(value["runtime_coverage_enabled"], false);
        assert!(value["days_until_expiry"].is_null());
        assert!(value["days_since_expiry"].is_null());
    }

    #[test]
    fn status_json_hard_fail_reports_days_since_and_no_runtime_coverage() {
        let status = LicenseStatus::HardFail {
            claims: sample_claims(&["runtime_coverage"]),
            days_since_expiry: 45,
        };
        let value = json_value(&status, LicenseKind::Status);
        assert_eq!(value["state"], "hard_fail");
        assert_eq!(value["days_since_expiry"], 45);
        // HardFail blocks paid features even though the claim lists the feature.
        assert_eq!(value["runtime_coverage_enabled"], false);
    }

    #[test]
    fn status_json_expired_warning_keeps_claims_visible() {
        let status = LicenseStatus::ExpiredWarning {
            claims: sample_claims(&["runtime_coverage"]),
            days_since_expiry: 3,
        };
        let value = json_value(&status, LicenseKind::Status);
        assert_eq!(value["state"], "expired_warning");
        assert_eq!(value["tier"], "pro");
        assert_eq!(value["days_since_expiry"], 3);
        // Warning window still permits the feature.
        assert_eq!(value["runtime_coverage_enabled"], true);
    }

    #[test]
    fn activate_and_refresh_kinds_are_distinct() {
        let status = LicenseStatus::Missing;
        assert_eq!(
            json_value(&status, LicenseKind::Activate)["kind"],
            "license-activate"
        );
        assert_eq!(
            json_value(&status, LicenseKind::Refresh)["kind"],
            "license-refresh"
        );
    }

    #[test]
    fn license_kind_strings_cover_all_subcommands() {
        assert_eq!(LicenseKind::Status.as_str(), "license-status");
        assert_eq!(LicenseKind::Activate.as_str(), "license-activate");
        assert_eq!(LicenseKind::Refresh.as_str(), "license-refresh");
        assert_eq!(LicenseKind::Deactivate.as_str(), "license-deactivate");
    }

    #[test]
    fn status_json_expired_watermark_keeps_claims_visible() {
        let status = LicenseStatus::ExpiredWatermark {
            claims: sample_claims(&["runtime_coverage"]),
            days_since_expiry: 12,
        };
        let value = json_value(&status, LicenseKind::Status);

        assert_eq!(value["state"], "expired_watermark");
        assert_eq!(value["tier"], "pro");
        assert_eq!(value["seats"], 5);
        assert_eq!(value["days_since_expiry"], 12);
        assert_eq!(value["runtime_coverage_enabled"], true);
    }

    #[test]
    fn refresh_suggested_true_when_refresh_after_passed() {
        let mut claims = sample_claims(&["runtime_coverage"]);
        claims.refresh_after = Some(current_unix_seconds() - 10);
        let status = LicenseStatus::Valid {
            claims,
            days_until_expiry: 5,
        };
        let value = json_value(&status, LicenseKind::Status);
        assert_eq!(value["refresh_suggested"], true);
    }

    #[test]
    fn message_pluralizes_seats_and_days() {
        let mut claims = sample_claims(&[]);
        claims.seats = 1;
        let status = LicenseStatus::Valid {
            claims,
            days_until_expiry: 1,
        };
        let msg = status_message(&status);
        assert!(msg.contains("1 seat)"), "got: {msg}");
        assert!(msg.contains("1 day until expiry"), "got: {msg}");
    }

    #[test]
    fn status_json_exit_code_matches_process_exit_code() {
        let cases = [
            (LicenseStatus::Missing, 3_u8),
            (
                LicenseStatus::HardFail {
                    claims: sample_claims(&["runtime_coverage"]),
                    days_since_expiry: 45,
                },
                3_u8,
            ),
            (
                LicenseStatus::Valid {
                    claims: sample_claims(&["runtime_coverage"]),
                    days_until_expiry: 10,
                },
                0_u8,
            ),
        ];
        for (status, expected_code) in cases {
            let expected_exit = status_exit_code(&status);
            assert_eq!(expected_exit, expected_code);
            let payload = build_status_payload(&status, active_license_path());
            let mut value = fallow_output::render_model(&payload, LicenseKind::Status.as_str())
                .expect("serialize payload");
            value["exit_code"] = expected_exit.into();
            let raw = JsonStyle::Compact
                .serialize_report(value)
                .expect("serialize report");
            let parsed: serde_json::Value =
                serde_json::from_str(&raw).expect("valid JSON envelope");
            assert_eq!(parsed["exit_code"], expected_code);
        }
    }

    #[test]
    fn read_jwt_rejects_conflicting_positional_and_from_file() {
        let args = ActivateArgs {
            raw_jwt: Some("a.b.c".into()),
            from_file: Some(PathBuf::from("license.jwt")),
            ..Default::default()
        };
        let err = read_jwt(&args).expect_err("conflicting sources must fail");
        assert!(err.contains("only one JWT source"), "got: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_license_write_through_a_link_is_refused() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("temp dir");
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "keep").expect("victim");
        let link = dir.path().join("license.jwt");
        symlink(&victim, &link).expect("link");
        assert!(write_jwt_to_path(&link, "token").is_err());
        assert_eq!(std::fs::read_to_string(&victim).expect("victim"), "keep");

        let other = dir.path().join("other");
        std::fs::create_dir(&other).expect("directory");
        let linked_dir = dir.path().join(".fallow");
        symlink(&other, &linked_dir).expect("link");
        assert!(write_jwt_to_path(&linked_dir.join("license.jwt"), "token").is_err());
        assert!(!other.join("license.jwt").exists());
    }

    #[test]
    fn only_a_license_past_its_grace_window_is_not_stored() {
        let claims = sample_claims(&["runtime_coverage"]);
        let days_since_expiry = 20;
        assert!(
            refuse_hard_fail(&LicenseStatus::HardFail {
                claims: claims.clone(),
                days_since_expiry,
            })
            .is_err()
        );
        assert!(
            refuse_hard_fail(&LicenseStatus::ExpiredWatermark {
                claims,
                days_since_expiry,
            })
            .is_ok()
        );
    }

    #[test]
    fn a_piped_license_is_bounded_before_the_decode() {
        assert_eq!(read_piped_jwt(&b" a.b\n.c "[..]).as_deref(), Ok("a.b.c"));
        // The limit cuts the last character in two.
        let long = format!(" {}", "\u{e9}".repeat(MAX_RAW_JWT_BYTES / 2));
        let error = read_piped_jwt(long.as_bytes()).unwrap_err();
        assert!(error.contains("larger than"), "{error}");
    }

    #[test]
    fn a_license_file_over_the_limit_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("license.jwt");
        std::fs::write(&path, " ".repeat(65 * 1024)).expect("write");
        let error = read_jwt(&ActivateArgs {
            from_file: Some(path),
            ..ActivateArgs::default()
        })
        .unwrap_err();
        assert!(error.contains("larger than"), "{error}");
    }

    #[test]
    fn configured_license_file_path_honors_env_and_refuses_cwd_fallback() {
        assert_eq!(
            resolve_configured_license_file_path(
                Some(" /custom/dir/license.jwt "),
                Some(PathBuf::from("/home/alice")),
            )
            .unwrap(),
            PathBuf::from("/custom/dir/license.jwt")
        );
        assert_eq!(
            resolve_configured_license_file_path(Some("   "), Some(PathBuf::from("/home/alice")))
                .unwrap(),
            PathBuf::from("/home/alice/.fallow/license.jwt")
        );
        let err = resolve_configured_license_file_path(None, None)
            .expect_err("missing HOME and FALLOW_LICENSE_PATH must fail closed");
        assert!(err.contains("FALLOW_LICENSE_PATH"), "{err}");
    }

    #[test]
    fn write_jwt_creating_parent_and_deactivate_handle_custom_and_missing_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let nested = dir.path().join("custom").join("nested").join("license.jwt");
        write_jwt_creating_parent(&nested, "tok.en.val").expect("create nested parent and write");
        assert_eq!(std::fs::read_to_string(&nested).unwrap(), "tok.en.val");

        // Removing existing file succeeds, and removing again (NotFound) still succeeds cleanly.
        assert_eq!(
            format!(
                "{:?}",
                deactivate_at_path(Some(&nested), false, JsonStyle::Compact)
            ),
            format!("{:?}", ExitCode::SUCCESS)
        );
        assert!(!nested.exists());
        assert_eq!(
            format!(
                "{:?}",
                deactivate_at_path(Some(&nested), true, JsonStyle::Compact)
            ),
            format!("{:?}", ExitCode::SUCCESS)
        );
        // No configured path (HOME unset and no FALLOW_LICENSE_PATH) succeeds without touching CWD.
        assert_eq!(
            format!("{:?}", deactivate_at_path(None, true, JsonStyle::Compact)),
            format!("{:?}", ExitCode::SUCCESS)
        );
    }
}
