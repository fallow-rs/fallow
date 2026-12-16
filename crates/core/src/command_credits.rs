//! Module-graph edges and reachable-module dependency credits for static
//! process-spawning calls (`child_process`, `execa`, `zx`, `Bun.spawn`, `Bun.$`).
//!
//! Script files named by static process invocations become out-of-thread
//! side-effect dynamic import edges on the calling module rather than global
//! entry points. That way a script file becomes reachable only when its caller
//! is reachable, and an unreachable dead file cannot keep target scripts or
//! packages alive.

use std::borrow::Cow;
use std::path::Path;

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{
    CommandInvocation, ImportInfo, ImportLoadKind, ImportLoadKindOverrideFact, ImportedName,
    SemanticFact,
};
use oxc_span::Span;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::{probe_directory_index_where, probe_runnable_file_where};
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use crate::{extract, graph, scripts};

/// Runnable extensions recognized when a direct `execFile("./scripts/run.mjs")`
/// program call has no explicit `node` or `tsx` prefix.
const DIRECT_SCRIPT_EXTENSIONS: &[&str] = &[".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"];

/// Add out-of-thread side-effect dynamic import edges from modules with static
/// process calls to the discovered project script files those calls invoke.
///
/// Only resolves concrete static paths that match an existing discovered file
/// in the project; unresolved paths produce no edge and no `unresolved-import`.
pub fn synthesize_command_script_edges(
    resolved: &mut [ResolvedModule],
    modules: &[extract::ModuleInfo],
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
    excluded: &FxHashSet<FileId>,
) {
    if !modules.iter().any(|m| !m.command_invocations().is_empty()) {
        return;
    }

    let path_to_id: FxHashMap<&Path, FileId> = files
        .iter()
        .map(|file| (file.path.as_path(), file.id))
        .collect();
    let module_by_id: FxHashMap<FileId, &extract::ModuleInfo> = modules
        .iter()
        .filter(|m| !m.command_invocations().is_empty() && !excluded.contains(&m.file_id))
        .map(|m| (m.file_id, m))
        .collect();
    if module_by_id.is_empty() {
        return;
    }

    let sorted_ws_roots = sorted_workspace_roots(workspaces);
    let empty_bin_map = FxHashMap::default();

    for resolved_module in resolved {
        let Some(&module) = module_by_id.get(&resolved_module.file_id) else {
            continue;
        };
        let ws_root = owning_workspace_root(&resolved_module.path, &sorted_ws_roots, &config.root);
        let ws_prefix = relative_prefix(&config.root, ws_root);
        let module_dir_prefix = resolved_module
            .path
            .parent()
            .map(|dir| relative_prefix(&config.root, dir))
            .unwrap_or_default();

        add_module_command_edges(
            resolved_module,
            module.command_invocations(),
            ws_root,
            &ws_prefix,
            &module_dir_prefix,
            &config.root,
            &empty_bin_map,
            &path_to_id,
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading precomputed root/workspace indexes"
)]
fn add_module_command_edges(
    resolved_module: &mut ResolvedModule,
    invocations: &[CommandInvocation],
    ws_root: &Path,
    ws_prefix: &str,
    module_dir_prefix: &str,
    root: &Path,
    empty_bin_map: &FxHashMap<String, String>,
    path_to_id: &FxHashMap<&Path, FileId>,
) {
    let mut seen_targets: FxHashSet<FileId> = FxHashSet::default();
    let mut new_override_spans: Vec<u32> = Vec::new();
    let mut seen_override_spans: FxHashSet<u32> = FxHashSet::default();

    for invocation in invocations {
        let cmd_str = command_string(invocation);
        let analysis = scripts::analyze_command(cmd_str.as_ref(), ws_root, empty_bin_map);
        for (raw, probe_dir_index) in candidate_script_paths(invocation, &analysis) {
            let Some(target_id) = resolve_script_target(
                raw,
                probe_dir_index,
                ws_prefix,
                module_dir_prefix,
                root,
                path_to_id,
            ) else {
                continue;
            };
            if target_id == resolved_module.file_id || !seen_targets.insert(target_id) {
                continue;
            }
            resolved_module
                .resolved_dynamic_imports
                .push(command_script_edge(raw, invocation.span_start, target_id));
            if seen_override_spans.insert(invocation.span_start) {
                new_override_spans.push(invocation.span_start);
            }
        }
    }
    append_out_of_thread_overrides(resolved_module, &new_override_spans);
}

fn append_out_of_thread_overrides(resolved_module: &mut ResolvedModule, spans: &[u32]) {
    if spans.is_empty() {
        return;
    }
    let missing: Vec<SemanticFact> = spans
        .iter()
        .copied()
        .filter(|&span_start| {
            !resolved_module.semantic_facts.iter().any(|fact| {
                matches!(
                    fact,
                    SemanticFact::ImportLoadKindOverride(override_fact)
                        if override_fact.span_start == span_start
                )
            })
        })
        .map(|span_start| {
            SemanticFact::ImportLoadKindOverride(ImportLoadKindOverrideFact {
                span_start,
                kind: ImportLoadKind::OutOfThread,
            })
        })
        .collect();
    if !missing.is_empty() {
        let mut facts = resolved_module.semantic_facts.to_vec();
        facts.extend(missing);
        resolved_module.semantic_facts = facts.into();
    }
}

/// Credit declared packages invoked by static process-spawning calls in
/// reachable, non-excluded modules.
///
/// The persisted graph cache does not store these credits because binary
/// resolution depends on `node_modules/.bin`, which the graph cache manifest
/// does not track. Both cold builds and warm graph cache hits call this pass.
pub fn credit_command_invocation_packages(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    bins: &scripts::DependencyBinaries,
    workspaces: &[WorkspaceInfo],
    excluded: &FxHashSet<FileId>,
) {
    if !modules.iter().any(|m| !m.command_invocations().is_empty()) {
        return;
    }

    let sorted_ws_roots = sorted_workspace_roots(workspaces);
    let mut credits: Vec<(String, FileId)> = Vec::new();

    for module in modules {
        if excluded.contains(&module.file_id) || module.command_invocations().is_empty() {
            continue;
        }
        let Some(node) = graph.module(module.file_id) else {
            continue;
        };
        if !node.is_reachable() {
            continue;
        }
        let ws_root = owning_workspace_root(&node.path, &sorted_ws_roots, bins.root());
        let mut seen_packages: FxHashSet<String> = FxHashSet::default();
        for invocation in module.command_invocations() {
            collect_invocation_packages(invocation, ws_root, bins, &mut seen_packages);
        }
        for pkg in seen_packages {
            credits.push((pkg, module.file_id));
        }
    }

    for (pkg, file_id) in credits {
        graph.package_usage.entry(pkg).or_default().push(file_id);
    }
}

fn collect_invocation_packages(
    invocation: &CommandInvocation,
    ws_root: &Path,
    bins: &scripts::DependencyBinaries,
    out: &mut FxHashSet<String>,
) {
    let cmd_str = command_string(invocation);
    let analysis = scripts::analyze_command(cmd_str.as_ref(), ws_root, bins.bin_map());
    for pkg in analysis.used_packages {
        if bins.declared_packages().contains(&pkg) {
            out.insert(pkg);
        }
    }
    if !invocation.shell
        && let Some(pkg) = bins.package_for(invocation.command.trim())
    {
        out.insert(pkg);
    }
}

/// Reconstruct a shell-parseable command line from a [`CommandInvocation`].
fn command_string(invocation: &CommandInvocation) -> Cow<'_, str> {
    if invocation.shell {
        return Cow::Borrowed(invocation.command.as_str());
    }
    let program = invocation.command.trim();
    if invocation.args.is_empty() {
        return Cow::Owned(shell_quote_token(program));
    }
    let mut parts = Vec::with_capacity(1 + invocation.args.len());
    parts.push(shell_quote_token(program));
    for arg in &invocation.args {
        parts.push(shell_quote_token(arg));
    }
    Cow::Owned(parts.join(" "))
}

