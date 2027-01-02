//! `fallow cloud login` and `fallow cloud logout`.
//!
//! `login` runs the Fallow Cloud device flow. The CLI asks for a device code
//! and an API key of one type (`read` by default), shows the user code and the
//! URL, and polls until a user confirms the code in the dashboard. The cloud
//! then mints one key for that user and organization. The CLI stores a `read`
//! key with [`crate::cloud::credentials::store_api_key`], or writes the key
//! to the new file of `--key-out`. The CLI never prints a key.
//!
//! `logout` removes the stored key from the keychain and from the credentials
//! file. The key stays valid in the cloud until a user revokes it in Settings.

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use fallow_config::OutputFormat;
use fallow_output::exit_code::EXIT_OK;
use fallow_output::{CloudLoginOutput, CloudLogoutOutput};
use serde::Deserialize;
use serde_json::json;

use crate::cloud::credentials::{self, Deletion, KeySource};
use crate::error::emit_input_error_with_style;
use crate::http::{
    SendCompactJson, is_loopback, parse_error_envelope, sanitize_network_error,
    try_api_agent_with_timeout_for_url, validate_api_origin, without_redirects,
};
use crate::json_style::JsonStyle;
use crate::server_text::redact_server_text;

/// Connect timeout of one device flow request.
const CONNECT_TIMEOUT_SECS: u64 = 5;
/// Total timeout of one device flow request.
const REQUEST_TIMEOUT_SECS: u64 = 20;
/// Minimum accepted device-code lifetime (seconds).
const MIN_DEVICE_EXPIRES_SECS: u64 = 1;
/// Maximum accepted device-code lifetime (seconds).
const MAX_DEVICE_EXPIRES_SECS: u64 = 3600;
/// Minimum accepted poll interval (seconds).
const MIN_POLL_INTERVAL_SECS: u64 = 1;
/// Maximum accepted poll interval (seconds).
const MAX_POLL_INTERVAL_SECS: u64 = 60;
/// Extra wait after the cloud answers `slow_down`.
const SLOW_DOWN_STEP_SECS: u64 = 5;
/// Longest machine name the cloud accepts.
/// The cloud limit of a machine name, counted in UTF-16 code units as the
/// cloud counts it.
const MAX_MACHINE_NAME_UNITS: usize = 64;
/// Machine name when the host name is not known.
const FALLBACK_MACHINE_NAME: &str = "fallow-cli";

/// Longest key name the cloud accepts, in UTF-16 code units.
const MAX_KEY_NAME_UNITS: usize = 64;

use crate::cli_args_cloud::KeyType;

impl KeyType {
    /// The `keyType` value of the device flow request.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Live => "live",
            Self::Ingest => "ingest",
            Self::ServerIngest => "server_ingest",
        }
    }

    /// The key with an article, for example "a live API key".
    const fn described(self) -> &'static str {
        match self {
            Self::Read => "a read-only API key",
            Self::Live => "a live API key",
            Self::Ingest => "an ingest API key",
            Self::ServerIngest => "a server ingest API key",
        }
    }

    /// The token prefix of a key of this type.
    const fn token_prefix(self) -> &'static str {
        match self {
            Self::Read => "fallow_read_k1_",
            Self::Live => "fallow_live_k1_",
            Self::Ingest => "fallow_pub_k1_",
            Self::ServerIngest => "fallow_srv_k1_",
        }
    }
}

/// Arguments of `fallow cloud login`.
#[derive(Debug, Clone, Default)]
pub struct LoginArgs {
    pub machine_name: Option<String>,
    pub key_type: KeyType,
    pub key_name: Option<String>,
    pub key_out: Option<PathBuf>,
    pub api_url: Option<String>,
}

/// The validated key request of one login.
struct KeyRequest<'a> {
    kind: KeyType,
    name: Option<String>,
    out: Option<ReservedKeyFile<'a>>,
}

impl KeyRequest<'_> {
    /// The name that Fallow Cloud gives the key, as `deviceApiKeyName` in the
    /// cloud builds it. The revoke hint uses this name.
    fn cloud_key_name(&self, machine_name: &str) -> String {
        let key_type = self.kind.as_str();
        match (&self.name, self.kind) {
            (Some(name), _) => format!("{name} (fallow cloud login, {key_type})"),
            (None, KeyType::Read) => format!("fallow cloud login ({machine_name})"),
            (None, _) => format!("fallow cloud login ({machine_name}, {key_type})"),
        }
    }
}

/// Checks the key flags and creates the `--key-out` file before the first
/// request, so that a refusal does not leave a key in the cloud that this
/// machine cannot save.
fn key_request(args: &LoginArgs) -> Result<KeyRequest<'_>, String> {
    let name = args.key_name.as_deref().map(key_name).transpose()?;
    let out = match args.key_out.as_deref() {
        Some(path) => Some(ReservedKeyFile::create(path)?),
        None if args.key_type != KeyType::Read => {
            return Err(format!(
                "--key-type {} needs --key-out <PATH>: the CLI stores only a read key and never prints a key",
                args.key_type.as_str()
            ));
        }
        None => None,
    };
    Ok(KeyRequest {
        kind: args.key_type,
        name,
        out,
    })
}

/// The `--key-name` value as the cloud stores it: 1 to 64 UTF-16 code units
/// without control characters. A run of spaces becomes one space, as in the
/// cloud, so that the revoke hint names the key as the key list shows it.
fn key_name(raw: &str) -> Result<String, String> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || raw.chars().any(char::is_control) {
        return Err("--key-name must contain 1 to 64 printable characters".to_owned());
    }
    if name.encode_utf16().count() > MAX_KEY_NAME_UNITS {
        return Err("--key-name must not be longer than 64 characters".to_owned());
    }
    Ok(name)
}

