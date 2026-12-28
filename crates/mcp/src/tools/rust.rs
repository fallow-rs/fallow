//! The Rust route: a tool call on a Cargo workspace runs `cargo-fallow`.
//!
//! The route is a thin layer. It finds the workspace, builds the arguments,
//! and runs the binary through [`super::run_child`], so the timeout, the
//! cancellation, the output cap and the exit-code policy stay the same as for
//! the JavaScript route. `cargo-fallow` writes the shared report contract
//! (`schema_version`, `kind`, `language`, `gate_outcomes`, `actions` and the
//! JSON error document), so the route passes its JSON through unchanged.
//!
//! A Cargo root takes the Rust route if it has no JavaScript or TypeScript
//! manifests or source files. A mixed root keeps the JavaScript route.
//! The result then includes a warning that points to `cargo fallow`.
//!
//! The mutation tool does not compile code or run tests. The plan action
//! lists mutants. The inspect action reads the cached coverage map.
//!
//! If `cargo-fallow` cannot apply a parameter, the caller gets a typed error.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde::Serialize;

use crate::params::{
    AnalyzeParams, ArchitectureParams, FindDuplicationParams, HealthParams, MutationInspectParams,
    MutationPlanParams,
};
use fallow_mutation_runner::MutationRunScope;

use super::mutation::plan_scope;
use super::{typed_validation_error_body, validation_error_body};

/// The environment variable that names the `cargo-fallow` binary.
pub const CARGO_FALLOW_BIN_ENV: &str = "CARGO_FALLOW_BIN";

const BINARY_NAME: &str = "cargo-fallow";
const NOT_FOUND_CODE: &str = "FALLOW_RUST_BINARY_NOT_FOUND";
const INVALID_REPORT_CODE: &str = "FALLOW_RUST_INVALID_REPORT";
const INVALID_REPORT_HELP: &str =
    "Verify that cargo-fallow matches this version of fallow-mcp and outputs a JSON report object.";
const UNSUPPORTED_PARAMS_CODE: &str = "FALLOW_RUST_UNSUPPORTED_PARAMS";
pub(super) const UNSUPPORTED_TOOL_CODE: &str = "FALLOW_RUST_UNSUPPORTED_TOOL";
const NO_CACHED_MAP_CODE: &str = "CARGO_FALLOW_NO_CACHED_MAP";
/// Added to the `help` of a missing coverage map: the command that builds the
/// map compiles the workspace and runs its tests.
const NO_CACHED_MAP_HELP: &str = "The command in the first sentence compiles the workspace and runs the tests, \
     so ask your host first. The MCP tools never compile and never run tests.";
const CONTEXT: &str = "rust";

/// One tool call that the Rust route runs.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub struct RustCall {
    /// The MCP tool name, for the telemetry tag of the subprocess.
    pub tool: &'static str,
    /// The arguments of `cargo-fallow`.
    pub args: Vec<String>,
}

/// Classification of a workspace root for Rust vs JavaScript routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    /// Has `Cargo.toml` and neither a JS/TS manifest nor any JS/TS source files.
    CargoOnly,
    /// Has `Cargo.toml` alongside a JS/TS manifest or JS/TS source files.
    Mixed,
    /// Not a Cargo workspace root (no `Cargo.toml`).
    NonCargo,
}

const JS_TS_MANIFESTS: &[&str] = &[
    "package.json",
    "tsconfig.json",
    "jsconfig.json",
    "deno.json",
    "deno.jsonc",
];

const JS_TS_SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "gts", "js", "jsx", "mjs", "cjs", "gjs", "vue", "svelte", "astro",
    "mdx",
];

const SKIP_DIRS: &[&str] = &["target", "node_modules", ".git", "dist", "build"];

/// Maximum directory entries inspected while checking a Cargo workspace for
/// JS/TS files, so huge Cargo-only trees cannot stall an MCP request.
const MAX_JS_TS_SCAN_ENTRIES: usize = 10_000;

/// Classify `dir` using both manifests and JS/TS source files so a Cargo
/// package that contains JS/TS fixtures or sources without a `package.json`
/// stays on the mixed JavaScript route instead of failing closed as Cargo-only.
pub fn classify_root(dir: &Path) -> RootKind {
    if !dir.join("Cargo.toml").is_file() {
        return RootKind::NonCargo;
    }
    if has_js_ts_files(dir) {
        RootKind::Mixed
    } else {
        RootKind::CargoOnly
    }
}

/// Outcome of scanning a Cargo workspace for JS/TS manifests or source files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsTsScan {
    Found,
    NotFound,
    LimitReached,
}

fn has_js_ts_files(dir: &Path) -> bool {
    match run_blocking_scan(|| scan_for_js_ts_files(dir, MAX_JS_TS_SCAN_ENTRIES)) {
        JsTsScan::Found => true,
        JsTsScan::NotFound => false,
        JsTsScan::LimitReached => {
            // Keep large Cargo-only workspaces on the Rust route when no root
            // manifest or shallow JS/TS file was found within the scan cap.
            tracing::debug!(
                path = %dir.display(),
                limit = MAX_JS_TS_SCAN_ENTRIES,
                "stopped scanning Cargo workspace for JS/TS files at entry limit"
            );
            false
        }
    }
}

/// Move synchronous directory traversal off a Tokio multi-threaded worker
/// thread without spawning a nested blocking task (which could deadlock when
/// called from a `spawn_blocking` thread on a saturated blocking pool).
fn run_blocking_scan<T>(work: impl FnOnce() -> T) -> T {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return work();
    };
    if handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
        return work();
    }
    tokio::task::block_in_place(work)
}

fn scan_for_js_ts_files(dir: &Path, max_entries: usize) -> JsTsScan {
    if JS_TS_MANIFESTS.iter().any(|name| dir.join(name).is_file()) {
        return JsTsScan::Found;
    }
    if max_entries == 0 {
        return JsTsScan::LimitReached;
    }
    let mut visited = 0usize;
    let mut queue = VecDeque::from([dir.to_path_buf()]);
    while let Some(current) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries {
            visited += 1;
            if let Ok(entry) = entry
                && let Ok(file_type) = entry.file_type()
            {
                if file_type.is_dir() {
                    if is_walkable_subdir(&entry.file_name()) {
                        queue.push_back(entry.path());
                    }
                } else if !file_type.is_symlink() && is_js_ts_entry(&entry) {
                    return JsTsScan::Found;
                }
            }
            if visited >= max_entries {
                return JsTsScan::LimitReached;
            }
        }
    }
    JsTsScan::NotFound
}

