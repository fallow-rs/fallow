//! Lightweight OpenAPI / Swagger contract-consumer crediting.
//!
//! Scans configured OpenAPI 3.x or Swagger 2.x specification files for
//! `operationId` entries and scans non-JS client files (such as Swift, Rust,
//! Kotlin, Go, or Python) for matching identifier tokens. Matching TS/JS
//! handler exports and their files receive analysis credits without adding any
//! foreign-language AST parser or external crate dependency.

use std::path::{Component, Path, PathBuf};

use fallow_config::{
    ResolvedConfig, ResolvedContractConsumer, compile_path_glob, try_compile_matcher,
};
use fallow_io::read_guard::read_to_string_inside;
use fallow_types::discover::{DiscoveredFile, FileId, host_path_text};
use fallow_types::extract::{ExportName, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

/// Maximum OpenAPI specification file size read from disk (8 MiB).
const MAX_SPEC_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum individual non-JS client file size read from disk (2 MiB).
const MAX_CLIENT_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of client files scanned per contract-consumer entry.
const MAX_CLIENT_FILES: usize = 5_000;

/// Standard OpenAPI / Swagger HTTP methods under each path item.
const HTTP_METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "trace",
];

/// Directories skipped while expanding client globs.
const SKIP_DIRS: &[&str] = &["node_modules", ".git", "target", ".build"];

/// File extensions where `#` always starts a line comment.
const HASH_COMMENT_EXTENSIONS: &[&str] = &[
    "py", "pyi", "rb", "sh", "bash", "zsh", "pl", "r", "ex", "exs", "cr", "nim", "yaml", "yml",
    "toml",
];

/// Export and file credits derived from `contractConsumers` entries.
#[derive(Debug, Default, Clone)]
pub struct ContractConsumerCredits {
    /// TS/JS handler files that have at least one credited export.
    credited_files: FxHashSet<FileId>,
    /// Exact exported symbol names credited per handler file.
    credited_exports: FxHashMap<FileId, FxHashSet<String>>,
}

impl ContractConsumerCredits {
    /// Returns `true` when no contract-consumer credits apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.credited_files.is_empty()
    }

    /// Handler files credited by at least one client operation reference.
    #[must_use]
    pub const fn credited_files(&self) -> &FxHashSet<FileId> {
        &self.credited_files
    }

    /// Returns `true` when `export_name` in `file_id` is credited by a
    /// configured contract consumer.
    #[must_use]
    pub fn is_export_credited(&self, file_id: FileId, export_name: &str) -> bool {
        self.credited_exports
            .get(&file_id)
            .is_some_and(|names| names.contains(export_name))
    }
}

/// Compute contract-consumer export and file credits for `config`.
///
/// Returns an empty [`ContractConsumerCredits`] with no disk I/O when
/// `config.contract_consumers` is empty.
#[must_use]
pub fn collect_contract_consumer_credits(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
) -> ContractConsumerCredits {
    if config.contract_consumers.is_empty() {
        return ContractConsumerCredits::default();
    }

    let Ok(canonical_root) = dunce::canonicalize(&config.root) else {
        return ContractConsumerCredits::default();
    };

    let mut relative_paths: FxHashMap<FileId, String> = FxHashMap::default();
    for file in files {
        let relative = file.path.strip_prefix(&config.root).unwrap_or(&file.path);
        relative_paths.insert(file.id, host_path_text(relative));
    }

    let mut credits = ContractConsumerCredits::default();
    for consumer in &config.contract_consumers {
        apply_consumer_credits(
            &config.root,
            &canonical_root,
            consumer,
            modules,
            &relative_paths,
            &mut credits,
        );
    }
    credits
}