/// The `--key-out` file, created empty before the first request. The CLI
/// removes the file again when the login ends without a key.
struct ReservedKeyFile<'a> {
    path: &'a Path,
    /// `None` after [`ReservedKeyFile::write`] succeeded.
    file: Option<std::fs::File>,
}

impl<'a> ReservedKeyFile<'a> {
    /// Creates the new file `path`, with mode 0600 on Unix. The create fails
    /// when the path exists, also as a symbolic link, and when the folder is
    /// missing or not writable.
    fn create(path: &'a Path) -> Result<Self, String> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(file) => Ok(Self {
                path,
                file: Some(file),
            }),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
                "--key-out {} already exists. Fallow does not overwrite a key file. Choose a new path.",
                path.display()
            )),
            Err(err) => Err(format!("cannot create --key-out {}: {err}", path.display())),
        }
    }

    /// Writes `key` and a newline to the file.
    fn write(&mut self, key: &str) -> Result<(), String> {
        let Some(mut file) = self.file.take() else {
            return Err(format!("{} is already written", self.path.display()));
        };
        let written = file
            .write_all(format!("{key}\n").as_bytes())
            .and_then(|()| file.sync_all());
        if let Err(err) = written {
            drop(file);
            let _ = std::fs::remove_file(self.path);
            return Err(format!("cannot write {}: {err}", self.path.display()));
        }
        Ok(())
    }
}

impl Drop for ReservedKeyFile<'_> {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

/// Refuses a key whose token prefix or `type` is not the requested type, so
/// that a key is never saved under the label of another type.
fn check_issued_type(issued: &IssuedKey, kind: KeyType) -> Result<(), String> {
    let type_matches = issued
        .key_type
        .as_deref()
        .is_none_or(|key_type| key_type == kind.as_str());
    if issued.key.starts_with(kind.token_prefix()) && type_matches {
        return Ok(());
    }
    Err(format!(
        "Fallow Cloud returned a key of another type than the requested `{}` key. No key was saved",
        kind.as_str()
    ))
}

/// The key prefix to show. The cloud prefix is used only when it is a short
/// start of the key, so that a malformed answer cannot print the key.
fn shown_prefix(issued: &IssuedKey, kind: KeyType) -> String {
    let token = kind.token_prefix();
    match issued.prefix.as_deref() {
        Some(prefix)
            if prefix.len() <= token.len() + 8
                && prefix.len() < issued.key.len()
                && issued.key.starts_with(prefix) =>
        {
            printable(prefix)
        }
        _ => token.to_owned(),
    }
}

/// A `fallow cloud` subcommand.
#[derive(Debug, Clone)]
pub enum CloudCommand {
    Login(LoginArgs),
    Logout { api_url: Option<String> },
}

/// Run a `fallow cloud` subcommand.
pub fn run(
    command: &CloudCommand,
    output: OutputFormat,
    json_style: JsonStyle,
    quiet: bool,
) -> ExitCode {
    match command {
        CloudCommand::Login(args) => run_login(args, output, json_style, quiet),
        CloudCommand::Logout { api_url } => run_logout(api_url.as_deref(), output, json_style),
    }
}

#[derive(Debug, Deserialize)]
struct DataEnvelope<T> {
    data: T,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceStart {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceToken {
    #[serde(default)]
    api_key: Option<IssuedKey>,
    /// Why the cloud did not create a key, for example `owner_required`
    /// when the user who approved the code is not an organization owner.
    #[serde(default)]
    api_key_error: Option<ApiKeyError>,
}

#[derive(Debug, Deserialize)]
struct ApiKeyError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct IssuedKey {
    key: String,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default, rename = "type")]
    key_type: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// One answer of the token poll.
enum PollOutcome {
    Issued(DeviceToken),
    Pending,
    SlowDown,
    /// The request or its answer was lost. The next poll tries again.
    Transient(String),
    /// An earlier poll finished the login, but its answer did not arrive.
    AlreadyClaimed,
    Failed(String),
}

/// Lost polls in a row after which the login stops.
const MAX_TRANSIENT_POLLS: u32 = 3;

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

const SETTINGS_PATH: &str = "/settings#api-keys";
const DASHBOARD_SETTINGS_PAGE: &str = "in the Fallow Cloud dashboard under Settings, API keys";

/// `text` without control characters, zero-width marks, or bidi overrides, so
/// a cloud answer cannot send terminal escape sequences or reorder output.
fn printable(text: &str) -> String {
    text.chars().filter(|ch| !is_refused_in_name(*ch)).collect()
}

fn without_api_prefix(host: &str) -> &str {
    match host.get(..4) {
        Some(prefix) if prefix.eq_ignore_ascii_case("api.") => &host[4..],
        _ => host,
    }
}

/// Where the user creates or revokes API keys on the cloud at `base_url`,
/// as a phrase after a verb ("at <link>" or a page name). The dashboard
/// origin from the login page counts only on the host of the API (without
/// `api.`), so a cloud cannot point the link at another site.
fn settings_location(base_url: &str, dashboard_url: Option<&str>) -> String {
    let Ok(api) = validate_api_origin(base_url) else {
        return DASHBOARD_SETTINGS_PAGE.to_owned();
    };
    let api_host = without_api_prefix(api.host);
    if let Some(dashboard) = dashboard_url.and_then(|url| validate_api_origin(url).ok())
        && dashboard.host.eq_ignore_ascii_case(api_host)
    {
        return format!(
            "at {}://{}{SETTINGS_PATH}",
            dashboard.scheme, dashboard.authority
        );
    }
    if api.authority == api.host && api_host != api.host {
        return format!("at {}://{api_host}{SETTINGS_PATH}", api.scheme);
    }
    DASHBOARD_SETTINGS_PAGE.to_owned()
}

/// Revoke steps for a key that the cloud created but this machine did not
/// save. `key_name` is the name of the key in the cloud key list.
fn orphan_key_hint(key_name: &str, settings_location: &str) -> String {
    format!(
        "Revoke the key \"{key_name}\" {settings_location}, then run `fallow cloud login` again."
    )
}

/// Validates the verification URL returned by the cloud before displaying it.
///
/// Rejects non-http(s) schemes, userinfo, backslashes, whitespace or control
/// characters, non-loopback plain HTTP, and hosts that do not match the API or
/// its dashboard host (keeping loopback dev URLs working).
fn validate_verification_uri<'a>(
    base_url: &str,
    verification_uri: &'a str,
) -> Result<&'a str, String> {
    let Ok(verification) = validate_api_origin(verification_uri) else {
        return Err("Fallow Cloud returned an invalid verification URL".to_owned());
    };
    let Ok(api) = validate_api_origin(base_url) else {
        return Err("cannot validate verification URL against an invalid API URL".to_owned());
    };
    let dashboard_host = without_api_prefix(api.host);
    let host_matches = verification.host.eq_ignore_ascii_case(api.host)
        || verification.host.eq_ignore_ascii_case(dashboard_host)
        || (is_loopback(api.host) && is_loopback(verification.host));
    if !host_matches {
        return Err(
            "Fallow Cloud returned a verification URL for a different host than the configured API"
                .to_owned(),
        );
    }
    Ok(verification_uri)
}

