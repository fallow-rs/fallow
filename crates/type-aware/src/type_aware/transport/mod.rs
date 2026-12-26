//! Backend-neutral protocol for the opt-in type-aware analysis pass.

mod discovery;
mod process;
mod session;
mod session_pool;
#[cfg(test)]
mod setup_store_tests;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use fallow_types::envelope::TypeAwareMeta;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::manifest::{
    BACKEND_ENV, BackendSpec, RUN_EXTERNAL_CODE_ENV, SESSION_ENVELOPE_TYPES,
    SIDECAR_PACKAGE as SIDECAR_BINARY, STATUS_OPERATION,
    WIRE_PROTOCOL_VERSION as TYPE_AWARE_PROTOCOL_VERSION, run_external_code_from_env,
    selected_backend,
};
#[cfg(windows)]
use discovery::canonical_sidecar_path;
#[cfg(test)]
use discovery::discover_type_aware_sidecar_from;
#[cfg(all(test, unix))]
use discovery::find_installed_sidecar;
pub use discovery::protocol_mismatch_hint;
use discovery::{
    canonicalize_root, discover_type_aware_sidecar, discover_type_aware_sidecar_with_source,
    non_empty_env,
};
#[cfg(all(test, windows))]
use process::sidecar_command_with_script;
use process::{
    SidecarTimeout, join_sidecar_worker, read_bounded_stream, run_sidecar_json, sidecar_command,
};
#[cfg(test)]
use process::{bounded_text, sanitize_search_path};
#[cfg(all(test, unix))]
use session::TypeAwareSessionProcess;
pub use session::{TypeAwareFileChanges, TypeAwareSession};
pub use session_pool::{WarmTypeAwarePool, WarmTypeAwarePoolLimits, install_session_pool};

const SIDECAR_SCRIPT_ENV: &str = "FALLOW_TYPE_AWARE_SCRIPT";
const SIDECAR_TIMEOUT_ENV: &str = "FALLOW_TYPE_AWARE_TIMEOUT_SECS";
const DEFAULT_SIDECAR_TIMEOUT_SECS: u64 = 120;
pub(in crate::type_aware) const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEMANTIC_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = MAX_STDERR_CHARS * 4;
const MAX_STDERR_CHARS: usize = 4_096;
static NEXT_ACTIVE_SIDECAR_ID: AtomicU64 = AtomicU64::new(1);
static SIDECAR_TERMINATION_EPOCH: AtomicU64 = AtomicU64::new(0);
static CLI_RUN_EXTERNAL_CODE: AtomicBool = AtomicBool::new(false);
static ACTIVE_SIDECARS: OnceLock<Mutex<BTreeMap<u64, fallow_process::ProcessTreeTerminator>>> =
    OnceLock::new();

/// Set the process-level CLI override for external TypeScript content mappers
/// (`--type-aware-run-external-code`). Defaults to `false`.
pub fn set_run_external_code(enabled: bool) {
    CLI_RUN_EXTERNAL_CODE.store(enabled, Ordering::SeqCst);
}

/// Resolve whether external TypeScript content mappers are enabled for this
/// process, combining `--type-aware-run-external-code` and
/// `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE`.
///
/// # Errors
///
/// Returns an error when `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` is set to an
/// invalid or non-UTF-8 value.
pub fn effective_run_external_code() -> Result<bool, String> {
    let env_enabled = run_external_code_from_env()?;
    Ok(CLI_RUN_EXTERNAL_CODE.load(Ordering::SeqCst) || env_enabled)
}

fn active_sidecars() -> &'static Mutex<BTreeMap<u64, fallow_process::ProcessTreeTerminator>> {
    ACTIVE_SIDECARS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Wall clock allowed for one sidecar request, overridable with
/// `FALLOW_TYPE_AWARE_TIMEOUT_SECS`.
///
/// The cost of a semantic query is a whole-program scan, so the ceiling that
/// suits a typical project is not the ceiling a very large TypeScript program
/// needs, especially on Windows where the sidecar transport is a named pipe.
fn sidecar_timeout() -> Duration {
    sidecar_timeout_from(non_empty_env(SIDECAR_TIMEOUT_ENV).as_deref())
}

/// Parse a raw `FALLOW_TYPE_AWARE_TIMEOUT_SECS` value, falling back to the
/// default for absent, zero, or non-numeric input. Pure so the parsing branches
/// stay testable without mutating the process env.
fn sidecar_timeout_from(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.parse::<u64>().ok().filter(|&secs| secs > 0))
        .map_or(
            Duration::from_secs(DEFAULT_SIDECAR_TIMEOUT_SECS),
            Duration::from_secs,
        )
}

/// Terminate every active type-aware sidecar started by this process.
///
/// Editor shutdown uses this targeted registry so an in-flight semantic query
/// stops promptly without affecting unrelated subprocesses.
pub fn terminate_active_type_aware_sidecars() {
    SIDECAR_TERMINATION_EPOCH.fetch_add(1, Ordering::SeqCst);
    let terminators = active_sidecars()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for terminator in terminators {
        let _ = terminator.terminate();
    }
}

struct ActiveSidecarGuard {
    id: u64,
}

impl ActiveSidecarGuard {
    fn register(terminator: fallow_process::ProcessTreeTerminator) -> Self {
        let id = NEXT_ACTIVE_SIDECAR_ID.fetch_add(1, Ordering::SeqCst);
        active_sidecars()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, terminator);
        Self { id }
    }
}

impl Drop for ActiveSidecarGuard {
    fn drop(&mut self) {
        active_sidecars()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.id);
    }
}

/// Semantic-companion availability report produced by [`status`].
#[derive(Debug, Clone, Serialize)]
pub struct TypeAwareStatus {
    /// True only when the companion was found, its wire protocol version
    /// equals the one this fallow build speaks, and its backend version is in
    /// the supported range of the selected backend.
    pub available: bool,
    /// How the companion binary was located: `installed-sibling`,
    /// `setup-directory`, `environment-override`, or a wrapper marker such as
    /// `npm-wrapper`; `None` when discovery failed.
    pub discovery_source: Option<&'static str>,
    /// Discovered companion binary path; `None` when discovery failed.
    #[serde(serialize_with = "fallow_types::serde_path::serialize_option")]
    pub companion_path: Option<PathBuf>,
    /// `fallow-type-aware` package version the companion reported.
    pub package_version: Option<String>,
    /// Protocol version: the companion's when it answered, otherwise the
    /// version this fallow build speaks.
    pub protocol_version: u32,
    /// Type-checker backend family the companion reported.
    pub backend_family: Option<String>,
    /// Type-checker backend version the companion reported.
    pub backend_version: Option<String>,
    /// Remediation instruction when the companion is unavailable or
    /// mismatched; `None` when `available` is true.
    pub remediation: Option<String>,
}

#[derive(Serialize)]
struct StatusRequest {
    protocol_version: u32,
    operation: &'static str,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusResponse {
    package_version: String,
    protocol_version: u32,
    backend_family: String,
    backend_version: String,
}

