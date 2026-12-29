//! Rust-side graph and extraction query execution shared by code-config
//! `customRules` and programmatic/MCP graph queries.
//!
//! Answers batched read-only queries directly against the live [`ModuleGraph`],
//! [`ResolvedModule`] slice, and [`ModuleInfo`] slice without running dead-code
//! detectors or spawning any external runtime.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use fallow_code_mode::HostQueryItem;
use fallow_config::{ResolvedConfig, WorkspaceInfo, compile_path_glob};
use fallow_graph::graph::ModuleGraph;
use fallow_graph::resolve::{ResolveResult, ResolvedModule};
use fallow_types::discover::FileId;
use fallow_types::extract::{ExportName, ImportLoadKind, ImportedName, ModuleInfo, SemanticFact};
use globset::GlobMatcher;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

use crate::core_backend::is_builtin_module;

/// All read-only query operations supported by [`QueryIndex`].
pub const SUPPORTED_QUERY_OPS: &[&str] = &[
    "graph.modules",
    "graph.importers",
    "graph.imports",
    "graph.cycles",
    "graph.shortestPath",
    "graph.impactClosure",
    "graph.affectedWorkspaces",
    "facts.imports",
    "facts.exports",
    "facts.callees",
    "facts.dependencies",
    "facts.complexity",
];

/// Returns `true` when `op` reads per-function complexity metrics from
/// [`ModuleInfo::complexity`].
#[must_use]
pub fn query_needs_complexity(op: &str) -> bool {
    op == "facts.complexity"
}

/// Validate an operation name and its JSON filter parameters before building a
/// module graph so malformed filters fail immediately.
///
/// # Errors
///
/// Returns a user-facing error message for unknown ops, invalid filter shapes,
/// invalid globs, or unknown enum values.
pub fn validate_query_params(op: &str, params: &serde_json::Value) -> Result<(), String> {
    if op.starts_with("graph.") {
        return validate_graph_op_params(op, params);
    }
    if op.starts_with("facts.") {
        return validate_fact_op_params(op, params);
    }
    Err(unsupported_query_op_error(op))
}

fn unsupported_query_op_error(op: &str) -> String {
    format!(
        "unsupported query op '{op}'; expected one of: {}",
        SUPPORTED_QUERY_OPS.join(", ")
    )
}

fn validate_graph_op_params(op: &str, params: &serde_json::Value) -> Result<(), String> {
    match op {
        "graph.modules" => {
            let filter: ModulesFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
            compile_source_globs(&filter.workspace)?;
        }
        "graph.importers" | "graph.imports" => {
            let filter: TargetPathFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
        }
        "graph.cycles" => {
            let filter: CyclesFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &[])?;
        }
        "graph.shortestPath" => {
            let _: ShortestPathFilter = parse_params(params)?;
        }
        "graph.impactClosure" | "graph.affectedWorkspaces" => {
            let _: FilesInput = parse_params(params)?;
        }
        _ => return Err(unsupported_query_op_error(op)),
    }
    Ok(())
}

fn validate_fact_op_params(op: &str, params: &serde_json::Value) -> Result<(), String> {
    match op {
        "facts.imports" => {
            let filter: ImportsFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
            compile_source_globs(&filter.source)?;
            validate_import_kinds(&filter.kind)?;
        }
        "facts.exports" => {
            let filter: ExportsFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
        }
        "facts.callees" => {
            let filter: CalleesFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
            compile_source_globs(&filter.name)?;
        }
        "facts.dependencies" => {
            let filter: DependenciesFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
            compile_source_globs(&filter.package)?;
        }
        "facts.complexity" => {
            let filter: ComplexityFilter = parse_params(params)?;
            PathFilter::compile(&filter.files, &filter.exclude)?;
        }
        _ => return Err(unsupported_query_op_error(op)),
    }
    Ok(())
}

fn validate_import_kinds(kinds: &[String]) -> Result<FxHashSet<&str>, String> {
    let mut want_kinds: FxHashSet<&str> = FxHashSet::default();
    for kind in kinds {
        if !matches!(
            kind.as_str(),
            "static" | "re-export" | "require" | "dynamic"
        ) {
            return Err(format!(
                "invalid import kind '{kind}'; expected one of: static, re-export, require, dynamic"
            ));
        }
        want_kinds.insert(kind.as_str());
    }
    Ok(want_kinds)
}

/// Pre-indexed read-only view of the current module graph and extracted facts,
/// built once per query batch to answer queries in `O(matched)` time.
pub struct QueryIndex<'a> {
    graph: &'a ModuleGraph,
    root: &'a Path,
    canonical_root: Option<std::path::PathBuf>,
    modules_by_id: FxHashMap<FileId, &'a ModuleInfo>,
    resolved_by_id: FxHashMap<FileId, &'a ResolvedModule>,
    rel_by_id: FxHashMap<FileId, String>,
    id_by_rel: FxHashMap<String, FileId>,
    workspaces: Vec<(String, String)>,
}

