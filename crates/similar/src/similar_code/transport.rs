//! Trusted sibling discovery and bounded local provider transport.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use fallow_engine::companion_install;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::protocol::{
    ANALYSIS_OPERATION, EMBEDDING_SEMANTICS_VERSION, EmbedBatchRequest, EmbedBatchResponse,
    EmbedCompletionStatus, EmbedErrorCode, EmbedFunctionRequest, MODEL_DIMENSIONS,
    MODEL_MAX_TOKENS, MODEL_REVISION, SIDECAR_BINARY, SimilarCodeProviderStatus,
    WIRE_PROTOCOL_VERSION,
};

const REQUEST_TIMEOUT: Duration = Duration::from_mins(2);
const STATUS_COMMAND_TIMEOUT: Duration = Duration::from_mins(2);
const SETUP_COMMAND_TIMEOUT: Duration = Duration::from_mins(55);
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const BASE_ENV: &[&str] = &[
    "FALLOW_SIMILAR_CODE_CACHE_DIR",
    "HOME",
    "LOCALAPPDATA",
    "USERPROFILE",
    "XDG_CACHE_HOME",
    "TEMP",
    "TMP",
    "TMPDIR",
    "SYSTEMROOT",
    "WINDIR",
];
const DOWNLOAD_ENV: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
];

/// The sibling of the active executable comes first (release archives ship
/// it there). Otherwise the provider that the npm launcher passed in, after
/// its signature check.
/// `project_root` only selects the package manager of the install hint.
pub(super) fn discover_provider(project_root: Option<&Path>) -> Result<PathBuf, String> {
    let current_exe = std::env::current_exe()
        .map_err(|error| format!("failed to locate the active Fallow executable: {error}"))?;
    select_provider(
        discover_provider_from(&current_exe, project_root),
        super::launcher_provider::provider_from_env(),
    )
}

fn select_provider(
    sibling: Result<PathBuf, String>,
    launcher: Option<Result<PathBuf, String>>,
) -> Result<PathBuf, String> {
    match (sibling, launcher) {
        (Ok(path), _) => Ok(path),
        (Err(_), Some(launcher)) => launcher,
        (Err(error), None) => Err(error),
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "provider discovery accepts regular files only and rejects every special file type"
)]
fn discover_provider_from(
    current_exe: &Path,
    project_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let current_exe = dunce::canonicalize(current_exe).map_err(|error| {
        format!(
            "failed to resolve the active Fallow executable {}: {error}",
            current_exe.display()
        )
    })?;
    let install_dir = current_exe.parent().ok_or_else(|| {
        format!(
            "the active Fallow executable {} has no install directory",
            current_exe.display()
        )
    })?;
    for name in binary_names(SIDECAR_BINARY) {
        let candidate = install_dir.join(name);
        let Ok(metadata) = candidate.symlink_metadata() else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        let Ok(canonical) = dunce::canonicalize(candidate) else {
            continue;
        };
        if canonical.parent() == Some(install_dir) {
            return Ok(canonical);
        }
    }
    if companion_install::is_standalone_fallow_binary(Some(&current_exe)) {
        return Err(standalone_missing_provider(install_dir));
    }
    if project_root.is_some_and(|root| {
        companion_install::pnpm_exec_finds(root, SIDECAR_BINARY, env!("CARGO_PKG_VERSION"))
    }) {
        return Err(format!(
            "Similar-code companion `{SIDECAR_BINARY}` was not found next to the active Fallow executable. This project has {SIDECAR_BINARY}@{}, but the active Fallow executable did not get it. With pnpm 12 (`extendNodePath: false`, or a Windows monorepo workspace package without a root `fallow` link), a direct call of `node_modules/.bin/fallow` does not pass the workspace package path. Run `{} similar-code status` instead.",
            env!("CARGO_PKG_VERSION"),
            companion_install::PNPM_EXEC_FALLOW,
        ));
    }
    Err(format!(
        "Similar-code companion `{SIDECAR_BINARY}` was not found next to the active Fallow executable. For a project that has `fallow` as a devDependency, add the companion at the same version: `{project_command}`. For a global `fallow`, run `npm install --global fallow-similar-code@{version}`. For npx, start both packages together: `npx -p fallow@{version} -p fallow-similar-code@{version} fallow similar-code status`. The `fallow` npm launcher passes the signed companion binary to Fallow. Project-local executables and PATH are never searched.",
        version = env!("CARGO_PKG_VERSION"),
        project_command = fallow_config::PackageManager::suggested_add_dev_command(
            project_root,
            &format!("{SIDECAR_BINARY}@{}", env!("CARGO_PKG_VERSION"))
        ),
    ))
}