/// A companion of another Fallow release stays usable while it speaks the same
/// wire protocol, so a Fallow upgrade does not need a new companion until the
/// protocol changes.
fn status_response_is_usable(response: &StatusResponse, backend: BackendSpec) -> bool {
    response.protocol_version == TYPE_AWARE_PROTOCOL_VERSION
        && response.backend_family == backend.family
        && backend.supports(&response.backend_version)
}

/// Names the mismatch that made a status response unusable. A backend outside
/// its supported range needs another backend install, not another companion.
fn status_mismatch_remediation(response: &StatusResponse, backend: BackendSpec) -> String {
    if response.protocol_version == TYPE_AWARE_PROTOCOL_VERSION
        && response.backend_family == backend.family
    {
        return format!(
            "The {} backend {} is outside the supported range {}. Install a supported version, for example {}@{}",
            backend.family,
            response.backend_version,
            backend.range(),
            backend.package,
            backend.version
        );
    }
    format!(
        "The companion speaks type-aware protocol {}, but Fallow {} speaks protocol {TYPE_AWARE_PROTOCOL_VERSION}. {}",
        response.protocol_version,
        env!("CARGO_PKG_VERSION"),
        discovery::protocol_mismatch_hint()
    )
}

/// Marker set alongside `FALLOW_TYPE_AWARE_BIN` by fallow's own launchers
/// (npm CLI launcher, Node-API loader, GitHub Action) when they wire a
/// version-matched companion themselves. Distinguishes tooling-provided wiring
/// from a user-set override in status output.
const SIDECAR_SOURCE_ENV: &str = "FALLOW_TYPE_AWARE_BIN_SOURCE";
const WRAPPER_SOURCES: &[&str] = &["npm-wrapper", "github-action"];

fn discovery_source_label(
    override_set: bool,
    source_marker: Option<&str>,
    from_setup_directory: bool,
) -> &'static str {
    if from_setup_directory {
        return fallow_engine::type_aware_setup::SETUP_DIRECTORY_SOURCE;
    }
    if !override_set {
        return "installed-sibling";
    }
    source_marker
        .and_then(|marker| WRAPPER_SOURCES.iter().find(|known| **known == marker))
        .map_or("environment-override", |known| known)
}

fn unavailable_status(
    discovery_source: &'static str,
    sidecar: PathBuf,
    remediation: String,
) -> TypeAwareStatus {
    TypeAwareStatus {
        available: false,
        discovery_source: Some(discovery_source),
        companion_path: Some(sidecar),
        package_version: None,
        protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
        backend_family: None,
        backend_version: None,
        remediation: Some(remediation),
    }
}

/// Inspect the optional semantic companion without loading or analyzing a
/// TypeScript project.
pub fn status(root: &Path) -> TypeAwareStatus {
    let override_set = non_empty_env("FALLOW_TYPE_AWARE_BIN").is_some();
    let source_marker = non_empty_env(SIDECAR_SOURCE_ENV);
    let (sidecar, discovery_source) = match discover_type_aware_sidecar_with_source(root) {
        Ok(found) => (
            found.path,
            discovery_source_label(
                override_set,
                source_marker.as_deref(),
                found.from_setup_directory,
            ),
        ),
        Err(error) => {
            let discovery_source =
                discovery_source_label(override_set, source_marker.as_deref(), false);
            // Both the sibling and wrapper paths are installation problems the
            // npm package fixes; only a user-set override keeps the raw error.
            let remediation = if discovery_source == "environment-override" {
                error.message
            } else {
                let current_exe = std::env::current_exe().ok();
                discovery::missing_sidecar_install_hint(Some(root), current_exe.as_deref())
            };
            return TypeAwareStatus {
                available: false,
                discovery_source: None,
                companion_path: None,
                package_version: None,
                protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
                backend_family: None,
                backend_version: None,
                remediation: Some(remediation),
            };
        }
    };
    let backend = match selected_backend() {
        Ok(backend) => backend,
        Err(error) => return unavailable_status(discovery_source, sidecar, error),
    };
    if let Err(error) = effective_run_external_code() {
        return unavailable_status(discovery_source, sidecar, error);
    }
    let request = StatusRequest {
        protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
        operation: STATUS_OPERATION,
    };
    match run_sidecar_json::<_, StatusResponse>(
        &sidecar,
        root,
        &request,
        sidecar_timeout(),
        MAX_RESPONSE_BYTES,
        false,
    ) {
        Ok(response) if status_response_is_usable(&response, backend) => TypeAwareStatus {
            available: true,
            discovery_source: Some(discovery_source),
            companion_path: Some(sidecar),
            package_version: Some(response.package_version),
            protocol_version: response.protocol_version,
            backend_family: Some(response.backend_family),
            backend_version: Some(response.backend_version),
            remediation: None,
        },
        Ok(response) => {
            let remediation = status_mismatch_remediation(&response, backend);
            TypeAwareStatus {
                available: false,
                discovery_source: Some(discovery_source),
                companion_path: Some(sidecar),
                package_version: Some(response.package_version),
                protocol_version: response.protocol_version,
                backend_family: Some(response.backend_family),
                backend_version: Some(response.backend_version),
                remediation: Some(remediation),
            }
        }
        Err(error) => unavailable_status(discovery_source, sidecar, error),
    }
}

/// Check whether the trusted type-aware companion can be discovered without
/// starting it or reading project source.
///
/// # Errors
///
/// Returns the same actionable discovery error used by [`status`] when no
/// trusted companion file is available.
pub fn discover_companion(root: &Path) -> Result<(), String> {
    discover_type_aware_sidecar(root)
        .map(|_| ())
        .map_err(|error| error.message)
}

/// Result of a completed type-aware pass.
#[derive(Debug)]
pub struct TypeAwareOutcome {
    /// Pass metadata merged into output envelope `meta` sections.
    pub meta: TypeAwareMeta,
    /// Non-fatal warnings surfaced to the caller alongside the results.
    pub warnings: Vec<String>,
}

/// Type-aware transport failure; the message is the full description.
#[derive(Debug)]
pub struct TypeAwareError {
    message: String,
    sidecar_not_found: bool,
}

impl TypeAwareError {
    /// True when discovery found no sidecar file, so the pass never started.
    ///
    /// False for a sidecar that started and then failed, timed out, or
    /// returned an invalid response.
    #[must_use]
    pub const fn is_sidecar_not_found(&self) -> bool {
        self.sidecar_not_found
    }
}

impl std::fmt::Display for TypeAwareError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for TypeAwareError {}

impl From<String> for TypeAwareError {
    fn from(message: String) -> Self {
        Self {
            message,
            sidecar_not_found: false,
        }
    }
}

impl From<discovery::DiscoveryError> for TypeAwareError {
    fn from(error: discovery::DiscoveryError) -> Self {
        Self {
            message: error.message,
            sidecar_not_found: error.not_found,
        }
    }
}