impl<'a> QueryIndex<'a> {
    pub fn new(
        config: &'a ResolvedConfig,
        graph: &'a ModuleGraph,
        resolved: &'a [ResolvedModule],
        modules: &'a [ModuleInfo],
        workspaces: &'a [WorkspaceInfo],
    ) -> Self {
        let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
            modules.iter().map(|m| (m.file_id, m)).collect();
        let resolved_by_id: FxHashMap<FileId, &ResolvedModule> =
            resolved.iter().map(|r| (r.file_id, r)).collect();
        let mut rel_by_id = FxHashMap::default();
        let mut id_by_rel = FxHashMap::default();
        for node in graph.modules() {
            let rel = to_root_relative(&node.path, &config.root);
            id_by_rel.insert(rel.clone(), node.file_id);
            rel_by_id.insert(node.file_id, rel);
        }
        let mut ws_pairs: Vec<(String, String)> = workspaces
            .iter()
            .map(|w| (to_root_relative(&w.root, &config.root), w.name.clone()))
            .collect();
        // Longest root prefix first so nested workspaces match the innermost package.
        ws_pairs.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
        let canonical_root = std::fs::canonicalize(&config.root).ok();
        Self {
            graph,
            root: &config.root,
            canonical_root,
            modules_by_id,
            resolved_by_id,
            rel_by_id,
            id_by_rel,
            workspaces: ws_pairs,
        }
    }

    /// Answer a worker RPC [`HostQueryItem`].
    ///
    /// # Errors
    ///
    /// Returns a user-facing error message for unknown ops or invalid params.
    pub fn answer_query(&self, query: &HostQueryItem) -> Result<serde_json::Value, String> {
        self.answer_op(&query.op, &query.params)
    }

    /// Answer one named query operation with its JSON parameters.
    ///
    /// # Errors
    ///
    /// Returns a user-facing error message for unknown ops or invalid params.
    pub fn answer_op(
        &self,
        op: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        match op {
            "graph.modules" => self.query_modules(params),
            "graph.importers" => self.query_importers(params),
            "graph.imports" => self.query_imports(params),
            "graph.cycles" => self.query_cycles(params),
            "graph.shortestPath" => self.query_shortest_path(params),
            "graph.impactClosure" => self.query_impact_closure(params),
            "graph.affectedWorkspaces" => self.query_affected_workspaces(params),
            "facts.imports" => self.query_fact_imports(params),
            "facts.exports" => self.query_fact_exports(params),
            "facts.callees" => self.query_fact_callees(params),
            "facts.dependencies" => self.query_fact_dependencies(params),
            "facts.complexity" => self.query_fact_complexity(params),
            other => Err(unsupported_query_op_error(other)),
        }
    }

    fn resolve_query_file_id(&self, raw: &str) -> Option<FileId> {
        let rel = normalize_query_path(self.root, self.canonical_root.as_deref(), raw)?;
        self.id_by_rel.get(rel.as_str()).copied()
    }

    fn workspace_for_rel(&self, rel: &str) -> Option<&str> {
        for (ws_root, name) in &self.workspaces {
            if ws_root.is_empty() || ws_root == "." {
                return Some(name.as_str());
            }
            if rel == ws_root
                || (rel.starts_with(ws_root.as_str())
                    && rel.as_bytes().get(ws_root.len()) == Some(&b'/'))
            {
                return Some(name.as_str());
            }
        }
        None
    }

