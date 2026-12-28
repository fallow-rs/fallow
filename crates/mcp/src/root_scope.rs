//! Check the project root and input files of each tool call.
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
//! An input file can reside outside the project. The server checks its type
//! before dispatch, even when the caller can select any root.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::model::{InputRequest, InputRequiredResult, InputResponses, ProtocolVersion};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value};
use tokio::sync::Mutex;

/// The environment variable that turns the root check off.
pub const ALLOW_ANY_ROOT_ENV: &str = "FALLOW_MCP_ALLOW_ANY_ROOT";
/// The environment variable that permits MCP tool calls to enable
/// `allow_remote_extends`.
pub const ALLOW_REMOTE_EXTENDS_ENV: &str = "FALLOW_MCP_ALLOW_REMOTE_EXTENDS";

/// The `code` of a refused `root`.
pub const ROOT_OUTSIDE_SCOPE_CODE: &str = "FALLOW_MCP_ROOT_OUTSIDE_SCOPE";
/// The `code` of a call refused because the client roots cannot be read.
pub const ROOTS_UNAVAILABLE_CODE: &str = "FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE";
/// The `code` for an input that does not resolve to a regular file.
pub const INPUT_NOT_A_FILE_CODE: &str = "FALLOW_MCP_INPUT_NOT_A_FILE";
/// The `code` of a call refused because `allow_remote_extends` is disabled by
/// the server environment.
pub const REMOTE_EXTENDS_DISABLED_CODE: &str = "FALLOW_MCP_REMOTE_EXTENDS_DISABLED";

/// The key of the roots request in `inputRequests` and `inputResponses`.
pub const ROOTS_INPUT_KEY: &str = "fallow_client_roots";

/// How long the server waits for the answer to `roots/list`.
const ROOTS_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the server keeps the roots of a client that does not declare
/// `roots.listChanged`. Such a client sends no notice of a change, so the
/// server reads the list again after this time. The time also covers the
/// retry rounds of one tool call on protocol `2026-07-28`.
const UNNOTIFIED_ROOTS_TTL: Duration = Duration::from_secs(30);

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    /// The CLI reader also accepts a stream.
    File,
    /// The reader checks the file and reports a missing path.
    GuardedFile,
    Coverage,
}

/// Each base matches the reader of the parameter. The standalone `coverage`
/// tool passes its `coverage` argument to the runtime coverage reader.
fn input_policy<'a>(
    tool: &str,
    param: &str,
    root: &'a Path,
    cwd: &'a Path,
) -> Option<(&'a Path, Input)> {
    match (tool, param) {
        (_, "config") => Some((cwd, Input::GuardedFile)),
        ("coverage", "coverage") | (_, "runtime_coverage") => Some((cwd, Input::Coverage)),
        (_, "coverage") => Some((root, Input::Coverage)),
        (_, "flag_state" | "churn_file" | "mutants") => Some((root, Input::File)),
        (
            _,
            "report"
            | "trend_from"
            | "baseline"
            | "regression_baseline"
            | "dead_code_baseline"
            | "health_baseline"
            | "duplication_baseline"
            | "type_aware_projects",
        ) => Some((root, Input::GuardedFile)),
        _ => None,
    }
}

fn check_input_files(
    tool: &str,
    arguments: &Map<String, Value>,
    root: &Path,
    cwd: &Path,
) -> Result<(), Refusal> {
    for (param, value) in arguments {
        let Some((base, kind)) = input_policy(tool, param, root, cwd) else {
            continue;
        };
        let paths = value
            .as_array()
            .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
        for path in paths.iter().filter_map(Value::as_str) {
            let path = match param.as_str() {
                "report" | "mutants" => path.trim(),
                _ => path,
            };
            if path.is_empty() {
                continue;
            }
            // Follow links without opening a device or waiting for a pipe.
            let accepted = match std::fs::metadata(base.join(path)) {
                Ok(meta) => meta.is_file() || (kind == Input::Coverage && meta.is_dir()),
                Err(error) => {
                    // Keep the reader's error for a missing file if it checks the file type.
                    kind != Input::File && error.kind() == std::io::ErrorKind::NotFound
                }
            };
            if !accepted {
                return Err(Refusal {
                    code: INPUT_NOT_A_FILE_CODE,
                    message: format!("`{param}` does not name a regular file: `{path}`."),
                    help: match kind {
                        Input::File | Input::GuardedFile => "Pass the path to a regular file.",
                        Input::Coverage => "Pass a coverage file or a coverage directory.",
                    },
                });
            }
        }
    }
    Ok(())
}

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