fn is_walkable_subdir(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| !name.starts_with('.') && !SKIP_DIRS.contains(&name))
}

fn is_js_ts_entry(entry: &std::fs::DirEntry) -> bool {
    if entry
        .file_name()
        .to_str()
        .is_some_and(|name| JS_TS_MANIFESTS.contains(&name))
    {
        return true;
    }
    entry
        .path()
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| JS_TS_SOURCE_EXTENSIONS.contains(&ext))
}

/// The `Cargo.toml` of the root when the call takes the Rust route.
pub fn rust_manifest(root: Option<&str>) -> Option<PathBuf> {
    let dir = root.map_or_else(|| PathBuf::from("."), PathBuf::from);
    is_rust_dir(&dir).then(|| dir.join("Cargo.toml"))
}

/// Whether `dir` is a Cargo-only root (has `Cargo.toml` and no JS/TS manifests
/// or source files).
pub fn is_rust_dir(dir: &Path) -> bool {
    classify_root(dir) == RootKind::CargoOnly
}

/// The `warnings` entry for a mixed root (has `Cargo.toml` alongside a JS/TS
/// manifest or JS/TS source files). The call keeps the JavaScript route, so the
/// entry points to `cargo fallow`.
pub fn mixed_root_warning(root: Option<&str>) -> Option<String> {
    let dir = root.map_or_else(|| PathBuf::from("."), PathBuf::from);
    (classify_root(&dir) == RootKind::Mixed).then(|| {
        "The root also has a Cargo.toml. This result covers TypeScript and JavaScript only. \
         Run `cargo fallow` to analyze the Rust workspace."
            .to_string()
    })
}

/// Add the [`mixed_root_warning`] to the root `warnings` array of a
/// successful JSON result. An error result, a text result, a result with a
/// `warnings` value that is not an array, and a result on another root stay
/// as they are.
pub fn with_mixed_root_warning(
    root: Option<&str>,
    result: Result<CallToolResult, McpError>,
) -> Result<CallToolResult, McpError> {
    let Some(warning) = mixed_root_warning(root) else {
        return result;
    };
    result.map(|result| append_warning(result, warning))
}

fn append_warning(result: CallToolResult, warning: String) -> CallToolResult {
    if result.is_error == Some(true) || result.content.len() != 1 {
        return result;
    }
    let Some(text) = result.content[0].as_text() else {
        return result;
    };
    let Ok(serde_json::Value::Object(mut root)) = serde_json::from_str(&text.text) else {
        return result;
    };
    let warnings = root
        .entry("warnings")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let Some(warnings) = warnings.as_array_mut() else {
        return result;
    };
    warnings.push(serde_json::Value::String(warning));
    CallToolResult::structured(serde_json::Value::Object(root))
}

/// The error body of a tool that has no Rust route.
pub fn unsupported_tool_body(tool: &str, help: &str) -> String {
    typed_validation_error_body(
        format!("{tool} has no route for a Rust workspace yet"),
        UNSUPPORTED_TOOL_CODE,
        help,
        CONTEXT,
    )
}

/// Resolve the `cargo-fallow` binary: `CARGO_FALLOW_BIN`, else a sibling of
/// the running executable, else the name for a PATH lookup.
pub fn resolve_cargo_fallow() -> String {
    resolve_cargo_fallow_from(
        std::env::var(CARGO_FALLOW_BIN_ENV).ok(),
        std::env::current_exe().ok(),
    )
}

fn resolve_cargo_fallow_from(override_bin: Option<String>, exe: Option<PathBuf>) -> String {
    if let Some(bin) = override_bin.filter(|bin| !bin.trim().is_empty()) {
        return bin;
    }
    if let Some(exe) = exe {
        let sibling = exe.with_file_name(executable_name(BINARY_NAME));
        if sibling.is_file()
            && let Some(path) = sibling.to_str()
        {
            return path.to_string();
        }
    }
    BINARY_NAME.to_string()
}

fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// The file that a spawn of `binary` runs, or `None` when no such file exists.
pub(super) fn locate(binary: &str, path_var: Option<OsString>) -> Option<PathBuf> {
    let candidate = Path::new(binary);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let name = executable_name(binary);
    std::env::split_paths(&path_var?)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}

/// The parameters of a call that are set and that the Rust route does not
/// support. `null` and `false` count as not set.
fn unsupported_params(params: &impl Serialize, supported: &[&str]) -> Vec<String> {
    let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(params) else {
        return Vec::new();
    };
    let mut unsupported: Vec<String> = fields
        .into_iter()
        .filter(|(_, value)| {
            !matches!(
                value,
                serde_json::Value::Null | serde_json::Value::Bool(false)
            )
        })
        .map(|(name, _)| name)
        .filter(|name| !supported.contains(&name.as_str()))
        .collect();
    unsupported.sort();
    unsupported
}

fn unsupported_error(tool: &str, unsupported: &[String], supported: &[&str]) -> String {
    typed_validation_error_body(
        format!(
            "{tool} on a Rust workspace does not support: {}",
            unsupported.join(", ")
        ),
        UNSUPPORTED_PARAMS_CODE,
        &format!(
            "Remove these parameters. On a Rust workspace, {tool} supports: {}.",
            supported.join(", ")
        ),
        CONTEXT,
    )
}

fn base_args(command: &str, manifest: &Path) -> Vec<String> {
    vec![
        command.to_string(),
        format!("--manifest-path={}", manifest.to_string_lossy()),
        "--format=json".to_string(),
        "--quiet".to_string(),
    ]
}

fn push_value(args: &mut Vec<String>, flag: &str, value: Option<impl ToString>) {
    if let Some(value) = value {
        args.push(format!("{flag}={}", value.to_string()));
    }
}

const DUPLICATION_PARAMS: &[&str] = &["root", "mode", "min_tokens", "min_lines", "threshold"];
const HEALTH_PARAMS: &[&str] = &["root", "max_cyclomatic", "max_cognitive"];
const ARCHITECTURE_PARAMS: &[&str] = &["root", "only_rules"];
const ANALYZE_PARAMS: &[&str] = &["root"];
const MUTATION_PLAN_PARAMS: &[&str] = &["root", "package", "changed_since", "all", "paths"];
const MUTATION_INSPECT_PARAMS: &[&str] = &["root", "package", "mutant_id"];