    fn query_modules(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: ModulesFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let ws_matchers = compile_source_globs(&filter.workspace)?;
        let mut out = Vec::new();
        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let workspace = self.workspace_for_rel(rel);
            if !ws_matchers.is_empty()
                && !workspace.is_some_and(|w| ws_matchers.iter().any(|m| m.is_match(w)))
            {
                continue;
            }
            if let Some(want) = filter.reachable
                && node.is_reachable() != want
            {
                continue;
            }
            if let Some(want) = filter.entry
                && node.is_entry_point() != want
            {
                continue;
            }
            let fan_out = self.graph.edges_for(node.file_id).len();
            let fan_in = self.graph.importers_of(node.file_id).len();
            if let Some(min_in) = filter.min_fan_in
                && fan_in < min_in
            {
                continue;
            }
            if let Some(min_out) = filter.min_fan_out
                && fan_out < min_out
            {
                continue;
            }
            out.push(serde_json::json!({
                "path": rel,
                "workspace": workspace,
                "isEntry": node.is_entry_point(),
                "isReachable": node.is_reachable(),
                "isTestReachable": self.graph.is_test_reachable(node.file_id),
                "isRuntimeReachable": node.is_runtime_reachable(),
                "fanIn": fan_in,
                "fanOut": fan_out,
                "importCount": fan_out,
                "exportCount": node.exports.len(),
            }));
        }
        out.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        Ok(serde_json::Value::Array(out))
    }

    fn query_importers(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: TargetPathFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let Some(file_id) = self.resolve_query_file_id(&filter.path) else {
            return Err(format!(
                "unknown module path '{}' in graph.importers",
                filter.path
            ));
        };
        let mut out: Vec<String> = self
            .graph
            .reverse_deps(file_id)
            .iter()
            .filter_map(|id| self.rel_by_id.get(id))
            .filter(|rel| path_filter.matches(rel))
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        Ok(serde_json::json!(out))
    }

    fn query_imports(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: TargetPathFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let Some(file_id) = self.resolve_query_file_id(&filter.path) else {
            return Err(format!(
                "unknown module path '{}' in graph.imports",
                filter.path
            ));
        };
        let mut out: Vec<String> = self
            .graph
            .edges_for(file_id)
            .into_iter()
            .filter_map(|id| self.rel_by_id.get(&id))
            .filter(|rel| path_filter.matches(rel))
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        Ok(serde_json::json!(out))
    }

    fn query_cycles(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: CyclesFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &[])?;
        let mut cycles: Vec<Vec<String>> =
            crate::core_backend::runtime_cycles(self.graph, self.root)
                .into_iter()
                .filter_map(|cycle| {
                    let mut rels: Vec<String> = cycle
                        .into_iter()
                        .map(|id| self.rel_by_id.get(&id).cloned())
                        .collect::<Option<Vec<_>>>()?;
                    if rels.len() < 2 || !rels.iter().all(|rel| path_filter.matches(rel)) {
                        return None;
                    }
                    if let Some((min_idx, _)) = rels.iter().enumerate().min_by(|a, b| a.1.cmp(b.1))
                    {
                        rels.rotate_left(min_idx);
                    }
                    Some(rels)
                })
                .collect();
        cycles.sort();
        cycles.dedup();
        Ok(serde_json::json!(cycles))
    }

    fn query_shortest_path(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: ShortestPathFilter = parse_params(params)?;
        let from_id = self.resolve_query_file_id(&filter.from);
        let to_id = self.resolve_query_file_id(&filter.to);
        let mut unresolved = Vec::new();
        if from_id.is_none() {
            unresolved.push(filter.from.clone());
        }
        if to_id.is_none() && filter.to != filter.from {
            unresolved.push(filter.to.clone());
        }
        let (Some(from_id), Some(to_id)) = (from_id, to_id) else {
            return Ok(serde_json::json!({
                "reachable": false,
                "hops": 0,
                "path": [],
                "edges": [],
                "unresolved": unresolved,
            }));
        };
        let route = if filter.eager_only {
            self.graph.shortest_eager_import_path(from_id, to_id)
        } else {
            self.graph.shortest_import_path(from_id, to_id)
        };
        let Some(hops) = route else {
            return Ok(serde_json::json!({
                "reachable": false,
                "hops": 0,
                "path": [],
                "edges": [],
                "unresolved": [],
            }));
        };
        let mut path = Vec::with_capacity(hops.len() + 1);
        if let Some(start) = self.rel_by_id.get(&from_id) {
            path.push(start.clone());
        }
        let mut edges = Vec::with_capacity(hops.len());
        for hop in &hops {
            let from_p = self.rel_by_id.get(&hop.from).cloned().unwrap_or_default();
            let to_p = self.rel_by_id.get(&hop.to).cloned().unwrap_or_default();
            path.push(to_p.clone());
            edges.push(serde_json::json!({
                "from": from_p,
                "to": to_p,
                "isTypeOnly": hop.all_type_only,
                "isDynamic": hop.dynamic,
            }));
        }
        Ok(serde_json::json!({
            "reachable": true,
            "hops": hops.len(),
            "path": path,
            "edges": edges,
            "unresolved": [],
        }))
    }

    fn seed_file_ids(&self, files: &[String]) -> (Vec<FileId>, Vec<String>) {
        let mut ids = Vec::new();
        let mut unresolved = Vec::new();
        for raw in files {
            if let Some(id) = self.resolve_query_file_id(raw) {
                ids.push(id);
            } else {
                unresolved.push(raw.clone());
            }
        }
        ids.sort_by_key(|id| id.0);
        ids.dedup();
        (ids, unresolved)
    }

    fn workspaces_for_paths<'b>(&self, paths: impl Iterator<Item = &'b str>) -> Vec<String> {
        let mut ws: Vec<String> = paths
            .filter_map(|rel| self.workspace_for_rel(rel).map(str::to_owned))
            .collect();
        ws.sort();
        ws.dedup();
        ws
    }

    fn query_impact_closure(
        &self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let filter: FilesInput = parse_params(params)?;
        let (seed_ids, unresolved) = self.seed_file_ids(&filter.files);
        let closure = self.graph.impact_closure(&seed_ids);
        let paths = self.graph.closure_with_paths(&closure, self.root);
        let affected_workspaces = self.workspaces_for_paths(
            paths
                .in_diff
                .iter()
                .chain(paths.affected_not_shown.iter())
                .map(String::as_str),
        );
        let coordination_gaps: Vec<serde_json::Value> = paths
            .coordination_gap
            .into_iter()
            .map(|gap| {
                serde_json::json!({
                    "changedFile": gap.changed_file,
                    "consumerFile": gap.consumer_file,
                    "symbols": gap.consumed_symbols,
                })
            })
            .collect();
        Ok(serde_json::json!({
            "inDiff": paths.in_diff,
            "affected": paths.affected_not_shown,
            "affectedWorkspaces": affected_workspaces,
            "coordinationGaps": coordination_gaps,
            "unresolved": unresolved,
        }))
    }

    fn query_affected_workspaces(
        &self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let filter: FilesInput = parse_params(params)?;
        let (seed_ids, unresolved) = self.seed_file_ids(&filter.files);
        let closure = self.graph.impact_closure(&seed_ids);
        let paths = self.graph.closure_with_paths(&closure, self.root);
        let affected_workspaces = self.workspaces_for_paths(
            paths
                .in_diff
                .iter()
                .chain(paths.affected_not_shown.iter())
                .map(String::as_str),
        );
        Ok(serde_json::json!({
            "workspaces": affected_workspaces,
            "unresolved": unresolved,
        }))
    }

    fn query_fact_imports(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: ImportsFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let source_matchers = compile_source_globs(&filter.source)?;
        let want_kinds = validate_import_kinds(&filter.kind)?;
        let mut out = Vec::new();

        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let Some(module) = self.modules_by_id.get(&node.file_id) else {
                continue;
            };
            let resolved = self.resolved_by_id.get(&node.file_id).copied();
            collect_module_import_facts(
                &ImportFactContext {
                    rel,
                    module,
                    resolved,
                    rel_by_id: &self.rel_by_id,
                    source_matchers: &source_matchers,
                    want_kinds: &want_kinds,
                },
                &mut out,
            );
        }

        out.sort_by(|a, b| {
            a["path"]
                .as_str()
                .cmp(&b["path"].as_str())
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
                .then_with(|| a["col"].as_u64().cmp(&b["col"].as_u64()))
                .then_with(|| a["source"].as_str().cmp(&b["source"].as_str()))
        });
        Ok(serde_json::Value::Array(out))
    }

    fn query_fact_exports(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: ExportsFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let name_set: FxHashSet<&str> = filter.name.iter().map(String::as_str).collect();
        let mut out = Vec::new();

        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let Some(module) = self.modules_by_id.get(&node.file_id) else {
                continue;
            };
            collect_local_export_facts(rel, module, &filter, &name_set, &mut out);
            if filter.include_re_exports {
                collect_reexport_facts(rel, module, &filter, &name_set, &mut out);
            }
        }

        out.sort_by(|a, b| {
            a["path"]
                .as_str()
                .cmp(&b["path"].as_str())
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        Ok(serde_json::Value::Array(out))
    }

    fn query_fact_callees(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: CalleesFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let name_matchers = compile_source_globs(&filter.name)?;
        let mut out = Vec::new();

        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let Some(module) = self.modules_by_id.get(&node.file_id) else {
                continue;
            };
            for callee in &module.callee_uses {
                if !filter.include_new && callee.is_new {
                    continue;
                }
                if !name_matchers.is_empty()
                    && !name_matchers
                        .iter()
                        .any(|m| m.is_match(&callee.callee_path))
                {
                    continue;
                }
                for &start in &callee.span_starts {
                    let (line, col) = span_to_line_col(&module.line_offsets, start);
                    out.push(serde_json::json!({
                        "path": rel,
                        "line": line,
                        "col": col,
                        "name": callee.callee_path,
                        "isNew": callee.is_new,
                        "rootLocal": callee.root_local,
                    }));
                }
            }
        }

        out.sort_by(|a, b| {
            a["path"]
                .as_str()
                .cmp(&b["path"].as_str())
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
                .then_with(|| a["col"].as_u64().cmp(&b["col"].as_u64()))
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        Ok(serde_json::Value::Array(out))
    }

    fn query_fact_dependencies(
        &self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let filter: DependenciesFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let pkg_matchers = compile_source_globs(&filter.package)?;

        // Group by (packageName, workspace) for deterministic aggregation.
        let mut groups: BTreeMap<(String, Option<String>), DependencyAgg> = BTreeMap::new();

        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let Some(module) = self.modules_by_id.get(&node.file_id) else {
                continue;
            };
            let resolved = self.resolved_by_id.get(&node.file_id).copied();
            let workspace = self.workspace_for_rel(rel).map(str::to_owned);
            record_module_dependencies(
                rel,
                workspace.as_ref(),
                module,
                resolved,
                &pkg_matchers,
                &mut groups,
            );
        }

        let out: Vec<serde_json::Value> = groups
            .into_iter()
            .map(|((pkg, workspace), mut agg)| {
                agg.files.sort();
                agg.files.dedup();
                serde_json::json!({
                    "packageName": pkg,
                    "workspace": workspace,
                    "files": agg.files,
                    "importCount": agg.import_count,
                    "isTypeOnly": agg.all_type_only,
                })
            })
            .collect();
        Ok(serde_json::Value::Array(out))
    }

    fn query_fact_complexity(
        &self,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let filter: ComplexityFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let mut out = Vec::new();

        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
                continue;
            }
            let Some(module) = self.modules_by_id.get(&node.file_id) else {
                continue;
            };
            for func in &module.complexity {
                if let Some(min_cyc) = filter.min_cyclomatic
                    && func.cyclomatic < min_cyc
                {
                    continue;
                }
                if let Some(min_cog) = filter.min_cognitive
                    && func.cognitive < min_cog
                {
                    continue;
                }
                if let Some(min_lines) = filter.min_lines
                    && func.line_count < min_lines
                {
                    continue;
                }
                out.push(serde_json::json!({
                    "path": rel,
                    "name": func.name,
                    "line": func.line,
                    "col": func.col,
                    "cyclomatic": func.cyclomatic,
                    "cognitive": func.cognitive,
                    "lineCount": func.line_count,
                    "paramCount": func.param_count,
                }));
            }
        }

        out.sort_by(|a, b| {
            b["cyclomatic"]
                .as_u64()
                .cmp(&a["cyclomatic"].as_u64())
                .then_with(|| b["cognitive"].as_u64().cmp(&a["cognitive"].as_u64()))
                .then_with(|| a["path"].as_str().cmp(&b["path"].as_str()))
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
        });
        Ok(serde_json::Value::Array(out))
    }
}