/// The compiler package directories of the companion that a semantic
/// request for `root` runs. The companion reads the library files of the
/// compiler there, also when it is installed outside the project. The list
/// is empty when no companion or no compiler package is found.
pub(in crate::type_aware) fn companion_compiler_dirs(root: &Path) -> Vec<PathBuf> {
    let (Ok(backend), Ok(sidecar)) = (selected_backend(), discover_type_aware_sidecar(root)) else {
        return Vec::new();
    };
    let module = process::sidecar_script().unwrap_or(sidecar);
    discovery::companion_compiler_dirs(&module, backend.package)
}

/// [`discovery::companion_compiler_dirs`] for a test.
#[cfg(test)]
pub(in crate::type_aware) fn compiler_dirs_of(sidecar: &Path, package: &str) -> Vec<PathBuf> {
    discovery::companion_compiler_dirs(sidecar, package)
}

pub fn run_semantic_request<Request, Response>(
    root: &Path,
    request: &Request,
) -> Result<Response, TypeAwareError>
where
    Request: Serialize + ?Sized,
    Response: DeserializeOwned,
{
    selected_backend()?;
    let run_external_code = effective_run_external_code()?;
    let root = canonicalize_root(root)?;
    let sidecar = discover_type_aware_sidecar(&root)?;
    run_semantic_request_with_sidecar(&sidecar, &root, run_external_code, request)
}

fn run_semantic_request_with_sidecar<Request, Response>(
    sidecar: &Path,
    root: &Path,
    run_external_code: bool,
    request: &Request,
) -> Result<Response, TypeAwareError>
where
    Request: Serialize + ?Sized,
    Response: DeserializeOwned,
{
    run_sidecar_json(
        sidecar,
        root,
        request,
        sidecar_timeout(),
        MAX_SEMANTIC_RESPONSE_BYTES,
        run_external_code,
    )
    .map_err(TypeAwareError::from)
}

/// Execute a `semantic-queries` request through the installed warm session pool
/// when available and not targeting an ephemeral audit base snapshot worktree.
/// Returns `(response, from_pool)` so callers can normalize session-only fields
/// for one-shot parity.
pub(in crate::type_aware) fn run_pooled_semantic_request<Request, Response>(
    root: &Path,
    request: &Request,
) -> Result<(Response, bool), TypeAwareError>
where
    Request: Serialize + ?Sized,
    Response: DeserializeOwned,
{
    selected_backend()?;
    let run_external_code = effective_run_external_code()?;
    let root = canonicalize_root(root)?;
    let sidecar = discover_type_aware_sidecar(&root)?;
    run_pooled_semantic_request_with_sidecar(&sidecar, &root, run_external_code, request)
}