fn apply_consumer_credits(
    root: &Path,
    canonical_root: &Path,
    consumer: &ResolvedContractConsumer,
    modules: &[ModuleInfo],
    relative_paths: &FxHashMap<FileId, String>,
    credits: &mut ContractConsumerCredits,
) {
    let Some(spec_ops) = load_spec_operations(root, &consumer.spec) else {
        return;
    };
    if spec_ops.is_empty() {
        return;
    }

    let client_files = expand_client_files(root, canonical_root, &consumer.clients);
    if client_files.is_empty() {
        return;
    }

    let mut referenced_ops = FxHashSet::default();
    for client_path in &client_files {
        let Ok(source) = read_to_string_inside(root, client_path, MAX_CLIENT_FILE_BYTES) else {
            continue;
        };
        let hash_always_comment = is_hash_comment_file(client_path);
        scan_client_source(&source, hash_always_comment, &spec_ops, &mut referenced_ops);
        if referenced_ops.len() == spec_ops.len() {
            break;
        }
    }

    if referenced_ops.is_empty() {
        return;
    }

    for module in modules {
        let Some(relative_path) = relative_paths.get(&module.file_id) else {
            continue;
        };
        if !consumer.matches_handler(relative_path) {
            continue;
        }
        for export in module.exports.iter() {
            let ExportName::Named(name) = &export.name else {
                continue;
            };
            let normalized = normalize_operation_key(name);
            if !normalized.is_empty() && referenced_ops.contains(&normalized) {
                credits.credited_files.insert(module.file_id);
                credits
                    .credited_exports
                    .entry(module.file_id)
                    .or_default()
                    .insert(name.clone());
            }
        }
    }
}

/// Read an OpenAPI 3.x or Swagger 2.x spec inside `root` and return the
/// canonicalized set of `operationId` keys.
fn load_spec_operations(root: &Path, spec: &str) -> Option<FxHashSet<String>> {
    if !is_safe_relative_path(spec) {
        tracing::warn!(spec, "skipping contractConsumers spec outside project root");
        return None;
    }
    let spec_path = root.join(spec);
    let content = match read_to_string_inside(root, &spec_path, MAX_SPEC_BYTES) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(spec, error = %err, "failed to read contractConsumers spec");
            return None;
        }
    };

    let ext = spec_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    let operation_ids = match ext.as_deref() {
        Some("json") => extract_operation_ids_json(&content),
        Some("yaml" | "yml") => extract_operation_ids_yaml(&content),
        _ => extract_operation_ids_json(&content).or_else(|| extract_operation_ids_yaml(&content)),
    };

    let Some(ids) = operation_ids else {
        tracing::warn!(spec, "failed to parse contractConsumers OpenAPI spec");
        return None;
    };

    let mut normalized = FxHashSet::default();
    for id in ids {
        let key = normalize_operation_key(&id);
        if !key.is_empty() {
            normalized.insert(key);
        }
    }
    Some(normalized)
}

/// Extract `operationId` values from an OpenAPI / Swagger JSON document.
fn extract_operation_ids_json(content: &str) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let paths = value.get("paths")?.as_object()?;
    let mut ids = Vec::new();
    for path_item in paths.values() {
        let Some(methods) = path_item.as_object() else {
            continue;
        };
        for (method, operation) in methods {
            if !is_http_method(method) {
                continue;
            }
            if let Some(op_id) = operation
                .get("operationId")
                .and_then(serde_json::Value::as_str)
                && !op_id.is_empty()
            {
                ids.push(op_id.to_owned());
            }
        }
    }
    Some(ids)
}

/// Extract `operationId` values from an OpenAPI / Swagger YAML document.
fn extract_operation_ids_yaml(content: &str) -> Option<Vec<String>> {
    let doc = fallow_config::yaml::parse(content).ok()?;
    let paths = doc.root().get("paths")?.as_mapping()?;
    let mut ids = Vec::new();
    for path_item in paths.values() {
        let Some(methods) = path_item.as_mapping() else {
            continue;
        };
        for (method_node, operation) in methods.iter() {
            let Some(method) = method_node.as_str() else {
                continue;
            };
            if !is_http_method(method) {
                continue;
            }
            if let Some(op_id) = operation
                .get("operationId")
                .and_then(fallow_config::yaml::YamlNode::as_str)
                && !op_id.is_empty()
            {
                ids.push(op_id.to_owned());
            }
        }
    }
    Some(ids)
}

fn is_http_method(method: &str) -> bool {
    HTTP_METHODS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(method))
}