struct DependencyAgg {
    files: Vec<String>,
    import_count: usize,
    all_type_only: bool,
}

fn collect_local_export_facts(
    rel: &str,
    module: &ModuleInfo,
    filter: &ExportsFilter,
    name_set: &FxHashSet<&str>,
    out: &mut Vec<serde_json::Value>,
) {
    for exp in module.exports.iter() {
        if let Some(want_type_only) = filter.is_type_only
            && exp.is_type_only() != want_type_only
        {
            continue;
        }
        let (name_str, is_default) = match &exp.name {
            ExportName::Default => ("default", true),
            ExportName::Named(n) => (n.as_str(), false),
        };
        if !name_set.is_empty() && !name_set.contains(name_str) {
            continue;
        }
        let (line, col) = span_to_line_col(&module.line_offsets, exp.span.start);
        out.push(serde_json::json!({
            "path": rel,
            "line": line,
            "col": col,
            "name": name_str,
            "isTypeOnly": exp.is_type_only(),
            "isDefault": is_default,
            "isReExport": false,
            "reExportSource": serde_json::Value::Null,
        }));
    }
}

fn collect_reexport_facts(
    rel: &str,
    module: &ModuleInfo,
    filter: &ExportsFilter,
    name_set: &FxHashSet<&str>,
    out: &mut Vec<serde_json::Value>,
) {
    for re_exp in &module.re_exports {
        if let Some(want_type_only) = filter.is_type_only
            && re_exp.is_type_only != want_type_only
        {
            continue;
        }
        let name_str = re_exp.exported_name.as_str();
        if !name_set.is_empty() && !name_set.contains(name_str) {
            continue;
        }
        let anchor = if re_exp.statement_span.start < re_exp.statement_span.end {
            re_exp.statement_span.start
        } else {
            re_exp.span.start
        };
        let (line, col) = span_to_line_col(&module.line_offsets, anchor);
        out.push(serde_json::json!({
            "path": rel,
            "line": line,
            "col": col,
            "name": name_str,
            "isTypeOnly": re_exp.is_type_only,
            "isDefault": name_str == "default",
            "isReExport": true,
            "reExportSource": re_exp.source,
        }));
    }
}

