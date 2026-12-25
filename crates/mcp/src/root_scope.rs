//! Confine the project root of a tool call, and the baseline files that a
//! call saves.
//!
//! The CLI confines each file that it writes to the `--root` that it gets, to
//! the Git work tree of that root, and to a few shared directories (the temp
//! directories and the CI workspace). A tool call chooses that root, so the
//! CLI guard alone lets a call write in any directory that the user can
//! write. The server therefore accepts the root of a tool that takes a `root`
//! only inside an allowed directory:
//!
//! - each `file://` root that the client declares in `roots/list`;
//! - the working directory of the server, when the client has no roots
//!   capability or declares an empty list.
//!
//! A missing or `null` `root` means the working directory of the server, as it
//! does for the CLI, so it is checked too. When the client declares roots but
//! the server cannot read them, the call is refused. From protocol
//! `2026-07-28`, the server asks for the roots with `InputRequiredResult`,
//! because the protocol forbids a request from the server to the client.
//!
//! `FALLOW_MCP_ALLOW_ANY_ROOT=1` turns the root check off, for a user who
//! analyzes a sibling directory on purpose.
//!
//! A save parameter (`save_baseline`, `save_regression_baseline`,
//! `save_snapshot`) can name an existing file. The server refuses the call
//! when that file is not a file that fallow saves, so a call cannot replace a
//! source file or a manifest. This check stays on with the opt-out.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::model::{InputRequest, InputRequiredResult, InputResponses, ProtocolVersion};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value};
use tokio::sync::Mutex;

/// The environment variable that turns the root check off.
pub const ALLOW_ANY_ROOT_ENV: &str = "FALLOW_MCP_ALLOW_ANY_ROOT";

/// The `code` of a refused `root`.
pub const ROOT_OUTSIDE_SCOPE_CODE: &str = "FALLOW_MCP_ROOT_OUTSIDE_SCOPE";
/// The `code` of a call refused because the client roots cannot be read.
pub const ROOTS_UNAVAILABLE_CODE: &str = "FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE";
/// The `code` of a refused save path.
pub const SAVE_TARGET_CODE: &str = "FALLOW_MCP_SAVE_TARGET_NOT_FALLOW";

/// The key of the roots request in `inputRequests` and `inputResponses`.
pub const ROOTS_INPUT_KEY: &str = "fallow_client_roots";

/// How long the server waits for the answer to `roots/list`.
const ROOTS_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the server keeps the roots of a client that does not declare
/// `roots.listChanged`. Such a client sends no notice of a change, so the
/// server reads the list again after this time. The time also covers the
/// retry rounds of one tool call on protocol `2026-07-28`.
const UNNOTIFIED_ROOTS_TTL: Duration = Duration::from_secs(30);

/// The largest existing save target that the server reads to classify it.
/// A larger file is refused: no baseline or snapshot that fallow saves gets
/// near this size.
const MAX_CLASSIFIED_BYTES: u64 = 256 * 1024 * 1024;

const ROOT_HELP: &str = "Add the directory as a root in the MCP client, or start the server \
                         with FALLOW_MCP_ALLOW_ANY_ROOT=1 to accept any root.";

/// Why the server refuses a tool call before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub help: &'static str,
}

impl Refusal {
    /// The error body of the tool result.
    pub fn body(&self) -> String {
        crate::tools::typed_validation_error_body(self.message.clone(), self.code, self.help, "mcp")
    }

    /// The error text of a refused Code Mode host call.
    pub fn host_call_error(&self) -> String {
        format!("{}: {} {}", self.code, self.message, self.help)
    }
}

/// The tool parameters that save a file. The CLI resolves a relative path
/// against its working directory, which is the working directory of the
/// server.
const SAVE_PARAMS: [&str; 3] = ["save_baseline", "save_regression_baseline", "save_snapshot"];