/// Normalize an operation ID or exported symbol name to lowercase snake_case
/// words so `getUserProfile`, `get_user_profile`, `GetUserProfile`, and
/// `get-user-profile` produce the same canonical key.
#[must_use]
fn normalize_operation_key(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len() + 4);
    let mut need_sep = false;

    for (index, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            if !out.is_empty() {
                need_sep = true;
            }
            continue;
        }

        let starts_new_word = if index > 0 {
            let prev = chars[index - 1];
            let next = chars.get(index + 1).copied();
            prev.is_alphanumeric()
                && ((ch.is_uppercase() && (prev.is_lowercase() || prev.is_numeric()))
                    || (prev.is_uppercase()
                        && ch.is_uppercase()
                        && next.is_some_and(char::is_lowercase)))
        } else {
            false
        };

        if (need_sep || starts_new_word) && !out.is_empty() {
            out.push('_');
        }
        need_sep = false;

        for lower in ch.to_lowercase() {
            out.push(lower);
        }
    }

    out
}

/// Reject empty, absolute, or parent-traversing (`..`) paths.
fn is_safe_relative_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return false;
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Expand `clients` globs safely inside `canonical_root`, skipping build and
/// VCS directories and symlinks escaping the project root.
fn expand_client_files(root: &Path, canonical_root: &Path, patterns: &[String]) -> Vec<PathBuf> {
    let mut compiled = Vec::new();
    let mut search_roots: Vec<PathBuf> = Vec::new();

    for raw in patterns {
        let normalized = raw.trim().trim_start_matches("./");
        if !is_safe_relative_path(normalized) {
            continue;
        }
        let Ok(glob) = compile_path_glob(normalized) else {
            continue;
        };
        let Ok(matcher) = try_compile_matcher(&glob) else {
            continue;
        };
        let prefix = literal_directory_prefix(normalized);
        let start_dir = if prefix.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(prefix)
        };
        if !search_roots.contains(&start_dir) {
            search_roots.push(start_dir);
        }
        compiled.push(matcher);
    }

    if compiled.is_empty() {
        return Vec::new();
    }

    let mut state = ClientWalkState::default();

    for start_dir in search_roots {
        if state.matched_files.len() >= MAX_CLIENT_FILES {
            break;
        }
        let Ok(meta) = std::fs::metadata(&start_dir) else {
            continue;
        };
        if meta.is_file() {
            if let Ok(canonical) = dunce::canonicalize(&start_dir)
                && canonical.starts_with(canonical_root)
                && state.seen_files.insert(canonical)
            {
                let rel = start_dir.strip_prefix(root).unwrap_or(&start_dir);
                let rel_text = host_path_text(rel);
                if compiled.iter().any(|matcher| matcher.is_match(&rel_text)) {
                    state.matched_files.push(start_dir);
                }
            }
            continue;
        }
        walk_client_dir(root, canonical_root, &start_dir, &compiled, &mut state);
    }

    state.matched_files.sort();
    state.matched_files
}

#[derive(Default)]
struct ClientWalkState {
    visited_dirs: FxHashSet<PathBuf>,
    seen_files: FxHashSet<PathBuf>,
    matched_files: Vec<PathBuf>,
}

fn literal_directory_prefix(pattern: &str) -> PathBuf {
    let mut prefix = PathBuf::new();
    let segments: Vec<&str> = pattern.split('/').collect();
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_empty() || *segment == "." {
            continue;
        }
        if segment.contains(['*', '?', '[', ']', '{', '}']) {
            break;
        }
        // Keep the final segment only when the pattern has a single literal
        // file path; otherwise stop before a filename so we can stat it.
        if index + 1 == segments.len() && segments.len() > 1 {
            break;
        }
        prefix.push(segment);
    }
    prefix
}