/// A binary outside `node_modules` has no npm launcher to pass the signed
/// companion, so only a sibling file in its install directory works.
fn standalone_missing_provider(install_dir: &Path) -> String {
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "Similar-code companion `{SIDECAR_BINARY}` was not found next to the active Fallow executable. This Fallow binary is not the npm install (for example `cargo install fallow-cli` or a standalone release binary). No npm launcher passes the companion to it. Download the v{version} release archive of your platform: https://github.com/fallow-rs/fallow/releases/tag/v{version}. Copy `{SIDECAR_BINARY}{exe}` from the archive into `{dir}`. Or install Fallow and the companion from npm: `npm install --global fallow@{version} {SIDECAR_BINARY}@{version}`. Fallow does not search project-local executables or PATH.",
        exe = std::env::consts::EXE_SUFFIX,
        dir = install_dir.display(),
    )
}

fn binary_names(binary: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![binary.to_owned(), format!("{binary}.exe")]
    } else {
        vec![binary.to_owned()]
    }
}

pub(super) fn provider_status(sidecar: &Path) -> Result<SimilarCodeProviderStatus, String> {
    run_command_json(
        sidecar,
        &["status", "--json"],
        false,
        STATUS_COMMAND_TIMEOUT,
    )
}

pub(super) fn setup_provider(sidecar: &Path) -> Result<SimilarCodeProviderStatus, String> {
    run_command_json(
        sidecar,
        &["setup", "--local", "--json"],
        true,
        SETUP_COMMAND_TIMEOUT,
    )
}

fn run_command_json<Response: DeserializeOwned>(
    sidecar: &Path,
    args: &[&str],
    allow_download: bool,
    command_timeout: Duration,
) -> Result<Response, String> {
    let mut command = provider_command(sidecar, allow_download)?;
    command.args(args).stdin(Stdio::null());
    let mut child = fallow_process::ScopedChild::spawn_process_tree(&mut command)
        .map_err(|error| format!("failed to spawn {}: {error}", sidecar.display()))?;
    let terminator = child
        .process_tree_terminator()
        .ok_or_else(|| "similar-code provider process tree was unavailable".to_owned())?;
    let stdout = child
        .take_stdout()
        .ok_or_else(|| "similar-code provider stdout was unavailable".to_owned())?;
    let stderr = child
        .take_stderr()
        .ok_or_else(|| "similar-code provider stderr was unavailable".to_owned())?;
    let stdout_terminator = terminator.clone();
    let stdout_reader = std::thread::spawn(move || {
        read_bounded(stdout, MAX_RESPONSE_BYTES, "stdout", stdout_terminator)
    });
    let stderr_terminator = terminator.clone();
    let stderr_reader = std::thread::spawn(move || {
        read_bounded(stderr, MAX_STDERR_BYTES, "stderr", stderr_terminator)
    });
    let timeout = ProcessTimeout::start(terminator, command_timeout);
    let status = child
        .wait()
        .map_err(|error| format!("failed to wait for similar-code provider: {error}"));
    let timeout_result = timeout.finish();
    let stdout = join_reader("stdout", stdout_reader)?;
    let stderr = join_reader("stderr", stderr_reader)?;
    timeout_result?;
    let status = status?;
    if !status.success() {
        return Err(provider_exit_error(status, &stdout, &stderr));
    }
    serde_json::from_slice(&stdout)
        .map_err(|error| format!("failed to parse similar-code provider response: {error}"))
}