/// Quote `token` with POSIX single quotes when it contains shell metacharacters
/// or whitespace so the script parser recovers the exact argument token.
fn shell_quote_token(token: &str) -> String {
    if !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:@+-=,".contains(&b))
    {
        return token.to_string();
    }
    let mut quoted = String::with_capacity(token.len() + 2);
    quoted.push('\'');
    for ch in token.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// Yield `(raw_path, probe_directory_index)` pairs from a command invocation.
///
/// Only module-runner arguments (`module_entry_files`, such as `node dir` or
/// `tsx dir`) probe directory index files. File-filter arguments such as
/// `vitest run src/lib` must not probe `src/lib/index.ts` (issue #5370).
fn candidate_script_paths<'a>(
    invocation: &'a CommandInvocation,
    analysis: &'a scripts::ScriptAnalysis,
) -> impl Iterator<Item = (&'a str, bool)> {
    let direct_program = (!invocation.shell && looks_like_script_path(invocation.command.trim()))
        .then_some((invocation.command.trim(), false));
    let entry_paths = analysis.entry_files.iter().map(|path| {
        let probe_index = analysis.module_entry_files.contains(path);
        (path.as_str(), probe_index)
    });
    let test_paths = analysis
        .test_entry_files
        .iter()
        .map(|path| (path.as_str(), false));
    let config_paths = analysis
        .binary_config_files
        .iter()
        .map(|cfg| (cfg.path.as_str(), false));
    entry_paths
        .chain(test_paths)
        .chain(config_paths)
        .chain(direct_program)
}