fn check_params(tool: &str, params: &impl Serialize, supported: &[&str]) -> Result<(), String> {
    let mut unsupported = unsupported_params(params, supported);
    if super::PRESENTATION
        .try_with(|options| options.summary)
        .unwrap_or(false)
    {
        unsupported.push("summary".to_owned());
    }
    if unsupported.is_empty() {
        Ok(())
    } else {
        Err(unsupported_error(tool, &unsupported, supported))
    }
}

fn check_package(package: Option<&str>) -> Result<(), String> {
    if package.is_some_and(|package| package.trim().is_empty()) {
        return Err(validation_error_body("package must not be empty"));
    }
    Ok(())
}

/// `analyze` runs `cargo fallow check` with the deps and visibility checks.
/// The partial run has no health score.
pub fn analyze_call(params: &AnalyzeParams, manifest: &Path) -> Result<RustCall, String> {
    check_params("analyze", params, ANALYZE_PARAMS)?;
    let mut args = base_args("check", manifest);
    args.extend(["--only=deps", "--only=visibility"].map(String::from));
    Ok(RustCall {
        tool: "analyze",
        args,
    })
}

/// Run `cargo fallow mutants --list`. Without `paths` or `changed_since`,
/// the list covers the whole package.
pub fn mutation_plan_call(
    params: &MutationPlanParams,
    manifest: &Path,
) -> Result<RustCall, String> {
    check_params("mutation with kind = plan", params, MUTATION_PLAN_PARAMS)?;
    check_package(params.package.as_deref())?;
    let scope = plan_scope(params)?;
    let mut args = base_args("mutants", manifest);
    args.push("--list".to_string());
    push_value(
        &mut args,
        "--package",
        params.package.as_deref().map(str::trim),
    );
    match scope {
        MutationRunScope::Changed { base } => push_value(&mut args, "--in-diff", base),
        MutationRunScope::Paths(paths) => {
            for path in paths {
                push_value(&mut args, "--file", Some(path.to_string_lossy()));
            }
        }
        MutationRunScope::All => {}
    }
    Ok(RustCall {
        tool: "mutation",
        args,
    })
}

/// Read the cached coverage map with `cargo fallow mutants --inspect <id> --no-build`.
pub fn mutation_inspect_call(
    params: &MutationInspectParams,
    manifest: &Path,
) -> Result<RustCall, String> {
    check_params(
        "mutation with kind = inspect",
        params,
        MUTATION_INSPECT_PARAMS,
    )?;
    check_package(params.package.as_deref())?;
    let mutant_id = params.mutant_id.trim();
    if mutant_id.is_empty() {
        return Err(validation_error_body("mutant_id must not be empty"));
    }
    let mut args = base_args("mutants", manifest);
    push_value(
        &mut args,
        "--package",
        params.package.as_deref().map(str::trim),
    );
    push_value(&mut args, "--inspect", Some(mutant_id));
    args.push("--no-build".to_string());
    Ok(RustCall {
        tool: "mutation",
        args,
    })
}

/// `analyze with kind = duplication` runs `cargo fallow dupes`.
pub fn duplication_call(
    params: &FindDuplicationParams,
    manifest: &Path,
) -> Result<RustCall, String> {
    check_params(
        "analyze with kind = duplication",
        params,
        DUPLICATION_PARAMS,
    )?;
    let mode = match params.mode.as_deref() {
        None | Some("") => None,
        Some("exact") => Some("mild"),
        Some("loose") => Some("semantic"),
        Some("structural") => {
            return Err(super::validation_error_body(
                "mode 'structural' has no equivalent in cargo-fallow (Cargo-only projects). Valid values: exact, loose"
                    .to_owned(),
            ));
        }
        Some(mode) => {
            if let Some(replacement) = fallow_config::removed_v3_mode_replacement(mode) {
                return Err(super::validation_error_body(format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )));
            }
            return Err(super::validation_error_body(format!(
                "Invalid mode '{mode}'. Valid values: exact, loose"
            )));
        }
    };
    let threshold = super::duplication_threshold_from_param(params.threshold)?;
    let mut args = base_args("dupes", manifest);
    push_value(&mut args, "--mode", mode);
    push_value(&mut args, "--min-tokens", params.min_tokens);
    push_value(&mut args, "--min-lines", params.min_lines);
    push_value(&mut args, "--threshold", threshold);
    Ok(RustCall {
        tool: "analyze",
        args,
    })
}

/// Run `cargo fallow complexity`. The report contains only complexity findings.
pub fn health_call(params: &HealthParams, manifest: &Path) -> Result<RustCall, String> {
    check_params("analyze with kind = health", params, HEALTH_PARAMS)?;
    let mut args = base_args("complexity", manifest);
    push_value(&mut args, "--max-cyclomatic", params.max_cyclomatic);
    push_value(&mut args, "--max-cognitive", params.max_cognitive);
    Ok(RustCall {
        tool: "analyze",
        args,
    })
}

/// Run `cargo fallow boundaries`. A Rust workspace supports only the boundaries group.
pub fn architecture_call(params: &ArchitectureParams, manifest: &Path) -> Result<RustCall, String> {
    check_params(
        "analyze with kind = architecture",
        params,
        ARCHITECTURE_PARAMS,
    )?;
    if params
        .only_rules
        .as_ref()
        .is_some_and(|rules| rules != &["boundaries"])
    {
        return Err(validation_error_body(
            "Rust architecture supports only_rules with the boundaries group.",
        ));
    }
    Ok(RustCall {
        tool: "analyze",
        args: base_args("boundaries", manifest),
    })
}

/// Run one Rust call. A missing binary gives a typed error that names `cargo-fallow`.
pub async fn run_rust_call(
    binary: &str,
    call: Result<RustCall, String>,
) -> Result<CallToolResult, McpError> {
    let call = match call {
        Ok(call) => call,
        Err(body) => return Ok(CallToolResult::error(vec![ContentBlock::text(body)])),
    };
    if locate(binary, fallow_process::HostPaths::from_env().search_path).is_none() {
        return Ok(CallToolResult::error(vec![ContentBlock::text(
            not_found_body(binary),
        )]));
    }
    let mut command = tokio::process::Command::new(binary);
    command.args(&call.args);
    super::run_child(
        command,
        false,
        super::ChildOutputMode::CargoJsonReport,
        super::timeout_duration(),
        super::output_limit(None),
        call.tool,
    )
    .await
    .map(explain_missing_map)
}

