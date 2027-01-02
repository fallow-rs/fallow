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

impl TypeAwareFileChanges {
    fn everything() -> Self {
        Self {
            invalidate_all: true,
            ..Self::default()
        }
    }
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

/// Explicitly owned semantic sidecar session for one canonical project root.
pub struct TypeAwareSession {
    pub(super) root: PathBuf,
    sidecar: PathBuf,
    /// True when `FALLOW_TYPE_AWARE_BIN` names the sidecar.
    from_override: bool,
    run_external_code: bool,
    /// The time limit of one request.
    pub(super) timeout: Duration,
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

    /// Start a root-bound persistent session with an already-resolved sidecar.
    pub(super) fn new_with_sidecar(
        root: &Path,
        sidecar: SidecarTarget<'_>,
        run_external_code: bool,
    ) -> Result<Self, TypeAwareError> {
        Self::new_inner(root, Some(sidecar), run_external_code, None)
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
        explicit_sidecar: Option<SidecarTarget<'_>>,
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
        let found;
        let sidecar = if let Some(sidecar) = explicit_sidecar {
            sidecar
        } else {
            found = discover_type_aware_sidecar(&root)?;
            found.target()
        };
        let process = TypeAwareSessionProcess::spawn(sidecar, &root, run_external_code)?;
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
            sidecar: sidecar.path.to_path_buf(),
            from_override: sidecar.from_override,
            run_external_code,
            timeout: sidecar_timeout(),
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
        let response = self.request_with_retry(request, changes);
        drop(self.process.take_if(|process| !process.healthy));
        response
    }

    fn request_with_retry<Request, Response>(
        &mut self,
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<Response, TypeAwareError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        let everything = TypeAwareFileChanges::everything();
        let changes = if self.process.is_none() || self.scope_root_changed() {
            self.restart()?;
            Some(&everything)
        } else {
            changes
        };
        let first_error = match self.request_once(request, changes) {
            Ok(response) => return Ok(response),
            Err(SessionExchangeError::NonRetryable(error)) => return Err(error),
            Err(SessionExchangeError::Retryable(error)) => error,
        };
        self.restart()?;
        self.request_once(request, Some(&everything))
            .map_err(|error| {
                TypeAwareError::from(format!(
                    "persistent type-aware request failed after one restart: {first_error}; {}",
                    error.into_error()
                ))
            })
    }

    pub(in crate::type_aware) fn serialized_request_byte_len<Request>(
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<usize, TypeAwareError>
    where
        Request: Serialize + ?Sized,
    {
        let line_len = |changes| {
            session_request_line(request, changes, u64::MAX, u64::MAX).map(|line| line.len())
        };
        let primary_len = line_len(changes)?;
        let retry_len = line_len(Some(&TypeAwareFileChanges::everything()))?;
        Ok(primary_len.max(retry_len))
    }

    fn request_once<Request, Response>(
        &mut self,
        request: &Request,
        changes: Option<&TypeAwareFileChanges>,
    ) -> Result<Response, SessionExchangeError>
    where
        Request: Serialize + ?Sized,
        Response: DeserializeOwned,
    {
        let Some(process) = self.process.as_mut() else {
            return Err(SessionExchangeError::Retryable(
                "persistent type-aware process is closed".to_string().into(),
            ));
        };
        let (request_id, revision) = (self.request_id + 1, self.revision + 1);
        let mut line = sized_request_line(request, changes, request_id, revision)
            // The process did not get these changes, so its state is stale.
            .inspect_err(|_| process.healthy &= changes.is_none())?
            .into_bytes();
        line.push(b'\n');
        self.request_id = request_id;
        self.revision = revision;
        let response = process.exchange_line(line, self.timeout)?;
        decode_response(&response, request_id, revision).map_err(|error| {
            process.healthy = false;
            SessionExchangeError::Retryable(error)
        })
    }

    /// Whether the read scope base of the root differs from the one that the
    /// running process got.
    ///
    /// The process reads it from the environment at its start, so a checkout
    /// that appears or goes away needs a new process (fallow-rs/fallow#6990).
    fn scope_root_changed(&self) -> bool {
        self.process.as_ref().is_some_and(|process| {
            process.scope_root != fallow_config::project_scope_base(&self.root)
        })
    }

    fn restart(&mut self) -> Result<(), TypeAwareError> {
        self.ensure_owner_open()?;
        drop(self.process.take());
        self.process = Some(TypeAwareSessionProcess::spawn(
            SidecarTarget {
                path: &self.sidecar,
                from_override: self.from_override,
            },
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
        if let Some(process) = self.process.take() {
            process.shut_down();
        }
    }
}

fn session_request_line<Request: Serialize + ?Sized>(
    request: &Request,
    file_changes: Option<&TypeAwareFileChanges>,
    request_id: u64,
    revision: u64,
) -> Result<String, TypeAwareError> {
    SessionRequest {
        r#type: SESSION_ENVELOPE_TYPES[0],
        request_id,
        revision,
        request,
        file_changes,
    }
    .to_line()
    .map_err(|error| {
        TypeAwareError::from(format!(
            "failed to serialize persistent type-aware request: {error}"
        ))
    })
}

/// [`session_request_line`] within [`MAX_REQUEST_BYTES`].
///
/// An oversized line is retryable only when a long list of changes makes it
/// too long. The retry sends `invalidate_all` instead of that list.
fn sized_request_line<Request: Serialize + ?Sized>(
    request: &Request,
    changes: Option<&TypeAwareFileChanges>,
    request_id: u64,
    revision: u64,
) -> Result<String, SessionExchangeError> {
    let line = session_request_line(request, changes, request_id, revision)
        .map_err(SessionExchangeError::NonRetryable)?;
    if line.len() <= MAX_REQUEST_BYTES {
        return Ok(line);
    }
    let error = TypeAwareError::from(format!(
        "persistent type-aware request exceeded the {MAX_REQUEST_BYTES} byte limit"
    ));
    let fits_without_list = changes.is_some_and(|changes| !changes.invalidate_all)
        && session_request_line(
            request,
            Some(&TypeAwareFileChanges::everything()),
            u64::MAX,
            u64::MAX,
        )
        .is_ok_and(|line| line.len() <= MAX_REQUEST_BYTES);
    Err(if fits_without_list {
        SessionExchangeError::Retryable(error)
    } else {
        SessionExchangeError::NonRetryable(error)
    })
}

fn decode_response<Response: DeserializeOwned>(
    bytes: &[u8],
    request_id: u64,
    revision: u64,
) -> Result<Response, TypeAwareError> {
    let response: SessionResponse<Response> = serde_json::from_slice(bytes).map_err(|error| {
        TypeAwareError::from(format!(
            "failed to parse persistent type-aware response: {error}"
        ))
    })?;
    if response.request_id != request_id || response.revision != revision {
        return Err(TypeAwareError::from(
            "persistent type-aware response identity mismatch".to_string(),
        ));
    }
    Ok(response.response)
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
