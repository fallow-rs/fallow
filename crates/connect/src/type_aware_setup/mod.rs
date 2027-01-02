//! `fallow setup type-aware setup` and `fallow setup type-aware cleanup`.
//!
//! Setup installs the signed type-aware bundle of this Fallow version into
//! the user setup directory, for a binary that has no npm launcher. The
//! command asks Node for its platform, gets the bundle from the GitHub
//! release (or from `--from <file>`), checks the detached Ed25519 and
//! ML-DSA-65 signatures with the release keys that this binary holds, and
//! unpacks it into a versioned
//! directory. Discovery checks that directory after `FALLOW_TYPE_AWARE_BIN`
//! and the sibling of the executable.

mod archive;
mod node;

use std::fmt::Write as _;
use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use fallow_config::OutputFormat;
use fallow_engine::type_aware_setup::{
    BUNDLE_MANIFEST, BundleManifest, BundlePlatform, DetachedSignatures, MLDSA65_SIGNATURE_SUFFIX,
    ReleaseKeys, bundle_platform, store_root, verify_bundle_signature_with_keys, version_dir,
};

use super::cleanup::{PARTIAL_PREFIX, PREVIOUS_PREFIX, lock_store, remove_dir_if_present};
#[cfg(test)]
use super::cleanup::{cleanup_targets, remove_all};
use crate::error::emit_error_with_style;
use crate::exit_codes::{ErrorExitCode, INVALID_INPUT, NETWORK_FAILURE, RESOURCE_UNAVAILABLE};
use crate::json_style::JsonStyle;

const RELEASE_DOWNLOAD_BASE: &str = "https://github.com/fallow-rs/fallow/releases/download";
const SIGNATURE_SUFFIX: &str = ".sig";
const MAX_BUNDLE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: u64 = 8 * 1024;
const CONNECT_TIMEOUT_SECS: u64 = 30;
const DOWNLOAD_TIMEOUT_SECS: u64 = 600;

/// Public keys that check the bundle signatures: the release keys, or under
/// the `test-sidecar-key` feature the keys of the public test seed
/// `[0xAA; 32]`. The Connect crate rejects that feature in
/// release builds.
#[cfg(not(feature = "test-sidecar-key"))]
fn bundle_keys() -> ReleaseKeys {
    fallow_engine::release_signature::RELEASE_KEYS
}

#[cfg(feature = "test-sidecar-key")]
fn bundle_keys() -> ReleaseKeys {
    use ml_dsa::{KeyExport as _, Keypair as _};
    let mldsa65 = ml_dsa::SigningKey::<ml_dsa::MlDsa65>::from_seed(&[0xAA; 32].into())
        .verifying_key()
        .to_bytes();
    ReleaseKeys {
        ed25519: [
            0xe7, 0x34, 0xea, 0x6c, 0x2b, 0x62, 0x57, 0xde, 0x72, 0x35, 0x5e, 0x47, 0x2a, 0xa0,
            0x5a, 0x4c, 0x48, 0x7e, 0x6b, 0x46, 0x3c, 0x02, 0x9e, 0xd3, 0x06, 0xdf, 0x2f, 0x01,
            0xb5, 0x63, 0x6b, 0x58,
        ],
        mldsa65: mldsa65
            .as_slice()
            .try_into()
            .unwrap_or([0; fallow_engine::type_aware_setup::MLDSA65_PUBLIC_KEY_BYTES]),
    }
}

/// The host command that reports whether the installed companion is usable.
/// The host rejects the path `type-aware status` without `setup`.
pub const HOST_STATUS_COMMAND: [&str; 3] = ["setup", "type-aware", "status"];

/// Inputs of `fallow setup type-aware setup`.
pub struct SetupInput<'a> {
    pub root: &'a Path,
    pub core_path: &'a Path,
    pub yes: bool,
    pub from: Option<&'a Path>,
    pub output: OutputFormat,
    pub json_style: JsonStyle,
}

/// Where the bundle comes from.
enum Source {
    File(PathBuf),
    Release(String),
}

impl Source {
    fn describe(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Release(url) => url.clone(),
        }
    }
}