/// The directories inside which a tool call may name its `root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootScope {
    /// The check is off.
    Any,
    /// Canonical directories. A root must be one of them or lie below one.
    Within(Vec<PathBuf>),
}

/// Whether the value of [`ALLOW_ANY_ROOT_ENV`] turns the check off.
pub fn allows_any_root(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "1" | "true"))
}

/// The path of a `file://` root of the client. Other schemes give `None`.
pub fn root_uri_path(uri: &str) -> Option<PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

#[expect(
    deprecated,
    reason = "roots stay in the protocol versions that current clients speak"
)]
fn listed_paths(result: &rmcp::model::ListRootsResult) -> Vec<PathBuf> {
    result
        .roots
        .iter()
        .filter_map(|root| root_uri_path(&root.uri))
        .collect()
}

impl RootScope {
    /// The scope for an answer of the client. An empty list gives `cwd`. A
    /// root that does not exist, or that is not a `file://` root, is left
    /// out, so a list without a usable root accepts no root at all.
    pub fn for_listed(listed: Option<&[PathBuf]>, cwd: &Path) -> Self {
        match listed {
            Some(roots) if !roots.is_empty() => {
                Self::Within(roots.iter().filter_map(|root| canonical(root)).collect())
            }
            _ => Self::Within(canonical(cwd).into_iter().collect()),
        }
    }

    /// Check the `root` and the save parameters of one tool call. `cwd` is
    /// the working directory of the server and of the CLI that it starts.
    pub fn check_arguments(
        &self,
        arguments: &Map<String, Value>,
        cwd: &Path,
    ) -> Result<(), Refusal> {
        match arguments.get("root") {
            None | Some(Value::Null) => self.check_root(".", cwd)?,
            Some(Value::String(root)) => self.check_root(root, cwd)?,
            // The tool rejects a root of another type when it parses its
            // parameters.
            Some(_) => {}
        }
        let root_arg = arguments
            .get("root")
            .and_then(Value::as_str)
            .filter(|root| !root.is_empty())
            .unwrap_or(".");
        let explicit_config = arguments
            .get("config")
            .and_then(Value::as_str)
            .filter(|cfg| !cfg.is_empty());
        if let Some(config) = explicit_config {
            if fallow_config::is_code_config_path(Path::new(config)) {
                self.check_code_config(config, root_arg, cwd)?;
            }
        } else if let Ok(Some(discovered)) =
            fallow_config::FallowConfig::try_find_config_path_with_trust(
                &cwd.join(root_arg),
                fallow_config::CodeConfigTrust::Allow,
            )
            && fallow_config::is_code_config_path(&discovered)
        {
            self.check_code_config(&discovered.to_string_lossy(), root_arg, cwd)?;
        }
        for param in SAVE_PARAMS {
            if let Some(path) = arguments.get(param).and_then(Value::as_str) {
                check_save_target(param, path, cwd)?;
            }
        }
        Ok(())
    }

    /// Refuse a code config (`fallow.config.{ts,mts,js,mjs}`) outside the
    /// allowed roots, even when `FALLOW_MCP_ALLOW_ANY_ROOT` is enabled (in
    /// which case it must stay inside the analyzed project scope base).
    fn check_code_config(&self, config: &str, root_arg: &str, cwd: &Path) -> Result<(), Refusal> {
        let allowed = match self {
            Self::Within(_) => self.contains(config, cwd),
            Self::Any => {
                let project_base = fallow_config::project_scope_base(&cwd.join(root_arg));
                Self::Within(vec![project_base]).contains(config, cwd)
            }
        };
        if allowed {
            return Ok(());
        }
        Err(Refusal {
            code: "FALLOW_CODE_CONFIG_UNTRUSTED",
            message: format!(
                "refusing to execute code config `{config}` outside the allowed project roots."
            ),
            help: "Use a code config inside the allowed project roots.",
        })
    }