fn record_module_dependencies<'a>(
    rel: &str,
    workspace: Option<&String>,
    module: &'a ModuleInfo,
    resolved: Option<&ResolvedModule>,
    pkg_matchers: &[GlobMatcher],
    groups: &mut BTreeMap<(String, Option<String>), DependencyAgg>,
) {
    // Deduplicate per non-empty statement span and specifier so
    // `import { a, b, c } from "zod"` counts as one import statement while
    // synthetic `(0, 0)` JSDoc spans never suppress distinct packages or tags.
    let mut seen_statements: FxHashSet<(u32, u32, &'a str)> = FxHashSet::default();
    let mut record = |source: &'a str,
                      target: Option<&ResolveResult>,
                      span_key: (u32, u32),
                      is_type_only: bool| {
        let Some(pkg) = package_name_for_target(source, target) else {
            return;
        };
        if !pkg_matchers.is_empty() && !pkg_matchers.iter().any(|m| m.is_match(&pkg)) {
            return;
        }
        let entry = groups
            .entry((pkg, workspace.cloned()))
            .or_insert_with(|| DependencyAgg {
                files: Vec::new(),
                import_count: 0,
                all_type_only: true,
            });
        let is_new_statement =
            span_key.0 >= span_key.1 || seen_statements.insert((span_key.0, span_key.1, source));
        if is_new_statement {
            entry.files.push(rel.to_owned());
            entry.import_count += 1;
        }
        if !is_type_only {
            entry.all_type_only = false;
        }
    };

    for imp in &module.imports {
        let key = if imp.statement_span.start < imp.statement_span.end {
            (imp.statement_span.start, imp.statement_span.end)
        } else {
            (imp.span.start, imp.span.end)
        };
        record(
            &imp.source,
            find_static_target(resolved, &imp.source),
            key,
            imp.is_type_only,
        );
    }
    for re_exp in &module.re_exports {
        let key = if re_exp.statement_span.start < re_exp.statement_span.end {
            (re_exp.statement_span.start, re_exp.statement_span.end)
        } else {
            (re_exp.span.start, re_exp.span.end)
        };
        record(
            &re_exp.source,
            find_re_export_target(resolved, &re_exp.source),
            key,
            re_exp.is_type_only,
        );
    }
    for req in &module.require_calls {
        record(
            &req.source,
            find_static_target(resolved, &req.source),
            (req.span.start, req.span.end),
            req.is_type_only,
        );
    }
    for dyn_imp in &module.dynamic_imports {
        if !dyn_imp.is_speculative {
            record(
                &dyn_imp.source,
                find_dynamic_target(resolved, &dyn_imp.source),
                (dyn_imp.span.start, dyn_imp.span.end),
                false,
            );
        }
    }
}

struct ImportFactContext<'a> {
    rel: &'a str,
    module: &'a ModuleInfo,
    resolved: Option<&'a ResolvedModule>,
    rel_by_id: &'a FxHashMap<FileId, String>,
    source_matchers: &'a [GlobMatcher],
    want_kinds: &'a FxHashSet<&'a str>,
}

fn collect_module_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    collect_static_and_reexport_facts(ctx, out);
    collect_runtime_import_facts(ctx, out);
}

struct GroupedImportFact<'a> {
    anchor: u32,
    source: &'a str,
    names: Vec<String>,
    all_type_only: bool,
}

fn collect_static_and_reexport_facts(
    ctx: &ImportFactContext<'_>,
    out: &mut Vec<serde_json::Value>,
) {
    let matches_kind = |k: &str| ctx.want_kinds.is_empty() || ctx.want_kinds.contains(k);
    if matches_kind("static") {
        collect_static_import_facts(ctx, out);
    }
    if matches_kind("re-export") {
        collect_reexport_import_facts(ctx, out);
    }
}