fn release_url(platform: BundlePlatform) -> String {
    format!(
        "{RELEASE_DOWNLOAD_BASE}/v{}/{}",
        env!("CARGO_PKG_VERSION"),
        platform.asset_name()
    )
}

fn failure(message: &str, code: ErrorExitCode, output: OutputFormat, style: JsonStyle) -> ExitCode {
    emit_error_with_style(message, code, output, style)
}

/// Run `fallow setup type-aware setup`.
pub fn run_setup(input: &SetupInput<'_>) -> ExitCode {
    let fail = |message: &str, code| failure(message, code, input.output, input.json_style);
    let node = match node::probe() {
        Ok(node) => node,
        Err(error) => return fail(&error, RESOURCE_UNAVAILABLE),
    };
    let platform = match bundle_platform(&node.platform, &node.arch) {
        Ok(platform) => platform,
        Err(error) => return fail(&error, RESOURCE_UNAVAILABLE),
    };
    let Some(store) = store_root() else {
        return fail(
            "cannot find a user directory for the companion: set HOME (or LOCALAPPDATA on Windows)",
            RESOURCE_UNAVAILABLE,
        );
    };
    let target = version_dir(&store, env!("CARGO_PKG_VERSION"));
    let source = input.from.map_or_else(
        || Source::Release(release_url(platform)),
        |path| Source::File(path.to_path_buf()),
    );

    if !input.yes {
        if !std::io::stdin().is_terminal() {
            return fail(
                "non-interactive type-aware setup requires `--yes`",
                INVALID_INPUT,
            );
        }
        errln!("Fallow will install the type-aware companion:");
        errln!(
            "  Bundle: {} (Fallow {})",
            platform.asset_name(),
            env!("CARGO_PKG_VERSION")
        );
        errln!("  Source: {}", source.describe());
        errln!("  Target: {}", target.display());
        errln!(
            "  Node: {} {}-{}, which must stay on PATH",
            node.version,
            node.platform,
            node.arch
        );
        errln!(
            "  License: the bundle holds TypeScript (Apache-2.0); THIRD_PARTY_NOTICES.md lists the notices."
        );
        errln!("  Fallow checks both signatures with its release keys before it unpacks.");
        errprint!("Type `yes` to continue: ");
        let _ = std::io::stderr().flush();
        let mut confirmation = String::new();
        if std::io::stdin().read_line(&mut confirmation).is_err() || confirmation.trim() != "yes" {
            return fail("setup type-aware setup cancelled", INVALID_INPUT);
        }
    }

    let fetched = match fetch(&source) {
        Ok(fetched) => fetched,
        Err((error, code)) => return fail(&error, code),
    };
    if let Err(error) = install(&InstallRequest {
        archive: &fetched.archive,
        signatures: DetachedSignatures {
            ed25519: &fetched.ed25519,
            mldsa65: fetched.mldsa65.as_deref(),
        },
        keys: &bundle_keys(),
        platform,
        store: &store,
        version: env!("CARGO_PKG_VERSION"),
    }) {
        return fail(&error, INVALID_INPUT);
    }

    verify_install(input, &target)
}

// Only the host can check discovery against its own executable directory.
fn verify_install(input: &SetupInput<'_>, target: &Path) -> ExitCode {
    let mut command = std::process::Command::new(input.core_path);
    command
        .args(HOST_STATUS_COMMAND)
        .args(["--format", "json", "--quiet", "--root"])
        .arg(input.root)
        .env("FALLOW_TELEMETRY", "off")
        .env_remove("FALLOW_TELEMETRY_DEBUG");
    let status = match fallow_process::output(&mut command) {
        Ok(result) if result.status.success() => {
            serde_json::from_slice::<serde_json::Value>(&result.stdout).ok()
        }
        _ => None,
    };
    let Some(status) = status.filter(|v| v["available"].is_boolean()) else {
        return failure(
            "cannot verify the installed companion with the host",
            RESOURCE_UNAVAILABLE,
            input.output,
            input.json_style,
        );
    };
    match input.output {
        OutputFormat::Json => {
            fallow_output::host::emit_report_json(status, "type-aware status", input.json_style)
        }
        _ => {
            fallow_output::host::sink::outln!(
                "Type-aware companion installed in {}.",
                target.display()
            );
            if status["available"] == true {
                fallow_output::host::sink::outln!(
                    "Run Fallow with `--type-aware` or set `typeAware.enabled: true`."
                );
                ExitCode::SUCCESS
            } else {
                let remediation = status["remediation"].as_str().unwrap_or_default();
                failure(
                    &format!("the installed companion is not usable: {remediation}"),
                    RESOURCE_UNAVAILABLE,
                    input.output,
                    input.json_style,
                )
            }
        }
    }
}