pub(super) struct ProviderSession {
    child: Option<fallow_process::ScopedChild>,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    terminator: fallow_process::ProcessTreeTerminator,
    stderr_reader: Option<std::thread::JoinHandle<Result<Vec<u8>, String>>>,
}

impl ProviderSession {
    pub(super) fn spawn(sidecar: &Path) -> Result<Self, String> {
        let mut command = provider_command(sidecar, false)?;
        command.arg("serve");
        let mut child = fallow_process::ScopedChild::spawn_process_tree(&mut command)
            .map_err(|error| format!("failed to spawn {}: {error}", sidecar.display()))?;
        let terminator = child
            .process_tree_terminator()
            .ok_or_else(|| "similar-code provider process tree was unavailable".to_owned())?;
        let stdin = child
            .take_stdin()
            .ok_or_else(|| "similar-code provider stdin was unavailable".to_owned())?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| "similar-code provider stdout was unavailable".to_owned())?;
        let stderr = child
            .take_stderr()
            .ok_or_else(|| "similar-code provider stderr was unavailable".to_owned())?;
        let stderr_terminator = terminator.clone();
        let stderr_reader = std::thread::spawn(move || {
            read_bounded(stderr, MAX_STDERR_BYTES, "stderr", stderr_terminator)
        });
        Ok(Self {
            child: Some(child),
            stdin,
            stdout: BufReader::new(stdout),
            terminator,
            stderr_reader: Some(stderr_reader),
        })
    }

    pub(super) fn embed(
        &mut self,
        functions: &[(u32, &str)],
    ) -> Result<EmbedBatchResponse, String> {
        self.embed_with_timeout(functions, REQUEST_TIMEOUT)
    }

    fn embed_with_timeout(
        &mut self,
        functions: &[(u32, &str)],
        request_timeout: Duration,
    ) -> Result<EmbedBatchResponse, String> {
        let functions = functions
            .iter()
            .map(|(key, source)| EmbedFunctionRequest { key: *key, source })
            .collect::<Vec<_>>();
        let request = EmbedBatchRequest {
            operation: ANALYSIS_OPERATION,
            protocol_version: WIRE_PROTOCOL_VERSION,
            embedding_semantics_version: EMBEDDING_SEMANTICS_VERSION,
            model_revision: MODEL_REVISION,
            dimensions: MODEL_DIMENSIONS,
            max_tokens: MODEL_MAX_TOKENS,
            functions: &functions,
        };
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|error| format!("failed to serialize similar-code request: {error}"))?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(format!(
                "similar-code request exceeded the {MAX_REQUEST_BYTES}-byte limit"
            ));
        }
        bytes.push(b'\n');
        let response_bytes = self.exchange(&bytes, request_timeout)?;
        if response_bytes.is_empty() {
            return Err("similar-code provider closed without a response".to_owned());
        }
        if response_bytes.len() > MAX_RESPONSE_BYTES {
            return Err(format!(
                "similar-code response exceeded the {MAX_RESPONSE_BYTES}-byte limit"
            ));
        }
        let response: EmbedBatchResponse = serde_json::from_slice(&response_bytes)
            .map_err(|error| format!("failed to parse similar-code response: {error}"))?;
        validate_embed_response(&response, &functions)?;
        Ok(response)
    }

    fn exchange(&mut self, bytes: &[u8], request_timeout: Duration) -> Result<Vec<u8>, String> {
        let timeout = ProcessTimeout::start(self.terminator.clone(), request_timeout);
        let mut response_bytes = Vec::new();
        let io_result = self
            .stdin
            .write_all(bytes)
            .and_then(|()| self.stdin.flush())
            .map_err(|error| format!("failed to write similar-code request: {error}"))
            .and_then(|()| {
                self.stdout
                    .by_ref()
                    .take((MAX_RESPONSE_BYTES + 1) as u64)
                    .read_until(b'\n', &mut response_bytes)
                    .map_err(|error| format!("failed to read similar-code response: {error}"))
            });
        let timeout_result = timeout.finish();
        if let Err(error) = timeout_result {
            self.terminate();
            return Err(error);
        }
        if let Err(error) = io_result {
            self.terminate();
            return Err(error);
        }
        Ok(response_bytes)
    }

    fn terminate(&mut self) {
        let _ = self.terminator.terminate();
        if let Some(child) = self.child.take() {
            let _ = child.wait();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = join_reader("stderr", reader);
        }
    }
}