fn collect_static_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    let mut grouped: Vec<GroupedImportFact<'_>> = Vec::new();
    let mut by_stmt: FxHashMap<(u32, u32, &str), usize> = FxHashMap::default();

    for imp in &ctx.module.imports {
        if !matches_source_globs(ctx.source_matchers, &imp.source) {
            continue;
        }
        let span_key = statement_span_key(
            imp.statement_span.start,
            imp.statement_span.end,
            imp.span.start,
            imp.span.end,
        );
        let idx = if span_key.0 < span_key.1 {
            *by_stmt
                .entry((span_key.0, span_key.1, imp.source.as_str()))
                .or_insert_with(|| {
                    let next = grouped.len();
                    grouped.push(GroupedImportFact {
                        anchor: span_key.0,
                        source: &imp.source,
                        names: Vec::new(),
                        all_type_only: true,
                    });
                    next
                })
        } else {
            let next = grouped.len();
            grouped.push(GroupedImportFact {
                anchor: span_key.0,
                source: &imp.source,
                names: Vec::new(),
                all_type_only: true,
            });
            next
        };
        let entry = &mut grouped[idx];
        let binding = match imp.imported_name() {
            ImportedName::Default => Some("default"),
            ImportedName::Namespace => Some("*"),
            ImportedName::SideEffect => None,
            ImportedName::Named(n) => Some(n),
        };
        if let Some(name) = binding
            && !entry.names.iter().any(|existing| existing == name)
        {
            entry.names.push(name.to_owned());
        }
        if !imp.is_type_only {
            entry.all_type_only = false;
        }
    }

    for entry in &grouped {
        let target = find_static_target(ctx.resolved, entry.source);
        push_grouped_import_fact(ctx, entry, "static", target, out);
    }
}

fn collect_reexport_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    let mut grouped: Vec<GroupedImportFact<'_>> = Vec::new();
    let mut by_stmt: FxHashMap<(u32, u32, &str), usize> = FxHashMap::default();

    for re_exp in &ctx.module.re_exports {
        if !matches_source_globs(ctx.source_matchers, &re_exp.source) {
            continue;
        }
        let span_key = statement_span_key(
            re_exp.statement_span.start,
            re_exp.statement_span.end,
            re_exp.span.start,
            re_exp.span.end,
        );
        let idx = if span_key.0 < span_key.1 {
            *by_stmt
                .entry((span_key.0, span_key.1, re_exp.source.as_str()))
                .or_insert_with(|| {
                    let next = grouped.len();
                    grouped.push(GroupedImportFact {
                        anchor: span_key.0,
                        source: &re_exp.source,
                        names: Vec::new(),
                        all_type_only: true,
                    });
                    next
                })
        } else {
            let next = grouped.len();
            grouped.push(GroupedImportFact {
                anchor: span_key.0,
                source: &re_exp.source,
                names: Vec::new(),
                all_type_only: true,
            });
            next
        };
        let entry = &mut grouped[idx];
        if !entry
            .names
            .iter()
            .any(|existing| existing == &re_exp.imported_name)
        {
            entry.names.push(re_exp.imported_name.clone());
        }
        if !re_exp.is_type_only {
            entry.all_type_only = false;
        }
    }

    for entry in &grouped {
        let target = find_re_export_target(ctx.resolved, entry.source);
        push_grouped_import_fact(ctx, entry, "re-export", target, out);
    }
}

fn matches_source_globs(source_matchers: &[GlobMatcher], source: &str) -> bool {
    source_matchers.is_empty() || source_matchers.iter().any(|m| m.is_match(source))
}

const fn statement_span_key(
    stmt_start: u32,
    stmt_end: u32,
    fallback_start: u32,
    fallback_end: u32,
) -> (u32, u32) {
    if stmt_start < stmt_end {
        (stmt_start, stmt_end)
    } else {
        (fallback_start, fallback_end)
    }
}

fn push_grouped_import_fact(
    ctx: &ImportFactContext<'_>,
    entry: &GroupedImportFact<'_>,
    kind: &str,
    target: Option<&ResolveResult>,
    out: &mut Vec<serde_json::Value>,
) {
    let resolved_path = target.and_then(|t| resolve_target_path(t, ctx.rel_by_id));
    let (line, col) = span_to_line_col(&ctx.module.line_offsets, entry.anchor);
    out.push(serde_json::json!({
        "path": ctx.rel,
        "line": line,
        "col": col,
        "source": entry.source,
        "packageName": package_name_for_target(entry.source, target),
        "resolvedPath": resolved_path,
        "kind": kind,
        "names": entry.names,
        "isTypeOnly": entry.all_type_only,
    }));
}

struct GroupedDynamicImportFact<'a> {
    fact: GroupedImportFact<'a>,
    whole_module: bool,
}

fn collect_runtime_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    let matches_kind = |k: &str| ctx.want_kinds.is_empty() || ctx.want_kinds.contains(k);
    if matches_kind("require") {
        collect_require_import_facts(ctx, out);
    }
    if matches_kind("dynamic") {
        collect_dynamic_import_facts(ctx, out);
    }
}

fn collect_require_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    for req in &ctx.module.require_calls {
        if !matches_source_globs(ctx.source_matchers, &req.source) {
            continue;
        }
        let names = if req.destructured_names.is_empty() {
            vec!["*".to_owned()]
        } else {
            req.destructured_names.clone()
        };
        let target = find_static_target(ctx.resolved, &req.source);
        let resolved_path = target.and_then(|t| resolve_target_path(t, ctx.rel_by_id));
        let (line, col) = span_to_line_col(&ctx.module.line_offsets, req.span.start);
        out.push(serde_json::json!({
            "path": ctx.rel,
            "line": line,
            "col": col,
            "source": req.source,
            "packageName": package_name_for_target(&req.source, target),
            "resolvedPath": resolved_path,
            "kind": "require",
            "names": names,
            "isTypeOnly": req.is_type_only,
        }));
    }
}