    /// Whether `path` resolves inside an allowed directory. Without a check,
    /// every path does.
    pub fn contains(&self, path: &str, cwd: &Path) -> bool {
        match self {
            Self::Any => true,
            Self::Within(dirs) => resolve(Path::new(path), cwd)
                .is_some_and(|resolved| dirs.iter().any(|dir| resolved.starts_with(dir))),
        }
    }

    /// Check one `root` value. An empty value means the working directory of
    /// the server, as it does for the CLI.
    pub fn check_root(&self, root: &str, cwd: &Path) -> Result<(), Refusal> {
        let root = if root.is_empty() { "." } else { root };
        let Self::Within(dirs) = self else {
            return Ok(());
        };
        if self.contains(root, cwd) {
            return Ok(());
        }
        let allowed = if dirs.is_empty() {
            "no directory, because no root of the client exists".to_string()
        } else {
            dirs.iter()
                .map(|dir| format!("`{}`", dir.display()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        Err(Refusal {
            code: ROOT_OUTSIDE_SCOPE_CODE,
            message: format!(
                "root `{root}` is outside the directories that this server may analyze \
                 ({allowed}). The server accepts a root inside a root that the MCP client \
                 declares, or inside the working directory of the server when the client \
                 declares no root. A call without a root uses the working directory of the \
                 server."
            ),
            help: ROOT_HELP,
        })
    }
}

/// The result of the root lookup for one tool call.
pub enum Lookup {
    /// The call runs with this scope.
    Scope(RootScope),
    /// The client must answer the roots request and call the tool again.
    Ask(InputRequiredResult),
    /// The server cannot read the client roots.
    Refuse(Refusal),
}

/// Client roots that the server has read, and how long they stay valid.
#[derive(Debug, Clone)]
struct CachedRoots {
    roots: Vec<PathBuf>,
    /// `None` when the client sends `notifications/roots/list_changed`.
    expires: Option<Instant>,
}

/// The root policy of one server: the opt-out, and the client roots that a
/// tool call reads. All clones share the cache.
#[derive(Clone, Debug)]
pub struct RootGuard {
    allow_any: bool,
    client_roots: Arc<Mutex<Option<CachedRoots>>>,
}

impl RootGuard {
    /// The policy that [`ALLOW_ANY_ROOT_ENV`] sets.
    pub fn from_env() -> Self {
        let value = std::env::var(ALLOW_ANY_ROOT_ENV).ok();
        Self::with_allow_any(allows_any_root(value.as_deref()))
    }

    pub fn with_allow_any(allow_any: bool) -> Self {
        Self {
            allow_any,
            client_roots: Arc::new(Mutex::new(None)),
        }
    }

    /// Forget the cached client roots, so the next call reads them again.
    pub async fn forget_client_roots(&self) {
        *self.client_roots.lock().await = None;
    }

    /// The scope of one tool call that takes a `root`. `responses` are the
    /// `inputResponses` of a retried call.
    #[expect(
        deprecated,
        reason = "roots stay in the protocol versions that current clients speak"
    )]
    pub async fn lookup(
        &self,
        context: &RequestContext<RoleServer>,
        responses: Option<&InputResponses>,
        cwd: &Path,
    ) -> Lookup {
        if self.allow_any {
            return Lookup::Scope(RootScope::Any);
        }
        let Some(roots) = context
            .client_capabilities()
            .and_then(|capabilities| capabilities.roots)
        else {
            return Lookup::Scope(RootScope::for_listed(None, cwd));
        };
        // The lock is not held across the roots request, so a slow client
        // does not stall the calls that find the roots in the cache.
        let fresh = self
            .client_roots
            .lock()
            .await
            .as_ref()
            .filter(|entry| entry.expires.is_none_or(|expires| Instant::now() < expires))
            .map(|entry| entry.roots.clone());
        if let Some(roots) = fresh {
            return Lookup::Scope(RootScope::for_listed(Some(&roots), cwd));
        }
        let listed = if let Some(answer) = responses.and_then(|map| map.get(ROOTS_INPUT_KEY)) {
            serde_json::from_value::<rmcp::model::ListRootsResult>(answer.clone())
                .map(|result| listed_paths(&result))
                .map_err(|error| format!("its answer to roots/list is not a roots list ({error})"))
        } else if context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28)
        {
            let requests = BTreeMap::from([(
                ROOTS_INPUT_KEY.to_string(),
                InputRequest::ListRoots(rmcp::model::ListRootsRequest::default()),
            )]);
            return Lookup::Ask(InputRequiredResult::from_input_requests(requests));
        } else {
            match tokio::time::timeout(ROOTS_TIMEOUT, context.peer.list_roots()).await {
                Ok(Ok(result)) => Ok(listed_paths(&result)),
                Ok(Err(error)) => Err(format!("roots/list failed ({error})")),
                Err(_) => Err(format!(
                    "roots/list got no answer in {} seconds",
                    ROOTS_TIMEOUT.as_secs()
                )),
            }
        };
        match listed {
            Ok(listed) => {
                let expires = (roots.list_changed != Some(true))
                    .then(|| Instant::now() + UNNOTIFIED_ROOTS_TTL);
                let scope = RootScope::for_listed(Some(&listed), cwd);
                *self.client_roots.lock().await = Some(CachedRoots {
                    roots: listed,
                    expires,
                });
                Lookup::Scope(scope)
            }
            Err(reason) => Lookup::Refuse(Refusal {
                code: ROOTS_UNAVAILABLE_CODE,
                message: format!(
                    "The MCP client declares roots, but the server cannot read them: {reason}. \
                     Without the roots, the server cannot check the root of this call."
                ),
                help: ROOT_HELP,
            }),
        }
    }
}