fn walk_client_dir(
    root: &Path,
    canonical_root: &Path,
    start_dir: &Path,
    matchers: &[fallow_config::PathMatcher],
    state: &mut ClientWalkState,
) {
    let Ok(start_canonical) = dunce::canonicalize(start_dir) else {
        return;
    };
    if !start_canonical.starts_with(canonical_root) || !state.visited_dirs.insert(start_canonical) {
        return;
    }

    let mut stack = vec![start_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if state.matched_files.len() >= MAX_CLIENT_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if state.matched_files.len() >= MAX_CLIENT_FILES {
                break;
            }
            let path = entry.path();
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let Ok(canonical) = dunce::canonicalize(&path) else {
                continue;
            };
            if !canonical.starts_with(canonical_root) {
                continue;
            }
            if canonical.is_dir() {
                if SKIP_DIRS.contains(&name_str) {
                    continue;
                }
                if state.visited_dirs.insert(canonical) {
                    stack.push(path);
                }
            } else if canonical.is_file() {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                let rel_text = host_path_text(rel);
                if matchers.iter().any(|matcher| matcher.is_match(&rel_text))
                    && state.seen_files.insert(canonical)
                {
                    state.matched_files.push(path);
                }
            }
        }
    }
}

fn is_hash_comment_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            HASH_COMMENT_EXTENSIONS
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
}

/// Tokenize identifier words in a non-JS client source file, skipping line
/// comments (`//`, `#`), block comments (`/* ... */`), and string literals.
/// Any identifier whose normalized key matches `spec_ops` is inserted into
/// `referenced_ops`.
fn scan_client_source(
    source: &str,
    hash_always_comment: bool,
    spec_ops: &FxHashSet<String>,
    referenced_ops: &mut FxHashSet<String>,
) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut block_comment_depth: usize = 0;

    while i < len {
        let b = bytes[i];

        if block_comment_depth > 0 {
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                block_comment_depth += 1;
                i += 2;
            } else if b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        // Single-line `//` comment.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i = skip_to_newline(bytes, i + 2);
            continue;
        }

        // Block `/* ... */` comment (with nesting support for Swift/Rust/Kotlin).
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            block_comment_depth = 1;
            i += 2;
            continue;
        }

        // `#` line comment (always in Python/Ruby/Shell; outside attributes and
        // compiler directives in Rust/Swift/C).
        if b == b'#' {
            let next = bytes.get(i + 1).copied();
            let is_directive = matches!(next, Some(b'[' | b'!'))
                || next.is_some_and(|ch| ch.is_ascii_alphabetic());
            if hash_always_comment || !is_directive {
                i = skip_to_newline(bytes, i + 1);
                continue;
            }
            i += 1;
            continue;
        }

        // Double-quoted (and triple-double-quoted) string literal.
        if b == b'"' {
            i = skip_quoted_string(bytes, i, b'"');
            continue;
        }

        // Single-quoted string literal in `#`-comment languages (Python/Ruby/Shell).
        if hash_always_comment && b == b'\'' {
            i = skip_quoted_string(bytes, i, b'\'');
            continue;
        }

        // Identifier token.
        if is_ident_start_byte(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue_byte(bytes[i]) {
                i += 1;
            }
            let ident = &source[start..i];
            let key = normalize_operation_key(ident);
            if !key.is_empty() && spec_ops.contains(&key) {
                referenced_ops.insert(key);
            }
            continue;
        }

        // Handle non-ASCII UTF-8 characters safely.
        if !b.is_ascii() {
            let rest = &source[i..];
            if let Some(ch) = rest.chars().next() {
                if ch.is_alphabetic() || ch == '_' {
                    let start = i;
                    i += ch.len_utf8();
                    while i < len {
                        let next_ch = source[i..].chars().next();
                        if let Some(c) = next_ch
                            && (c.is_alphanumeric() || c == '_')
                        {
                            i += c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    let ident = &source[start..i];
                    let key = normalize_operation_key(ident);
                    if !key.is_empty() && spec_ops.contains(&key) {
                        referenced_ops.insert(key);
                    }
                } else {
                    i += ch.len_utf8();
                }
                continue;
            }
        }

        i += 1;
    }
}

fn skip_to_newline(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_quoted_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    let len = bytes.len();
    // Handle triple-quoted strings (`"""..."""` or `'''...'''`).
    if start + 2 < len && bytes[start + 1] == quote && bytes[start + 2] == quote {
        let mut i = start + 3;
        while i + 2 < len {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
                return i + 3;
            }
            i += 1;
        }
        return len;
    }

    let mut i = start + 1;
    while i < len {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == quote || b == b'\n' {
            return i + 1;
        }
        i += 1;
    }
    len
}