fn collect_dynamic_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    let mut grouped: Vec<GroupedDynamicImportFact<'_>> = Vec::new();
    let mut by_span: FxHashMap<(u32, u32, &str), usize> = FxHashMap::default();
    let load_kind_overrides: FxHashMap<u32, ImportLoadKind> =
        if ctx.module.dynamic_imports.is_empty() {
            FxHashMap::default()
        } else {
            ctx.module
                .semantic_facts
                .iter()
                .filter_map(|fact| match fact {
                    SemanticFact::ImportLoadKindOverride(override_fact) => {
                        Some((override_fact.span_start, override_fact.kind))
                    }
                    _ => None,
                })
                .collect()
        };

    for dyn_imp in &ctx.module.dynamic_imports {
        if dyn_imp.is_speculative
            || matches!(
                load_kind_overrides.get(&dyn_imp.span.start).copied(),
                Some(kind) if !matches!(kind, ImportLoadKind::Dynamic | ImportLoadKind::DynamicPattern)
            )
            || !matches_source_globs(ctx.source_matchers, &dyn_imp.source)
        {
            continue;
        }
        let idx = if dyn_imp.span.start < dyn_imp.span.end {
            *by_span
                .entry((
                    dyn_imp.span.start,
                    dyn_imp.span.end,
                    dyn_imp.source.as_str(),
                ))
                .or_insert_with(|| {
                    let next = grouped.len();
                    grouped.push(GroupedDynamicImportFact {
                        fact: GroupedImportFact {
                            anchor: dyn_imp.span.start,
                            source: &dyn_imp.source,
                            names: Vec::new(),
                            all_type_only: false,
                        },
                        whole_module: false,
                    });
                    next
                })
        } else {
            let next = grouped.len();
            grouped.push(GroupedDynamicImportFact {
                fact: GroupedImportFact {
                    anchor: dyn_imp.span.start,
                    source: &dyn_imp.source,
                    names: Vec::new(),
                    all_type_only: false,
                },
                whole_module: false,
            });
            next
        };
        let entry = &mut grouped[idx];
        if dyn_imp.destructured_names.is_empty() {
            entry.whole_module = true;
            entry.fact.names.clear();
        } else if !entry.whole_module {
            for name in &dyn_imp.destructured_names {
                if !entry.fact.names.iter().any(|existing| existing == name) {
                    entry.fact.names.push(name.clone());
                }
            }
        }
    }

    for mut entry in grouped {
        if entry.whole_module {
            entry.fact.names = vec!["*".to_owned()];
        }
        let target = find_dynamic_target(ctx.resolved, entry.fact.source);
        push_grouped_import_fact(ctx, &entry.fact, "dynamic", target, out);
    }
}

fn find_static_target<'a>(
    resolved: Option<&'a ResolvedModule>,
    source: &str,
) -> Option<&'a ResolveResult> {
    resolved?
        .resolved_imports
        .iter()
        .find(|imp| imp.info.source == source)
        .map(|imp| &imp.target)
}

fn find_re_export_target<'a>(
    resolved: Option<&'a ResolvedModule>,
    source: &str,
) -> Option<&'a ResolveResult> {
    resolved?
        .re_exports
        .iter()
        .find(|re_exp| re_exp.info.source == source)
        .map(|re_exp| &re_exp.target)
}

fn find_dynamic_target<'a>(
    resolved: Option<&'a ResolvedModule>,
    source: &str,
) -> Option<&'a ResolveResult> {
    resolved?
        .resolved_dynamic_imports
        .iter()
        .find(|imp| imp.info.source == source)
        .map(|imp| &imp.target)
}

fn resolve_target_path(
    target: &ResolveResult,
    rel_by_id: &FxHashMap<FileId, String>,
) -> Option<String> {
    target
        .internal_file_id()
        .and_then(|id| rel_by_id.get(&id).cloned())
}

fn package_name_for_target(specifier: &str, target: Option<&ResolveResult>) -> Option<String> {
    if specifier.starts_with("virtual:") {
        return None;
    }
    let pkg = target?.package_usage_name()?;
    if is_builtin_module(pkg) || pkg.contains(':') {
        return None;
    }
    Some(pkg.to_owned())
}

fn to_root_relative(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

fn normalize_query_path(root: &Path, canonical_root: Option<&Path>, raw: &str) -> Option<String> {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        let stripped = candidate
            .strip_prefix(root)
            .ok()
            .or_else(|| canonical_root.and_then(|cr| candidate.strip_prefix(cr).ok()));
        if let Some(rel) = stripped {
            return normalize_lexical_rel(&rel.to_string_lossy());
        }
        let canon_file = std::fs::canonicalize(candidate).ok()?;
        let rel = canonical_root
            .and_then(|cr| canon_file.strip_prefix(cr).ok())
            .or_else(|| canon_file.strip_prefix(root).ok())?;
        return normalize_lexical_rel(&rel.to_string_lossy());
    }
    normalize_lexical_rel(raw)
}

