//! Rust-side graph and extraction query execution for code-config `customRules`.
//!
//! Answers batched `host_query` frames sent by `fallow-code-worker.mjs` directly
//! against the live [`ModuleGraph`], [`ResolvedModule`] slice, and [`ModuleInfo`]
//! slice without triggering any additional analysis stages.

use std::path::Path;

use fallow_code_mode::HostQueryItem;
use fallow_config::{ResolvedConfig, WorkspaceInfo, compile_path_glob};
use fallow_graph::graph::ModuleGraph;
use fallow_graph::resolve::{ResolveResult, ResolvedModule, extract_package_name};
use fallow_types::discover::FileId;
use fallow_types::extract::{ExportName, ImportedName, ModuleInfo};
use globset::GlobMatcher;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

/// Pre-indexed read-only view of the current module graph and extracted facts,
/// built once per `run_rules` pass to answer batched queries in O(matched) time.
pub struct QueryIndex<'a> {
    graph: &'a ModuleGraph,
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
        Self {
            graph,
            modules_by_id,
            resolved_by_id,
            rel_by_id,
            id_by_rel,
            workspaces: ws_pairs,
        }
    }

    pub fn answer_query(&self, query: &HostQueryItem) -> Result<serde_json::Value, String> {
        match query.op.as_str() {
            "graph.modules" => self.query_modules(&query.params),
            "graph.importers" => self.query_importers(&query.params),
            "graph.imports" => self.query_imports(&query.params),
            "graph.cycles" => self.query_cycles(&query.params),
            "facts.imports" => self.query_fact_imports(&query.params),
            "facts.exports" => self.query_fact_exports(&query.params),
            other => Err(format!("unsupported host query op '{other}'")),
        }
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
        let mut out = Vec::new();
        for node in self.graph.modules() {
            let Some(rel) = self.rel_by_id.get(&node.file_id) else {
                continue;
            };
            if !path_filter.matches(rel) {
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
            let import_count = self.graph.edges_for(node.file_id).len();
            out.push(serde_json::json!({
                "path": rel,
                "workspace": self.workspace_for_rel(rel),
                "isEntry": node.is_entry_point(),
                "isReachable": node.is_reachable(),
                "importCount": import_count,
                "exportCount": node.exports.len(),
            }));
        }
        out.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        Ok(serde_json::Value::Array(out))
    }

    fn query_importers(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: TargetPathFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let target = normalize_rel_arg(&filter.path);
        let Some(&file_id) = self.id_by_rel.get(target.as_str()) else {
            return Ok(serde_json::Value::Array(Vec::new()));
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
        let target = normalize_rel_arg(&filter.path);
        let Some(&file_id) = self.id_by_rel.get(target.as_str()) else {
            return Ok(serde_json::Value::Array(Vec::new()));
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
        let cycles = find_simple_cycles(self.graph, &self.rel_by_id, &path_filter);
        Ok(serde_json::json!(cycles))
    }

    fn query_fact_imports(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let filter: ImportsFilter = parse_params(params)?;
        let path_filter = PathFilter::compile(&filter.files, &filter.exclude)?;
        let source_matchers = compile_source_globs(&filter.source)?;
        let want_kinds: FxHashSet<&str> = filter.kind.iter().map(String::as_str).collect();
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
                }));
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

fn collect_static_and_reexport_facts(
    ctx: &ImportFactContext<'_>,
    out: &mut Vec<serde_json::Value>,
) {
    let matches_kind = |k: &str| ctx.want_kinds.is_empty() || ctx.want_kinds.contains(k);
    let matches_source = |s: &str| {
        ctx.source_matchers.is_empty() || ctx.source_matchers.iter().any(|m| m.is_match(s))
    };

    if matches_kind("static") {
        for imp in &ctx.module.imports {
            if !matches_source(&imp.source) {
                continue;
            }
            let names: Vec<String> = match imp.imported_name() {
                ImportedName::Default => vec!["default".to_owned()],
                ImportedName::Namespace => vec!["*".to_owned()],
                ImportedName::SideEffect => Vec::new(),
                ImportedName::Named(n) => vec![n.to_owned()],
            };
            let resolved_path = resolve_static_target(ctx.resolved, &imp.source, ctx.rel_by_id);
            let anchor = if imp.statement_span.start < imp.statement_span.end {
                imp.statement_span.start
            } else {
                imp.span.start
            };
            let (line, col) = span_to_line_col(&ctx.module.line_offsets, anchor);
            out.push(serde_json::json!({
                "path": ctx.rel,
                "line": line,
                "col": col,
                "source": imp.source,
                "packageName": bare_package_name(&imp.source),
                "resolvedPath": resolved_path,
                "kind": "static",
                "names": names,
                "isTypeOnly": imp.is_type_only,
            }));
        }
    }

    if matches_kind("re-export") {
        for re_exp in &ctx.module.re_exports {
            if !matches_source(&re_exp.source) {
                continue;
            }
            let resolved_path =
                resolve_re_export_target(ctx.resolved, &re_exp.source, ctx.rel_by_id);
            let anchor = if re_exp.statement_span.start < re_exp.statement_span.end {
                re_exp.statement_span.start
            } else {
                re_exp.span.start
            };
            let (line, col) = span_to_line_col(&ctx.module.line_offsets, anchor);
            out.push(serde_json::json!({
                "path": ctx.rel,
                "line": line,
                "col": col,
                "source": re_exp.source,
                "packageName": bare_package_name(&re_exp.source),
                "resolvedPath": resolved_path,
                "kind": "re-export",
                "names": vec![re_exp.imported_name.clone()],
                "isTypeOnly": re_exp.is_type_only,
            }));
        }
    }
}

fn collect_runtime_import_facts(ctx: &ImportFactContext<'_>, out: &mut Vec<serde_json::Value>) {
    let matches_kind = |k: &str| ctx.want_kinds.is_empty() || ctx.want_kinds.contains(k);
    let matches_source = |s: &str| {
        ctx.source_matchers.is_empty() || ctx.source_matchers.iter().any(|m| m.is_match(s))
    };

    if matches_kind("require") {
        for req in &ctx.module.require_calls {
            if !matches_source(&req.source) {
                continue;
            }
            let names = if req.destructured_names.is_empty() {
                vec!["*".to_owned()]
            } else {
                req.destructured_names.clone()
            };
            let resolved_path = resolve_static_target(ctx.resolved, &req.source, ctx.rel_by_id);
            let (line, col) = span_to_line_col(&ctx.module.line_offsets, req.span.start);
            out.push(serde_json::json!({
                "path": ctx.rel,
                "line": line,
                "col": col,
                "source": req.source,
                "packageName": bare_package_name(&req.source),
                "resolvedPath": resolved_path,
                "kind": "require",
                "names": names,
                "isTypeOnly": false,
            }));
        }
    }

    if matches_kind("dynamic") {
        for dyn_imp in &ctx.module.dynamic_imports {
            if dyn_imp.is_speculative || !matches_source(&dyn_imp.source) {
                continue;
            }
            let names = if dyn_imp.destructured_names.is_empty() {
                vec!["*".to_owned()]
            } else {
                dyn_imp.destructured_names.clone()
            };
            let resolved_path =
                resolve_dynamic_target(ctx.resolved, &dyn_imp.source, ctx.rel_by_id);
            let (line, col) = span_to_line_col(&ctx.module.line_offsets, dyn_imp.span.start);
            out.push(serde_json::json!({
                "path": ctx.rel,
                "line": line,
                "col": col,
                "source": dyn_imp.source,
                "packageName": bare_package_name(&dyn_imp.source),
                "resolvedPath": resolved_path,
                "kind": "dynamic",
                "names": names,
                "isTypeOnly": false,
            }));
        }
    }
}

fn resolve_static_target(
    resolved: Option<&ResolvedModule>,
    source: &str,
    rel_by_id: &FxHashMap<FileId, String>,
) -> Option<String> {
    let resolved = resolved?;
    resolved
        .resolved_imports
        .iter()
        .find(|imp| imp.info.source == source)
        .and_then(|imp| match imp.target {
            ResolveResult::InternalModule(id) => rel_by_id.get(&id).cloned(),
            _ => None,
        })
}

fn resolve_re_export_target(
    resolved: Option<&ResolvedModule>,
    source: &str,
    rel_by_id: &FxHashMap<FileId, String>,
) -> Option<String> {
    let resolved = resolved?;
    resolved
        .re_exports
        .iter()
        .find(|re_exp| re_exp.info.source == source)
        .and_then(|re_exp| match re_exp.target {
            ResolveResult::InternalModule(id) => rel_by_id.get(&id).cloned(),
            _ => None,
        })
}

fn resolve_dynamic_target(
    resolved: Option<&ResolvedModule>,
    source: &str,
    rel_by_id: &FxHashMap<FileId, String>,
) -> Option<String> {
    let resolved = resolved?;
    resolved
        .resolved_dynamic_imports
        .iter()
        .find(|imp| imp.info.source == source)
        .and_then(|imp| match imp.target {
            ResolveResult::InternalModule(id) => rel_by_id.get(&id).cloned(),
            _ => None,
        })
}

fn bare_package_name(specifier: &str) -> Option<String> {
    if specifier.starts_with('.') || specifier.starts_with('/') || specifier.starts_with('#') {
        return None;
    }
    Some(extract_package_name(specifier))
}

fn to_root_relative(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

fn normalize_rel_arg(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    slash.strip_prefix("./").unwrap_or(&slash).to_owned()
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
            .map_err(|err| format!("invalid source pattern '{pat}': {err}"))?;
        out.push(glob.compile_matcher());
    }
    Ok(out)
}

fn parse_params<T: for<'de> Deserialize<'de>>(params: &serde_json::Value) -> Result<T, String> {
    let value = if params.is_null() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        params.clone()
    };
    serde_json::from_value(value).map_err(|err| format!("invalid query parameters: {err}"))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ModulesFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    reachable: Option<bool>,
    #[serde(default)]
    entry: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetPathFilter {
    path: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CyclesFilter {
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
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
#[serde(rename_all = "camelCase")]
struct ExportsFilter {
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    name: Vec<String>,
    #[serde(default)]
    is_type_only: Option<bool>,
}

/// Finds bounded simple import cycles (`<= 12` nodes, at most `100` cycles)
/// restricted to modules matching `path_filter`, canonicalized by lowest path.
fn find_simple_cycles(
    graph: &ModuleGraph,
    rel_by_id: &FxHashMap<FileId, String>,
    path_filter: &PathFilter,
) -> Vec<Vec<String>> {
    const MAX_LEN: usize = 12;
    const MAX_CYCLES: usize = 100;

    let mut nodes: Vec<(FileId, &str)> = graph
        .modules()
        .iter()
        .filter_map(|n| {
            let rel = rel_by_id.get(&n.file_id)?.as_str();
            path_filter.matches(rel).then_some((n.file_id, rel))
        })
        .collect();
    nodes.sort_by(|a, b| a.1.cmp(b.1));
    let allowed: FxHashSet<FileId> = nodes.iter().map(|(id, _)| *id).collect();
    let mut cycles: Vec<Vec<String>> = Vec::new();
    let mut seen_keys: FxHashSet<Vec<String>> = FxHashSet::default();

    for &(start_id, start_rel) in &nodes {
        if cycles.len() >= MAX_CYCLES {
            break;
        }
        let mut stack: Vec<(FileId, Vec<FileId>)> = vec![(start_id, vec![start_id])];
        while let Some((cur, path)) = stack.pop() {
            if cycles.len() >= MAX_CYCLES {
                break;
            }
            for next in graph.edges_for(cur) {
                if !allowed.contains(&next) {
                    continue;
                }
                if next == start_id && path.len() >= 2 {
                    let cycle: Vec<String> = path
                        .iter()
                        .filter_map(|id| rel_by_id.get(id).cloned())
                        .collect();
                    if seen_keys.insert(cycle.clone()) {
                        cycles.push(cycle);
                    }
                    continue;
                }
                if path.len() >= MAX_LEN || path.contains(&next) {
                    continue;
                }
                let Some(next_rel) = rel_by_id.get(&next) else {
                    continue;
                };
                if next_rel.as_str() <= start_rel {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push(next);
                stack.push((next, next_path));
            }
        }
    }

    cycles.sort();
    cycles
}
