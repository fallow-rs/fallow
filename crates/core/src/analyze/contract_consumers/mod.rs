//! Lightweight OpenAPI / Swagger contract-consumer crediting.
//!
//! Scans configured OpenAPI 3.x or Swagger 2.x specification files for
//! `operationId` entries and scans non-JS client files (such as Swift, Rust,
//! Kotlin, Go, or Python) for matching identifier tokens. Matching TS/JS
//! handler exports and their files receive analysis credits without adding any
//! foreign-language AST parser or external crate dependency.

mod client_walk;
mod scanner;

use std::path::Path;

use fallow_config::{ResolvedConfig, ResolvedContractConsumer};
use fallow_io::read_guard::read_to_string_inside;
use fallow_types::discover::{
    DiscoveredFile, EntryPoint, EntryPointSource, FileId, host_path_text,
};
use fallow_types::extract::{ExportName, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

use client_walk::{expand_client_files, is_safe_relative_path};
use scanner::scan_client_file_source;

/// Maximum OpenAPI specification file size read from disk (8 MiB).
const MAX_SPEC_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum individual non-JS client file size read from disk (2 MiB).
const MAX_CLIENT_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Standard OpenAPI / Swagger HTTP methods under each path item.
const HTTP_METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "trace",
];

/// Export and file credits derived from `contractConsumers` entries.
#[derive(Debug, Default, Clone)]
pub struct ContractConsumerCredits {
    /// TS/JS handler files that have at least one credited export.
    credited_files: FxHashSet<FileId>,
    /// Exact exported symbol names credited per handler file.
    credited_exports: FxHashMap<FileId, FxHashSet<String>>,
    /// Normalized operation keys for handler files with `export *` re-exports,
    /// resolved against the module graph once imports are linked.
    star_handler_ops: FxHashMap<FileId, FxHashSet<String>>,
}

impl ContractConsumerCredits {
    /// Returns `true` when no contract-consumer credits apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.credited_files.is_empty()
    }

    /// Returns `true` when `export_name` in `file_id` is credited by a
    /// configured contract consumer.
    #[must_use]
    pub fn is_export_credited(&self, file_id: FileId, export_name: &str) -> bool {
        self.credited_exports
            .get(&file_id)
            .is_some_and(|names| names.contains(export_name))
    }

    /// Trace re-exports from credited handler entries through `graph` so both
    /// barrel re-exports and their target implementations stay credited.
    #[must_use]
    pub(crate) fn expand_re_exports(&self, graph: &crate::graph::ModuleGraph) -> Self {
        let mut expanded = self.clone();
        let mut worklist = std::collections::VecDeque::new();
        let mut visited: FxHashSet<(FileId, String)> = FxHashSet::default();

        for (&file_id, names) in &expanded.credited_exports {
            for name in names {
                let pair = (file_id, name.clone());
                if visited.insert(pair.clone()) {
                    worklist.push_back(pair);
                }
            }
        }

        let mut state = CreditWorklist {
            credited_exports: &mut expanded.credited_exports,
            visited: &mut visited,
            worklist: &mut worklist,
        };
        expand_star_handlers(&self.star_handler_ops, graph, &mut state);

        while let Some((file_id, export_name)) = state.worklist.pop_front() {
            expand_one_export_step(file_id, &export_name, graph, &mut state);
        }

        expanded
    }
}

struct CreditWorklist<'a> {
    credited_exports: &'a mut FxHashMap<FileId, FxHashSet<String>>,
    visited: &'a mut FxHashSet<(FileId, String)>,
    worklist: &'a mut std::collections::VecDeque<(FileId, String)>,
}

impl CreditWorklist<'_> {
    fn enqueue(&mut self, file_id: FileId, name: String) {
        let pair = (file_id, name);
        if self.visited.insert(pair.clone()) {
            self.credited_exports
                .entry(pair.0)
                .or_default()
                .insert(pair.1.clone());
            self.worklist.push_back(pair);
        }
    }
}

