//! Persistent semantic sessions, revisions, invalidation, and bounded restart.

use super::*;

/// Project-relative changes applied before the next persistent semantic query.
#[derive(Debug, Default, Clone, Serialize)]
pub struct TypeAwareFileChanges {
    /// Project-relative paths whose contents changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<PathBuf>,
    /// Project-relative paths created since the last query.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created: Vec<PathBuf>,
    /// Project-relative paths deleted since the last query.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<PathBuf>,
    /// Discard the session's entire semantic state instead of applying the
    /// per-file lists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invalidate_all: bool,
}

#[derive(Serialize)]
struct SessionRequest<'a, Request: ?Sized> {
    r#type: &'static str,
    request_id: u64,
    revision: u64,
    request: &'a Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_changes: Option<&'a TypeAwareFileChanges>,
}

impl<Request: Serialize + ?Sized> SessionRequest<'_, Request> {
    /// The request as one line, without its line feed. The sidecar reads the
    /// session with `node:readline`, which also ends a line at U+2028 and
    /// U+2029. Both are legal in a JSON string, for example in a file path, so
    /// the line has their JSON escapes.
    fn to_line(&self) -> serde_json::Result<String> {
        let line = serde_json::to_string(self)?;
        Ok(if line.contains(['\u{2028}', '\u{2029}']) {
            line.replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029")
        } else {
            line
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionResponse<Response> {
    request_id: u64,
    revision: u64,
    response: Response,
}

pub(super) struct TypeAwareSessionProcess {
    /// The read scope base that the process got at its start.
    scope_root: PathBuf,
    _child: fallow_process::ScopedChild,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    terminator: fallow_process::ProcessTreeTerminator,
    _active: ActiveSidecarGuard,
    stderr_reader: Option<std::thread::JoinHandle<Result<Vec<u8>, String>>>,
}

impl TypeAwareSessionProcess {
    pub(super) fn spawn(
        sidecar: &Path,
        root: &Path,
        run_external_code: bool,
    ) -> Result<Self, TypeAwareError> {
        let termination_epoch = SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst);
        // Read before the command reads it. A checkout that appears between
        // the two reads then costs one more restart, not a stale process.
        let scope_root = fallow_config::project_scope_base(root);
        let mut command =
            sidecar_command(sidecar, root, run_external_code).map_err(TypeAwareError::from)?;
        command.arg("--session");
        let mut child =
            fallow_process::ScopedChild::spawn_process_tree(&mut command).map_err(|error| {
                TypeAwareError::from(format!(
                    "failed to spawn persistent {}: {error}",
                    sidecar.display()
                ))
            })?;
        let terminator = child.process_tree_terminator().ok_or_else(|| {
            TypeAwareError::from(
                "persistent type-aware sidecar process tree was not available".to_string(),
            )
        })?;
        let active = ActiveSidecarGuard::register(terminator.clone());
        if SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst) != termination_epoch {
            let _ = terminator.terminate();
            return Err(TypeAwareError::from(
                "persistent type-aware sidecar start was cancelled".to_string(),
            ));
        }
        let stdin = child.take_stdin().ok_or_else(|| {
            TypeAwareError::from("persistent type-aware stdin was unavailable".to_string())
        })?;
        let stdout = child.take_stdout().ok_or_else(|| {
            TypeAwareError::from("persistent type-aware stdout was unavailable".to_string())
        })?;
        let stderr = child.take_stderr().ok_or_else(|| {
            TypeAwareError::from("persistent type-aware stderr was unavailable".to_string())
        })?;
        let stderr_terminator = terminator.clone();
        let stderr_reader = std::thread::spawn(move || {
            read_bounded_stream(stderr, MAX_STDERR_BYTES, "stderr", Some(stderr_terminator))
        });
        Ok(Self {
            scope_root,
            _child: child,
            stdin,
            stdout: BufReader::new(stdout),
            terminator,
            _active: active,
            stderr_reader: Some(stderr_reader),
        })
    }

    fn terminate(&mut self) {
        let _ = self.terminate_and_read_stderr();
    }

    /// End the process and return the stderr that it wrote, bounded.
    fn terminate_and_read_stderr(&mut self) -> String {
        let _ = self.terminator.terminate();
        self.stderr_reader
            .take()
            .and_then(|reader| join_sidecar_worker("stderr reader", reader).ok())
            .map(|bytes| {
                super::process::bounded_text(&bytes, MAX_STDERR_CHARS)
                    .trim()
                    .to_owned()
            })
            .unwrap_or_default()
    }
}

/// Explicitly owned semantic sidecar session for one canonical project root.
pub struct TypeAwareSession {
    pub(super) root: PathBuf,
    pub(super) sidecar: PathBuf,
    pub(super) run_external_code: bool,
    pub(super) process: Option<TypeAwareSessionProcess>,
    pub(super) request_id: u64,
    pub(super) revision: u64,
    pub(super) cancellation: Option<Arc<AtomicBool>>,
}

impl TypeAwareSession {
    /// Start a root-bound persistent semantic session.
    pub fn new(root: &Path) -> Result<Self, TypeAwareError> {
        let run_external_code = effective_run_external_code().map_err(TypeAwareError::from)?;
        Self::new_inner(root, None, run_external_code, None)
    }

    /// Start a root-bound persistent session using an already-resolved sidecar path.
    pub(super) fn new_with_sidecar(
        root: &Path,
        sidecar: &Path,
        run_external_code: bool,
    ) -> Result<Self, TypeAwareError> {
        Self::new_inner(root, Some(sidecar.to_path_buf()), run_external_code, None)
    }

    /// Start a root-bound session that cannot restart after its owner cancels.
    pub fn new_cancellable(
        root: &Path,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Self, TypeAwareError> {
        let run_external_code = effective_run_external_code().map_err(TypeAwareError::from)?;
        Self::new_inner(root, None, run_external_code, Some(cancellation))
    }

    fn new_inner(
        root: &Path,
        explicit_sidecar: Option<PathBuf>,
        run_external_code: bool,
        cancellation: Option<Arc<AtomicBool>>,
    ) -> Result<Self, TypeAwareError> {
        if cancellation
            .as_ref()
            .is_some_and(|cancelled| cancelled.load(Ordering::SeqCst))
        {
            return Err(TypeAwareError::from(
                "type-aware session owner is closing".to_string(),
            ));
        }
        let root = canonicalize_root(root)?;
        let sidecar = match explicit_sidecar {
            Some(path) => path,
            None => discover_type_aware_sidecar(&root)?,
        };
        let process = TypeAwareSessionProcess::spawn(&sidecar, &root, run_external_code)?;
        if cancellation
            .as_ref()
            .is_some_and(|cancelled| cancelled.load(Ordering::SeqCst))
        {
            drop(process);
            return Err(TypeAwareError::from(
                "type-aware session owner closed during startup".to_string(),
            ));
        }
        Ok(Self {
            root,
            sidecar,
            run_external_code,
            process: Some(process),
            request_id: 0,
            revision: 0,
            cancellation,
        })
    }

    pub(in crate::type_aware) fn run_semantic_request<Request, Response>(
        &mut self,
        root: &Path,
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<Response, TypeAwareError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        self.ensure_owner_open()?;
        let root = canonicalize_root(root)?;
        if root != self.root {
            return Err(TypeAwareError::from(format!(
                "type-aware session root mismatch: expected {}, received {}",
                self.root.display(),
                root.display()
            )));
        }
        let invalidate_all = TypeAwareFileChanges {
            invalidate_all: true,
            ..TypeAwareFileChanges::default()
        };
        // The process reads its scope root from the environment at its start,
        // so a checkout that appears or goes away needs a new process
        // (fallow-rs/fallow#6990).
        let changes = if self.scope_root_changed() {
            self.restart()?;
            Some(&invalidate_all)
        } else {
            changes
        };
        match self.request_once(request, changes) {
            Ok(response) => Ok(response),
            Err(first_error) => {
                self.restart()?;
                self.request_once(request, Some(&invalidate_all)).map_err(|error| {
                    TypeAwareError::from(format!(
                        "persistent type-aware request failed after one restart: {first_error}; {error}"
                    ))
                })
            }
        }
    }

    pub(in crate::type_aware) fn serialized_request_byte_len<Request>(
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<usize, TypeAwareError>
    where
        Request: Serialize + ?Sized,
    {
        let serialize_len = |file_changes| {
            let envelope = SessionRequest {
                r#type: SESSION_ENVELOPE_TYPES[0],
                request_id: u64::MAX,
                revision: u64::MAX,
                request,
                file_changes,
            };
            envelope.to_line().map(|line| line.len()).map_err(|error| {
                TypeAwareError::from(format!(
                    "failed to serialize persistent type-aware request: {error}"
                ))
            })
        };
        let primary_len = serialize_len(changes)?;
        let invalidate_all = TypeAwareFileChanges {
            invalidate_all: true,
            ..TypeAwareFileChanges::default()
        };
        let retry_len = serialize_len(Some(&invalidate_all))?;
        Ok(primary_len.max(retry_len))
    }

    fn request_once<Request, Response>(
        &mut self,
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<Response, TypeAwareError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        self.request_id += 1;
        self.revision += 1;
        let envelope = SessionRequest {
            r#type: SESSION_ENVELOPE_TYPES[0],
            request_id: self.request_id,
            revision: self.revision,
            request,
            file_changes: changes,
        };
        let mut line = envelope.to_line().map_err(|error| {
            TypeAwareError::from(format!(
                "failed to serialize persistent type-aware request: {error}"
            ))
        })?;
        if line.len() > MAX_REQUEST_BYTES {
            return Err(TypeAwareError::from(format!(
                "persistent type-aware request exceeded the {MAX_REQUEST_BYTES} byte limit"
            )));
        }
        line.push('\n');
        let process = self.process.as_mut().ok_or_else(|| {
            TypeAwareError::from("persistent type-aware process is closed".to_string())
        })?;
        if let Err(error) = process
            .stdin
            .write_all(line.as_bytes())
            .and_then(|()| process.stdin.flush())
        {
            // A sidecar that exits at startup breaks the pipe. Its stderr
            // names the cause (fallow-rs/fallow#6343).
            let stderr = process.terminate_and_read_stderr();
            let suffix = if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            };
            return Err(TypeAwareError::from(format!(
                "failed to write persistent type-aware request: {error}{suffix}"
            )));
        }
        let timeout = SidecarTimeout::start(process.terminator.clone(), sidecar_timeout());
        let mut response_bytes = Vec::new();
        process
            .stdout
            .by_ref()
            .take((MAX_SEMANTIC_RESPONSE_BYTES + 1) as u64)
            .read_until(b'\n', &mut response_bytes)
            .map_err(|error| {
                TypeAwareError::from(format!(
                    "failed to read persistent type-aware response: {error}"
                ))
            })?;
        timeout.finish().map_err(TypeAwareError::from)?;
        if response_bytes.is_empty() {
            let stderr = process.terminate_and_read_stderr();
            let suffix = if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            };
            return Err(TypeAwareError::from(format!(
                "persistent type-aware sidecar closed without a response{suffix}"
            )));
        }
        if response_bytes.len() > MAX_SEMANTIC_RESPONSE_BYTES {
            return Err(TypeAwareError::from(format!(
                "persistent type-aware response exceeded the {MAX_SEMANTIC_RESPONSE_BYTES} byte limit"
            )));
        }
        let response: SessionResponse<Response> =
            serde_json::from_slice(&response_bytes).map_err(|error| {
                TypeAwareError::from(format!(
                    "failed to parse persistent type-aware response: {error}"
                ))
            })?;
        if response.request_id != self.request_id || response.revision != self.revision {
            return Err(TypeAwareError::from(
                "persistent type-aware response identity mismatch".to_string(),
            ));
        }
        Ok(response.response)
    }

    /// Whether the read scope base of the root differs from the one that the
    /// running process got.
    fn scope_root_changed(&self) -> bool {
        self.process.as_ref().is_some_and(|process| {
            process.scope_root != fallow_config::project_scope_base(&self.root)
        })
    }

    fn restart(&mut self) -> Result<(), TypeAwareError> {
        self.ensure_owner_open()?;
        if let Some(mut process) = self.process.take() {
            process.terminate();
        }
        self.process = Some(TypeAwareSessionProcess::spawn(
            &self.sidecar,
            &self.root,
            self.run_external_code,
        )?);
        self.ensure_owner_open()?;
        Ok(())
    }

    fn ensure_owner_open(&self) -> Result<(), TypeAwareError> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(|cancelled| cancelled.load(Ordering::SeqCst))
        {
            return Err(TypeAwareError::from(
                "type-aware session owner is closing".to_string(),
            ));
        }
        Ok(())
    }
}

impl Drop for TypeAwareSession {
    fn drop(&mut self) {
        if let Some(process) = self.process.as_mut() {
            let _ = process.stdin.write_all(b"{\"type\":\"shutdown\"}\n");
            let _ = process.stdin.flush();
            process.terminate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_separator_in_a_path_does_not_end_the_request_line() {
        let path = "src/a\u{2028}b\u{2029}c.ts";
        let line = SessionRequest {
            r#type: SESSION_ENVELOPE_TYPES[0],
            request_id: 1,
            revision: 1,
            request: path,
            file_changes: None,
        }
        .to_line()
        .expect("line");

        assert!(!line.contains(['\n', '\u{2028}', '\u{2029}']), "{line}");
        let sent: serde_json::Value = serde_json::from_str(&line).expect("json");
        assert_eq!(sent["request"], path);
    }
}