/// Lines printed to stderr when waiting for device-flow approval.
///
/// The verification URL and code stay visible so the user can approve the
/// request; the progress line is suppressed under `--quiet`.
fn login_prompt_lines(
    verification_uri: &str,
    user_code: &str,
    key_type: KeyType,
    machine_name: &str,
    quiet: bool,
) -> Vec<String> {
    let mut lines = vec![format!(
        "Open {verification_uri} and enter the code {}",
        printable(user_code)
    )];
    if !quiet {
        lines.push(format!(
            "This creates {} for \"{machine_name}\". Waiting for approval...",
            key_type.described()
        ));
    }
    lines
}

/// The error of a JSON login that no person can approve. The code and the URL
/// go to stderr, and the JSON document comes only after the approval. A caller
/// without a terminal then gets no output until the code expires.
const JSON_LOGIN_NEEDS_TERMINAL: &str = "`fallow cloud login` with JSON output needs a terminal, because a person must approve the login code. Run `fallow cloud login` in a terminal, or set FALLOW_API_KEY.";

fn prepare_login(args: &LoginArgs) -> Result<(String, String, KeyRequest<'_>), String> {
    let base_url = credentials::api_base_url(args.api_url.as_deref());
    validate_api_origin(&base_url)?;
    let machine_name = machine_name(args.machine_name.as_deref())?;
    let request = key_request(args)?;
    Ok((base_url, machine_name, request))
}

fn run_login(
    args: &LoginArgs,
    output: OutputFormat,
    json_style: JsonStyle,
    quiet: bool,
) -> ExitCode {
    let has_terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if matches!(output, OutputFormat::Json) && !has_terminal {
        return emit_input_error_with_style(JSON_LOGIN_NEEDS_TERMINAL, output, json_style);
    }
    let (base_url, machine_name, mut request) = match prepare_login(args) {
        Ok(prepared) => prepared,
        Err(message) => return emit_input_error_with_style(&message, output, json_style),
    };
    let agent = match try_api_agent_with_timeout_for_url(
        &base_url,
        CONNECT_TIMEOUT_SECS,
        REQUEST_TIMEOUT_SECS,
    ) {
        Ok(agent) => agent,
        Err(err) => return emit_input_error_with_style(&err.to_string(), output, json_style),
    };
    let start = match start_device_flow(&agent, &base_url, &machine_name, &request) {
        Ok(start) => start,
        Err(message) => return emit_input_error_with_style(&message, output, json_style),
    };
    let verification_uri = match validate_verification_uri(&base_url, &start.verification_uri) {
        Ok(uri) => uri,
        Err(message) => return emit_input_error_with_style(&message, output, json_style),
    };
    for line in login_prompt_lines(
        verification_uri,
        &start.user_code,
        request.kind,
        &machine_name,
        quiet,
    ) {
        errln!("{line}");
    }

    let settings_location = settings_location(&base_url, Some(verification_uri));
    let hint = orphan_key_hint(&request.cloud_key_name(&machine_name), &settings_location);
    let token = match poll_for_key(&agent, &base_url, &start, &hint) {
        Ok(token) => token,
        Err(message) => return emit_input_error_with_style(&message, output, json_style),
    };
    let Some(issued) = token.api_key else {
        return emit_input_error_with_style(
            &no_key_message(
                token.api_key_error.as_ref(),
                request.kind,
                &settings_location,
            ),
            output,
            json_style,
        );
    };
    if let Err(message) = check_issued_type(&issued, request.kind) {
        return emit_input_error_with_style(&format!("{message}. {hint}"), output, json_style);
    }
    let saved = match request.out.as_mut() {
        Some(file) => file.write(&issued.key).map(|()| SavedTo::KeyOut(file.path)),
        None => credentials::store_api_key(&base_url, &issued.key).map(SavedTo::Store),
    };
    match saved {
        Ok(saved) => report_login(&issued, request.kind, saved, &base_url, output, json_style),
        Err(message) => emit_input_error_with_style(
            &format!("failed to save the API key: {message}. {hint}"),
            output,
            json_style,
        ),
    }
}

/// The access of a `--key-out` file, as the success message states it. On
/// Windows the file gets the access rights of its folder.
#[cfg(unix)]
const KEY_FILE_ACCESS: &str = " (mode 0600)";
#[cfg(not(unix))]
const KEY_FILE_ACCESS: &str = ". The file has the access rights of its folder";