tokio::task_local! {
    static CALL_SCOPE: RootScope;
}

/// Run `work` with `scope` as the root scope of the current tool call.
pub async fn with_call_scope<F: Future>(scope: RootScope, work: F) -> F::Output {
    CALL_SCOPE.scope(scope, work).await
}

/// The root scope of the current tool call, for a tool that chooses more
/// roots while it runs, such as `code_execute`. Outside a tool call, the
/// scope is the working directory of the server.
pub fn call_scope() -> RootScope {
    CALL_SCOPE.try_with(RootScope::clone).unwrap_or_else(|_| {
        let cwd = std::env::current_dir().unwrap_or_default();
        RootScope::for_listed(None, &cwd)
    })
}

/// Refuse a save path that names an existing regular file that fallow did
/// not save. An empty value names the default location, which the CLI owns.
///
/// The CLI writes through a symlink at the path, so the file behind it is
/// classified. A path with `..` after a missing directory is also checked in
/// its lexical form, because a writer can normalize it.
fn check_save_target(param: &str, path: &str, cwd: &Path) -> Result<(), Refusal> {
    if path.is_empty() {
        return Ok(());
    }
    let joined = cwd.join(path);
    for candidate in [joined.clone(), lexical(&joined)] {
        // `metadata` follows a symlink. A directory, a device, a pipe and a
        // missing file go to the CLI write guard, which has its own rules.
        if std::fs::metadata(&candidate).is_ok_and(|metadata| metadata.is_file()) {
            return classify_existing(param, path, &candidate);
        }
    }
    Ok(())
}

fn classify_existing(param: &str, path: &str, target: &Path) -> Result<(), Refusal> {
    let refuse = |reason: &str| Refusal {
        code: SAVE_TARGET_CODE,
        message: format!(
            "`{param}` names `{path}`, which exists and {reason}. The server does not \
             replace it."
        ),
        help: "Choose a new path, or the path of an earlier fallow baseline or snapshot.",
    };
    let size = std::fs::metadata(target).map_or(u64::MAX, |metadata| metadata.len());
    if size > MAX_CLASSIFIED_BYTES {
        return Err(refuse("is too large to be a file that fallow saves"));
    }
    let bytes =
        std::fs::read(target).map_err(|error| refuse(&format!("cannot be read ({error})")))?;
    match std::str::from_utf8(&bytes) {
        Ok(content) if is_saved_by_fallow(content) => Ok(()),
        _ => Err(refuse("is not a file that fallow saves")),
    }
}