impl Drop for ProviderSession {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"operation\":\"shutdown\"}\n");
        let _ = self.stdin.flush();
        self.terminate();
    }
}

fn validate_embed_response(
    response: &EmbedBatchResponse,
    request: &[EmbedFunctionRequest<'_>],
) -> Result<(), String> {
    if response.protocol_version != WIRE_PROTOCOL_VERSION
        || response.embedding_semantics_version != EMBEDDING_SEMANTICS_VERSION
        || response.model_revision != MODEL_REVISION
        || response.dimensions != MODEL_DIMENSIONS
    {
        return Err("similar-code provider identity mismatch".to_owned());
    }
    if !response.timing.inference_ms.is_finite() || response.timing.inference_ms < 0.0 {
        return Err("similar-code provider returned invalid timing".to_owned());
    }
    let mut expected = request
        .iter()
        .map(|function| function.key)
        .collect::<Vec<_>>();
    let mut actual = response
        .vectors
        .iter()
        .map(|vector| vector.key)
        .collect::<Vec<_>>();
    expected.sort_unstable();
    actual.sort_unstable();
    if actual.windows(2).any(|pair| pair[0] == pair[1])
        || actual
            .iter()
            .any(|key| expected.binary_search(key).is_err())
    {
        return Err("similar-code provider returned duplicate or unknown vector keys".to_owned());
    }
    if response.vectors.iter().any(|vector| {
        vector.values.len() != MODEL_DIMENSIONS
            || vector.values.iter().any(|value| !value.is_finite())
    }) {
        return Err("similar-code provider returned an invalid vector".to_owned());
    }
    validate_completion_counts(response, request.len())?;
    validate_embedding_errors(response, &expected, &actual)?;
    validate_completion_status(response, request.len())
}

fn validate_completion_status(
    response: &EmbedBatchResponse,
    requested: usize,
) -> Result<(), String> {
    let completion = &response.completion;
    match response.status {
        EmbedCompletionStatus::Complete
            if response.vectors.len() == requested
                && response.errors.is_empty()
                && completion.skipped_functions == 0 => {}
        EmbedCompletionStatus::Partial
            if !response.vectors.is_empty()
                && response.vectors.len() < requested
                && !response.errors.is_empty() => {}
        EmbedCompletionStatus::Error
            if response.vectors.is_empty()
                && completion.skipped_functions == requested
                && !response.errors.is_empty() => {}
        _ => {
            return Err("similar-code provider returned an invalid completion state".to_owned());
        }
    }
    Ok(())
}

fn validate_completion_counts(
    response: &EmbedBatchResponse,
    requested: usize,
) -> Result<(), String> {
    let completion = &response.completion;
    if completion.requested_functions != requested
        || completion.embedded_functions != response.vectors.len()
        || completion.skipped_functions
            != completion
                .requested_functions
                .saturating_sub(completion.embedded_functions)
        || completion.truncated_functions
            != response
                .vectors
                .iter()
                .filter(|vector| vector.truncated)
                .count()
        || completion.applied_limits.max_tokens != MODEL_MAX_TOKENS
        || completion.applied_limits.batch_size == 0
        || completion.applied_limits.max_functions == 0
        || completion.applied_limits.max_total_source_bytes == 0
        || completion.applied_limits.max_source_bytes_per_function == 0
        || completion.applied_limits.timeout_ms == 0
    {
        return Err("similar-code provider returned inconsistent completion accounting".to_owned());
    }
    Ok(())
}

fn validate_embedding_errors(
    response: &EmbedBatchResponse,
    expected: &[u32],
    actual: &[u32],
) -> Result<(), String> {
    let mut error_keys = response
        .errors
        .iter()
        .filter_map(|error| error.key)
        .collect::<Vec<_>>();
    error_keys.sort_unstable();
    if error_keys.windows(2).any(|pair| pair[0] == pair[1])
        || error_keys
            .iter()
            .any(|key| expected.binary_search(key).is_err() || actual.binary_search(key).is_ok())
        || response.errors.iter().any(|error| {
            error.retryable
                || error.message.as_ref().is_some_and(|message| {
                    message.chars().count() > 2_000 || message.chars().any(char::is_control)
                })
                || error
                    .observed
                    .zip(error.limit)
                    .is_some_and(|(observed, limit)| {
                        observed <= limit
                            && matches!(
                                error.code,
                                EmbedErrorCode::FunctionLimit
                                    | EmbedErrorCode::TotalSourceBytesLimit
                                    | EmbedErrorCode::FunctionSourceBytesLimit
                                    | EmbedErrorCode::RequestTooLarge
                            )
                    })
        })
    {
        return Err("similar-code provider returned invalid error accounting".to_owned());
    }
    Ok(())
}

pub(super) fn embed_problem(response: &EmbedBatchResponse) -> String {
    let codes = response
        .errors
        .iter()
        .map(|error| match error.code {
            EmbedErrorCode::InvalidRequest => "invalid-request",
            EmbedErrorCode::ProtocolMismatch => "protocol-mismatch",
            EmbedErrorCode::EmbeddingSemanticsMismatch => "embedding-semantics-mismatch",
            EmbedErrorCode::ModelRevisionMismatch => "model-revision-mismatch",
            EmbedErrorCode::DimensionMismatch => "dimension-mismatch",
            EmbedErrorCode::MaxTokensMismatch => "max-tokens-mismatch",
            EmbedErrorCode::DuplicateFunctionKey => "duplicate-function-key",
            EmbedErrorCode::FunctionLimit => "function-limit",
            EmbedErrorCode::TotalSourceBytesLimit => "total-source-bytes-limit",
            EmbedErrorCode::FunctionSourceBytesLimit => "function-source-bytes-limit",
            EmbedErrorCode::Timeout => "timeout",
            EmbedErrorCode::ModelNotReady => "model-not-ready",
            EmbedErrorCode::InferenceFailed => "inference-failed",
            EmbedErrorCode::RequestTooLarge => "request-too-large",
        })
        .collect::<Vec<_>>()
        .join(", ");
    let messages = response
        .errors
        .iter()
        .filter_map(|error| error.message.as_deref())
        .collect::<Vec<_>>()
        .join("; ");
    if messages.is_empty() {
        format!(
            "similar-code provider returned {:?}: {codes}",
            response.status
        )
    } else {
        format!(
            "similar-code provider returned {:?}: {codes}: {messages}",
            response.status
        )
    }
}

fn provider_command(sidecar: &Path, allow_download: bool) -> Result<Command, String> {
    let sidecar = dunce::canonicalize(sidecar).map_err(|error| {
        format!(
            "failed to resolve similar-code companion {}: {error}",
            sidecar.display()
        )
    })?;
    let install_dir = sidecar.parent().ok_or_else(|| {
        format!(
            "similar-code companion {} has no install directory",
            sidecar.display()
        )
    })?;
    let mut command = Command::new(&sidecar);
    command
        .current_dir(install_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !allow_download {
        command.stdin(Stdio::piped());
    }
    fallow_process::close_inherited_descriptors(&mut command);
    restrict_environment(&mut command, allow_download);
    Ok(command)
}

fn restrict_environment(command: &mut Command, allow_download: bool) {
    let values = BASE_ENV
        .iter()
        .chain(allow_download.then_some(DOWNLOAD_ENV).into_iter().flatten())
        .filter_map(|key| std::env::var_os(key).map(|value| (*key, value)))
        .collect::<Vec<_>>();
    command.env_clear().envs(values);
    if !allow_download {
        command.env("FALLOW_SIMILAR_CODE_OFFLINE", "1");
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the reader thread owns its process-tree terminator"
)]
fn read_bounded(
    reader: impl Read,
    limit: usize,
    stream: &str,
    terminator: fallow_process::ProcessTreeTerminator,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(limit.min(16 * 1024));
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("failed to read similar-code {stream}: {error}"))?;
    if bytes.len() > limit {
        let _ = terminator.terminate();
        return Err(format!(
            "similar-code provider {stream} exceeded the {limit}-byte limit"
        ));
    }
    Ok(bytes)
}

fn join_reader(
    stream: &str,
    reader: std::thread::JoinHandle<Result<Vec<u8>, String>>,
) -> Result<Vec<u8>, String> {
    reader
        .join()
        .map_err(|_| format!("similar-code provider {stream} reader panicked"))?
}

#[derive(Deserialize)]
struct SidecarErrorEnvelope {
    protocol_version: u32,
    kind: String,
    error: SidecarErrorDetail,
}

#[derive(Deserialize)]
struct SidecarErrorDetail {
    code: String,
    message: String,
}

fn describe_exit_status(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exited with code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return format!("terminated by signal {signal}");
        }
    }
    format!("exited with {status}")
}