/// A bundle and its detached signatures. `mldsa65` is `None` when the
/// bundle has no `.mldsa65.sig` file.
struct FetchedBundle {
    archive: Vec<u8>,
    ed25519: Vec<u8>,
    mldsa65: Option<Vec<u8>>,
}

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut sibling = path.as_os_str().to_os_string();
    sibling.push(suffix);
    PathBuf::from(sibling)
}

fn fetch(source: &Source) -> Result<FetchedBundle, (String, ErrorExitCode)> {
    match source {
        Source::File(path) => {
            let archive = read_bounded(path, MAX_BUNDLE_BYTES).map_err(|e| (e, INVALID_INPUT))?;
            let ed25519 = read_bounded(&sibling_path(path, SIGNATURE_SUFFIX), MAX_SIGNATURE_BYTES)
                .map_err(|e| (e, INVALID_INPUT))?;
            let mldsa_path = sibling_path(path, MLDSA65_SIGNATURE_SUFFIX);
            let mldsa65 = match std::fs::symlink_metadata(&mldsa_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                _ => Some(
                    read_bounded(&mldsa_path, MAX_SIGNATURE_BYTES)
                        .map_err(|e| (e, INVALID_INPUT))?,
                ),
            };
            Ok(FetchedBundle {
                archive,
                ed25519,
                mldsa65,
            })
        }
        Source::Release(url) => {
            let agent = crate::http::try_api_agent_with_timeout_for_url(
                url,
                CONNECT_TIMEOUT_SECS,
                DOWNLOAD_TIMEOUT_SECS,
            )
            .map_err(|error| (error.to_string(), NETWORK_FAILURE))?;
            let archive = download(&agent, url, MAX_BUNDLE_BYTES)?;
            let ed25519 = download(
                &agent,
                &format!("{url}{SIGNATURE_SUFFIX}"),
                MAX_SIGNATURE_BYTES,
            )?;
            let mldsa65 = download_optional(
                &agent,
                &format!("{url}{MLDSA65_SIGNATURE_SUFFIX}"),
                MAX_SIGNATURE_BYTES,
            )?;
            Ok(FetchedBundle {
                archive,
                ed25519,
                mldsa65,
            })
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "{} is not a type-aware bundle file",
            path.display()
        ));
    }
    std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// GET `url` and return at most `limit` bytes. The agent honors
/// `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY` and
/// `FALLOW_CA_BUNDLE`.
fn download(
    agent: &ureq::Agent,
    url: &str,
    limit: u64,
) -> Result<Vec<u8>, (String, ErrorExitCode)> {
    download_optional(agent, url, limit)?.ok_or_else(|| {
        (
            format!(
                "{url} does not exist. The type-aware bundle is published with each release; a development build has none. Use `--from <file>` with a bundle of this version."
            ),
            NETWORK_FAILURE,
        )
    })
}

/// [`download`], with `None` for HTTP 404.
fn download_optional(
    agent: &ureq::Agent,
    url: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, (String, ErrorExitCode)> {
    let mut response = match agent.get(url).call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(error) => {
            return Err((format!("cannot download {url}: {error}"), NETWORK_FAILURE));
        }
    };
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err((format!("GET {url} returned HTTP {status}"), NETWORK_FAILURE));
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map(Some)
        .map_err(|error| (format!("cannot read {url}: {error}"), NETWORK_FAILURE))
}

struct InstallRequest<'a> {
    archive: &'a [u8],
    signatures: DetachedSignatures<'a>,
    keys: &'a ReleaseKeys,
    platform: BundlePlatform,
    store: &'a Path,
    version: &'a str,
}