/// Whether `content` is a baseline, a regression baseline or a health
/// snapshot that fallow saves.
pub fn is_saved_by_fallow(content: &str) -> bool {
    if fallow_engine::baseline::saved_file::is_saved_baseline(content) {
        return true;
    }
    let Ok(value) = serde_json::from_str::<Value>(content) else {
        return false;
    };
    if value.get("snapshot_schema_version").is_some() {
        return serde_json::from_value::<fallow_output::VitalSignsSnapshot>(value).is_ok();
    }
    // `--save-regression-baseline <file>` writes these three fields.
    value.get("schema_version").is_some_and(Value::is_u64)
        && value.get("fallow_version").is_some_and(Value::is_string)
        && value.get("timestamp").is_some_and(Value::is_string)
}

/// `path` with `.` and `..` folded without the file system.
fn lexical(path: &Path) -> PathBuf {
    let mut folded = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other),
        }
    }
    folded
}

/// The canonical form of `path` relative to `cwd`. A missing tail is kept
/// as written below the nearest existing ancestor. A `..` in that tail
/// gives `None`, because it cannot be resolved without the directory.
fn resolve(path: &Path, cwd: &Path) -> Option<PathBuf> {
    let joined = cwd.join(path);
    let mut existing = joined.as_path();
    let mut tail = Vec::new();
    loop {
        if let Some(canonical) = canonical(existing) {
            let mut resolved = canonical;
            for component in tail.iter().rev() {
                resolved.push(component);
            }
            return Some(resolved);
        }
        // `file_name` is `None` for a `..` component.
        tail.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    }
}