fn provider_exit_error(status: std::process::ExitStatus, stdout: &[u8], stderr: &[u8]) -> String {
    provider_exit_error_with_description(&describe_exit_status(status), stdout, stderr)
}

fn provider_exit_error_with_description(
    exit_description: &str,
    stdout: &[u8],
    stderr: &[u8],
) -> String {
    if let Ok(envelope) = serde_json::from_slice::<SidecarErrorEnvelope>(stdout)
        && envelope.protocol_version == WIRE_PROTOCOL_VERSION
        && envelope.kind == "similar-code-sidecar-error"
        && !envelope.error.message.trim().is_empty()
    {
        return format!(
            "similar-code provider {exit_description} ({}): {}",
            envelope.error.code, envelope.error.message
        );
    }
    let detail = String::from_utf8_lossy(stderr)
        .chars()
        .take(2_000)
        .collect::<String>()
        .trim()
        .to_owned();
    if detail.is_empty() {
        format!("similar-code provider {exit_description}")
    } else {
        format!("similar-code provider {exit_description}: {detail}")
    }
}

struct ProcessTimeout {
    done: mpsc::Sender<()>,
    timed_out: std::sync::Arc<std::sync::atomic::AtomicBool>,
    watcher: std::thread::JoinHandle<()>,
    duration: Duration,
}