/// Check, unpack and move a bundle into `<store>/<version>`.
fn install(request: &InstallRequest<'_>) -> Result<PathBuf, String> {
    verify_bundle_signature_with_keys(
        request.archive,
        &request.signatures,
        request.keys,
        request.version,
    )?;
    let files = archive::read_bundle(request.archive)?;
    let manifest = bundle_manifest(&files)?;
    check_manifest(&manifest, request.platform, request.version)?;

    std::fs::create_dir_all(request.store)
        .map_err(|error| format!("cannot create {}: {error}", request.store.display()))?;
    let _lock = lock_store(request.store)?;
    let partial = request.store.join(format!(
        "{PARTIAL_PREFIX}{}-{}",
        request.version,
        std::process::id()
    ));
    remove_dir_if_present(&partial)?;
    if let Err(error) = archive::unpack(&files, &partial) {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(error);
    }
    let target = version_dir(request.store, request.version);
    if let Err(error) = replace_install(&partial, &target) {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(error);
    }
    Ok(target)
}

/// Move the unpacked `partial` directory to `target`. A previous install
/// moves aside first and is deleted only after the new one is in place. When
/// the new directory cannot move in, the previous install moves back, and an
/// error names it when that move also fails. A crash between the two moves
/// leaves the previous install in `.previous-<version>-<pid>`; the next setup
/// installs the version again and cleanup removes that directory.
fn replace_install(partial: &Path, target: &Path) -> Result<(), String> {
    replace_install_with(partial, target, |from, to| std::fs::rename(from, to))
}

fn replace_install_with(
    partial: &Path,
    target: &Path,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let name = target
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let previous = target.with_file_name(format!("{PREVIOUS_PREFIX}{name}-{}", std::process::id()));
    remove_dir_if_present(&previous)?;
    let moved_aside = match rename(target, &previous) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(format!(
                "cannot move the previous companion out of {}: {error}",
                target.display()
            ));
        }
    };
    if let Err(error) = rename(partial, target) {
        let mut message = format!("cannot move the companion to {}: {error}", target.display());
        if moved_aside && let Err(restore) = rename(&previous, target) {
            let _ = write!(
                message,
                "; cannot restore the previous install, which stays at {}: {restore}",
                previous.display()
            );
        }
        return Err(message);
    }
    if moved_aside {
        let _ = std::fs::remove_dir_all(&previous);
    }
    Ok(())
}

fn bundle_manifest(files: &[archive::BundleFile]) -> Result<BundleManifest, String> {
    let file = files
        .iter()
        .find(|file| file.path == BUNDLE_MANIFEST)
        .ok_or_else(|| format!("the bundle has no {BUNDLE_MANIFEST}"))?;
    if !files
        .iter()
        .any(|file| file.path == "fallow-type-aware" && file.executable)
    {
        return Err("the bundle has no executable fallow-type-aware launcher".to_owned());
    }
    serde_json::from_slice(&file.data)
        .map_err(|error| format!("the bundle has an invalid {BUNDLE_MANIFEST}: {error}"))
}

fn check_manifest(
    manifest: &BundleManifest,
    platform: BundlePlatform,
    version: &str,
) -> Result<(), String> {
    if manifest.schema_version != fallow_engine::type_aware_setup::BUNDLE_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "the bundle has manifest schema {}; this Fallow reads schema {}",
            manifest.schema_version,
            fallow_engine::type_aware_setup::BUNDLE_MANIFEST_SCHEMA_VERSION
        ));
    }
    if manifest.fallow_version != version {
        return Err(format!(
            "the bundle is for Fallow {}, but this is Fallow {version}",
            manifest.fallow_version
        ));
    }
    if manifest.platform != platform.platform || manifest.arch != platform.arch {
        return Err(format!(
            "the bundle is for {}-{}, but Node reports {}-{}",
            manifest.platform, manifest.arch, platform.platform, platform.arch
        ));
    }
    if manifest.wire_protocol_version != fallow_engine::type_aware_setup::wire_protocol_version() {
        return Err(format!(
            "the bundle speaks type-aware protocol {}, but this Fallow speaks {}",
            manifest.wire_protocol_version,
            fallow_engine::type_aware_setup::wire_protocol_version()
        ));
    }
    Ok(())
}

/// Bound for the Node probe, so a hung `node` cannot block setup.
const NODE_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