fn normalize_lexical_rel(raw: &str) -> Option<String> {
    let slash = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for comp in Path::new(&slash).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::Normal(seg) => {
                let s = seg.to_str()?;
                if !s.is_empty() {
                    parts.push(s);
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn span_to_line_col(line_offsets: &[u32], byte_offset: u32) -> (u32, u32) {
    if line_offsets.is_empty() {
        return (1, 0);
    }
    let idx = line_offsets
        .partition_point(|&start| start <= byte_offset)
        .saturating_sub(1);
    let line = u32::try_from(idx + 1).unwrap_or(u32::MAX);
    let col = byte_offset.saturating_sub(line_offsets[idx]);
    (line, col)
}

struct PathFilter {
    include: Vec<GlobMatcher>,
    exclude: Vec<GlobMatcher>,
}

impl PathFilter {
    fn compile(files: &[String], exclude: &[String]) -> Result<Self, String> {
        let mut include = Vec::with_capacity(files.len());
        for pat in files {
            let glob = compile_path_glob(pat)
                .map_err(|err| format!("invalid files glob '{pat}': {err}"))?;
            include.push(glob.compile_matcher());
        }
        let mut exc = Vec::with_capacity(exclude.len());
        for pat in exclude {
            let glob = compile_path_glob(pat)
                .map_err(|err| format!("invalid exclude glob '{pat}': {err}"))?;
            exc.push(glob.compile_matcher());
        }
        Ok(Self {
            include,
            exclude: exc,
        })
    }

    fn matches(&self, rel: &str) -> bool {
        (self.include.is_empty() || self.include.iter().any(|m| m.is_match(rel)))
            && !self.exclude.iter().any(|m| m.is_match(rel))
    }
}

fn compile_source_globs(patterns: &[String]) -> Result<Vec<GlobMatcher>, String> {
    let mut out = Vec::with_capacity(patterns.len());
    for pat in patterns {
        let glob = globset::GlobBuilder::new(pat)
            .build()
            .map_err(|err| format!("invalid pattern '{pat}': {err}"))?;
        out.push(glob.compile_matcher());
    }
    Ok(out)
}

fn parse_params<T: for<'de> Deserialize<'de>>(params: &serde_json::Value) -> Result<T, String> {
    let value = match params {
        serde_json::Value::Null => serde_json::Value::Object(serde_json::Map::new()),
        serde_json::Value::Object(_) => params.clone(),
        _ => return Err("query params must be a JSON object or null".to_owned()),
    };
    serde_json::from_value(value).map_err(|err| format!("invalid query parameters: {err}"))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModulesFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    workspace: Vec<String>,
    #[serde(default)]
    reachable: Option<bool>,
    #[serde(default)]
    entry: Option<bool>,
    #[serde(default)]
    min_fan_in: Option<usize>,
    #[serde(default)]
    min_fan_out: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TargetPathFilter {
    path: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CyclesFilter {
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShortestPathFilter {
    from: String,
    to: String,
    #[serde(default)]
    eager_only: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FilesInput {
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportsFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    source: Vec<String>,
    #[serde(default)]
    kind: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportsFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    name: Vec<String>,
    #[serde(default)]
    is_type_only: Option<bool>,
    #[serde(default)]
    include_re_exports: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CalleesFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    name: Vec<String>,
    #[serde(default)]
    include_new: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DependenciesFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    package: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ComplexityFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    min_cyclomatic: Option<u16>,
    #[serde(default)]
    min_cognitive: Option<u16>,
    #[serde(default)]
    min_lines: Option<u32>,
}

#[cfg(test)]
mod tests {
    use fallow_types::extract::DynamicImportInfo;
    use oxc_span::Span;

    use super::*;

    fn dynamic_import(source: &str, span: Span, names: &[&str]) -> DynamicImportInfo {
        DynamicImportInfo {
            source: source.to_owned(),
            span,
            destructured_names: names.iter().map(|&n| n.to_owned()).collect(),
            destructured_locals: Vec::new(),
            local_name: None,
            is_speculative: false,
            value_escapes: false,
        }
    }

    #[test]
    fn dynamic_import_facts_preserve_empty_spans_and_distinct_sources() {
        let mut module = ModuleInfo::empty(FileId(0));
        module.line_offsets = vec![0].into();
        module.dynamic_imports = vec![
            dynamic_import("./synthetic", Span::new(0, 0), &["a"]),
            dynamic_import("./synthetic", Span::new(0, 0), &["b"]),
            dynamic_import("./branch-a", Span::new(10, 30), &["x"]),
            dynamic_import("./branch-b", Span::new(10, 30), &["y"]),
        ];

        let rel_by_id = FxHashMap::default();
        let want_kinds = FxHashSet::default();
        let ctx = ImportFactContext {
            rel: "src/loader.ts",
            module: &module,
            resolved: None,
            rel_by_id: &rel_by_id,
            source_matchers: &[],
            want_kinds: &want_kinds,
        };
        let mut out = Vec::new();
        collect_dynamic_import_facts(&ctx, &mut out);

        assert_eq!(
            out.len(),
            4,
            "empty spans and distinct sources must stay separate: {out:?}"
        );
        assert_eq!(out[0]["source"], "./synthetic");
        assert_eq!(out[0]["names"], serde_json::json!(["a"]));
        assert_eq!(out[1]["source"], "./synthetic");
        assert_eq!(out[1]["names"], serde_json::json!(["b"]));
        assert_eq!(out[2]["source"], "./branch-a");
        assert_eq!(out[2]["names"], serde_json::json!(["x"]));
        assert_eq!(out[3]["source"], "./branch-b");
        assert_eq!(out[3]["names"], serde_json::json!(["y"]));
    }
}