impl ProcessTimeout {
    fn start(terminator: fallow_process::ProcessTreeTerminator, duration: Duration) -> Self {
        let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watcher_timed_out = std::sync::Arc::clone(&timed_out);
        let (done, receiver) = mpsc::channel();
        let watcher = std::thread::spawn(move || match receiver.recv_timeout(duration) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                watcher_timed_out.store(true, std::sync::atomic::Ordering::Release);
                let _ = terminator.terminate();
            }
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
        });
        Self {
            done,
            timed_out,
            watcher,
            duration,
        }
    }

    fn finish(self) -> Result<(), String> {
        let _ = self.done.send(());
        let _ = self.watcher.join();
        if self.timed_out.load(std::sync::atomic::Ordering::Acquire) {
            return Err(format!(
                "similar-code provider timed out after {} seconds",
                self.duration.as_secs_f64()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixture construction must fail immediately"
)]
mod tests {
    use super::*;

    #[test]
    fn discovery_only_accepts_a_sibling_file() {
        let temp = tempfile::tempdir().unwrap();
        let fallow = temp.path().join(if cfg!(windows) {
            "fallow.exe"
        } else {
            "fallow"
        });
        std::fs::write(&fallow, b"").unwrap();
        let error = discover_provider_from(&fallow, None).unwrap_err();
        assert!(error.contains("not found next to"));

        let sidecar = temp.path().join(if cfg!(windows) {
            "fallow-similar-code.exe"
        } else {
            "fallow-similar-code"
        });
        std::fs::write(&sidecar, b"").unwrap();
        assert_eq!(
            discover_provider_from(&fallow, None).unwrap(),
            dunce::canonicalize(sidecar).unwrap()
        );
    }

    #[test]
    fn the_sibling_provider_comes_before_the_launcher_provider() {
        let sibling = PathBuf::from("/install/fallow-similar-code");
        let launcher = PathBuf::from("/project/node_modules/x/fallow-similar-code");
        assert_eq!(
            select_provider(Ok(sibling.clone()), Some(Ok(launcher.clone()))).unwrap(),
            sibling
        );
        assert_eq!(
            select_provider(Err("no sibling".to_owned()), Some(Ok(launcher.clone()))).unwrap(),
            launcher
        );
        assert_eq!(
            select_provider(
                Err("no sibling".to_owned()),
                Some(Err("bad signature".to_owned()))
            )
            .unwrap_err(),
            "bad signature"
        );
        assert_eq!(
            select_provider(Err("no sibling".to_owned()), None).unwrap_err(),
            "no sibling"
        );
    }

    /// An npm platform package keeps the `fallow` binary in `node_modules`.
    fn npm_install_fallow(temp: &Path) -> PathBuf {
        let package_dir = temp
            .join("node_modules")
            .join("@fallow-cli")
            .join("linux-x64-gnu");
        std::fs::create_dir_all(&package_dir).unwrap();
        let fallow = package_dir.join("fallow");
        std::fs::write(&fallow, b"").unwrap();
        fallow
    }

    /// A Homebrew or `cargo install` binary has no npm launcher, so the
    /// npm-only commands cannot help (fallow-rs/fallow#4609).
    #[test]
    fn missing_provider_of_a_binary_outside_node_modules_names_its_install_directory() {
        let temp = tempfile::tempdir().unwrap();
        let fallow = temp.path().join("fallow");
        std::fs::write(&fallow, b"").unwrap();
        let error = discover_provider_from(&fallow, None).unwrap_err();
        let version = env!("CARGO_PKG_VERSION");
        let install_dir = dunce::canonicalize(temp.path()).unwrap();
        assert!(error.contains("is not the npm install"), "{error}");
        assert!(
            error.contains(&format!("`{}`", install_dir.display())),
            "{error}"
        );
        assert!(error.contains(&format!("v{version}")), "{error}");
        assert!(
            error.contains(&format!(
                "npm install --global fallow@{version} fallow-similar-code@{version}"
            )),
            "{error}"
        );
        assert!(!error.contains("devDependency"), "{error}");
    }

    #[test]
    fn missing_provider_names_the_npm_install_command() {
        let temp = tempfile::tempdir().unwrap();
        let fallow = npm_install_fallow(temp.path());
        let error = discover_provider_from(&fallow, None).unwrap_err();
        assert!(error.contains(&format!(
            "npm install --save-dev fallow-similar-code@{}",
            env!("CARGO_PKG_VERSION")
        )));
    }

    #[test]
    fn missing_provider_uses_the_package_manager_of_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let fallow = npm_install_fallow(temp.path());
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("bun.lock"), "").unwrap();
        let error = discover_provider_from(&fallow, Some(project.path())).unwrap_err();
        assert!(
            error.contains(&format!(
                "`bun add -d fallow-similar-code@{}`",
                env!("CARGO_PKG_VERSION")
            )),
            "{error}"
        );
    }

    /// Yarn 1 refuses `yarn add -D` at a workspace root without `-W`
    /// (fallow-rs/fallow#4519).
    #[test]
    fn missing_provider_adds_the_yarn_classic_workspace_root_flag() {
        let temp = tempfile::tempdir().unwrap();
        let fallow = npm_install_fallow(temp.path());
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join("package.json"),
            r#"{"private":true,"workspaces":["packages/*"]}"#,
        )
        .unwrap();
        std::fs::write(project.path().join("yarn.lock"), "# yarn lockfile v1\n").unwrap();
        let error = discover_provider_from(&fallow, Some(project.path())).unwrap_err();
        assert!(
            error.contains(&format!(
                "`yarn add -D -W fallow-similar-code@{}`",
                env!("CARGO_PKG_VERSION")
            )),
            "{error}"
        );
    }

    #[test]
    fn provider_environment_excludes_project_and_provider_overrides() {
        let mut command = Command::new("fallow-similar-code");
        restrict_environment(&mut command, false);
        // `Command`'s Debug output lists environment entries on Unix only, so
        // inspect the explicit environment instead of the rendered string.
        let set = |key: &str| {
            command
                .get_envs()
                .any(|(name, value)| name == key && value.is_some())
        };
        assert!(set("FALLOW_SIMILAR_CODE_OFFLINE"));
        assert!(!set("FALLOW_SIMILAR_CODE_BIN"));
        assert!(!set("PATH"));
        assert!(BASE_ENV.contains(&"FALLOW_SIMILAR_CODE_CACHE_DIR"));
        assert!(BASE_ENV.contains(&"LOCALAPPDATA"));
        assert!(BASE_ENV.contains(&"XDG_CACHE_HOME"));
    }

    #[cfg(unix)]
    #[test]
    fn request_timeout_bounds_blocked_provider_stdin_and_reaps_process() {
        const SERIALIZATION_HEADROOM_BYTES: usize = 1024;

        let temp = tempfile::tempdir().unwrap();
        let sidecar = temp.path().join("fallow-similar-code");
        fallow_engine::stub_executable::write_stub_executable(&sidecar, "#!/bin/sh\nsleep 5\n");

        let mut session = ProviderSession::spawn(&sidecar).unwrap();
        let source = "x".repeat(MAX_REQUEST_BYTES - SERIALIZATION_HEADROOM_BYTES);
        let error = session
            .embed_with_timeout(&[(0, &source)], Duration::from_millis(250))
            .unwrap_err();

        assert!(error.contains("timed out after 0.25 seconds"), "{error}");
        assert!(session.child.is_none(), "timed-out provider was not reaped");
    }

    #[test]
    fn provider_exit_prefers_the_typed_sidecar_error() {
        let stdout = br#"{"protocol_version":2,"kind":"similar-code-sidecar-error","error":{"code":"sidecar-error","message":"response header timed out","retryable":false}}"#;

        assert_eq!(
            provider_exit_error_with_description("exited with code 2", stdout, b"generic stderr"),
            "similar-code provider exited with code 2 (sidecar-error): response header timed out"
        );
    }

    #[test]
    fn provider_exit_formats_code_and_stderr_without_duplicate_status_wording() {
        assert_eq!(
            provider_exit_error_with_description("exited with code 1", b"", b""),
            "similar-code provider exited with code 1"
        );
        assert_eq!(
            provider_exit_error_with_description("exited with code 1", b"", b"model cache corrupt"),
            "similar-code provider exited with code 1: model cache corrupt"
        );
    }

    #[cfg(unix)]
    #[test]
    fn describe_exit_status_formats_exit_codes_and_signals_cleanly() {
        use std::os::unix::process::ExitStatusExt as _;

        let exit_one = std::process::ExitStatus::from_raw(1 << 8);
        assert_eq!(describe_exit_status(exit_one), "exited with code 1");
        assert_eq!(
            provider_exit_error(exit_one, b"", b"boom"),
            "similar-code provider exited with code 1: boom"
        );

        let sigkill = std::process::ExitStatus::from_raw(9);
        assert_eq!(describe_exit_status(sigkill), "terminated by signal 9");
        assert_eq!(
            provider_exit_error(sigkill, b"", b""),
            "similar-code provider terminated by signal 9"
        );
    }
}