/// Where the login saved the key.
#[derive(Clone, Copy)]
enum SavedTo<'a> {
    Store(KeySource),
    KeyOut(&'a Path),
}

fn report_login(
    issued: &IssuedKey,
    key_type: KeyType,
    saved: SavedTo<'_>,
    base_url: &str,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if matches!(output, OutputFormat::Json) {
        let report = login_report(issued, key_type, saved, base_url);
        return fallow_output::host::emit_kind_json(&report, "cloud-login", json_style, EXIT_OK);
    }
    let prefix = shown_prefix(issued, key_type);
    let described = key_type.described();
    match saved {
        SavedTo::Store(source) => errln!(
            "Logged in. Stored {described} {prefix}... in {}.",
            source.label()
        ),
        SavedTo::KeyOut(path) => errln!(
            "Logged in. Wrote {described} {prefix}... to {}{KEY_FILE_ACCESS}.",
            path.display()
        ),
    }
    ExitCode::SUCCESS
}

/// The JSON report of a login. It never holds the key.
fn login_report(
    issued: &IssuedKey,
    key_type: KeyType,
    saved: SavedTo<'_>,
    base_url: &str,
) -> CloudLoginOutput {
    let (store, key_out) = match saved {
        SavedTo::Store(source) => (store_name(source), None),
        SavedTo::KeyOut(path) => ("key_out", Some(path.display().to_string())),
    };
    CloudLoginOutput {
        status: "logged_in",
        api_url: base_url.to_owned(),
        key_type: key_type.as_str(),
        key_prefix: shown_prefix(issued, key_type),
        key_name: issued.name.clone(),
        store,
        key_out,
    }
}

const fn store_name(source: KeySource) -> &'static str {
    match source {
        KeySource::Keychain => "keychain",
        KeySource::CredentialsFile => "credentials_file",
        KeySource::Flag | KeySource::Environment => "none",
    }
}

fn run_logout(api_url: Option<&str>, output: OutputFormat, json_style: JsonStyle) -> ExitCode {
    let base_url = credentials::api_base_url(api_url);
    let removed = match credentials::remove_api_key(&base_url) {
        Ok(removed) => removed,
        Err(message) => return emit_input_error_with_style(&message, output, json_style),
    };
    if removed.keychain == Deletion::Failed {
        return emit_input_error_with_style(
            &incomplete_logout_message(&base_url, removed.file),
            output,
            json_style,
        );
    }
    let from_keychain = removed.keychain == Deletion::Removed;
    if matches!(output, OutputFormat::Json) {
        let report = CloudLogoutOutput {
            api_url: base_url,
            removed_from_keychain: from_keychain,
            removed_from_credentials_file: removed.file,
        };
        return fallow_output::host::emit_kind_json(&report, "cloud-logout", json_style, EXIT_OK);
    }
    if from_keychain || removed.file {
        errln!("Logged out. Removed the stored API key for {base_url}.");
        errln!(
            "The key stays valid until you revoke it {}.",
            settings_location(&base_url, None)
        );
    } else {
        errln!("No stored API key for {base_url}.");
    }
    ExitCode::SUCCESS
}

/// The error of a logout whose keychain delete did not succeed.
fn incomplete_logout_message(base_url: &str, removed_from_file: bool) -> String {
    let file = if removed_from_file {
        " Fallow removed the key from the credentials file."
    } else {
        ""
    };
    format!(
        "logout is incomplete: the keychain did not confirm the removal of the API key for {base_url}. The prompt was denied, timed out, or the keychain tool failed, so the key can still be stored.{file} Run `fallow cloud logout` again and allow the keychain prompt, or remove the `fallow-cloud` entry from the keychain by hand."
    )
}

/// The body of `POST /v1/auth/device`.
fn device_request_body(machine_name: &str, request: &KeyRequest<'_>) -> serde_json::Value {
    let mut body = json!({
        "keyType": request.kind.as_str(),
        "machineName": machine_name,
    });
    if let Some(name) = &request.name {
        body["keyName"] = json!(name);
    }
    body
}

fn start_device_flow(
    agent: &ureq::Agent,
    base_url: &str,
    machine_name: &str,
    request: &KeyRequest<'_>,
) -> Result<DeviceStart, String> {
    let url = format!("{base_url}/v1/auth/device");
    let mut response = without_redirects(agent.post(&url))
        .send_compact_json(&device_request_body(machine_name, request))
        .map_err(|err| sanitize_network_error(&format!("failed to start the login: {err}")))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|err| format!("failed to read the login answer: {err}"))?;
    if !(200..300).contains(&status) {
        return Err(failure_message("start the login", status, &body));
    }
    serde_json::from_str::<DataEnvelope<DeviceStart>>(&body)
        .map(|envelope| envelope.data)
        .map_err(|err| format!("malformed login answer from Fallow Cloud: {err}"))
}

/// The message of a sign-in that the cloud approved without a key.
fn no_key_message(
    error: Option<&ApiKeyError>,
    key_type: KeyType,
    settings_location: &str,
) -> String {
    let key = key_type.described();
    let Some(error) = error else {
        return format!(
            "Fallow Cloud approved the login but returned no API key. The cloud may not support `fallow cloud login` yet. Create {key} {settings_location} and set FALLOW_API_KEY."
        );
    };
    // The CLI states the owner rule itself, so it does not repeat the cloud text.
    if error.code.as_deref() == Some("owner_required") {
        return format!(
            "You signed in, but Fallow Cloud did not create an API key: only an organization owner can approve a key. Ask an owner to approve the code, or to create {key} {settings_location}. Set that key as FALLOW_API_KEY. No key was stored."
        );
    }
    let reason = error
        .message
        .as_deref()
        .map(printable)
        .map(|message| message.trim().trim_end_matches('.').to_owned())
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| "the cloud gave no reason".to_owned());
    format!(
        "You signed in, but Fallow Cloud did not create an API key: {reason}. No key was stored."
    )
}