fn expand_one_export_step(
    file_id: FileId,
    export_name: &str,
    graph: &crate::graph::ModuleGraph,
    state: &mut CreditWorklist<'_>,
) {
    let Some(module) = graph.module(file_id) else {
        return;
    };
    // A local value export shadows any re-export with the same name.
    if module
        .exports
        .iter()
        .any(|exp| !exp.is_type_only && exp.name.to_string() == export_name)
    {
        return;
    }

    let winning_origin = graph
        .resolve_export_origin(file_id, export_name, crate::graph::ExportNamespace::Value)
        .map(|origin| (origin.file_id(), origin.export().name.to_string()));

    let mut matched_named = false;
    for re_export in &module.re_exports {
        if re_export.is_type_only {
            continue;
        }
        let exported = re_export.exported_name(graph);
        let imported = re_export.imported_name(graph);
        if exported == export_name && imported != "*" {
            matched_named = true;
            state.enqueue(re_export.source_file, imported.to_owned());
        }
    }
    if matched_named || export_name == "default" {
        return;
    }

    for re_export in &module.re_exports {
        if re_export.is_type_only {
            continue;
        }
        if re_export.exported_name(graph) != "*" || re_export.imported_name(graph) != "*" {
            continue;
        }
        if let Some(ref expected) = winning_origin {
            let source_origin = graph
                .resolve_export_origin(
                    re_export.source_file,
                    export_name,
                    crate::graph::ExportNamespace::Value,
                )
                .map(|origin| (origin.file_id(), origin.export().name.to_string()));
            if source_origin.as_ref() != Some(expected) {
                continue;
            }
        }
        state.enqueue(re_export.source_file, export_name.to_owned());
    }
}

fn expand_star_handlers(
    star_handler_ops: &FxHashMap<FileId, FxHashSet<String>>,
    graph: &crate::graph::ModuleGraph,
    state: &mut CreditWorklist<'_>,
) {
    for (&handler_file, ops) in star_handler_ops {
        expand_one_star_handler(handler_file, ops, graph, state);
    }
}