/// Validate `cargo-fallow` stdout on exit 0 or exit 1.
///
/// Cargo commands always pass `--format json --quiet`, so a successful or
/// findings exit must emit a valid JSON report object with the supported
/// `protocol_version`, a non-empty `kind`, and no `"error": true` flag.
pub(super) fn validate_cargo_stdout(
    binary: &str,
    exit_code: i32,
    stdout: &str,
    stderr: &str,
) -> Result<(), String> {
    if exit_code != 0 && exit_code != 1 {
        return Ok(());
    }
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        let stderr = stderr.trim();
        let message = if stderr.is_empty() {
            format!("cargo-fallow binary `{binary}` exited with code {exit_code} and empty stdout")
        } else {
            format!(
                "cargo-fallow binary `{binary}` exited with code {exit_code} and empty stdout: {stderr}"
            )
        };
        return Err(invalid_report_body(message));
    }
    let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|err| {
        invalid_report_body(format!(
            "cargo-fallow binary `{binary}` exited with code {exit_code} and invalid JSON stdout: {err}"
        ))
    })?;
    let Some(object) = value.as_object() else {
        return Err(invalid_report_body(format!(
            "cargo-fallow binary `{binary}` exited with code {exit_code} and non-object JSON stdout"
        )));
    };
    if object.get("error").and_then(serde_json::Value::as_bool) == Some(true) {
        let detail = object
            .get("message")
            .and_then(serde_json::Value::as_str)
            .filter(|msg| !msg.trim().is_empty())
            .map_or_else(String::new, |msg| format!(": {msg}"));
        return Err(invalid_report_body(format!(
            "cargo-fallow binary `{binary}` returned an error payload with exit code {exit_code}{detail}"
        )));
    }
    if object.get("protocol_version")
        != Some(&serde_json::Value::from(
            fallow_output::wire::REPORT_PROTOCOL_VERSION,
        ))
    {
        return Err(invalid_report_body(format!(
            "cargo-fallow binary `{binary}` returned a JSON object without a supported protocol_version"
        )));
    }
    if object
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .is_none_or(|kind| kind.trim().is_empty())
    {
        return Err(invalid_report_body(format!(
            "cargo-fallow binary `{binary}` returned a JSON object without a report kind"
        )));
    }
    Ok(())
}

fn invalid_report_body(message: String) -> String {
    typed_validation_error_body(message, INVALID_REPORT_CODE, INVALID_REPORT_HELP, CONTEXT)
}

/// A missing coverage map keeps the message and the help of `cargo-fallow`,
/// and the help adds that the command which builds the map runs the tests.
fn explain_missing_map(result: CallToolResult) -> CallToolResult {
    if result.is_error != Some(true) || result.content.len() != 1 {
        return result;
    }
    let Some(text) = result.content[0].as_text() else {
        return result;
    };
    let Ok(serde_json::Value::Object(mut body)) = serde_json::from_str(&text.text) else {
        return result;
    };
    if body.get("code").and_then(serde_json::Value::as_str) != Some(NO_CACHED_MAP_CODE) {
        return result;
    }
    let help = match body.get("help").and_then(serde_json::Value::as_str) {
        Some(help) => format!("{help} {NO_CACHED_MAP_HELP}"),
        None => NO_CACHED_MAP_HELP.to_string(),
    };
    body.insert("help".to_string(), serde_json::Value::String(help));
    body.insert(
        "context".to_string(),
        serde_json::Value::String(CONTEXT.to_string()),
    );
    let text = serde_json::Value::Object(body).to_string();
    CallToolResult::error(vec![ContentBlock::text(text)])
}

fn not_found_body(binary: &str) -> String {
    typed_validation_error_body(
        format!("the root is a Rust workspace, but the binary `{binary}` was not found"),
        NOT_FOUND_CODE,
        &format!(
            "Install cargo-fallow and put it on the PATH, or set {CARGO_FALLOW_BIN_ENV} to its path."
        ),
        CONTEXT,
    )
}

#[cfg(test)]
#[path = "cargo_contract.rs"]
pub mod contract;

#[cfg(test)]
mod tests {
    use super::contract::inspect_params;
    use super::*;

    fn workspace(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for file in files {
            std::fs::write(dir.path().join(file), "").expect("write file");
        }
        dir
    }

    fn root_of(dir: &tempfile::TempDir) -> Option<String> {
        dir.path().to_str().map(str::to_string)
    }

    #[test]
    fn a_cargo_root_without_package_json_takes_the_rust_route() {
        let dir = workspace(&["Cargo.toml"]);
        assert_eq!(
            rust_manifest(root_of(&dir).as_deref()),
            Some(dir.path().join("Cargo.toml"))
        );
    }

    #[test]
    fn a_root_with_package_json_keeps_the_javascript_route() {
        let mixed = workspace(&["Cargo.toml", "package.json"]);
        assert_eq!(rust_manifest(root_of(&mixed).as_deref()), None);
        let js = workspace(&["package.json"]);
        assert_eq!(rust_manifest(root_of(&js).as_deref()), None);
        let empty = workspace(&[]);
        assert_eq!(rust_manifest(root_of(&empty).as_deref()), None);
    }

    #[test]
    fn the_binary_override_wins_and_an_empty_override_is_ignored() {
        assert_eq!(
            resolve_cargo_fallow_from(Some("/opt/cargo-fallow".into()), None),
            "/opt/cargo-fallow"
        );
        assert_eq!(
            resolve_cargo_fallow_from(Some("  ".into()), None),
            BINARY_NAME
        );
        assert_eq!(resolve_cargo_fallow_from(None, None), BINARY_NAME);
    }

    #[test]
    fn a_sibling_binary_wins_over_the_path_lookup() {
        let dir = workspace(&[]);
        let sibling = dir.path().join(executable_name(BINARY_NAME));
        std::fs::write(&sibling, "").expect("write sibling");
        let exe = dir.path().join("fallow-mcp");
        assert_eq!(
            resolve_cargo_fallow_from(None, Some(exe)),
            sibling.to_string_lossy()
        );
    }