fn run_pooled_semantic_request_with_sidecar<Request, Response>(
    sidecar: &Path,
    root: &Path,
    run_external_code: bool,
    request: &Request,
) -> Result<(Response, bool), TypeAwareError>
where
    Request: Serialize + ?Sized,
    Response: DeserializeOwned,
{
    // External content mappers can read extensions outside SOURCE_EXTENSIONS
    // or execute local JS mappers whose edits do not trigger warm-pool
    // invalidation, so always run a fresh one-shot sidecar when enabled.
    if !run_external_code
        && fallow_config::snapshot_checkout(root).is_none()
        && let Some(pool) = session_pool::installed()
    {
        let response = pool.run_semantic_request(root, sidecar, run_external_code, request)?;
        return Ok((response, true));
    }
    let response = run_semantic_request_with_sidecar(sidecar, root, run_external_code, request)?;
    Ok((response, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    static SIDECAR_LIFECYCLE_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn lock_sidecar_lifecycle_tests() -> std::sync::MutexGuard<'static, ()> {
        SIDECAR_LIFECYCLE_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    #[test]
    fn status_remediation_names_the_backend_range_for_an_unsupported_backend() {
        let backend = selected_backend().expect("default backend");
        let mut response = StatusResponse {
            package_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
            backend_family: backend.family.to_string(),
            backend_version: "6.0.3".to_string(),
        };
        let remediation = status_mismatch_remediation(&response, backend);
        assert!(remediation.contains("6.0.3"), "{remediation}");
        assert!(remediation.contains(&backend.range()), "{remediation}");
        assert!(
            remediation.contains(&format!("{}@{}", backend.package, backend.version)),
            "{remediation}"
        );

        response.protocol_version += 1;
        assert!(
            status_mismatch_remediation(&response, backend)
                .contains("fallow setup type-aware setup"),
            "a protocol mismatch names the companion install"
        );
    }

    #[test]
    fn status_accepts_a_companion_of_another_release_with_the_same_protocol() {
        let backend = selected_backend().expect("default backend");
        let mut response = StatusResponse {
            package_version: "0.0.1".to_string(),
            protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
            backend_family: backend.family.to_string(),
            backend_version: backend.version.to_string(),
        };
        assert!(status_response_is_usable(&response, backend));
        response.protocol_version += 1;
        assert!(!status_response_is_usable(&response, backend));
        let remediation = status_mismatch_remediation(&response, backend);
        assert!(
            remediation.contains("fallow setup type-aware setup"),
            "{remediation}"
        );
    }

    #[test]
    fn sidecar_timeout_honors_a_valid_override_and_falls_back_otherwise() {
        let default = Duration::from_secs(DEFAULT_SIDECAR_TIMEOUT_SECS);
        assert_eq!(sidecar_timeout_from(Some("600")), Duration::from_mins(10));
        assert_eq!(sidecar_timeout_from(None), default);
        // Zero would mean "no time at all"; treat it as unset, like the other
        // timeout overrides in this repository.
        assert_eq!(sidecar_timeout_from(Some("0")), default);
        assert_eq!(sidecar_timeout_from(Some("not-a-number")), default);
        assert_eq!(sidecar_timeout_from(Some("-30")), default);
    }

    #[test]
    fn discovery_source_labels_each_resolution_path() {
        assert_eq!(
            discovery_source_label(false, None, false),
            "installed-sibling"
        );
        // A stale wrapper marker without an override must not relabel siblings.
        assert_eq!(
            discovery_source_label(false, Some("npm-wrapper"), false),
            "installed-sibling"
        );
        assert_eq!(
            discovery_source_label(true, None, false),
            "environment-override"
        );
        assert_eq!(
            discovery_source_label(true, Some("npm-wrapper"), false),
            "npm-wrapper"
        );
        assert_eq!(
            discovery_source_label(true, Some("github-action"), false),
            "github-action"
        );
        // Unrecognized marker values never leak into the reported taxonomy.
        assert_eq!(
            discovery_source_label(true, Some("custom-marker"), false),
            "environment-override"
        );
        assert_eq!(discovery_source_label(false, None, true), "setup-directory");
    }

    #[test]
    fn invalid_explicit_sidecar_override_does_not_fall_back_to_sibling() {
        let install = tempfile::tempdir().expect("temporary install directory");
        let executable = install.path().join("fallow");
        let sibling = install.path().join(SIDECAR_BINARY);
        std::fs::write(&executable, []).expect("write fallow executable fixture");
        std::fs::write(&sibling, []).expect("write sibling sidecar fixture");
        let missing = install.path().join("missing-sidecar");

        let error = discover_type_aware_sidecar_from(
            missing.to_str(),
            Some(executable.as_path()),
            None,
            None,
        )
        .expect_err("invalid explicit override must not fall back");

        assert!(
            error.not_found,
            "a missing override file is a missing sidecar"
        );
        let error = error.message;
        assert!(error.contains("FALLOW_TYPE_AWARE_BIN is set"));
        assert!(error.contains("Point it at a trusted fallow-type-aware executable"));
    }

    #[test]
    fn discovery_checks_the_override_then_the_sibling_then_the_setup_directory() {
        use super::setup_store_tests::write_install;

        let store = tempfile::tempdir().expect("temporary setup directory");
        let installed = write_install(
            store.path(),
            env!("CARGO_PKG_VERSION"),
            TYPE_AWARE_PROTOCOL_VERSION,
        );
        let from_store =
            dunce::canonicalize(installed.join(SIDECAR_BINARY)).expect("canonical setup companion");

        let bare = tempfile::tempdir().expect("directory without a sibling");
        let lone_executable = bare.path().join("fallow");
        std::fs::write(&lone_executable, []).expect("write fallow executable fixture");
        let found = discover_type_aware_sidecar_from(
            None,
            Some(lone_executable.as_path()),
            Some(store.path()),
            None,
        )
        .expect("the setup directory is the last step");
        assert_eq!(found.path, from_store);
        assert!(found.from_setup_directory);

        let install = tempfile::tempdir().expect("temporary install directory");
        let executable = install.path().join("fallow");
        let sibling = install.path().join(SIDECAR_BINARY);
        std::fs::write(&executable, []).expect("write fallow executable fixture");
        std::fs::write(&sibling, []).expect("write sibling sidecar fixture");
        let found = discover_type_aware_sidecar_from(
            None,
            Some(executable.as_path()),
            Some(store.path()),
            None,
        )
        .expect("the sibling wins over the setup directory");
        assert_eq!(
            found.path,
            dunce::canonicalize(&sibling).expect("canonical sibling")
        );
        assert!(!found.from_setup_directory);

        let override_dir = tempfile::tempdir().expect("temporary override directory");
        let override_sidecar = override_dir.path().join("custom-sidecar");
        std::fs::write(&override_sidecar, []).expect("write override sidecar fixture");
        let found = discover_type_aware_sidecar_from(
            override_sidecar.to_str(),
            Some(executable.as_path()),
            Some(store.path()),
            None,
        )
        .expect("the override wins over every other location");
        assert_eq!(
            found.path,
            dunce::canonicalize(&override_sidecar).expect("canonical override")
        );

        let missing = bare.path().join("missing");
        let error = discover_type_aware_sidecar_from(
            missing.to_str(),
            Some(lone_executable.as_path()),
            Some(store.path()),
            None,
        )
        .expect_err("a broken override never falls back to the setup directory");
        assert!(error.message.contains("FALLOW_TYPE_AWARE_BIN is set"));
    }

    #[cfg(unix)]
    #[test]
    fn installed_sibling_discovery_rejects_symlinks() {
        use std::os::unix::fs::symlink;

        let install = tempfile::tempdir().expect("temporary install directory");
        let executable = install.path().join("fallow");
        std::fs::write(&executable, []).expect("write fallow executable fixture");

        let outside = tempfile::tempdir().expect("temporary external directory");
        let external_sidecar = outside.path().join(SIDECAR_BINARY);
        std::fs::write(&external_sidecar, []).expect("write external sidecar fixture");
        symlink(&external_sidecar, install.path().join(SIDECAR_BINARY))
            .expect("create sibling symlink fixture");

        assert!(find_installed_sidecar(&executable).is_none());
    }

    /// A Homebrew, `cargo install`, or release-archive binary has no npm
    /// launcher, so the npm-only commands cannot help (fallow-rs/fallow#4609).
    #[test]
    fn a_binary_outside_node_modules_gets_the_standalone_hint() {
        let install = tempfile::tempdir().expect("temporary install directory");
        let executable = install.path().join("fallow");
        std::fs::write(&executable, []).expect("write fallow executable fixture");

        // A project-local companion stays outside the trust boundary.
        let project = tempfile::tempdir().expect("temporary project directory");
        let project_bin = project.path().join("node_modules").join(".bin");
        std::fs::create_dir_all(&project_bin).expect("create project bin directory");
        std::fs::write(project_bin.join(SIDECAR_BINARY), [])
            .expect("write project-local sidecar fixture");

        let error = discover_type_aware_sidecar_from(
            None,
            Some(executable.as_path()),
            None,
            Some(project.path()),
        )
        .expect_err("no trusted companion is installed")
        .message;

        assert!(error.contains("is not the npm install"), "{error}");
        assert_eq!(
            error.contains("`fallow setup type-aware setup`"),
            !cfg!(windows),
            "{error}"
        );
        assert!(!error.contains("devDependency"), "{error}");
        assert!(!error.contains("npx -p"), "{error}");
    }

    #[test]
    fn the_windows_search_text_names_no_setup_directory() {
        assert!(!discovery::searched_locations(true).contains("type-aware setup"));
        assert!(
            discovery::searched_locations(false)
                .contains("`fallow setup type-aware setup` directory")
        );
    }

    #[test]
    fn the_unix_standalone_hint_names_the_setup_command() {
        let hint = discovery::standalone_install_hint(false);
        for text in [
            "Run `fallow setup type-aware setup`",
            "Node.js 20 or later on PATH",
            "FALLOW_TYPE_AWARE_BIN",
        ] {
            assert!(hint.contains(text), "{text}\n{hint}");
        }
        assert!(!hint.contains("npm prefix --global"), "{hint}");
    }

    /// The npm launcher starts the companion through Node with a script path
    /// on Windows, so the hint names no unproven `.cmd` override there.
    #[test]
    fn the_windows_standalone_hint_names_only_the_npm_install() {
        let version = env!("CARGO_PKG_VERSION");
        let hint = discovery::standalone_install_hint(true);
        assert!(
            hint.contains(&format!(
                "`npm install --global fallow@{version} fallow-type-aware@{version}`"
            )),
            "{hint}"
        );
        assert!(!hint.contains("FALLOW_TYPE_AWARE_BIN"), "{hint}");
        assert!(!hint.contains(".cmd"), "{hint}");
    }

    #[test]
    fn does_not_discover_project_local_or_path_sidecars() {
        let install = tempfile::tempdir().expect("temporary install directory");
        let package_dir = install
            .path()
            .join("node_modules")
            .join("@fallow-cli")
            .join("darwin-arm64");
        std::fs::create_dir_all(&package_dir).expect("create npm package directory");
        let executable = package_dir.join("fallow");
        std::fs::write(&executable, []).expect("write fallow executable fixture");

        let project = tempfile::tempdir().expect("temporary project directory");
        let project_sidecar = project
            .path()
            .join("node_modules")
            .join(".bin")
            .join(SIDECAR_BINARY);
        std::fs::create_dir_all(project_sidecar.parent().expect("project bin directory"))
            .expect("create project bin directory");
        std::fs::write(&project_sidecar, []).expect("write project-local sidecar fixture");

        let path_dir = tempfile::tempdir().expect("temporary PATH directory");
        std::fs::write(path_dir.path().join(SIDECAR_BINARY), [])
            .expect("write PATH sidecar fixture");

        let error = discover_type_aware_sidecar_from(None, Some(executable.as_path()), None, None)
            .expect_err("untrusted discovery locations must be ignored");
        assert!(error.not_found, "no sibling sidecar is a missing sidecar");
        let error = error.message;

        assert!(error.contains("next to the active Fallow executable"));
        assert!(error.contains("does not search project node_modules or PATH"));
        let version = env!("CARGO_PKG_VERSION");
        for command in [
            format!("npm install --save-dev fallow-type-aware@{version}"),
            format!("npm install --global fallow-type-aware@{version}"),
            format!("npx -p fallow@{version} -p fallow-type-aware@{version} fallow"),
        ] {
            assert!(error.contains(&command), "{command}");
        }
    }

    /// The root that the test process of
    /// [`the_compiler_dirs_belong_to_the_companion_of_the_npm_launcher`] gets.
    const LAUNCHED_ROOT_ENV: &str = "FALLOW_TEST_LAUNCHED_ROOT";

    /// The npm launcher names the companion module in `FALLOW_TYPE_AWARE_BIN`.
    /// On Windows it names `node.exe` there and the module in
    /// `FALLOW_TYPE_AWARE_SCRIPT`. The test starts itself again, because the
    /// environment of a running test process cannot change.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn the_compiler_dirs_belong_to_the_companion_of_the_npm_launcher() {
        if let Some(root) = std::env::var_os(LAUNCHED_ROOT_ENV) {
            let root = PathBuf::from(root);
            let modules = root.with_file_name("install").join("node_modules");
            assert_eq!(
                companion_compiler_dirs(&root),
                vec![modules.join("typescript"), modules]
            );
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(dir.path()).expect("canonical");
        let modules = base.join("install/node_modules");
        let write = |file: PathBuf, text: &str| {
            std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
            std::fs::write(&file, text).expect("write");
            file
        };
        write(modules.join("typescript/package.json"), "{}");
        let module = write(modules.join("fallow-type-aware/fallow-type-aware.mjs"), "");
        let node = write(base.join("node/node.exe"), "");
        std::fs::create_dir(base.join("project")).expect("mkdir");

        let mut command = Command::new(std::env::current_exe().expect("test executable"));
        command
            .args([
                "--exact",
                "type_aware::transport::tests::the_compiler_dirs_belong_to_the_companion_of_the_npm_launcher",
            ])
            .env(LAUNCHED_ROOT_ENV, base.join("project"));
        if cfg!(windows) {
            command
                .env("FALLOW_TYPE_AWARE_BIN", node)
                .env(SIDECAR_SCRIPT_ENV, module);
        } else {
            command.env("FALLOW_TYPE_AWARE_BIN", module);
        }
        let output = command.output().expect("start the test process");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    #[test]
    fn install_hint_uses_the_package_manager_of_the_project() {
        let version = env!("CARGO_PKG_VERSION");
        let project = tempfile::tempdir().expect("temporary project directory");
        std::fs::write(project.path().join("pnpm-lock.yaml"), "").expect("write lockfile");
        let hint = discovery::missing_sidecar_install_hint(Some(project.path()), None);
        assert!(
            hint.contains(&format!("`pnpm add -D fallow-type-aware@{version}`")),
            "{hint}"
        );

        let yarn_classic_root = tempfile::tempdir().expect("temporary project directory");
        std::fs::write(
            yarn_classic_root.path().join("package.json"),
            r#"{"private":true,"workspaces":["packages/*"]}"#,
        )
        .expect("write package.json");
        std::fs::write(
            yarn_classic_root.path().join("yarn.lock"),
            "# yarn lockfile v1\n",
        )
        .expect("write lockfile");
        let hint = discovery::missing_sidecar_install_hint(Some(yarn_classic_root.path()), None);
        assert!(
            hint.contains(&format!("`yarn add -D -W fallow-type-aware@{version}`")),
            "{hint}"
        );

        let plain = tempfile::tempdir().expect("temporary project directory");
        let hint = discovery::missing_sidecar_install_hint(Some(plain.path()), None);
        assert!(
            hint.contains(&format!(
                "`npm install --save-dev fallow-type-aware@{version}`"
            )),
            "{hint}"
        );
    }

    /// With pnpm 12 (`extendNodePath: false`, or a Windows monorepo workspace
    /// package without a root `fallow` link) in a global virtual store, a
    /// direct call of `node_modules/.bin/fallow` does not find the companion,
    /// so an install command does not help (fallow-rs/fallow#7363).
    #[test]
    fn a_pnpm_project_with_the_companion_gets_the_exec_command() {
        let version = env!("CARGO_PKG_VERSION");
        let project = tempfile::tempdir().expect("temporary project directory");
        let modules = project.path().join("node_modules");
        let package = modules.join(SIDECAR_BINARY);
        std::fs::create_dir_all(&package).expect("create package directory");
        std::fs::write(modules.join(".modules.yaml"), "").expect("write install state");
        std::fs::write(
            package.join("package.json"),
            format!(r#"{{"version":"{version}"}}"#),
        )
        .expect("write manifest");
        let hint = discovery::missing_sidecar_install_hint(Some(project.path()), None);
        assert!(hint.contains("`pnpm exec fallow`"), "{hint}");
        assert!(!hint.contains("pnpm add"), "{hint}");
    }

    #[test]
    fn child_path_removes_project_local_node_shims() {
        let project = tempfile::tempdir().expect("temporary project directory");
        let root = dunce::canonicalize(project.path()).expect("canonical project root");
        let project_bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&project_bin).expect("create project bin directory");
        std::fs::write(project_bin.join("node"), []).expect("write project-local node shim");

        let trusted = tempfile::tempdir().expect("temporary trusted directory");
        std::fs::write(trusted.path().join("node"), []).expect("write trusted node fixture");
        let value = std::env::join_paths([
            PathBuf::from("."),
            project_bin,
            trusted.path().to_path_buf(),
        ])
        .expect("join test PATH");

        let sanitized = sanitize_search_path(&root, &value).expect("sanitized PATH");
        let entries = std::env::split_paths(&sanitized).collect::<Vec<_>>();

        assert_eq!(
            entries,
            [dunce::canonicalize(trusted.path()).expect("canonical trusted path")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn child_path_removes_the_bun_node_shim() {
        let project = tempfile::tempdir().expect("temporary project directory");
        let root = dunce::canonicalize(project.path()).expect("canonical project root");
        let bun_dir = tempfile::tempdir().expect("temporary bun directory");
        let bun = bun_dir.path().join("bun");
        std::fs::write(&bun, []).expect("write bun fixture");
        let shim_dir = tempfile::tempdir().expect("temporary shim directory");
        std::os::unix::fs::symlink(&bun, shim_dir.path().join("node")).expect("link node to bun");
        let trusted = tempfile::tempdir().expect("temporary trusted directory");
        std::fs::write(trusted.path().join("node"), []).expect("write trusted node fixture");
        let value = std::env::join_paths([
            shim_dir.path().to_path_buf(),
            bun_dir.path().to_path_buf(),
            trusted.path().to_path_buf(),
        ])
        .expect("join test PATH");

        let sanitized = sanitize_search_path(&root, &value).expect("sanitized PATH");
        let entries = std::env::split_paths(&sanitized).collect::<Vec<_>>();

        assert_eq!(
            entries,
            [
                dunce::canonicalize(bun_dir.path()).expect("canonical bun path"),
                dunce::canonicalize(trusted.path()).expect("canonical trusted path"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_sidecar_command_cannot_resolve_a_project_root_node_shim() {
        let _lock = lock_sidecar_lifecycle_tests();
        let project = tempfile::tempdir().expect("temporary project directory");
        let root = dunce::canonicalize(project.path()).expect("canonical project root");
        std::fs::write(root.join("node.cmd"), "@exit /b 99\r\n")
            .expect("write project-root node shim");

        let install = tempfile::tempdir().expect("temporary trusted install directory");
        let sidecar = install.path().join("fallow-type-aware.cmd");
        let command = sidecar_command(&sidecar, &root, false).expect("configure sidecar command");
        let no_current_dir = command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("NoDefaultCurrentDirectoryInExePath"))
            .and_then(|(_, value)| value);
        let electron_run_as_node = command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("ELECTRON_RUN_AS_NODE"))
            .and_then(|(_, value)| value);

        assert_eq!(command.get_current_dir(), Some(install.path()));
        assert_eq!(no_current_dir, Some(OsStr::new("1")));
        assert_eq!(electron_run_as_node, None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_script_sidecar_runs_electron_as_node() {
        let _lock = lock_sidecar_lifecycle_tests();
        let project = tempfile::tempdir().expect("temporary project directory");
        let root = dunce::canonicalize(project.path()).expect("canonical project root");
        let install = tempfile::tempdir().expect("temporary trusted install directory");
        let electron = install.path().join("Code.exe");
        let script = install.path().join("fallow-type-aware.mjs");
        std::fs::write(&electron, []).expect("write Electron fixture");
        std::fs::write(&script, []).expect("write sidecar script fixture");
        let canonical_script =
            canonical_sidecar_path(&script).expect("canonical sidecar script fixture");
        assert_eq!(
            canonical_script,
            dunce::simplified(&canonical_script),
            "Node must receive a non-verbatim Windows path"
        );

        let command = sidecar_command_with_script(&electron, &root, Some(&script), false)
            .expect("configure sidecar command");
        let electron_run_as_node = command
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("ELECTRON_RUN_AS_NODE"))
            .and_then(|(_, value)| value);

        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [canonical_script.as_os_str()]
        );
        assert_eq!(electron_run_as_node, Some(OsStr::new("1")));
    }

    #[test]
    fn process_error_output_is_bounded() {
        let text = bounded_text(&vec![b'x'; MAX_STDERR_CHARS + 100], MAX_STDERR_CHARS);
        assert_eq!(text.chars().count(), MAX_STDERR_CHARS);
    }

    #[test]
    fn oversized_response_is_rejected_during_read() {
        let response = std::io::Cursor::new(vec![b'x'; 65]);
        let error = read_bounded_stream(response, 64, "response", None)
            .expect_err("oversized response should fail");

        assert!(error.contains("exceeded the 64-byte limit"));
    }

    /// A companion of an older protocol refuses the request on stderr and
    /// exits 2, so the version check never sees a response. The error must
    /// still name the way to a companion of this protocol.
    #[cfg(unix)]
    #[test]
    fn an_older_protocol_companion_gets_the_install_hint() {
        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let sidecar = root.path().join("protocol-7-sidecar.sh");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            &format!(
                "#!/bin/sh\ncat >/dev/null\necho 'fallow-type-aware: unsupported protocol_version {TYPE_AWARE_PROTOCOL_VERSION}' >&2\nexit 2\n"
            ),
        );

        let request = StatusRequest {
            protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
            operation: "status",
        };
        let error = run_sidecar_json::<_, StatusResponse>(
            &sidecar,
            root.path(),
            &request,
            Duration::from_secs(20),
            MAX_RESPONSE_BYTES,
            false,
        )
        .expect_err("an older companion refuses the request");

        assert!(error.contains("unsupported protocol_version"), "{error}");
        assert!(error.contains("`fallow setup type-aware setup`"), "{error}");
        assert!(
            error.contains(&format!("fallow-type-aware@{}", env!("CARGO_PKG_VERSION"))),
            "{error}"
        );
    }

    /// A companion that exits before it reads the request breaks the pipe of
    /// a request larger than the pipe buffer. The error must still carry the
    /// stderr of the companion, not only the broken pipe.
    #[cfg(unix)]
    #[test]
    fn a_companion_that_exits_unread_reports_its_stderr() {
        #[derive(Serialize)]
        struct Request {
            padding: String,
        }

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let install = tempfile::tempdir().expect("temporary sidecar install");
        let sidecar = install.path().join("early-exit-sidecar.sh");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            "#!/bin/sh\necho 'fallow-type-aware: startup failed' >&2\nexit 2\n",
        );
        let canonical_root = root.path().canonicalize().expect("canonical root");
        let canonical_sidecar = sidecar.canonicalize().expect("canonical sidecar");
        let request = Request {
            padding: "x".repeat(2 * 1024 * 1024),
        };

        let error = run_sidecar_json::<_, serde_json::Value>(
            &canonical_sidecar,
            &canonical_root,
            &request,
            Duration::from_secs(20),
            MAX_RESPONSE_BYTES,
            false,
        )
        .expect_err("the companion exits without a response");
        assert!(error.contains("startup failed"), "{error}");

        let process = TypeAwareSessionProcess::spawn(&canonical_sidecar, &canonical_root, false)
            .expect("spawn persistent sidecar");
        let mut session = TypeAwareSession {
            root: canonical_root.clone(),
            sidecar: canonical_sidecar,
            run_external_code: false,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation: None,
        };
        let error = session
            .run_semantic_request::<_, serde_json::Value>(&canonical_root, &request, None)
            .expect_err("the persistent companion exits without a response")
            .to_string();
        assert!(error.contains("startup failed"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn timeout_covers_blocked_stdin() {
        use std::time::Instant;

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let sidecar = root.path().join("blocked-sidecar.sh");
        fallow_engine::stub_executable::write_stub_executable(&sidecar, "#!/bin/sh\nsleep 30\n");

        let request = StatusRequest {
            protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
            operation: "status",
        };
        let started = Instant::now();
        let error = run_sidecar_json::<_, StatusResponse>(
            &sidecar,
            root.path(),
            &request,
            Duration::from_millis(100),
            MAX_RESPONSE_BYTES,
            false,
        )
        .expect_err("blocked sidecar should time out");

        assert!(error.contains("timed out"), "unexpected error: {error}");
        // Without the timeout the request lasts the full 30 second sleep. The
        // bound stays far below that and far above a slow start on a loaded
        // machine.
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[cfg(unix)]
    #[test]
    fn active_sidecar_termination_interrupts_blocking_request() {
        use std::time::Instant;

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let sidecar = root.path().join("blocking-sidecar.sh");
        let ready = root.path().join("sidecar-ready");
        // The transport writes the request only after its post-spawn
        // termination-epoch re-check passed, so signaling readiness after
        // consuming stdin guarantees termination lands past the start window
        // and surfaces the exit status instead of start cancellation (#2231).
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            "#!/bin/sh\nread request\nprintf ready > sidecar-ready\nexec sleep 30\n",
        );

        let root_path = root.path().to_path_buf();
        let request = std::thread::spawn(move || {
            run_sidecar_json::<_, StatusResponse>(
                &sidecar,
                &root_path,
                &StatusRequest {
                    protocol_version: TYPE_AWARE_PROTOCOL_VERSION,
                    operation: "status",
                },
                Duration::from_secs(30),
                MAX_RESPONSE_BYTES,
                false,
            )
        });

        let ready_deadline = Instant::now() + Duration::from_mins(2);
        while !ready.exists() && !request.is_finished() && Instant::now() < ready_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !ready.exists() {
            let outcome = request.join().expect("request thread");
            panic!("sidecar did not start; request result: {outcome:?}");
        }

        let started = Instant::now();
        terminate_active_type_aware_sidecars();
        let error = request
            .join()
            .expect("request thread")
            .expect_err("terminated sidecar should fail");

        // Without termination the request ends only at its 30 second
        // transport timeout. A slow start shortens that margin, so the
        // `exited with status` check below is what separates a real
        // termination from the timeout.
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "sidecar termination did not unblock the request"
        );
        assert!(
            error.contains("exited with status"),
            "unexpected termination error: {error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn persistent_session_reuses_one_process_and_preserves_revision_identity() {
        #[derive(Serialize)]
        struct Request {
            value: u32,
        }

        #[derive(Debug, Deserialize)]
        struct Response {
            value: u32,
            revision: u64,
            invalidate_all: bool,
            process_id: u32,
        }

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let install = tempfile::tempdir().expect("temporary sidecar install");
        let sidecar = install.path().join("session-sidecar.mjs");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            r#"#!/usr/bin/env node
import readline from "node:readline";
const lines = readline.createInterface({ input: process.stdin });
for await (const line of lines) {
  const envelope = JSON.parse(line);
  if (envelope.type === "shutdown") process.exit(0);
  process.stdout.write(`${JSON.stringify({
    request_id: envelope.request_id,
    revision: envelope.revision,
    response: {
      value: envelope.request.value,
      revision: envelope.revision,
      invalidate_all: envelope.file_changes?.invalidate_all === true,
      process_id: process.pid,
    },
  })}\n`);
}
"#,
        );

        let canonical_root = root.path().canonicalize().expect("canonical root");
        let canonical_sidecar = sidecar.canonicalize().expect("canonical sidecar");
        let process = TypeAwareSessionProcess::spawn(&canonical_sidecar, &canonical_root, false)
            .expect("spawn persistent sidecar");
        let cancellation = Arc::new(AtomicBool::new(false));
        let mut session = TypeAwareSession {
            root: canonical_root.clone(),
            sidecar: canonical_sidecar,
            run_external_code: false,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation: Some(Arc::clone(&cancellation)),
        };

        let first: Response = session
            .run_semantic_request(&canonical_root, &Request { value: 1 }, None)
            .expect("first request");
        let second: Response = session
            .run_semantic_request(
                &canonical_root,
                &Request { value: 2 },
                Some(&TypeAwareFileChanges {
                    invalidate_all: true,
                    ..TypeAwareFileChanges::default()
                }),
            )
            .expect("second request");

        assert_eq!(first.value, 1);
        assert_eq!(first.revision, 1);
        assert!(!first.invalidate_all);
        assert_eq!(second.value, 2);
        assert_eq!(second.revision, 2);
        assert!(second.invalidate_all);
        assert_eq!(first.process_id, second.process_id);
        assert_eq!(session.request_id, 2);
        assert_eq!(session.revision, 2);

        cancellation.store(true, Ordering::SeqCst);
        let error = session
            .run_semantic_request::<_, Response>(&canonical_root, &Request { value: 3 }, None)
            .expect_err("a cancelled owner must reject new requests");
        assert!(
            error.to_string().contains("owner is closing"),
            "unexpected error: {error}"
        );
        assert_eq!(session.request_id, 2);
    }

    /// A checkout that appears above the session root moves the project
    /// boundary. A running sidecar keeps the boundary of its environment, so
    /// the session must start a new one (#6990).
    #[cfg(unix)]
    #[test]
    fn persistent_session_restarts_when_the_scope_root_moves() {
        #[derive(Serialize)]
        struct Request;

        #[derive(Debug, Deserialize)]
        struct Response {
            scope_root: std::path::PathBuf,
            invalidate_all: bool,
            process_id: u32,
        }

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let checkout = tempfile::tempdir().expect("temporary checkout");
        let install = tempfile::tempdir().expect("temporary sidecar install");
        let sidecar = install.path().join("scope-sidecar.mjs");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            r#"#!/usr/bin/env node
import readline from "node:readline";
const lines = readline.createInterface({ input: process.stdin });
for await (const line of lines) {
  const envelope = JSON.parse(line);
  if (envelope.type === "shutdown") process.exit(0);
  process.stdout.write(`${JSON.stringify({
    request_id: envelope.request_id,
    revision: envelope.revision,
    response: {
      scope_root: process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT,
      invalidate_all: envelope.file_changes?.invalidate_all === true,
      process_id: process.pid,
    },
  })}\n`);
}
"#,
        );
        let checkout_root = checkout.path().canonicalize().expect("canonical checkout");
        let root = checkout_root.join("app");
        std::fs::create_dir(&root).expect("create the session root");
        let sidecar = sidecar.canonicalize().expect("canonical sidecar");
        fallow_config::clear_project_scope_bases();
        let process = TypeAwareSessionProcess::spawn(&sidecar, &root, false)
            .expect("spawn persistent sidecar");
        let mut session = TypeAwareSession {
            root: root.clone(),
            sidecar,
            run_external_code: false,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation: None,
        };

        let first: Response = session
            .run_semantic_request(&root, &Request, None)
            .expect("request before the checkout exists");
        std::fs::create_dir(checkout_root.join(".git")).expect("create the checkout");
        fallow_config::clear_project_scope_bases();
        let second: Response = session
            .run_semantic_request(&root, &Request, None)
            .expect("request after the checkout appears");
        let third: Response = session
            .run_semantic_request(&root, &Request, None)
            .expect("request with an unchanged checkout");

        assert_eq!(first.scope_root, root);
        assert_eq!(second.scope_root, checkout_root);
        assert_ne!(first.process_id, second.process_id);
        assert!(second.invalidate_all);
        assert_eq!(second.process_id, third.process_id);
        assert!(!third.invalidate_all);
    }

    #[cfg(unix)]
    #[test]
    fn persistent_session_restarts_once_with_full_invalidation() {
        #[derive(Serialize)]
        struct Request {
            value: u32,
        }

        #[derive(Debug, Deserialize)]
        struct Response {
            value: u32,
            request_id: u64,
            revision: u64,
            invalidate_all: bool,
            launches: u32,
            first_process_id: u32,
            process_id: u32,
        }

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let install = tempfile::tempdir().expect("temporary sidecar install");
        let sidecar = install.path().join("restart-sidecar.mjs");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            r#"#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
const statePath = path.join(process.cwd(), ".session-restart-state.json");
const state = fs.existsSync(statePath)
  ? JSON.parse(fs.readFileSync(statePath, "utf8"))
  : { launches: 0, first_process_id: process.pid };
state.launches += 1;
fs.writeFileSync(statePath, JSON.stringify(state));
const lines = readline.createInterface({ input: process.stdin });
for await (const line of lines) {
  const envelope = JSON.parse(line);
  if (envelope.type === "shutdown") process.exit(0);
  if (state.launches === 1) {
    process.stdout.write(`${JSON.stringify({
      request_id: envelope.request_id + 1,
      revision: envelope.revision,
      response: {},
    })}\n`);
    process.exit(0);
  }
  process.stdout.write(`${JSON.stringify({
    request_id: envelope.request_id,
    revision: envelope.revision,
    response: {
      value: envelope.request.value,
      request_id: envelope.request_id,
      revision: envelope.revision,
      invalidate_all: envelope.file_changes?.invalidate_all === true,
      launches: state.launches,
      first_process_id: state.first_process_id,
      process_id: process.pid,
    },
  })}\n`);
}
"#,
        );

        let canonical_root = root.path().canonicalize().expect("canonical root");
        let canonical_sidecar = sidecar.canonicalize().expect("canonical sidecar");
        let process = TypeAwareSessionProcess::spawn(&canonical_sidecar, &canonical_root, false)
            .expect("spawn persistent sidecar");
        let mut session = TypeAwareSession {
            root: canonical_root.clone(),
            sidecar: canonical_sidecar,
            run_external_code: false,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation: None,
        };

        let response: Response = session
            .run_semantic_request(&canonical_root, &Request { value: 7 }, None)
            .expect("request succeeds after one restart");

        assert_eq!(response.value, 7);
        assert_eq!(response.request_id, 2);
        assert_eq!(response.revision, 2);
        assert!(response.invalidate_all);
        assert_eq!(response.launches, 2);
        assert_ne!(response.first_process_id, response.process_id);
        assert_eq!(session.request_id, 2);
        assert_eq!(session.revision, 2);
    }

    #[cfg(unix)]
    #[test]
    fn cancelled_session_does_not_restart_after_request_failure() {
        use std::fs;
        use std::time::Instant;

        #[derive(Serialize)]
        struct Request {
            value: u32,
        }

        let _lifecycle_lock = lock_sidecar_lifecycle_tests();
        let root = tempfile::tempdir().expect("temporary sidecar root");
        let install = tempfile::tempdir().expect("temporary sidecar install");
        let sidecar = install.path().join("cancelled-restart-sidecar.mjs");
        fallow_engine::stub_executable::write_stub_executable(
            &sidecar,
            r#"#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
const launchesPath = path.join(process.cwd(), ".session-launches");
const launches = fs.existsSync(launchesPath)
  ? Number(fs.readFileSync(launchesPath, "utf8")) + 1
  : 1;
fs.writeFileSync(launchesPath, String(launches));
const lines = readline.createInterface({ input: process.stdin });
for await (const line of lines) {
  const envelope = JSON.parse(line);
  if (envelope.type === "shutdown") process.exit(0);
  fs.writeFileSync(path.join(process.cwd(), ".session-request-seen"), "1");
  const cancellationAcknowledgement = path.join(process.cwd(), ".session-cancelled");
  const deadline = Date.now() + 120_000;
  while (!fs.existsSync(cancellationAcknowledgement) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  process.exit(1);
}
"#,
        );

        let canonical_root = root.path().canonicalize().expect("canonical root");
        let canonical_sidecar = sidecar.canonicalize().expect("canonical sidecar");
        let sidecar_dir = canonical_sidecar
            .parent()
            .expect("sidecar install directory")
            .to_path_buf();
        let process = TypeAwareSessionProcess::spawn(&canonical_sidecar, &canonical_root, false)
            .expect("spawn persistent sidecar");
        let cancellation = Arc::new(AtomicBool::new(false));
        let request_marker = sidecar_dir.join(".session-request-seen");
        let cancellation_marker = sidecar_dir.join(".session-cancelled");
        let mut session = TypeAwareSession {
            root: canonical_root.clone(),
            sidecar: canonical_sidecar,
            run_external_code: false,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation: Some(Arc::clone(&cancellation)),
        };
        let request_root = canonical_root;
        let request = std::thread::spawn(move || {
            let error = session
                .run_semantic_request::<_, serde_json::Value>(
                    &request_root,
                    &Request { value: 9 },
                    None,
                )
                .expect_err("cancelled owner prevents restart");
            (session, error)
        });

        // Node startup can take many seconds on a loaded machine. The request
        // thread finishing first means the sidecar failed before it saw the
        // request, so the long deadline only guards against a hang.
        let request_deadline = Instant::now() + Duration::from_mins(2);
        while !request_marker.exists()
            && !request.is_finished()
            && Instant::now() < request_deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let request_seen = request_marker.exists();
        cancellation.store(true, Ordering::SeqCst);
        fs::write(cancellation_marker, "1").expect("acknowledge cancellation");
        let (session, error) = request.join().expect("semantic request");

        assert!(request_seen, "sidecar did not observe the semantic request");

        assert!(
            error.to_string().contains("owner is closing"),
            "unexpected error: {error}"
        );
        assert_eq!(
            fs::read_to_string(sidecar_dir.join(".session-launches")).expect("launch counter"),
            "1"
        );
        assert_eq!(session.request_id, 1);
        assert_eq!(session.revision, 1);
    }
}