fn expand_one_star_handler(
    handler_file: FileId,
    ops: &FxHashSet<String>,
    graph: &crate::graph::ModuleGraph,
    state: &mut CreditWorklist<'_>,
) {
    let mut star_visited = FxHashSet::from_iter([handler_file]);
    let mut star_queue = std::collections::VecDeque::from([handler_file]);
    while let Some(curr_file) = star_queue.pop_front() {
        let Some(module) = graph.module(curr_file) else {
            continue;
        };
        let is_target = curr_file != handler_file;
        credit_star_target_re_exports(
            handler_file,
            module,
            is_target,
            ops,
            graph,
            &mut star_visited,
            &mut star_queue,
            state,
        );
        if is_target {
            credit_star_target_exports(handler_file, module, ops, graph, state);
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "star-export expansion passes graph traversal state directly"
)]
fn credit_star_target_re_exports(
    handler_file: FileId,
    module: &crate::graph::ModuleNode,
    is_target: bool,
    ops: &FxHashSet<String>,
    graph: &crate::graph::ModuleGraph,
    star_visited: &mut FxHashSet<FileId>,
    star_queue: &mut std::collections::VecDeque<FileId>,
    state: &mut CreditWorklist<'_>,
) {
    for re_export in &module.re_exports {
        if re_export.is_type_only {
            continue;
        }
        let exported = re_export.exported_name(graph);
        let imported = re_export.imported_name(graph);
        if exported == "*" && imported == "*" {
            if star_visited.insert(re_export.source_file) {
                star_queue.push_back(re_export.source_file);
            }
            continue;
        }
        if is_target
            && ops.contains(&normalize_operation_key(exported))
            && star_candidate_wins_on_handler(handler_file, module.file_id, exported, graph)
        {
            state.enqueue(module.file_id, exported.to_owned());
        }
    }
}

fn credit_star_target_exports(
    handler_file: FileId,
    module: &crate::graph::ModuleNode,
    ops: &FxHashSet<String>,
    graph: &crate::graph::ModuleGraph,
    state: &mut CreditWorklist<'_>,
) {
    for export in &module.exports {
        if export.is_type_only {
            continue;
        }
        let name = export.name.to_string();
        if name != "default"
            && ops.contains(&normalize_operation_key(&name))
            && star_candidate_wins_on_handler(handler_file, module.file_id, &name, graph)
        {
            state.enqueue(module.file_id, name);
        }
    }
}

/// Whether `candidate_file`'s export of `name` is the winning value binding
/// exposed by `handler_file` (not shadowed by a local export or named
/// re-export on `handler_file` or an intermediate barrel).
fn star_candidate_wins_on_handler(
    handler_file: FileId,
    candidate_file: FileId,
    name: &str,
    graph: &crate::graph::ModuleGraph,
) -> bool {
    let Some(handler_origin) =
        graph.resolve_export_origin(handler_file, name, crate::graph::ExportNamespace::Value)
    else {
        return false;
    };
    let Some(candidate_origin) =
        graph.resolve_export_origin(candidate_file, name, crate::graph::ExportNamespace::Value)
    else {
        return false;
    };
    handler_origin.file_id() == candidate_origin.file_id()
        && handler_origin.export().name == candidate_origin.export().name
}

/// Seed runtime entry points for handler files credited by `contractConsumers`,
/// returning both the export credits and the files that were not already entry
/// points (so those files remain `consumer_checked` for unreferenced exports).
pub fn seed_contract_consumer_entries(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    entry_points: &mut crate::discover::CategorizedEntryPoints,
) -> (ContractConsumerCredits, FxHashSet<FileId>) {
    let contract_credits = collect_contract_consumer_credits(config, files, modules);
    let mut contract_consumer_only_files = FxHashSet::default();
    if contract_credits.is_empty() {
        return (contract_credits, contract_consumer_only_files);
    }
    let existing_paths: FxHashSet<&Path> = entry_points
        .all
        .iter()
        .map(|ep| ep.path.as_path())
        .collect();
    let mut contract_entries = Vec::new();
    for &file_id in &contract_credits.credited_files {
        if let Some(file) = files.get(file_id.0 as usize) {
            if !existing_paths.contains(file.path.as_path()) {
                contract_consumer_only_files.insert(file_id);
            }
            contract_entries.push(EntryPoint {
                path: file.path.clone(),
                source: EntryPointSource::ContractConsumer,
            });
        }
    }
    entry_points.extend_runtime(contract_entries);
    (contract_credits, contract_consumer_only_files)
}

/// Compute contract-consumer export and file credits for `config`.
///
/// Returns an empty [`ContractConsumerCredits`] with no disk I/O when
/// `config.contract_consumers` is empty.
#[must_use]
fn collect_contract_consumer_credits(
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
    let mut path_to_file_id: FxHashMap<std::path::PathBuf, FileId> = FxHashMap::default();
    for file in files {
        let relative = file.path.strip_prefix(&config.root).unwrap_or(&file.path);
        relative_paths.insert(file.id, host_path_text(relative));
        path_to_file_id.insert(file.path.clone(), file.id);
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    let mut credits = ContractConsumerCredits::default();
    for consumer in &config.contract_consumers {
        apply_consumer_credits(
            &config.root,
            &canonical_root,
            consumer,
            files,
            modules,
            &modules_by_id,
            &path_to_file_id,
            &relative_paths,
            &mut credits,
        );
    }
    credits
}

#[expect(
    clippy::too_many_arguments,
    reason = "each lookup map is borrowed separately during entry seeding"
)]
fn apply_consumer_credits(
    root: &Path,
    canonical_root: &Path,
    consumer: &ResolvedContractConsumer,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    path_to_file_id: &FxHashMap<std::path::PathBuf, FileId>,
    relative_paths: &FxHashMap<FileId, String>,
    credits: &mut ContractConsumerCredits,
) {
    let Some(spec_ops) = load_spec_operations(root, &consumer.spec) else {
        return;
    };
    if spec_ops.is_empty() {
        return;
    }

    let referenced_ops = scan_consumer_clients(root, canonical_root, &consumer.clients, &spec_ops);
    if referenced_ops.is_empty() {
        return;
    }

    credit_matching_exports(
        consumer,
        files,
        modules,
        modules_by_id,
        path_to_file_id,
        relative_paths,
        &referenced_ops,
        credits,
    );
}