    #[test]
    fn locate_reads_the_path_and_explicit_paths() {
        let dir = workspace(&[]);
        let binary = dir.path().join(executable_name(BINARY_NAME));
        std::fs::write(&binary, "").expect("write binary");
        let path_var = std::env::join_paths([dir.path()]).expect("join paths");
        assert_eq!(
            locate(BINARY_NAME, Some(path_var.clone())),
            Some(binary.clone())
        );
        assert_eq!(locate("not-a-binary", Some(path_var)), None);
        assert_eq!(locate(BINARY_NAME, None), None);
        let explicit = binary.to_string_lossy().into_owned();
        assert_eq!(locate(&explicit, None), Some(binary));
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        assert_eq!(locate(&missing, None), None);
    }

    #[test]
    fn duplication_maps_the_supported_params_to_flags() {
        for (input, flag_value) in [("exact", "mild"), ("loose", "semantic")] {
            let params = FindDuplicationParams {
                root: Some("/repo".into()),
                mode: Some(input.into()),
                min_tokens: Some(40),
                min_lines: Some(4),
                threshold: Some(2.5),
                ..FindDuplicationParams::default()
            };
            let call = duplication_call(&params, Path::new("/repo/Cargo.toml")).expect("supported");
            assert_eq!(call.tool, "analyze");
            assert_eq!(
                call.args,
                [
                    "dupes",
                    "--manifest-path=/repo/Cargo.toml",
                    "--format=json",
                    "--quiet",
                    &format!("--mode={flag_value}"),
                    "--min-tokens=40",
                    "--min-lines=4",
                    "--threshold=2.5"
                ]
            );
        }
    }