/// Polls until the cloud answers. `orphan_hint` names the revoke steps for a
/// key that the cloud created but whose answer did not arrive.
fn poll_for_key(
    agent: &ureq::Agent,
    base_url: &str,
    start: &DeviceStart,
    orphan_hint: &str,
) -> Result<DeviceToken, String> {
    let expires = Duration::from_secs(
        start
            .expires_in
            .clamp(MIN_DEVICE_EXPIRES_SECS, MAX_DEVICE_EXPIRES_SECS),
    );
    let deadline = Instant::now()
        .checked_add(expires)
        .ok_or_else(|| "device login expiry is out of range".to_owned())?;
    let mut interval = Duration::from_secs(
        start
            .interval
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS),
    );
    let max_interval = Duration::from_secs(MAX_POLL_INTERVAL_SECS);
    let mut lost = 0;
    loop {
        match poll_once(agent, base_url, &start.device_code) {
            PollOutcome::Issued(token) => return Ok(token),
            PollOutcome::Pending => lost = 0,
            PollOutcome::SlowDown => {
                interval = interval
                    .saturating_add(Duration::from_secs(SLOW_DOWN_STEP_SECS))
                    .min(max_interval);
            }
            PollOutcome::Transient(message) => {
                lost += 1;
                if lost >= MAX_TRANSIENT_POLLS {
                    return Err(format!(
                        "{message}. If you approved the code, {}",
                        lowercase_first(orphan_hint)
                    ));
                }
            }
            PollOutcome::AlreadyClaimed => {
                return Err(format!(
                    "the login was approved, but the API key did not reach this machine. {orphan_hint}"
                ));
            }
            PollOutcome::Failed(message) => return Err(message),
        }
        if deadline.saturating_duration_since(Instant::now()) <= interval {
            return Err(
                "the login code expired before it was approved. Run `fallow cloud login` again."
                    .to_owned(),
            );
        }
        std::thread::sleep(interval);
    }
}

fn poll_once(agent: &ureq::Agent, base_url: &str, device_code: &str) -> PollOutcome {
    let url = format!("{base_url}/v1/auth/device/token");
    let mut response = match without_redirects(agent.post(&url))
        .send_compact_json(&json!({ "deviceCode": device_code }))
    {
        Ok(response) => response,
        Err(err) => {
            return PollOutcome::Transient(sanitize_network_error(&format!(
                "failed to check the login: {err}"
            )));
        }
    };
    let status = response.status().as_u16();
    let body = match response.body_mut().read_to_string() {
        Ok(body) => body,
        Err(err) => {
            return PollOutcome::Transient(format!("failed to read the login answer: {err}"));
        }
    };
    if (200..300).contains(&status) {
        return match serde_json::from_str::<DataEnvelope<DeviceToken>>(&body) {
            Ok(envelope) => PollOutcome::Issued(envelope.data),
            Err(err) => {
                // The parse error can quote the issued key, so only its
                // position goes into the message.
                PollOutcome::Failed(format!(
                    "malformed login answer from Fallow Cloud (line {}, column {})",
                    err.line(),
                    err.column()
                ))
            }
        };
    }
    match parse_error_envelope(&body).code() {
        Some("authorization_pending") => PollOutcome::Pending,
        Some("slow_down") => PollOutcome::SlowDown,
        Some("already_claimed") => PollOutcome::AlreadyClaimed,
        Some("expired_token") => PollOutcome::Failed(
            "the login code expired before it was approved. Run `fallow cloud login` again."
                .to_owned(),
        ),
        _ => PollOutcome::Failed(redact_server_text(
            &failure_message("finish the login", status, &body),
            device_code,
        )),
    }
}

fn failure_message(operation: &str, status: u16, body: &str) -> String {
    let envelope = parse_error_envelope(body);
    let clean = envelope
        .message()
        .map(printable)
        .map(|message| message.trim().trim_end_matches('.').to_owned())
        .filter(|message| !message.is_empty());
    match clean {
        Some(message) => format!("failed to {operation} (HTTP {status}): {message}"),
        None => format!("failed to {operation} (HTTP {status})"),
    }
}

/// The machine name for the key: the flag, else the host name, else
/// `fallow-cli`. Control characters are removed and the name is cut to 64
/// characters, the cloud limit.
fn machine_name(explicit: Option<&str>) -> Result<String, String> {
    if let Some(name) = explicit {
        let cleaned = clean_machine_name(name);
        if cleaned.is_empty() {
            return Err("--machine-name must contain 1 to 64 printable characters".to_owned());
        }
        return Ok(cleaned);
    }
    let cleaned = clean_machine_name(&host_name().unwrap_or_default());
    Ok(if cleaned.is_empty() {
        FALLBACK_MACHINE_NAME.to_owned()
    } else {
        cleaned
    })
}

fn clean_machine_name(raw: &str) -> String {
    let printable: String = raw.chars().filter(|ch| !is_refused_in_name(*ch)).collect();
    let mut name = String::new();
    let mut units = 0;
    for ch in printable.trim().chars() {
        units += ch.len_utf16();
        if units > MAX_MACHINE_NAME_UNITS {
            break;
        }
        name.push(ch);
    }
    name.trim().to_owned()
}

/// The characters that Fallow Cloud refuses in a machine name: control
/// characters, zero-width and direction marks, line and paragraph separators,
/// bidi embeddings and isolates, and the byte order mark.
fn is_refused_in_name(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
        )
}