fn scan_consumer_clients(
    root: &Path,
    canonical_root: &Path,
    client_patterns: &[String],
    spec_ops: &FxHashSet<String>,
) -> FxHashSet<String> {
    let client_files = expand_client_files(root, canonical_root, client_patterns);
    let mut referenced_ops = FxHashSet::default();
    for client_path in &client_files {
        let Ok(source) = read_to_string_inside(root, client_path, MAX_CLIENT_FILE_BYTES) else {
            continue;
        };
        scan_client_file_source(client_path, &source, spec_ops, &mut referenced_ops);
        if referenced_ops.len() == spec_ops.len() {
            break;
        }
    }
    referenced_ops
}

#[expect(
    clippy::too_many_arguments,
    reason = "each lookup map is borrowed separately during entry seeding"
)]
fn credit_matching_exports(
    consumer: &ResolvedContractConsumer,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    path_to_file_id: &FxHashMap<std::path::PathBuf, FileId>,
    relative_paths: &FxHashMap<FileId, String>,
    referenced_ops: &FxHashSet<String>,
    credits: &mut ContractConsumerCredits,
) {
    for module in modules {
        let Some(relative_path) = relative_paths.get(&module.file_id) else {
            continue;
        };
        if !consumer.matches_handler(relative_path) {
            continue;
        }
        credit_module_exports(
            module,
            files,
            modules_by_id,
            path_to_file_id,
            referenced_ops,
            credits,
        );
    }
}