    #[test]
    fn duplication_rejects_structural_and_removed_v3_modes_on_cargo_roots() {
        let structural = FindDuplicationParams {
            root: Some("/repo".into()),
            mode: Some("structural".into()),
            ..FindDuplicationParams::default()
        };
        let err = duplication_call(&structural, Path::new("/repo/Cargo.toml"))
            .expect_err("structural must be rejected on Cargo-only roots");
        assert!(
            err.contains("structural") && err.contains("exact") && err.contains("loose"),
            "{err}"
        );

        let unknown = FindDuplicationParams {
            root: Some("/repo".into()),
            mode: Some("aggressive".into()),
            ..FindDuplicationParams::default()
        };
        let err = duplication_call(&unknown, Path::new("/repo/Cargo.toml"))
            .expect_err("unknown mode must be rejected on Cargo-only roots");
        assert!(
            err.contains("Invalid mode 'aggressive'. Valid values: exact, loose")
                && !err.contains("structural"),
            "{err}"
        );

        for (mode, replacement) in [
            ("strict", "exact"),
            ("mild", "exact"),
            ("weak", "exact with normalization.ignoreStringValues: true"),
            (
                "semantic",
                "loose (set normalization.consistentIdentifiers: false to keep v3 matches)",
            ),
        ] {
            let params = FindDuplicationParams {
                root: Some("/repo".into()),
                mode: Some(mode.into()),
                ..FindDuplicationParams::default()
            };
            let err = duplication_call(&params, Path::new("/repo/Cargo.toml"))
                .expect_err(&format!("{mode} must be rejected"));
            assert!(
                err.contains(&format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )),
                "{mode}: {err}"
            );
        }
    }

    #[test]
    fn an_unsupported_param_gives_a_typed_error_that_names_it() {
        let params = FindDuplicationParams {
            workspace: Some("app".into()),
            skip_local: Some(true),
            ..FindDuplicationParams::default()
        };
        let body = duplication_call(&params, Path::new("Cargo.toml")).expect_err("unsupported");
        let value: serde_json::Value = serde_json::from_str(&body).expect("json body");
        assert_eq!(value["error"], true);
        assert_eq!(value["exit_code"], 2);
        assert_eq!(value["code"], UNSUPPORTED_PARAMS_CODE);
        assert_eq!(value["context"], CONTEXT);
        assert_eq!(
            value["message"],
            "analyze with kind = duplication on a Rust workspace does not support: skip_local, workspace"
        );
    }

    #[test]
    fn a_false_flag_counts_as_not_set() {
        let params = FindDuplicationParams {
            skip_local: Some(false),
            ..FindDuplicationParams::default()
        };
        assert!(duplication_call(&params, Path::new("Cargo.toml")).is_ok());
    }

    #[test]
    fn health_maps_the_thresholds_and_rejects_the_rest() {
        let params = HealthParams {
            max_cyclomatic: Some(25),
            max_cognitive: Some(18),
            ..HealthParams::default()
        };
        let call = health_call(&params, Path::new("Cargo.toml")).expect("supported");
        assert_eq!(call.tool, "analyze");
        assert_eq!(
            call.args[4..],
            ["--max-cyclomatic=25", "--max-cognitive=18"]
        );
        assert_eq!(call.args[0], "complexity");
        let scored = HealthParams {
            score: Some(true),
            ..HealthParams::default()
        };
        let body = health_call(&scored, Path::new("Cargo.toml")).expect_err("unsupported");
        assert!(
            body.contains("analyze with kind = health on a Rust workspace does not support: score")
        );
    }

    #[test]
    fn architecture_runs_boundaries_and_rejects_cycles() {
        let params = ArchitectureParams {
            only_rules: Some(vec!["boundaries".to_owned()]),
            ..ArchitectureParams::default()
        };
        let call = architecture_call(&params, Path::new("Cargo.toml")).expect("supported");
        assert_eq!(call.args[0], "boundaries");
        let cycles = ArchitectureParams {
            only_rules: Some(vec!["cycles".to_owned()]),
            ..ArchitectureParams::default()
        };
        let body = architecture_call(&cycles, Path::new("Cargo.toml")).expect_err("unsupported");
        assert!(body.contains("boundaries group"));
    }

    #[tokio::test]
    async fn a_missing_binary_gives_a_typed_error_and_spawns_nothing() {
        let dir = workspace(&[]);
        let missing = dir
            .path()
            .join("cargo-fallow")
            .to_string_lossy()
            .into_owned();
        let call = duplication_call(&FindDuplicationParams::default(), Path::new("Cargo.toml"));
        let result = run_rust_call(&missing, call).await.expect("tool result");
        assert_eq!(result.is_error, Some(true));
        let text = result_text(&result);
        let value: serde_json::Value = serde_json::from_str(&text).expect("json body");
        assert_eq!(value["code"], NOT_FOUND_CODE);
        assert!(
            value["help"]
                .as_str()
                .is_some_and(|help| help.contains(CARGO_FALLOW_BIN_ENV))
        );
    }

    fn result_text(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|block| block.as_text().map(|text| text.text.clone()))
            .collect()
    }

    /// A stub binary that prints a fixed report and exits with a fixed code.
    #[cfg(unix)]
    fn stub_binary(dir: &Path, stdout: &str, exit_code: i32) -> String {
        let report = dir.join("report.json");
        std::fs::write(&report, stdout).expect("write report");
        let stub = dir.join("cargo-fallow");
        fallow_engine::stub_executable::write_stub_executable(
            &stub,
            &format!(
                "#!/bin/sh\ncat '{}'\nexit {exit_code}\n",
                report.to_string_lossy()
            ),
        );
        stub.to_string_lossy().into_owned()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_report_with_findings_passes_through_as_a_success() {
        for case in contract::cases() {
            let route = contract::route(case.id);
            if route.error_code.is_some() {
                continue;
            }
            let report = route.report();
            for exit in route.exit_codes {
                let dir = workspace(&[]);
                let stub = stub_binary(dir.path(), &report.to_string(), exit);
                let result = run_rust_call(&stub, Ok(case.call.clone()))
                    .await
                    .expect("tool result");
                assert_ne!(result.is_error, Some(true), "{result:?}");
                assert_eq!(error_value(&result_text(&result)), report);
                assert_eq!(result.structured_content.as_ref(), Some(&report));
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_json_error_document_passes_through_as_an_error() {
        let dir = workspace(&[]);
        let report = r#"{"error":true,"message":"the manifest does not exist","exit_code":2,"code":"CARGO_FALLOW_MANIFEST_NOT_FOUND"}"#;
        let stub = stub_binary(dir.path(), report, 2);
        let call = health_call(&HealthParams::default(), Path::new("Cargo.toml"));
        let result = run_rust_call(&stub, call).await.expect("tool result");
        assert_eq!(result.is_error, Some(true));
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        assert_eq!(value["code"], "CARGO_FALLOW_MANIFEST_NOT_FOUND");
        assert_eq!(
            value.get("help"),
            None,
            "only a missing map gets a help: {value}"
        );
        assert_eq!(value.get("context"), None, "{value}");
    }

    fn error_value(body: &str) -> serde_json::Value {
        serde_json::from_str(body).expect("json body")
    }

    #[test]
    fn analyze_runs_the_deps_and_visibility_checks() {
        let params = AnalyzeParams {
            root: Some("/repo".into()),
            ..AnalyzeParams::default()
        };
        let call = analyze_call(&params, Path::new("/repo/Cargo.toml")).expect("supported");
        assert_eq!(call.tool, "analyze");
        assert_eq!(call.args[0], "check");
        assert_eq!(call.args[4..], ["--only=deps", "--only=visibility"]);
    }

    #[test]
    fn analyze_rejects_a_javascript_param() {
        let params = AnalyzeParams {
            production: Some(true),
            ..AnalyzeParams::default()
        };
        let body = analyze_call(&params, Path::new("Cargo.toml")).expect_err("unsupported");
        assert_eq!(
            error_value(&body)["message"],
            "analyze on a Rust workspace does not support: production"
        );
    }

    #[test]
    fn mutation_plan_lists_the_mutants_and_compiles_nothing() {
        let params = MutationPlanParams {
            package: Some("core".into()),
            paths: Some(vec!["src/lib.rs".into(), "src/a".into()]),
            ..MutationPlanParams::default()
        };
        let call = mutation_plan_call(&params, Path::new("/repo/Cargo.toml")).expect("supported");
        assert_eq!(call.tool, "mutation");
        assert_eq!(call.args[0], "mutants");
        assert_eq!(
            call.args[4..],
            [
                "--list",
                "--package=core",
                "--file=src/lib.rs",
                "--file=src/a"
            ]
        );
        let changed = MutationPlanParams {
            changed_since: Some("origin/main".into()),
            ..MutationPlanParams::default()
        };
        let call = mutation_plan_call(&changed, Path::new("Cargo.toml")).expect("supported");
        assert_eq!(call.args[4..], ["--list", "--in-diff=origin/main"]);
        let all = MutationPlanParams {
            all: Some(true),
            ..MutationPlanParams::default()
        };
        let call = mutation_plan_call(&all, Path::new("Cargo.toml")).expect("supported");
        assert_eq!(call.args[4..], ["--list"]);
    }

    #[test]
    fn mutation_plan_rejects_a_limit_and_conflicting_scopes() {
        let limited = MutationPlanParams {
            max_mutants: Some(5),
            ..MutationPlanParams::default()
        };
        let body = mutation_plan_call(&limited, Path::new("Cargo.toml")).expect_err("limit");
        assert_eq!(error_value(&body)["code"], UNSUPPORTED_PARAMS_CODE);
        let both = MutationPlanParams {
            all: Some(true),
            changed_since: Some("main".into()),
            ..MutationPlanParams::default()
        };
        let body = mutation_plan_call(&both, Path::new("Cargo.toml")).expect_err("scopes");
        assert!(body.contains("mutually exclusive"));
    }

    #[test]
    fn mutation_inspect_reads_the_cache_only() {
        let params = MutationInspectParams {
            package: Some("core".into()),
            ..inspect_params(" m-12 ")
        };
        let call = mutation_inspect_call(&params, Path::new("Cargo.toml")).expect("supported");
        assert_eq!(call.tool, "mutation");
        assert_eq!(call.args[0], "mutants");
        assert_eq!(
            call.args[4..],
            ["--package=core", "--inspect=m-12", "--no-build"]
        );
    }

    #[test]
    fn mutation_inspect_rejects_a_report_and_an_empty_id() {
        let params = MutationInspectParams {
            report: Some("report.json".into()),
            ..inspect_params("m-1")
        };
        let body = mutation_inspect_call(&params, Path::new("Cargo.toml")).expect_err("report");
        assert_eq!(
            error_value(&body)["message"],
            "mutation with kind = inspect on a Rust workspace does not support: report"
        );
        let body =
            mutation_inspect_call(&inspect_params("  "), Path::new("Cargo.toml")).expect_err("id");
        assert!(body.contains("mutant_id must not be empty"));
    }

    #[test]
    fn a_rust_only_tool_error_names_the_tool_and_the_code() {
        let value = error_value(&unsupported_tool_body(
            "project with kind = info",
            "Call analyze.",
        ));
        assert_eq!(value["code"], UNSUPPORTED_TOOL_CODE);
        assert_eq!(value["context"], CONTEXT);
        assert_eq!(value["exit_code"], 2);
        assert_eq!(
            value["message"],
            "project with kind = info has no route for a Rust workspace yet"
        );
        assert_eq!(value["help"], "Call analyze.");
    }

    #[test]
    fn a_mixed_root_gets_a_warning_and_other_roots_do_not() {
        let mixed = workspace(&["Cargo.toml", "package.json"]);
        let warning = mixed_root_warning(root_of(&mixed).as_deref()).expect("mixed root");
        assert!(warning.contains("cargo fallow"));
        let js = workspace(&["package.json"]);
        assert_eq!(mixed_root_warning(root_of(&js).as_deref()), None);
        let rust = workspace(&["Cargo.toml"]);
        assert_eq!(mixed_root_warning(root_of(&rust).as_deref()), None);
    }

    #[test]
    fn the_mixed_root_warning_lands_in_the_root_warnings_array() {
        let mixed = workspace(&["Cargo.toml", "package.json"]);
        let root = root_of(&mixed);
        let report = CallToolResult::success(vec![ContentBlock::text(
            r#"{"kind":"dupes","warnings":["first"]}"#,
        )]);
        let result = with_mixed_root_warning(root.as_deref(), Ok(report)).expect("result");
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        let warnings = value["warnings"].as_array().expect("warnings array");
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0], "first");
        assert!(
            warnings[1]
                .as_str()
                .is_some_and(|w| w.contains("cargo fallow"))
        );

        let bare = CallToolResult::success(vec![ContentBlock::text(r#"{"kind":"health"}"#)]);
        let result = with_mixed_root_warning(root.as_deref(), Ok(bare)).expect("result");
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        assert_eq!(value["warnings"].as_array().map(Vec::len), Some(1));

        let failed = CallToolResult::error(vec![ContentBlock::text(r#"{"error":true}"#)]);
        let result = with_mixed_root_warning(root.as_deref(), Ok(failed)).expect("result");
        assert_eq!(result_text(&result), r#"{"error":true}"#);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_missing_coverage_map_gives_an_error_that_keeps_the_help() {
        let dir = workspace(&[]);
        let route = contract::route("mutants-inspect-no-cached-map");
        let report = route.report();
        let stub = stub_binary(dir.path(), &report.to_string(), route.exit_codes[0]);
        let call =
            mutation_inspect_call(&inspect_params(contract::MUTANT), Path::new("Cargo.toml"));
        let result = run_rust_call(&stub, call).await.expect("tool result");
        assert_eq!(result.is_error, Some(true));
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        assert_eq!(value["code"], NO_CACHED_MAP_CODE);
        assert_eq!(value["context"], CONTEXT);
        let help = value["help"].as_str().expect("help");
        assert!(help.starts_with(report["help"].as_str().expect("original help")));
        assert_eq!(value["message"], report["message"]);
        assert_eq!(value["exit_code"], report["exit_code"]);
        assert!(
            help.contains(
                "The command in the first sentence compiles the workspace and runs the tests"
            ),
            "{help}"
        );
    }

    #[test]
    fn an_empty_package_or_path_list_is_an_error() {
        let plan = MutationPlanParams {
            package: Some(" ".into()),
            ..MutationPlanParams::default()
        };
        let body = mutation_plan_call(&plan, Path::new("Cargo.toml")).expect_err("package");
        assert_eq!(error_value(&body)["message"], "package must not be empty");
        let inspect = MutationInspectParams {
            package: Some(String::new()),
            ..inspect_params("m-1")
        };
        let body = mutation_inspect_call(&inspect, Path::new("Cargo.toml")).expect_err("package");
        assert_eq!(error_value(&body)["message"], "package must not be empty");
        let paths = MutationPlanParams {
            paths: Some(Vec::new()),
            ..MutationPlanParams::default()
        };
        let body = mutation_plan_call(&paths, Path::new("Cargo.toml")).expect_err("paths");
        assert!(body.contains("paths must contain at least one entry"));
    }

    #[test]
    fn duplication_call_validates_and_normalizes_threshold() {
        for invalid in [101.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let params = FindDuplicationParams {
                threshold: Some(invalid),
                ..FindDuplicationParams::default()
            };
            let err = duplication_call(&params, Path::new("Cargo.toml"))
                .expect_err(&format!("threshold {invalid:?} must fail"));
            assert!(
                err.contains("between 0 and 100"),
                "unexpected error for {invalid:?}: {err}"
            );
        }

        let neg_zero = FindDuplicationParams {
            threshold: Some(-0.0),
            ..FindDuplicationParams::default()
        };
        let call =
            duplication_call(&neg_zero, Path::new("Cargo.toml")).expect("-0.0 must normalize to 0");
        assert!(
            call.args.contains(&"--threshold=0".to_string()),
            "expected --threshold=0 in {:?}",
            call.args
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn malformed_empty_and_non_report_cargo_stdout_is_rejected_on_exit_zero_and_one() {
        let invalid_outputs = [
            ("empty", ""),
            ("whitespace", "   \n\t  "),
            ("malformed text", "not valid json"),
            ("json null", "null"),
            ("json scalar", "42"),
            ("json string", "\"ok\""),
            ("json array", "[]"),
            ("empty object", "{}"),
            ("error object", r#"{"error":true,"message":"boom"}"#),
            (
                "protocol error object",
                r#"{"protocol_version":1,"error":true,"message":"boom"}"#,
            ),
            ("version only", r#"{"protocol_version":1}"#),
            (
                "version and schema only",
                r#"{"protocol_version":1,"schema_version":1}"#,
            ),
        ];

        for exit_code in [0, 1] {
            for (label, stdout) in invalid_outputs {
                let dir = workspace(&[]);
                let stub = stub_binary(dir.path(), stdout, exit_code);
                let call =
                    duplication_call(&FindDuplicationParams::default(), Path::new("Cargo.toml"));
                let result = run_rust_call(&stub, call).await.expect("tool result");
                assert_eq!(
                    result.is_error,
                    Some(true),
                    "exit {exit_code} with {label} stdout must fail: {result:?}"
                );
                let value: serde_json::Value =
                    serde_json::from_str(&result_text(&result)).expect("json error body");
                assert_eq!(
                    value["error"], true,
                    "exit {exit_code} with {label} must return typed error: {value}"
                );
                assert_eq!(
                    value["code"], "FALLOW_RUST_INVALID_REPORT",
                    "exit {exit_code} with {label} must return FALLOW_RUST_INVALID_REPORT: {value}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn realistic_cargo_boundaries_report_passes_and_missing_protocol_version_hits_protocol_mismatch()
     {
        let dir = workspace(&[]);
        let route = contract::route("boundaries");
        let mut report = route.report();
        report["summary"] = serde_json::json!({"crate_rules": 12, "source_rules": 79});
        report["total_issues"] = serde_json::json!(0);
        report["findings"] = serde_json::json!([]);
        report["gate_outcomes"] = serde_json::json!({
            "boundary-violations": {"status": "pass", "enforced": false, "observed": 0.0}
        });
        let stub = stub_binary(dir.path(), &report.to_string(), route.exit_codes[0]);
        let call = architecture_call(&ArchitectureParams::default(), Path::new("Cargo.toml"));
        let result = run_rust_call(&stub, call).await.expect("tool result");
        assert_ne!(result.is_error, Some(true), "{result:?}");
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        assert_eq!(value["kind"], "boundaries");
        assert_eq!(value["language"], "rust");
        assert_eq!(value["total_issues"], 0);

        let unversioned_dir = workspace(&[]);
        report.as_object_mut().unwrap().remove("protocol_version");
        let legacy_stub = stub_binary(
            unversioned_dir.path(),
            &report.to_string(),
            route.exit_codes[0],
        );
        let call = architecture_call(&ArchitectureParams::default(), Path::new("Cargo.toml"));
        let result = run_rust_call(&legacy_stub, call)
            .await
            .expect("tool result");
        assert_eq!(result.is_error, Some(true), "{result:?}");
        let value: serde_json::Value =
            serde_json::from_str(&result_text(&result)).expect("json body");
        assert_eq!(value["code"], "FALLOW_MCP_PROTOCOL_MISMATCH", "{value}");
    }

    #[test]
    fn rust_route_binds_flag_values_with_equals() {
        let manifest = Path::new("-repo/Cargo.toml");
        let plan = MutationPlanParams {
            package: Some("-weird".into()),
            paths: Some(vec!["--flag.rs".into()]),
            ..MutationPlanParams::default()
        };
        let call = mutation_plan_call(&plan, manifest).expect("supported");
        assert!(
            call.args
                .contains(&"--manifest-path=-repo/Cargo.toml".to_string()),
            "{:?}",
            call.args
        );
        assert!(
            call.args.contains(&"--format=json".to_string()),
            "{:?}",
            call.args
        );
        assert!(
            call.args.contains(&"--package=-weird".to_string()),
            "{:?}",
            call.args
        );
        assert!(
            call.args.contains(&"--file=--flag.rs".to_string()),
            "{:?}",
            call.args
        );
        assert!(
            !call
                .args
                .iter()
                .any(|arg| arg == "-weird" || arg == "--flag.rs"),
            "values must not be passed as standalone argv entries: {:?}",
            call.args
        );

        let inspect = MutationInspectParams {
            package: Some("-pkg".into()),
            ..inspect_params("--help")
        };
        let call = mutation_inspect_call(&inspect, manifest).expect("supported");
        assert!(
            call.args.contains(&"--inspect=--help".to_string()),
            "{:?}",
            call.args
        );
        assert!(
            !call.args.iter().any(|arg| arg == "--help"),
            "mutant_id must not be passed as a standalone argv entry: {:?}",
            call.args
        );
    }

    #[test]
    fn has_js_ts_files_stops_at_entry_limit_on_large_trees() {
        let dir = workspace(&["Cargo.toml"]);
        let deep = dir.path().join("deep/nested");
        std::fs::create_dir_all(&deep).expect("deep dir");
        for idx in 0..80 {
            std::fs::write(dir.path().join(format!("file_{idx:03}.rs")), "fn f() {}\n")
                .expect("write rust file");
        }
        std::fs::write(deep.join("sample.ts"), "export const x = 1;\n").expect("write ts file");

        assert_eq!(
            scan_for_js_ts_files(dir.path(), 20),
            JsTsScan::LimitReached,
            "bounded walk must report LimitReached once the entry budget is exhausted"
        );
        assert_eq!(
            scan_for_js_ts_files(dir.path(), 500),
            JsTsScan::Found,
            "walk with sufficient budget must still detect nested JS/TS files"
        );

        let rust_only = workspace(&["Cargo.toml"]);
        std::fs::write(rust_only.path().join("lib.rs"), "pub fn f() {}\n").expect("write rs");
        assert_eq!(
            scan_for_js_ts_files(rust_only.path(), 100),
            JsTsScan::NotFound
        );
    }

    #[test]
    fn run_blocking_scan_yields_worker_and_avoids_nested_blocking_deadlock() {
        // Use 1 worker thread and 1 blocking thread:
        // 1. A concurrent async task must still run while `run_blocking_scan`
        //    is active (proving the scan left the async worker thread).
        // 2. Calling `classify_root` from inside `spawn_blocking` must not
        //    deadlock waiting for a second blocking thread.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .expect("multi-thread runtime");

        runtime.block_on(async {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let helper = tokio::spawn(async move {
                tx.send(()).expect("signal from concurrent async task");
            });
            let received = run_blocking_scan(move || {
                rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok()
            });
            helper.await.expect("helper task");
            assert!(
                received,
                "blocking scan must allow concurrent async tasks to run on a 1-worker runtime"
            );

            let dir = workspace(&["Cargo.toml"]);
            let nested = dir.path().to_path_buf();
            let from_blocking = tokio::task::spawn_blocking(move || classify_root(&nested))
                .await
                .expect("nested blocking scan must not deadlock");
            assert_eq!(from_blocking, RootKind::CargoOnly);
        });
    }
}