fn looks_like_script_path(command: &str) -> bool {
    if command.is_empty() || command.contains("node_modules") {
        return false;
    }
    let normalized = command.replace('\\', "/");
    normalized.starts_with("./")
        || normalized.starts_with("../")
        || (normalized.contains('/')
            && DIRECT_SCRIPT_EXTENSIONS
                .iter()
                .any(|ext| normalized.ends_with(ext)))
}

fn resolve_script_target(
    raw: &str,
    probe_dir_index: bool,
    ws_prefix: &str,
    module_dir_prefix: &str,
    root: &Path,
    path_to_id: &FxHashMap<&Path, FileId>,
) -> Option<FileId> {
    if raw.is_empty() || raw.contains(['*', '?', '[', '{', '$', '`']) {
        return None;
    }
    let normalized_raw = if raw.contains('\\') {
        Cow::Owned(raw.replace('\\', "/"))
    } else {
        Cow::Borrowed(raw)
    };
    let raw = normalized_raw.as_ref();
    if let Some(id) = lookup_normalized(ws_prefix, raw, probe_dir_index, root, path_to_id) {
        return Some(id);
    }
    if !ws_prefix.is_empty()
        && let Some(id) = lookup_normalized("", raw, probe_dir_index, root, path_to_id)
    {
        return Some(id);
    }
    if (raw.starts_with("./") || raw.starts_with("../")) && module_dir_prefix != ws_prefix {
        return lookup_normalized(module_dir_prefix, raw, probe_dir_index, root, path_to_id);
    }
    None
}

fn lookup_normalized(
    base_prefix: &str,
    raw: &str,
    probe_dir_index: bool,
    root: &Path,
    path_to_id: &FxHashMap<&Path, FileId>,
) -> Option<FileId> {
    let rel = scripts::normalize_script_entry_pattern(base_prefix, raw)?;
    let resolved = root.join(&rel);
    let is_discovered = |candidate: &Path| path_to_id.contains_key(candidate);
    if let Some(found) = probe_runnable_file_where(&resolved, is_discovered) {
        return path_to_id.get(found.as_path()).copied();
    }
    if probe_dir_index && let Some(found) = probe_directory_index_where(&resolved, is_discovered) {
        return path_to_id.get(found.as_path()).copied();
    }
    None
}

fn sorted_workspace_roots(workspaces: &[WorkspaceInfo]) -> Vec<&Path> {
    let mut roots: Vec<&Path> = workspaces.iter().map(|ws| ws.root.as_path()).collect();
    roots.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    roots
}

fn owning_workspace_root<'a>(
    file_path: &Path,
    sorted_ws_roots: &[&'a Path],
    fallback: &'a Path,
) -> &'a Path {
    sorted_ws_roots
        .iter()
        .copied()
        .find(|dir| file_path.starts_with(dir))
        .unwrap_or(fallback)
}

fn relative_prefix(root: &Path, dir: &Path) -> String {
    dir.strip_prefix(root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn command_script_edge(raw: &str, span_start: u32, target_id: FileId) -> ResolvedImport {
    let span = Span::new(span_start, span_start);
    ResolvedImport {
        info: ImportInfo {
            source: raw.to_string(),
            imported_name: ImportedName::SideEffect,
            local_name: String::new(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span,
            source_span: span,
            statement_span: span,
        },
        target: ResolveResult::InternalModule(target_id),
    }
}