fn credit_module_exports(
    module: &ModuleInfo,
    files: &[DiscoveredFile],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    path_to_file_id: &FxHashMap<std::path::PathBuf, FileId>,
    referenced_ops: &FxHashSet<String>,
    credits: &mut ContractConsumerCredits,
) {
    for export in module.exports.iter() {
        if export.is_type_only() {
            continue;
        }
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

    let mut has_star_re_export = false;
    for re_export in &module.re_exports {
        if re_export.is_type_only {
            continue;
        }
        if re_export.exported_name == "*" {
            has_star_re_export = true;
            continue;
        }
        let normalized = normalize_operation_key(&re_export.exported_name);
        if !normalized.is_empty() && referenced_ops.contains(&normalized) {
            credits.credited_files.insert(module.file_id);
            credits
                .credited_exports
                .entry(module.file_id)
                .or_default()
                .insert(re_export.exported_name.clone());
        }
    }

    if has_star_re_export
        && star_re_export_exposes_op(
            module,
            files,
            modules_by_id,
            path_to_file_id,
            referenced_ops,
        )
    {
        credits.credited_files.insert(module.file_id);
        credits
            .star_handler_ops
            .entry(module.file_id)
            .or_default()
            .extend(referenced_ops.iter().cloned());
    }
}

fn star_re_export_exposes_op(
    root_module: &ModuleInfo,
    files: &[DiscoveredFile],
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    path_to_file_id: &FxHashMap<std::path::PathBuf, FileId>,
    referenced_ops: &FxHashSet<String>,
) -> bool {
    let mut visited = FxHashSet::from_iter([root_module.file_id]);
    let mut queue = std::collections::VecDeque::from([root_module.file_id]);

    while let Some(file_id) = queue.pop_front() {
        let Some(module) = modules_by_id.get(&file_id) else {
            continue;
        };
        let Some(dir) = files.get(file_id.0 as usize).and_then(|f| f.path.parent()) else {
            continue;
        };
        for re_export in module
            .re_exports
            .iter()
            .filter(|re| !re.is_type_only && re.exported_name == "*")
        {
            let Some(target_id) =
                resolve_relative_discovered_file(dir, &re_export.source, path_to_file_id)
            else {
                continue;
            };
            if !visited.insert(target_id) {
                continue;
            }
            if modules_by_id
                .get(&target_id)
                .is_some_and(|target_mod| module_exposes_referenced_op(target_mod, referenced_ops))
            {
                return true;
            }
            queue.push_back(target_id);
        }
    }
    false
}

fn module_exposes_referenced_op(module: &ModuleInfo, referenced_ops: &FxHashSet<String>) -> bool {
    let matches_local = module.exports.iter().any(|exp| {
        !exp.is_type_only()
            && matches!(&exp.name, ExportName::Named(name) if {
                let key = normalize_operation_key(name);
                !key.is_empty() && referenced_ops.contains(&key)
            })
    });
    matches_local
        || module.re_exports.iter().any(|re| {
            !re.is_type_only && re.exported_name != "*" && {
                let key = normalize_operation_key(&re.exported_name);
                !key.is_empty() && referenced_ops.contains(&key)
            }
        })
}

fn resolve_relative_discovered_file(
    dir: &Path,
    specifier: &str,
    path_to_file_id: &FxHashMap<std::path::PathBuf, FileId>,
) -> Option<FileId> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let base = normalize_lexical_path(&dir.join(specifier));
    if let Some(&id) = path_to_file_id.get(&base) {
        return Some(id);
    }
    let base_text = base.to_string_lossy();
    let (stem, extensions): (&str, &[&str]) = if let Some(s) = base_text.strip_suffix(".js") {
        (s, &["ts", "tsx", "js", "jsx"])
    } else if let Some(s) = base_text.strip_suffix(".jsx") {
        (s, &["tsx", "jsx"])
    } else if let Some(s) = base_text.strip_suffix(".mjs") {
        (s, &["mts", "mjs"])
    } else if let Some(s) = base_text.strip_suffix(".cjs") {
        (s, &["cts", "cjs"])
    } else {
        (
            base_text.as_ref(),
            &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"],
        )
    };
    for ext in extensions {
        let candidate = std::path::PathBuf::from(format!("{stem}.{ext}"));
        if let Some(&id) = path_to_file_id.get(&candidate) {
            return Some(id);
        }
    }
    for index in [
        "index.ts",
        "index.tsx",
        "index.mts",
        "index.cts",
        "index.js",
        "index.jsx",
        "index.mjs",
        "index.cjs",
    ] {
        let candidate = base.join(index);
        if let Some(&id) = path_to_file_id.get(&candidate) {
            return Some(id);
        }
    }
    None
}

fn normalize_lexical_path(path: &Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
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

/// Fold an operation ID or exported symbol name to lowercase alphanumerics
/// without separators so `camelCase`, `snake_case`, `PascalCase`, `kebab-case`,
/// acronyms (`getUserIDs` / `get_user_ids`, `getOAuthToken` / `get_oauth_token`),
/// and digits (`getUser2FA` / `get_user_2fa`) map to the same canonical key.
#[must_use]
fn normalize_operation_key(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_common_identifier_cases_acronyms_and_digits() {
        assert_eq!(
            normalize_operation_key("getUserProfile"),
            normalize_operation_key("get_user_profile")
        );
        assert_eq!(
            normalize_operation_key("GetUserProfile"),
            normalize_operation_key("get-user-profile")
        );
        assert_eq!(
            normalize_operation_key("GET_USER_PROFILE"),
            normalize_operation_key("getUserProfile")
        );
        assert_eq!(
            normalize_operation_key("getUserIDs"),
            normalize_operation_key("get_user_ids")
        );
        assert_eq!(
            normalize_operation_key("getOAuthToken"),
            normalize_operation_key("get_oauth_token")
        );
        assert_eq!(
            normalize_operation_key("getUser2FA"),
            normalize_operation_key("get_user_2fa")
        );
        assert_eq!(
            normalize_operation_key("createOrder"),
            normalize_operation_key("create_order")
        );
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
}