fn host_name() -> Option<String> {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(key)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
    }
    let output = std::process::Command::new("hostname").output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_name_strips_control_characters_and_caps_length() {
        assert_eq!(clean_machine_name("  box\u{7}\n "), "box");
        let long = "a".repeat(100);
        assert_eq!(
            clean_machine_name(&long).chars().count(),
            MAX_MACHINE_NAME_UNITS
        );
        assert!(machine_name(Some("\n\t")).is_err());
        assert_eq!(machine_name(Some("ci-box")).unwrap(), "ci-box");
    }

    #[test]
    fn machine_name_drops_what_the_cloud_refuses_and_counts_utf16_units() {
        assert_eq!(
            clean_machine_name("Bart\u{200B}'s\u{202E} Mac\u{FEFF}\u{2066}"),
            "Bart's Mac"
        );
        let emoji = clean_machine_name(&"\u{1F600}".repeat(64));
        assert_eq!(emoji.encode_utf16().count(), MAX_MACHINE_NAME_UNITS);
        assert_eq!(emoji.chars().count(), MAX_MACHINE_NAME_UNITS / 2);
    }

    #[test]
    fn an_owner_refusal_states_the_owner_rule_once() {
        let token: DeviceToken = serde_json::from_str(
            r#"{"licenseJwt":"jwt","apiKeyError":{"code":"owner_required","message":"Only an organization owner can create an API key. The CLI is signed in without one. Ask an owner to create a read-only key in Settings."}}"#,
        )
        .unwrap();
        assert!(token.api_key.is_none());
        let message = no_key_message(
            token.api_key_error.as_ref(),
            KeyType::Read,
            "at https://fallow.cloud/settings#api-keys",
        );
        assert_eq!(
            message.matches("organization owner").count(),
            1,
            "{message}"
        );
        assert!(!message.contains("signed in without one"), "{message}");
        assert!(message.contains("No key was stored"), "{message}");
        assert!(
            message.contains("https://fallow.cloud/settings#api-keys"),
            "{message}"
        );
        assert!(!message.contains("may not support"), "{message}");
    }

    #[test]
    fn a_key_refusal_names_the_cloud_reason() {
        let other = no_key_message(
            Some(&ApiKeyError {
                code: Some("acknowledgement_required".to_owned()),
                message: Some("Confirm the key in the dashboard.".to_owned()),
            }),
            KeyType::Read,
            "at https://fallow.cloud/settings#api-keys",
        );
        assert!(
            other.contains("Confirm the key in the dashboard"),
            "{other}"
        );
        assert!(!other.contains(".."), "{other}");
    }

    #[test]
    fn the_settings_link_follows_the_dashboard_on_the_api_host() {
        let production = "https://api.fallow.cloud";
        assert_eq!(
            settings_location(production, Some("https://fallow.cloud/device")),
            "at https://fallow.cloud/settings#api-keys"
        );
        assert_eq!(
            settings_location(
                "http://localhost:3000",
                Some("http://localhost:5173/device?x=1")
            ),
            "at http://localhost:5173/settings#api-keys"
        );
        assert_eq!(
            settings_location("http://[::1]:3000", Some("http://[::1]:5173/device")),
            "at http://[::1]:5173/settings#api-keys"
        );
        assert_eq!(
            settings_location(production, Some("https://fallow.cloud:8443/device")),
            "at https://fallow.cloud:8443/settings#api-keys"
        );
        assert_eq!(
            settings_location(production, Some("HTTPS://Fallow.Cloud/device")),
            "at https://Fallow.Cloud/settings#api-keys"
        );
    }

    #[test]
    fn printable_drops_terminal_escapes() {
        assert_eq!(
            printable("https://fallow.cloud/device\u{1b}[2J"),
            "https://fallow.cloud/device[2J"
        );
        assert_eq!(printable("safe\u{202E}spoof\u{200B}"), "safespoof");
        assert_eq!(printable("ABCD-EFGH"), "ABCD-EFGH");
    }

    #[test]
    fn a_cloud_cannot_point_the_settings_link_at_another_host() {
        let production = "https://api.fallow.cloud";
        let expected = "at https://fallow.cloud/settings#api-keys";
        for dashboard in [
            "https://fallow.cloud@evil.example/device",
            "https://evil.example\\@fallow.cloud/device",
            "https://evil.example/device",
            "http://fallow.cloud/device",
            "javascript://fallow.cloud/device",
            "device?next=https://fallow.cloud",
            "https://fallow .cloud/device",
            "https://fallow.cloud:\u{1b}[2J/device",
            "https://fallow.cloud:99999x/device",
            "https://fallow.cloud:/device",
            "https://[::1]junk/device",
            "",
        ] {
            assert_eq!(
                settings_location(production, Some(dashboard)),
                expected,
                "{dashboard}"
            );
        }
    }

    #[test]
    fn the_logout_location_follows_the_api_url() {
        assert_eq!(
            settings_location("https://api.staging.fallow.cloud", None),
            "at https://staging.fallow.cloud/settings#api-keys"
        );
        for base_url in [
            "http://localhost:3000",
            "https://api.fallow.cloud:8443",
            "https://api.fallow.cloud@evil.example",
            "http://api.fallow.cloud",
            "not a url",
        ] {
            assert_eq!(
                settings_location(base_url, None),
                DASHBOARD_SETTINGS_PAGE,
                "{base_url}"
            );
        }
    }

    #[test]
    fn orphan_and_owner_messages_use_the_given_location() {
        let hint = orphan_key_hint("fallow cloud login (ci-box)", DASHBOARD_SETTINGS_PAGE);
        assert!(
            hint.contains("\"fallow cloud login (ci-box)\" in the Fallow Cloud dashboard"),
            "{hint}"
        );
        let message = no_key_message(
            Some(&ApiKeyError {
                code: Some("owner_required".to_owned()),
                message: None,
            }),
            KeyType::Read,
            DASHBOARD_SETTINGS_PAGE,
        );
        assert!(message.contains("only an organization owner"), "{message}");
        assert!(message.contains(DASHBOARD_SETTINGS_PAGE), "{message}");
    }

    #[test]
    fn failure_message_names_the_cloud_message() {
        let message = failure_message(
            "start the login",
            429,
            r#"{"error":true,"message":"Too many requests","code":"rate_limited"}"#,
        );
        assert_eq!(
            message,
            "failed to start the login (HTTP 429): Too many requests"
        );
    }

    #[test]
    fn server_error_messages_strip_control_characters_and_fallback_when_empty() {
        let no_key = no_key_message(
            Some(&ApiKeyError {
                code: Some("other".to_owned()),
                message: Some("\u{1b}\n\t...".to_owned()),
            }),
            KeyType::Read,
            DASHBOARD_SETTINGS_PAGE,
        );
        assert!(!no_key.chars().any(char::is_control), "{no_key}");
        assert!(no_key.contains("the cloud gave no reason"), "{no_key}");

        let failed = failure_message(
            "start the login",
            500,
            r#"{"error":true,"message":"\u001b[2Jbad\r\n"}"#,
        );
        assert!(!failed.chars().any(char::is_control), "{failed}");
        assert_eq!(failed, "failed to start the login (HTTP 500): [2Jbad");

        let only_ctrl = failure_message(
            "start the login",
            500,
            r#"{"error":true,"message":"\u001b\t..."}"#,
        );
        assert_eq!(only_ctrl, "failed to start the login (HTTP 500)");
    }

    #[test]
    fn poll_for_key_handles_overflowing_expiry_and_zero_interval_without_panicking() {
        use std::io::{BufRead as _, BufReader, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            // Drain request headers and body before replying so Linux/Windows do not reset the socket.
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut head = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                head.push_str(&line);
                line.clear();
            }
            let body_len = head
                .lines()
                .find_map(|header| {
                    let (name, value) = header.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let mut body = vec![0; body_len];
            let _ = reader.read_exact(&mut body);
            let payload = r#"{"code":"expired_token"}"#;
            let reply = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
        });
        let base_url = format!("http://127.0.0.1:{port}");
        let agent = try_api_agent_with_timeout_for_url(&base_url, 5, 5).expect("agent");
        let start = DeviceStart {
            device_code: "dev_code".to_owned(),
            user_code: "ABCD-EFGH".to_owned(),
            verification_uri: format!("{base_url}/device"),
            expires_in: u64::MAX,
            interval: 0,
        };
        let Err(err) = poll_for_key(&agent, &base_url, &start, "hint") else {
            panic!("expired token should return error");
        };
        assert!(err.contains("expired"), "{err}");
        let _ = handle.join();
    }

    fn request(key_type: KeyType, key_name: Option<&str>) -> KeyRequest<'static> {
        KeyRequest {
            kind: key_type,
            name: key_name.map(str::to_owned),
            out: None,
        }
    }

    #[test]
    fn the_device_request_names_the_key_type_and_the_key_name() {
        for (key_type, wire) in [
            (KeyType::Read, "read"),
            (KeyType::Live, "live"),
            (KeyType::Ingest, "ingest"),
            (KeyType::ServerIngest, "server_ingest"),
        ] {
            assert_eq!(
                device_request_body("ci-box", &request(key_type, None)),
                json!({ "keyType": wire, "machineName": "ci-box" })
            );
            assert_eq!(
                device_request_body("ci-box", &request(key_type, Some("deploy"))),
                json!({ "keyType": wire, "machineName": "ci-box", "keyName": "deploy" })
            );
        }
    }

    #[test]
    fn the_revoke_hint_uses_the_name_that_the_cloud_gives_the_key() {
        assert_eq!(
            request(KeyType::Read, None).cloud_key_name("ci-box"),
            "fallow cloud login (ci-box)"
        );
        assert_eq!(
            request(KeyType::ServerIngest, None).cloud_key_name("ci-box"),
            "fallow cloud login (ci-box, server_ingest)"
        );
        assert_eq!(
            request(KeyType::Live, Some("deploy")).cloud_key_name("ci-box"),
            "deploy (fallow cloud login, live)"
        );
    }

    #[test]
    fn a_key_name_must_fit_the_cloud_limits() {
        assert_eq!(key_name("  deploy ").unwrap(), "deploy");
        assert_eq!(key_name("two  words").unwrap(), "two words");
        assert!(key_name("   ").is_err());
        assert!(key_name("de\u{7}ploy").is_err());
        assert!(key_name(&"a".repeat(64)).is_ok());
        assert!(key_name(&"a".repeat(65)).is_err());
        assert!(key_name(&"\u{1F600}".repeat(33)).is_err());
    }

    #[test]
    fn only_a_read_key_may_go_to_the_credential_store() {
        for key_type in [KeyType::Live, KeyType::Ingest, KeyType::ServerIngest] {
            let args = LoginArgs {
                key_type,
                ..LoginArgs::default()
            };
            let Err(message) = key_request(&args) else {
                panic!("{key_type:?} without --key-out must fail");
            };
            assert!(message.contains("--key-out"), "{message}");
        }
        assert!(key_request(&LoginArgs::default()).is_ok());
    }

    #[test]
    fn the_key_file_is_new_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.key");
        let mut reserved = ReservedKeyFile::create(&path).unwrap();
        let again = ReservedKeyFile::create(&path).err().unwrap();
        assert!(again.contains("already exists"), "{again}");
        reserved.write("fallow_live_k1_x").unwrap();
        drop(reserved);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "fallow_live_k1_x\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let missing = dir.path().join("missing/live.key");
        assert!(ReservedKeyFile::create(&missing).is_err());
    }

    #[test]
    fn a_login_without_a_key_removes_the_reserved_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.key");
        drop(ReservedKeyFile::create(&path).unwrap());
        assert!(!path.exists());
    }

    fn issued(key: &str, prefix: Option<&str>, key_type: Option<&str>) -> IssuedKey {
        IssuedKey {
            key: key.to_owned(),
            prefix: prefix.map(str::to_owned),
            key_type: key_type.map(str::to_owned),
            name: None,
        }
    }

    #[test]
    fn the_json_report_names_the_store_and_never_holds_the_key() {
        let key = "fallow_live_k1_fromlogin";
        let issued = issued(key, Some("fallow_live_k1_fro"), Some("live"));
        let base_url = "https://api.fallow.cloud";
        let to_file = login_report(
            &issued,
            KeyType::Live,
            SavedTo::KeyOut(Path::new("live.key")),
            base_url,
        );
        assert_eq!(to_file.key_type, "live");
        assert_eq!(to_file.store, "key_out");
        assert_eq!(to_file.key_out.as_deref(), Some("live.key"));
        let text = json!(to_file).to_string();
        assert!(!text.contains(key), "{text}");

        for (source, store) in [
            (KeySource::Keychain, "keychain"),
            (KeySource::CredentialsFile, "credentials_file"),
        ] {
            let stored = login_report(&issued, KeyType::Live, SavedTo::Store(source), base_url);
            assert_eq!(stored.store, store);
            assert_eq!(stored.key_out, None);
        }
    }

    #[test]
    fn a_key_of_another_type_is_refused() {
        let live = issued("fallow_live_k1_secret", None, Some("live"));
        assert!(check_issued_type(&live, KeyType::Live).is_ok());
        assert!(check_issued_type(&live, KeyType::Ingest).is_err());
        let mislabeled = issued("fallow_live_k1_secret", None, Some("ingest"));
        assert!(check_issued_type(&mislabeled, KeyType::Live).is_err());
        let untyped = issued("fallow_pub_k1_secret", None, None);
        assert!(check_issued_type(&untyped, KeyType::Ingest).is_ok());
    }

    #[test]
    fn the_shown_prefix_never_holds_the_key() {
        let key = "fallow_live_k1_0123456789abcdef";
        assert_eq!(
            shown_prefix(
                &issued(key, Some("fallow_live_k1_012"), None),
                KeyType::Live
            ),
            "fallow_live_k1_012"
        );
        for prefix in [
            Some(key),
            Some("fallow_live_k1_0123456789"),
            Some("other"),
            None,
        ] {
            assert_eq!(
                shown_prefix(&issued(key, prefix, None), KeyType::Live),
                "fallow_live_k1_",
                "{prefix:?}"
            );
        }
    }

    #[test]
    fn verification_uri_validation_accepts_matching_hosts_and_loopback() {
        let production = "https://api.fallow.cloud";
        assert_eq!(
            validate_verification_uri(production, "https://fallow.cloud/device").unwrap(),
            "https://fallow.cloud/device"
        );
        assert_eq!(
            validate_verification_uri(production, "https://api.fallow.cloud/device").unwrap(),
            "https://api.fallow.cloud/device"
        );
        assert_eq!(
            validate_verification_uri("http://localhost:3000", "http://localhost:5173/device")
                .unwrap(),
            "http://localhost:5173/device"
        );
        assert_eq!(
            validate_verification_uri("http://127.0.0.1:3000", "http://localhost:5173/device")
                .unwrap(),
            "http://localhost:5173/device"
        );
        assert_eq!(
            validate_verification_uri("http://[::1]:3000", "http://[::1]:5173/device").unwrap(),
            "http://[::1]:5173/device"
        );
    }

    #[test]
    fn verification_uri_validation_rejects_untrusted_or_malformed_urls() {
        let production = "https://api.fallow.cloud";
        for bad in [
            "javascript://fallow.cloud/device",
            "file:///etc/passwd",
            "https://fallow.cloud@evil.example/device",
            "http://fallow.cloud/device",
            "https://evil.example/device",
            "https://fallow.cloud/device\u{1b}[2J",
            "https://fallow.cloud/device extra",
            "https://fallow.cloud/device\\evil",
            "https://evil.example\\@fallow.cloud/device",
            "https://fallow.cloud:99999/device",
            "",
        ] {
            assert!(
                validate_verification_uri(production, bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(
            validate_verification_uri("http://localhost:3000", "http://localhost:99999/device")
                .is_err()
        );
    }

    #[test]
    fn login_prompt_suppresses_progress_line_under_quiet() {
        let normal = login_prompt_lines(
            "https://fallow.cloud/device",
            "ABCD-EFGH",
            KeyType::Read,
            "devbox",
            false,
        );
        assert_eq!(normal.len(), 2);
        assert!(normal[0].contains("https://fallow.cloud/device"));
        assert!(normal[0].contains("ABCD-EFGH"));
        assert!(normal[1].contains("Waiting for approval"));

        let quiet = login_prompt_lines(
            "https://fallow.cloud/device",
            "ABCD-EFGH",
            KeyType::Read,
            "devbox",
            true,
        );
        assert_eq!(quiet.len(), 1);
        assert!(quiet[0].contains("https://fallow.cloud/device"));
        assert!(quiet[0].contains("ABCD-EFGH"));
    }

    #[test]
    fn prepare_login_rejects_invalid_api_url_before_touching_key_out() {
        let dir = tempfile::tempdir().expect("tempdir");
        let existing = dir.path().join("keep.key");
        std::fs::write(&existing, "existing-secret\n").expect("seed key");
        let args = LoginArgs {
            api_url: Some("http://api.fallow.cloud".to_owned()),
            key_out: Some(existing.clone()),
            ..LoginArgs::default()
        };
        let Err(message) = prepare_login(&args) else {
            panic!("invalid API URL must fail before key_request");
        };
        assert!(
            message.contains("plain http:// is allowed only for loopback"),
            "expected origin error before --key-out check, got: {message}"
        );
        assert_eq!(
            std::fs::read_to_string(&existing).expect("existing key untouched"),
            "existing-secret\n"
        );
    }
}