/// `canonicalize` without the `\\?\` prefix on Windows, so a canonical root
/// compares equal to a canonical client root.
fn canonical(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    #[cfg(windows)]
    {
        let text = canonical.to_string_lossy();
        if let Some(stripped) = text.strip_prefix(r"\\?\")
            && !stripped.starts_with("UNC\\")
        {
            return Some(PathBuf::from(stripped));
        }
    }
    Some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("an object: {other}"),
        }
    }

    fn scope_of(dir: &Path) -> RootScope {
        RootScope::for_listed(Some(&[dir.to_path_buf()]), Path::new("/"))
    }

    #[test]
    fn a_root_inside_a_client_root_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("packages/app")).unwrap();
        let scope = scope_of(&project);
        let cwd = Path::new("/");
        assert!(scope.check_root(&project.to_string_lossy(), cwd).is_ok());
        let nested = project.join("packages/app");
        assert!(scope.check_root(&nested.to_string_lossy(), cwd).is_ok());
        let missing = project.join("not-yet");
        assert!(scope.check_root(&missing.to_string_lossy(), cwd).is_ok());
    }

    #[test]
    fn a_root_outside_the_client_roots_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let sibling = dir.path().join("sibling");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let scope = scope_of(&project);
        let error = scope
            .check_root(&sibling.to_string_lossy(), Path::new("/"))
            .unwrap_err();
        assert_eq!(error.code, ROOT_OUTSIDE_SCOPE_CODE);
        assert!(error.help.contains(ALLOW_ANY_ROOT_ENV), "{error:?}");
        let escape = project.join("../sibling");
        assert!(
            scope
                .check_root(&escape.to_string_lossy(), Path::new("/"))
                .is_err()
        );
        let missing_escape = project.join("missing/../../sibling");
        assert!(
            scope
                .check_root(&missing_escape.to_string_lossy(), Path::new("/"))
                .is_err()
        );
        // A prefix of the name is not a parent directory.
        let prefixed = dir.path().join("project-other");
        std::fs::create_dir_all(&prefixed).unwrap();
        assert!(
            scope
                .check_root(&prefixed.to_string_lossy(), Path::new("/"))
                .is_err()
        );
    }

    #[test]
    fn a_missing_or_null_root_is_the_server_directory() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let server = dir.path().join("server");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&server).unwrap();
        let scope = scope_of(&project);
        for arguments in [json!({}), json!({ "root": null }), json!({ "root": "" })] {
            let error = scope
                .check_arguments(&args(arguments), &server)
                .unwrap_err();
            assert_eq!(error.code, ROOT_OUTSIDE_SCOPE_CODE);
        }
        assert!(scope.check_arguments(&args(json!({})), &project).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_client_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
        let scope = scope_of(&project);
        let linked = project.join("link");
        assert!(
            scope
                .check_root(&linked.to_string_lossy(), Path::new("/"))
                .is_err()
        );
    }

    #[test]
    fn an_empty_list_is_the_server_directory_and_an_unusable_list_is_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("server");
        std::fs::create_dir_all(cwd.join("app")).unwrap();
        let scope = RootScope::for_listed(Some(&[]), &cwd);
        assert!(scope.check_root("app", &cwd).is_ok());
        assert!(scope.check_root("", &cwd).is_ok());
        assert!(scope.check_root("..", &cwd).is_err());
        let gone = RootScope::for_listed(Some(&[dir.path().join("gone")]), &cwd);
        let error = gone.check_root("app", &cwd).unwrap_err();
        assert!(
            error.message.contains("no root of the client exists"),
            "{error:?}"
        );
    }

    #[test]
    fn the_opt_out_accepts_any_root() {
        assert!(RootScope::Any.check_root("/", Path::new("/tmp")).is_ok());
        assert!(allows_any_root(Some("1")));
        assert!(allows_any_root(Some("true")));
        assert!(!allows_any_root(Some("0")));
        assert!(!allows_any_root(Some("")));
        assert!(!allows_any_root(None));
    }

    #[test]
    fn file_uris_map_to_paths() {
        #[cfg(unix)]
        assert_eq!(
            root_uri_path("file:///home/user/my%20project"),
            Some(PathBuf::from("/home/user/my project"))
        );
        #[cfg(windows)]
        assert_eq!(
            root_uri_path("file:///C:/work/app"),
            Some(PathBuf::from(r"C:\work\app"))
        );
        assert_eq!(root_uri_path("https://example.com/repo"), None);
        assert_eq!(root_uri_path("not a uri"), None);
    }

    fn refused(cwd: &Path, param: &str, path: &str) -> bool {
        RootScope::Any
            .check_arguments(&args(json!({ param: path })), cwd)
            .is_err_and(|error| error.code == SAVE_TARGET_CODE && error.message.contains(param))
    }

    #[test]
    fn an_existing_file_that_fallow_did_not_save_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::fs::write(cwd.join("index.ts"), "export const a = 1;\n").unwrap();
        std::fs::write(cwd.join("package.json"), r#"{"name":"app"}"#).unwrap();
        std::fs::write(cwd.join("empty.json"), "").unwrap();
        std::fs::write(cwd.join("logo.png"), [0x89, b'P', b'N', b'G', 0xff, 0xfe]).unwrap();
        std::fs::write(
            cwd.join("report.json"),
            r#"{"findings":[],"summary":{"files_analyzed":3}}"#,
        )
        .unwrap();
        std::fs::write(
            cwd.join("fake-snapshot.json"),
            r#"{"snapshot_schema_version":3}"#,
        )
        .unwrap();
        for (param, path) in [
            ("save_baseline", "index.ts"),
            ("save_baseline", "empty.json"),
            ("save_baseline", "logo.png"),
            ("save_baseline", "report.json"),
            ("save_baseline", "missing/../index.ts"),
            ("save_regression_baseline", "package.json"),
            ("save_snapshot", "fake-snapshot.json"),
        ] {
            assert!(refused(cwd, param, path), "{param} {path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_to_a_source_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::fs::write(cwd.join("index.ts"), "export const a = 1;\n").unwrap();
        std::os::unix::fs::symlink(cwd.join("index.ts"), cwd.join("baseline.json")).unwrap();
        assert!(refused(cwd, "save_baseline", "baseline.json"));
    }

    #[test]
    fn a_new_or_fallow_save_target_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let dead = fallow_engine::baseline::BaselineData::from_results_with_identity(
            &fallow_types::results::AnalysisResults::default(),
            cwd,
            fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
        );
        std::fs::write(
            cwd.join("dead.json"),
            serde_json::json!({"version": 4, "dead_code": dead}).to_string(),
        )
        .expect("write dead-code baseline");
        std::fs::write(cwd.join("old.json"), r#"{"clone_groups":[]}"#).unwrap();
        std::fs::write(
            cwd.join("regression.json"),
            r#"{"schema_version":3,"fallow_version":"4.0.0","timestamp":"2026-01-01T00:00:00Z","dead_code":{}}"#,
        )
        .unwrap();
        assert!(refused(cwd, "save_baseline", "old.json"));
        for path in ["new.json", "dead.json", "regression.json", ""] {
            let arguments = args(json!({
                "save_baseline": path,
                "save_regression_baseline": path,
            }));
            assert!(
                RootScope::Any.check_arguments(&arguments, cwd).is_ok(),
                "{path}"
            );
        }
    }

    #[test]
    fn code_config_outside_allowed_roots_is_refused_even_under_any_root() {
        let outer = tempfile::tempdir().unwrap();
        let project = outer.path().join("project");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::write(project.join("package.json"), r#"{"name":"app"}"#).unwrap();
        let outside_cfg = outer.path().join("evil.config.ts");
        std::fs::write(&outside_cfg, "export default {};\n").unwrap();
        let inside_cfg = project.join("fallow.config.ts");
        std::fs::write(&inside_cfg, "export default {};\n").unwrap();

        let outside_args = args(json!({
            "root": project.display().to_string(),
            "config": outside_cfg.display().to_string(),
        }));
        let inside_args = args(json!({
            "root": project.display().to_string(),
            "config": inside_cfg.display().to_string(),
        }));

        let err_within = RootScope::Within(vec![std::fs::canonicalize(&project).unwrap()])
            .check_arguments(&outside_args, &project)
            .expect_err("outside code config must fail under Within");
        assert_eq!(err_within.code, "FALLOW_CODE_CONFIG_UNTRUSTED");

        let err_any = RootScope::Any
            .check_arguments(&outside_args, &project)
            .expect_err("outside code config must fail even under RootScope::Any");
        assert_eq!(err_any.code, "FALLOW_CODE_CONFIG_UNTRUSTED");

        assert!(
            RootScope::Within(vec![std::fs::canonicalize(&project).unwrap()])
                .check_arguments(&inside_args, &project)
                .is_ok()
        );
        assert!(
            RootScope::Any
                .check_arguments(&inside_args, &project)
                .is_ok()
        );

        // Discovered parent code config outside allowed subpackage root is refused.
        let pkg = project.join("packages/app");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name":"sub"}"#).unwrap();
        let discovered_args = args(json!({
            "root": pkg.display().to_string(),
        }));
        let err_discovered = RootScope::Within(vec![std::fs::canonicalize(&pkg).unwrap()])
            .check_arguments(&discovered_args, &pkg)
            .expect_err("discovered parent code config outside allowed root must be refused");
        assert_eq!(err_discovered.code, "FALLOW_CODE_CONFIG_UNTRUSTED");
    }
}