/// Whether the value of [`ALLOW_REMOTE_EXTENDS_ENV`] permits MCP tool calls to
/// enable `allow_remote_extends`.
pub fn allows_remote_extends(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "1" | "true"))
}

/// Refuse `allow_remote_extends: true` unless the MCP server environment opted
/// in with [`ALLOW_REMOTE_EXTENDS_ENV`].
pub fn check_remote_extends(
    arguments: &Map<String, Value>,
    allow_remote_extends: bool,
) -> Result<(), Refusal> {
    if arguments.get("allow_remote_extends") == Some(&Value::Bool(true)) && !allow_remote_extends {
        return Err(Refusal {
            code: REMOTE_EXTENDS_DISABLED_CODE,
            message: "allow_remote_extends is disabled on this MCP server.".to_string(),
            help: "Start the MCP server with FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1 to permit HTTPS \
                   config extends, or omit allow_remote_extends.",
        });
    }
    Ok(())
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

    /// Check the project and the input files before a tool or host call runs.
    pub fn check_arguments(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        cwd: &Path,
    ) -> Result<(), Refusal> {
        let text = |name: &str| {
            arguments
                .get(name)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let root = self.check_root(text("root").unwrap_or("."), cwd)?;
        let config = match text("config") {
            Some(path) => Some(PathBuf::from(path)),
            None => fallow_config::FallowConfig::try_find_config_path_with_trust(
                &root,
                fallow_config::CodeConfigTrust::Allow,
            )
            .ok()
            .flatten(),
        };
        if let Some(config) = config.filter(|path| fallow_config::is_code_config_path(path)) {
            self.check_code_config(&config, &root, cwd)?;
        }
        check_input_files(tool, arguments, &root, cwd)
    }

    /// Refuse a code config (`fallow.config.{ts,mts,js,mjs}`) outside the
    /// allowed roots, even when `FALLOW_MCP_ALLOW_ANY_ROOT` is enabled (in
    /// which case it must stay inside the analyzed project scope base).
    fn check_code_config(&self, config: &Path, root: &Path, cwd: &Path) -> Result<(), Refusal> {
        let allowed = match self {
            Self::Within(_) => self.contains(config, cwd),
            Self::Any => {
                let project_base = fallow_config::project_scope_base(root);
                Self::Within(vec![project_base]).contains(config, cwd)
            }
        };
        if allowed {
            return Ok(());
        }
        Err(Refusal {
            code: "FALLOW_CODE_CONFIG_UNTRUSTED",
            message: format!(
                "refusing to execute code config `{}` outside the allowed project roots.",
                config.display()
            ),
            help: "Use a code config inside the allowed project roots.",
        })
    }

    /// Whether `path` resolves inside an allowed directory. Without a check,
    /// every path does.
    pub fn contains(&self, path: impl AsRef<Path>, cwd: &Path) -> bool {
        match self {
            Self::Any => true,
            Self::Within(dirs) => resolve(path.as_ref(), cwd)
                .is_some_and(|resolved| dirs.iter().any(|dir| resolved.starts_with(dir))),
        }
    }

    /// Return the same resolved root for the scope check and config discovery.
    pub fn check_root(&self, root: &str, cwd: &Path) -> Result<PathBuf, Refusal> {
        let root = if root.is_empty() { "." } else { root };
        let resolved = resolve(Path::new(root), cwd);
        let Self::Within(dirs) = self else {
            return resolved.ok_or_else(|| Refusal {
                code: "FALLOW_INVALID_ROOT",
                message: format!("Cannot resolve root `{root}`."),
                help: "Pass the path to an existing project directory.",
            });
        };
        if let Some(path) = resolved.filter(|path| dirs.iter().any(|dir| path.starts_with(dir))) {
            return Ok(path);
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
                .check_arguments("analyze", &args(arguments), &server)
                .unwrap_err();
            assert_eq!(error.code, ROOT_OUTSIDE_SCOPE_CODE);
        }
        assert!(
            scope
                .check_arguments("analyze", &args(json!({})), &project)
                .is_ok()
        );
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

    #[test]
    fn every_path_parameter_has_a_policy() {
        // Discovery omits descriptions. Classify each free text or list parameter
        // so that a new file input cannot silently miss the check.
        let selectors = [
            "root",
            "file",
            "files",
            "paths",
            "from",
            "to",
            "workspace",
            "coverage_root",
            "base",
            "candidate_id",
            "change",
            "changed_since",
            "changed_workspaces",
            "class_name",
            "code",
            "commit_sha",
            "cursor",
            "duplication_mode",
            "effort",
            "environment",
            "export_name",
            "finding_ids",
            "fingerprint",
            "flag_age",
            "functions",
            "gate",
            "group",
            "group_by",
            "member_name",
            "min_severity",
            "mode",
            "mutant_id",
            "only_analyses",
            "only_rules",
            "operators",
            "package",
            "package_name",
            "project_id",
            "queries",
            "repo",
            "sections",
            "sha",
            "since",
            "skip_analyses",
            "skip_rules",
            "sort",
            "source",
            "specifiers",
            "test_profile",
            "tolerance",
            "trace",
            "worsened",
        ];
        for group in crate::routes::GROUPS.iter() {
            let schema = group.schema();
            let fields = schema["properties"].as_object().unwrap();
            if !fields.contains_key("root") {
                continue;
            }
            for (name, field) in fields {
                let text_or_list = |ty: &Value| ty == "string" || ty == "array";
                let ty = &field["type"];
                if field.get("enum").is_none()
                    && (text_or_list(ty)
                        || ty
                            .as_array()
                            .is_some_and(|types| types.iter().any(text_or_list)))
                {
                    let dir = Path::new(".");
                    assert!(
                        selectors.contains(&name.as_str())
                            || input_policy(group.name, name, dir, dir).is_some(),
                        "{}.{name} needs a path policy",
                        group.name
                    );
                }
            }
        }
    }

    #[test]
    fn input_files_use_the_directory_of_the_reader() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let project = cwd.join("project");
        std::fs::create_dir_all(project.join("input")).unwrap();
        std::fs::write(cwd.join("input"), "{}").unwrap();
        let check = |param: &str, value: Value| {
            let arguments = args(json!({ "root": "project", param: value }));
            scope_of(&project).check_arguments("analyze", &arguments, cwd)
        };
        for param in [
            "flag_state",
            "churn_file",
            "mutants",
            "report",
            "trend_from",
            "baseline",
            "regression_baseline",
            "dead_code_baseline",
            "health_baseline",
            "duplication_baseline",
        ] {
            let error = check(param, json!("input")).unwrap_err();
            assert_eq!(error.code, INPUT_NOT_A_FILE_CODE, "{param}");
            assert!(check(param, json!("../input")).is_ok(), "{param}");
        }
        assert!(check("config", json!("input")).is_ok());
        assert!(check("coverage", json!("input")).is_ok());
        assert!(check("runtime_coverage", json!("project/input")).is_ok());
        assert_eq!(
            check("type_aware_projects", json!(["../input", "input"]))
                .unwrap_err()
                .code,
            INPUT_NOT_A_FILE_CODE
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_device_is_refused_with_any_root() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        std::os::unix::fs::symlink("/dev/null", cwd.join("input")).unwrap();
        let arguments = args(json!({ "mutants": " input " }));
        let error = RootScope::Any
            .check_arguments("mutation", &arguments, cwd)
            .unwrap_err();
        assert_eq!(error.code, INPUT_NOT_A_FILE_CODE);
        let app = cwd.join("project");
        std::fs::create_dir_all(app.join("input")).unwrap();
        let coverage = args(json!({ "root": "project", "coverage": "input" }));
        assert!(
            RootScope::Any
                .check_arguments("analyze", &coverage, cwd)
                .is_ok()
        );
        assert_eq!(
            RootScope::Any
                .check_arguments("coverage", &coverage, cwd)
                .unwrap_err()
                .code,
            INPUT_NOT_A_FILE_CODE
        );
    }

    #[test]
    fn saved_files_are_inputs_only() {
        for group in crate::routes::GROUPS.iter() {
            let schema = group.schema();
            for param in ["save_baseline", "save_regression_baseline", "save_snapshot"] {
                assert!(
                    schema["properties"].get(param).is_none(),
                    "{}.{param}",
                    group.name
                );
            }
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

        let project_scope = RootScope::for_listed(Some(std::slice::from_ref(&project)), &project);
        let err_within = project_scope
            .check_arguments("analyze", &outside_args, &project)
            .expect_err("outside code config must fail under Within");
        assert_eq!(err_within.code, "FALLOW_CODE_CONFIG_UNTRUSTED");

        let err_any = RootScope::Any
            .check_arguments("analyze", &outside_args, &project)
            .expect_err("outside code config must fail even under RootScope::Any");
        assert_eq!(err_any.code, "FALLOW_CODE_CONFIG_UNTRUSTED");

        assert!(
            project_scope
                .check_arguments("analyze", &inside_args, &project)
                .is_ok()
        );
        assert!(
            RootScope::Any
                .check_arguments("analyze", &inside_args, &project)
                .is_ok()
        );

        // Discovered parent code config outside allowed subpackage root is refused.
        let pkg = project.join("packages/app");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), r#"{"name":"sub"}"#).unwrap();
        let demo = pkg.join("fixtures/demo");
        std::fs::create_dir_all(&demo).unwrap();
        std::fs::write(demo.join(".fallowrc.json"), "{}").unwrap();
        let scope = scope_of(&pkg);
        let check = |root: &Path| {
            let arguments = args(json!({ "root": root }));
            let error = scope
                .check_arguments("analyze", &arguments, &pkg)
                .unwrap_err();
            assert_eq!(error.code, "FALLOW_CODE_CONFIG_UNTRUSTED", "{root:?}");
        };
        check(&pkg);
        check(&demo.join("../.."));
        #[cfg(unix)]
        {
            let link = outer.path().join("app-link");
            std::os::unix::fs::symlink(&pkg, &link).unwrap();
            check(&link);
        }
    }

    #[test]
    fn remote_extends_requires_server_env_opt_in() {
        assert!(allows_remote_extends(Some("1")));
        assert!(allows_remote_extends(Some(" 1 ")));
        assert!(allows_remote_extends(Some("true")));
        assert!(!allows_remote_extends(None));
        assert!(!allows_remote_extends(Some("")));
        assert!(!allows_remote_extends(Some("0")));
        assert!(!allows_remote_extends(Some("false")));
        assert!(!allows_remote_extends(Some("yes")));

        let enabled = args(json!({ "allow_remote_extends": true }));
        let disabled = args(json!({ "allow_remote_extends": false }));
        let omitted = args(json!({}));

        let refusal = check_remote_extends(&enabled, false).unwrap_err();
        assert_eq!(refusal.code, REMOTE_EXTENDS_DISABLED_CODE);
        assert!(refusal.help.contains(ALLOW_REMOTE_EXTENDS_ENV));

        assert!(check_remote_extends(&enabled, true).is_ok());
        assert!(check_remote_extends(&disabled, false).is_ok());
        assert!(check_remote_extends(&omitted, false).is_ok());
    }
}