const fn is_ident_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

const fn is_ident_continue_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_identifier_cases() {
        assert_eq!(
            normalize_operation_key("getUserProfile"),
            "get_user_profile"
        );
        assert_eq!(
            normalize_operation_key("GetUserProfile"),
            "get_user_profile"
        );
        assert_eq!(
            normalize_operation_key("get_user_profile"),
            "get_user_profile"
        );
        assert_eq!(
            normalize_operation_key("get-user-profile"),
            "get_user_profile"
        );
        assert_eq!(
            normalize_operation_key("GET_USER_PROFILE"),
            "get_user_profile"
        );
        assert_eq!(
            normalize_operation_key("getHTTPResponse"),
            "get_http_response"
        );
        assert_eq!(normalize_operation_key("getUserByID"), "get_user_by_id");
        assert_eq!(normalize_operation_key("createOrder"), "create_order");
        assert_eq!(normalize_operation_key("create_order"), "create_order");
    }

    #[test]
    fn extracts_operation_ids_from_json_and_yaml() {
        let json = r#"{
            "openapi": "3.0.3",
            "paths": {
                "/users/{id}": {
                    "get": { "operationId": "getUserProfile" },
                    "delete": { "operationId": "deleteLegacyAccount" }
                },
                "/orders": {
                    "post": { "operationId": "createOrder" }
                }
            }
        }"#;
        let mut json_ids = extract_operation_ids_json(json).unwrap();
        json_ids.sort();
        assert_eq!(
            json_ids,
            vec!["createOrder", "deleteLegacyAccount", "getUserProfile"]
        );

        let yaml = r"
openapi: 3.1.0
paths:
  /users/{id}:
    get:
      operationId: getUserProfile
    delete:
      operationId: deleteLegacyAccount
  /orders:
    post:
      operationId: createOrder
";
        let mut yaml_ids = extract_operation_ids_yaml(yaml).unwrap();
        yaml_ids.sort();
        assert_eq!(
            yaml_ids,
            vec!["createOrder", "deleteLegacyAccount", "getUserProfile"]
        );
    }

    #[test]
    fn scanner_ignores_comments_and_strings() {
        let spec_ops: FxHashSet<String> = [
            "get_user_profile",
            "create_order",
            "delete_legacy_account",
            "list_invoices",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        let swift = r#"
            // client.deleteLegacyAccount()
            /*
               /* nested comment */
               client.listInvoices()
            */
            let url = "https://api.example.com/deleteLegacyAccount"
            let profile = try await client.getUserProfile(id: userId)
        "#;
        let mut referenced = FxHashSet::default();
        scan_client_source(swift, false, &spec_ops, &mut referenced);
        assert!(referenced.contains("get_user_profile"));
        assert!(!referenced.contains("delete_legacy_account"));
        assert!(!referenced.contains("list_invoices"));

        let python = r"
            # client.delete_legacy_account()
            result = client.create_order(payload)
        ";
        let mut py_referenced = FxHashSet::default();
        scan_client_source(python, true, &spec_ops, &mut py_referenced);
        assert!(py_referenced.contains("create_order"));
        assert!(!py_referenced.contains("delete_legacy_account"));
    }

    #[test]
    fn scanner_preserves_rust_attributes_and_lifetimes() {
        let spec_ops: FxHashSet<String> = std::iter::once("create_order".to_owned()).collect();
        let rust = r#"
            #[cfg(feature = "api")] fn run<'a>(client: &'a Client) { client.create_order(); }
        "#;
        let mut referenced = FxHashSet::default();
        scan_client_source(rust, false, &spec_ops, &mut referenced);
        assert!(referenced.contains("create_order"));
    }

    #[test]
    fn rejects_unsafe_relative_paths() {
        assert!(is_safe_relative_path("openapi.json"));
        assert!(is_safe_relative_path("specs/api.yaml"));
        assert!(!is_safe_relative_path(""));
        assert!(!is_safe_relative_path("../secret.json"));
        assert!(!is_safe_relative_path("specs/../../secret.json"));
        assert!(!is_safe_relative_path("/etc/passwd"));
    }
}
