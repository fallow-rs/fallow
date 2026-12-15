//! Local security candidate detection (opt-in, surfaced only by `fallow security`).
//!
//! These are CANDIDATES for downstream agent verification, NOT verified
//! vulnerabilities. The graph-structural `client-server-leak` rule has two
//! sink predicates over the SAME `"use client"` transitive import cone (static
//! and dynamic):
//!
//! 1. The cone reaches a module that reads a non-public env secret
//!    (`category: "client-server-leak"`, the original finding).
//! 2. The cone reaches a SERVER-ONLY module (`category: Some("server-only-import")`):
//!    a module that loads the `server-only` poison package or a server-only
//!    Next.js / Node API through an import, a re-export or an `import()` (see
//!    the shared `server_only_loads` list in `analyze::server_only`). A
//!    `"use server"` directive is deliberately NOT a server-only marker here:
//!    a Server Action module imported from a `"use client"` file is the
//!    framework's sanctioned mutation pattern (the bundler swaps the import for
//!    an RPC action stub), so the client cone stops at the `"use server"`
//!    boundary.
//!
//! Server Action boundary: a module with a top-level `"use server"` directive
//! stops the client cone. Next.js and React Server Components bundlers replace
//! client imports of `"use server"` modules with RPC action stubs, so neither
//! the module body nor its server imports enter the client bundle. A misplaced
//! `"use server"` directive after another statement is not in
//! `ModuleInfo::directives` and does not stop the cone.
//!
//! Type-only edges: an import that names only type exports of the target
//! (`import { Props } from "./x"` where `x` has `export interface Props`) is
//! erased at build time and is not a cone edge, the same as `import type`.
//!
//! fallow emits the structural import-hop trace; it does not prove the path is
//! exploitable.
//!
//! Blind spots (surfaced in-band via [`LeakScanStats`], not silently
//! dropped): the BFS follows only resolved static import edges, so glob-shaped
//! dynamic `import()` patterns and unresolved specifiers can hide a real leak.
//!
//! ssr:false escape hatch: a server module pulled in ONLY through
//! `next/dynamic(() => import('./X'), { ssr: false })` is the sanctioned
//! client-only escape hatch, NOT a leak. fallow's arrow-wrapped dynamic-import
//! detection resolves `next/dynamic(() => import('./X'))` to a STATIC graph edge
//! (it credits the target's default export), so that edge IS in the cone. The
//! extract layer records the `import()` span of each ssr:false call on
//! `ModuleInfo::client_only_dynamic_import_spans`, and the BFS excludes an edge
//! reached ONLY through such a span (see
//! `ModuleGraph::outgoing_edge_summaries_with_exclusions`). An edge also reached
//! via a real static import stays in the cone.

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use fallow_types::extract::{EnvRead, ModuleInfo};
use fallow_types::output::{IssueAction, SuppressFileAction, SuppressFileKind};
use fallow_types::results::{
    SecurityCandidate, SecurityCandidateBoundary, SecurityCandidateSink, SecurityFinding,
    SecurityFindingKind, SecuritySeverity, TraceHop, TraceHopRole, TraceSecretRead,
};
use fallow_types::security_stable_id::SecurityStableIdInput;
use fallow_types::suppress::IssueKind;

use super::server_only::ServerOnlyLoad;
use super::{LineOffsetsMap, byte_offset_to_line_col};
use crate::discover::FileId;
use crate::graph::{ModuleGraph, ModuleNode};
use crate::resolve::ResolvedImport;
use crate::suppress::SuppressionContext;

mod browser_only;
mod export_reads;
mod framework_roots;
mod hardcoded_secret;
mod js_yaml;
mod rank;
mod route_module_split;
mod tainted_sink;

use export_reads::{ConeImports, ReadReach};
use framework_roots::react_router_client_modules;
use framework_roots::{ClientRootKind, FrameworkClientRoots};
use hardcoded_secret::find_hardcoded_secret_candidates;
pub use rank::{
    SecurityRankingInput, annotate_dead_code_cross_links, boundary_crossings_by_file,
    rank_security_findings, reportable_dead_code_for_cross_links,
};
use tainted_sink::{CategoryFilter, TaintedSinkContext, find_tainted_sinks};

/// Segment-aware callee pattern matcher, re-exported for the boundary
/// forbidden-call detector (`analyze::boundary_calls`).
pub use fallow_security::{CalleePattern, Matcher};

// The provenance predicate lives in `fallow-security` so that the mutation
// plan applies the same import check as the detectors.
#[cfg(test)]
use fallow_security::import_source_matches;

/// The inline suppression kind token for the client-server-leak rule.
const SUPPRESS_KIND: &str = "security-client-server-leak";

/// Stable `category` string of the secret-leak sink. It equals the rule name,
/// so every security finding carries a category.
const SECRET_LEAK_CATEGORY: &str = "client-server-leak";

/// Stable `category` string distinguishing the server-only-import sink from the
/// secret-leak sink (`category: "client-server-leak"`). Same rule, same suppress kind, same
/// `SecurityFinding` shape; only the category differs so JSON / human / SARIF
/// consumers can tell "reaches server-only code" apart from "reads a secret".
const SERVER_ONLY_CATEGORY: &str = "server-only-import";

/// Build the machine-actionable suppress hint emitted on every finding: a
/// file-level suppress action for the client file (`auto_fixable: false`).
/// There is no auto-fix because verifying the candidate is the agent's job,
/// not fallow's. A transitive leak also gets [`cause_suppress_action`].
fn build_actions() -> Vec<IssueAction> {
    vec![suppress_file_action(
        "Suppress with a file-level comment at the top of the client file",
    )]
}

fn suppress_file_action(description: &str) -> IssueAction {
    IssueAction::SuppressFile(SuppressFileAction {
        kind: SuppressFileKind::SuppressFile,
        auto_fixable: false,
        description: description.to_owned(),
        comment: format!("// fallow-ignore-file {SUPPRESS_KIND}"),
    })
}

/// The suppress action for the module that brings a transitive leak into the
/// client cone. One comment there covers every client file that reaches the
/// sink through that module.
fn cause_suppress_action(finding: &SecurityFinding) -> Option<IssueAction> {
    let cause = fallow_security::client_server_leak_cause_hop(finding)?;
    let description = if cause.role == TraceHopRole::SecretSource {
        "Suppress for every client file that reaches this secret: add the file-level \
         comment at the top of the secret-source module in the trace"
    } else {
        "Suppress for every client file that reaches this sink through the shared module: \
         add the file-level comment at the top of the last intermediate module in the trace"
    };
    Some(suppress_file_action(description))
}

fn build_client_server_leak_finding(
    evidence: String,
    trace: Vec<TraceHop>,
    candidate: SecurityCandidate,
) -> SecurityFinding {
    let category = candidate.sink.category.clone();

    let mut finding = SecurityFinding {
        finding_id: String::new(),
        stable_finding_id: None,
        stable_group_id: None,
        stable_id_input: None,
        kind: SecurityFindingKind::ClientServerLeak,
        category,
        cwe: None,
        path: candidate.sink.path.clone(),
        line: candidate.sink.line,
        col: candidate.sink.col,
        evidence,
        // The client-server-leak rule is graph-structural, not source-to-sink;
        // source-backing is a tainted-sink concept (issue #859).
        source_backed: false,
        // client-server-leak is module-level by construction (no arg-level read).
        source_read: None,
        severity: SecuritySeverity::Low,
        trace,
        actions: build_actions(),
        dead_code: None,
        reachability: None,
        candidate,
        taint_flow: None,
        runtime: None,
        attack_surface: None,
    };
    finding.actions.extend(cause_suppress_action(&finding));
    finding
}

/// The React Server Components client-boundary directive.
const USE_CLIENT: &str = "use client";

/// The React Server Components server-action boundary directive.
const USE_SERVER: &str = "use server";

/// Singular/plural noun for the count of secret vars named in the evidence.
const fn secret_word(count: usize) -> &'static str {
    if count == 1 { "secret" } else { "secrets" }
}

/// For each module that reads a non-public env secret: its reads in source
/// order.
type SecretSources = FxHashMap<FileId, Vec<EnvRead>>;

#[cfg(test)]
use fallow_types::extract::is_public_env_var;

/// Blind-spot accounting surfaced in-band so the user is never told "clean" when
/// the analysis could not see part of the import graph.
#[derive(Debug, Default, Clone, Copy)]
pub struct LeakScanStats {
    /// Number of `"use client"` files whose transitive import cone contains a
    /// dynamic `import()` pattern the reachability BFS cannot follow, so a leak
    /// could be hiding behind it.
    pub client_files_with_unresolved_edges: usize,
    /// Number of starting points of the leak scan: files with a top-level
    /// `"use client"` directive plus the client roots of framework plugins.
    /// Zero means the rule checked nothing.
    pub client_roots: usize,
}

pub(super) fn populate_tainted_sink_findings(
    ctx: &super::SecurityDetectionContext<'_, '_>,
    results: &mut crate::results::AnalysisResults,
) {
    let filter = if ctx.config.rules.security_v4 {
        CategoryFilter::from_v4_config(ctx.config)
    } else {
        CategoryFilter::from_categories(ctx.config.security.categories.as_ref())
    };
    let client_modules =
        react_router_client_modules(ctx.graph, &ctx.config.root, ctx.plugin_result);
    let sink_context = TaintedSinkContext {
        category_filter: &filter,
        request_receivers: ctx.request_receivers,
        root: &ctx.config.root,
        workspaces: ctx.workspaces,
        client_modules: &client_modules,
    };
    let (sink_findings, sink_stats) = find_tainted_sinks(
        ctx.graph,
        ctx.modules,
        ctx.suppressions,
        ctx.line_offsets_by_file,
        ctx.declared_deps,
        &sink_context,
    );
    results.security_findings.extend(sink_findings);
    results.security_unresolved_callee_sites = sink_stats.sinks_skipped_dynamic_callee;
    results.security_unresolved_callee_diagnostics = sink_stats.unresolved_callee_diagnostics;
    results.suppressed_security_findings = sink_stats.suppressed_findings;
    find_hardcoded_secret_candidates(
        ctx.graph,
        ctx.modules,
        ctx.suppressions,
        ctx.line_offsets_by_file,
        &sink_context,
        results,
    );
}

/// Run the security MVP rules over the graph. Returns the findings plus the
/// blind-spot stats. Callers gate this on the `security_client_server_leak`
/// rule severity; it never runs under bare `fallow` or the `audit` gate.
#[must_use]
pub(super) fn find_security_findings(
    ctx: &super::SecurityDetectionContext<'_, '_>,
) -> (Vec<SecurityFinding>, LeakScanStats) {
    let framework_roots =
        FrameworkClientRoots::collect(ctx.graph, &ctx.config.root, ctx.plugin_result);
    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        ctx.modules.iter().map(|m| (m.file_id, m)).collect();
    let dynamic_imports_by_id: DynamicImportsById<'_> = ctx
        .resolved_modules
        .iter()
        .filter(|module| !module.resolved_dynamic_imports.is_empty())
        .map(|module| (module.file_id, module.resolved_dynamic_imports.as_slice()))
        .collect();

    let mut secret_sources = compute_secret_source_set(&modules_by_id);
    let mut server_only_sources =
        compute_server_only_source_set(&modules_by_id, &dynamic_imports_by_id);
    apply_route_splits(
        &modules_by_id,
        &dynamic_imports_by_id,
        &framework_roots,
        &mut secret_sources,
        &mut server_only_sources,
    );
    server_only_sources.extend(framework_roots.server_sinks());
    let read_reaches = ReadReaches::new(ctx.graph);

    find_client_server_leaks(
        &LeakSources {
            graph: ctx.graph,
            modules_by_id: &modules_by_id,
            dynamic_imports_by_id: &dynamic_imports_by_id,
            secret_sources: &secret_sources,
            read_reaches: &read_reaches,
            server_only_sources: &server_only_sources,
            framework_roots: &framework_roots,
        },
        ctx.suppressions,
        ctx.line_offsets_by_file,
    )
}

/// Count only the client code of each React Router route module as a sink:
/// drop the env reads and the server-only imports that only its server-only
/// exports use. The same sets serve the route module as a root and as a
/// module that the cone reaches.
fn apply_route_splits(
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    dynamic_imports_by_id: &DynamicImportsById<'_>,
    framework_roots: &FrameworkClientRoots,
    secret_sources: &mut SecretSources,
    server_only_sources: &mut FxHashSet<FileId>,
) {
    for (file_id, split) in framework_roots.route_splits() {
        if let Some(reads) = secret_sources.get_mut(&file_id) {
            reads.retain(|read| !split.is_dead_offset(read.span_start));
            if reads.is_empty() {
                secret_sources.remove(&file_id);
            }
        }
        if server_only_sources.contains(&file_id) {
            let imports_client_server_only_code =
                modules_by_id.get(&file_id).is_some_and(|module| {
                    server_only_loads_of(module, dynamic_imports_by_id)
                        .any(|load| !split.server_only_spans.contains(&load.edge_span_start))
                });
            if !imports_client_server_only_code {
                server_only_sources.remove(&file_id);
            }
        }
    }
}

/// The reach of each read of a secret source, in the order of its reads.
/// A module is parsed again on the first cone that reaches it, so a run
/// parses only the secret sources that client code imports.
struct ReadReaches<'g> {
    graph: &'g ModuleGraph,
    /// `None` for a module that does not parse cleanly: every read counts.
    parsed: RefCell<FxHashMap<FileId, Option<Rc<[ReadReach]>>>>,
}

impl<'g> ReadReaches<'g> {
    fn new(graph: &'g ModuleGraph) -> Self {
        Self {
            graph,
            parsed: RefCell::default(),
        }
    }

    fn get(&self, file_id: FileId, reads: &[EnvRead]) -> Option<Rc<[ReadReach]>> {
        if let Some(reaches) = self.parsed.borrow().get(&file_id) {
            return reaches.clone();
        }
        let reaches = self
            .graph
            .modules()
            .get(file_id.0 as usize)
            .and_then(|node| export_reads::read_reaches(&node.path, reads))
            .map(Rc::from);
        self.parsed.borrow_mut().insert(file_id, reaches.clone());
        reaches
    }
}

/// The reads of `secret_id` that the cone can run, given the names it imports
/// from the module.
fn runnable_reads(
    scan: &LeakScanInput<'_>,
    secret_id: FileId,
    imports: Option<&ConeImports>,
) -> Vec<EnvRead> {
    let Some(reads) = scan.secret_sources.get(&secret_id) else {
        return Vec::new();
    };
    let Some(reaches) = scan.read_reaches.get(secret_id, reads) else {
        return reads.clone();
    };
    let empty = ConeImports::default();
    let imports = imports.unwrap_or(&empty);
    reads
        .iter()
        .zip(reaches.iter())
        .filter(|(_, reach)| imports.runs(reach))
        .map(|(read, _)| read.clone())
        .collect()
}

/// The resolved `import()` edges of each module that has one.
type DynamicImportsById<'a> = FxHashMap<FileId, &'a [ResolvedImport]>;

/// The server-only loads of a module, with its resolved `import()` edges.
fn server_only_loads_of<'a>(
    module: &'a ModuleInfo,
    dynamic_imports_by_id: &DynamicImportsById<'a>,
) -> impl Iterator<Item = ServerOnlyLoad<'a>> {
    let dynamic_imports = dynamic_imports_by_id
        .get(&module.file_id)
        .copied()
        .unwrap_or_default();
    super::server_only::server_only_loads(module, dynamic_imports)
}

/// The graph facts that the leak scan reads.
struct LeakSources<'a> {
    graph: &'a ModuleGraph,
    modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
    dynamic_imports_by_id: &'a DynamicImportsById<'a>,
    secret_sources: &'a SecretSources,
    read_reaches: &'a ReadReaches<'a>,
    server_only_sources: &'a FxHashSet<FileId>,
    framework_roots: &'a FrameworkClientRoots,
}

/// Map each module that reads a non-public env secret to its reads, in
/// source order. Extraction records the reads (`ModuleInfo::env_reads`) and
/// skips public vars.
fn compute_secret_source_set(modules_by_id: &FxHashMap<FileId, &ModuleInfo>) -> SecretSources {
    let mut sources = SecretSources::default();
    for (&file_id, module) in modules_by_id {
        if module.env_reads().is_empty() {
            continue;
        }
        let mut reads = module.env_reads().to_vec();
        reads.sort_by_key(|read| read.span_start);
        sources.insert(file_id, reads);
    }
    sources
}

/// The distinct read names of a module, sorted.
fn secret_names(reads: &[EnvRead]) -> Vec<String> {
    let mut names: Vec<String> = reads.iter().map(|read| read.name.clone()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The `secret-source` hop of a module: it points at the first read and lists
/// every read.
fn secret_source_hop(
    graph: &ModuleGraph,
    file_id: FileId,
    reads: &[EnvRead],
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> TraceHop {
    let secret_reads: Vec<TraceSecretRead> = reads
        .iter()
        .map(|read| {
            let (line, col) =
                byte_offset_to_line_col(line_offsets_by_file, file_id, read.span_start);
            TraceSecretRead {
                name: read.name.clone(),
                line,
                col,
            }
        })
        .collect();
    let (line, col) = secret_reads
        .first()
        .map_or((1, 0), |read| (read.line, read.col));
    TraceHop {
        path: graph.modules()[file_id.0 as usize].path.clone(),
        line,
        col,
        role: TraceHopRole::SecretSource,
        secret_reads,
    }
}

/// The first server-only load of a module that ships to the client: a static
/// import, a re-export or an `import()`. `None` for a module without one, such
/// as a React Router `.server` module that is a sink by its file name.
fn first_server_only_load<'a>(
    scan: &LeakScanInput<'a>,
    file_id: FileId,
) -> Option<ServerOnlyLoad<'a>> {
    let module: &'a ModuleInfo = scan.modules_by_id.get(&file_id)?;
    let excluded = scan.excluded_spans.get(&file_id);
    server_only_loads_of(module, scan.dynamic_imports_by_id)
        .filter(|load| excluded.is_none_or(|spans| !spans.contains(&load.edge_span_start)))
        .min_by_key(|load| load.site_start)
}

/// The location and the specifier of the first server-only load of a
/// module. A module without such an import gets the module start and no
/// specifier.
struct ServerOnlySite<'a> {
    line: u32,
    col: u32,
    specifier: Option<&'a str>,
}

fn server_only_site<'a>(scan: &LeakScanInput<'a>, file_id: FileId) -> ServerOnlySite<'a> {
    first_server_only_load(scan, file_id).map_or(
        ServerOnlySite {
            line: 1,
            col: 0,
            specifier: None,
        },
        |load| {
            let (line, col) =
                byte_offset_to_line_col(scan.line_offsets_by_file, file_id, load.site_start);
            ServerOnlySite {
                line,
                col,
                specifier: Some(load.specifier),
            }
        },
    )
}

/// Set of file ids whose module is a SERVER-ONLY sink: it loads a server-only
/// package or a server-only named API from `next/headers` through an import, a
/// re-export or an `import()`. The shared
/// [`server_only_loads`](super::server_only::server_only_loads) list gives the
/// loads. An `import()` in `next/dynamic(..., { ssr: false })` does not count:
/// only the client runs it, so the BFS also skips its edge. A bare
/// `"use server"` directive does NOT qualify: a Server Action module is meant
/// to be imported by client components, so only its server-only loads make it
/// a sink.
fn compute_server_only_source_set(
    modules_by_id: &FxHashMap<FileId, &ModuleInfo>,
    dynamic_imports_by_id: &DynamicImportsById<'_>,
) -> FxHashSet<FileId> {
    let mut server_only: FxHashSet<FileId> = FxHashSet::default();
    for (&file_id, module) in modules_by_id {
        let client_only = module.client_only_dynamic_import_spans();
        if server_only_loads_of(module, dynamic_imports_by_id)
            .any(|load| !client_only.contains(&load.edge_span_start))
        {
            server_only.insert(file_id);
        }
    }
    server_only
}

/// For each `"use client"` file, BFS its transitive import cone (static and
/// dynamic). Two
/// distinct sink predicates run over the SAME cone:
///
/// - reaching a module that reads a non-public env secret emits the secret-leak
///   finding (`category: "client-server-leak"`);
/// - reaching a SERVER-ONLY module emits the server-only finding
///   (`category: Some("server-only-import")`).
///
/// Both can fire for one client file (they are different concerns). Type-only
/// edges are skipped (erased at build, so they cannot carry a secret or a
/// server-only import into the client bundle).
/// Result of a single client file's import-cone BFS: the parent map for trace
/// reconstruction, the first secret / server-only module reached, and whether
/// any unresolved dynamic-import edge was seen in the cone.
struct ClientConeResult {
    parent: FxHashMap<FileId, (FileId, Option<u32>)>,
    /// The first secret source in BFS order with a read that the cone can
    /// run, with those reads.
    reached_secret: Option<(FileId, Vec<EnvRead>)>,
    reached_server_only: Option<FileId>,
    had_unresolved_edge: bool,
}

/// BFS the import cone (static and dynamic) of a `"use client"` file, draining
/// the FULL cone (no early break) so the dynamic-import blind-spot count
/// reflects every edge, not just the path to the first finding. A plain
/// `import()` edge stays in the cone, because its chunk still ships to the
/// client. Type-only and `next/dynamic ssr:false`-only edges are excluded
/// (neither can leak into the client bundle).
fn walk_client_cone(scan: &LeakScanInput<'_>, client_id: FileId) -> ClientConeResult {
    let mut visited: FxHashSet<FileId> = FxHashSet::default();
    visited.insert(client_id);
    let mut result = ClientConeResult {
        parent: FxHashMap::default(),
        reached_secret: None,
        reached_server_only: None,
        had_unresolved_edge: false,
    };
    let mut queue: VecDeque<FileId> = VecDeque::new();
    queue.push_back(client_id);
    let mut secret_order: Vec<FileId> = Vec::new();
    let mut server_only_order: Vec<FileId> = Vec::new();
    let mut cone_imports: FxHashMap<FileId, ConeImports> = FxHashMap::default();
    let mut suppressed_only: FxHashMap<FileId, FileId> = FxHashMap::default();

    while let Some(current) = queue.pop_front() {
        record_client_cone_module(scan, current, &mut result);
        if current != client_id {
            if scan.secret_sources.contains_key(&current) {
                secret_order.push(current);
            }
            if scan.server_only_sources.contains(&current) {
                server_only_order.push(current);
            }
        }
        let excluded = scan
            .excluded_spans
            .get(&current)
            .unwrap_or(scan.empty_spans);
        enqueue_client_cone_edges(
            scan,
            current,
            excluded,
            &mut ConeWalk {
                visited: &mut visited,
                parent: &mut result.parent,
                queue: &mut queue,
                cone_imports: &mut cone_imports,
                suppressed_only: &mut suppressed_only,
            },
        );
    }

    // The names that the cone imports from a module are known only after the
    // whole cone is walked. A suppression is consumed only when it hides the
    // leak that the cone would report: a runnable secret, or the first
    // server-only module.
    let parent = &result.parent;
    let is_hidden = |file_id: FileId, code: &str| {
        suppressed_entry(parent, &suppressed_only, file_id)
            .is_some_and(|importer| is_leak_cause_suppressed(scan, importer, code))
    };
    result.reached_secret = secret_order.into_iter().find_map(|secret_id| {
        let reads = runnable_reads(scan, secret_id, cone_imports.get(&secret_id));
        if reads.is_empty()
            || is_hidden(secret_id, SECRET_LEAK_CATEGORY)
            || is_leak_cause_suppressed(scan, secret_id, SECRET_LEAK_CATEGORY)
        {
            return None;
        }
        Some((secret_id, reads))
    });
    result.reached_server_only = server_only_order
        .into_iter()
        .find(|&server_id| !is_hidden(server_id, SERVER_ONLY_CATEGORY));
    result
}

/// The suppressed importer through which the trace of `file_id` enters a
/// server-only module, or `None` when the trace has no such import. The
/// trace follows the parent chain of the cone walk.
fn suppressed_entry(
    parent: &FxHashMap<FileId, (FileId, Option<u32>)>,
    suppressed_only: &FxHashMap<FileId, FileId>,
    file_id: FileId,
) -> Option<FileId> {
    if suppressed_only.is_empty() {
        return None;
    }
    let mut cursor = file_id;
    loop {
        if let Some(&importer) = suppressed_only.get(&cursor) {
            return Some(importer);
        }
        cursor = parent.get(&cursor)?.0;
    }
}

/// Whether a file-level `security-client-server-leak` suppression in `file_id`
/// hides the leak that this module brings into a client cone: the secret that
/// it reads, or the server-only modules that it imports. The comment then
/// works for every client file that reaches the module, so a shared module
/// needs one comment, not one in each client file.
///
/// This check marks the suppression as used, so call it only when the
/// suppression changes the reported leak. [`has_leak_cause_suppression`]
/// reads the same fact without that mark.
fn is_leak_cause_suppressed(scan: &LeakScanInput<'_>, file_id: FileId, code: &str) -> bool {
    scan.suppressions.is_security_file_suppressed(
        file_id,
        IssueKind::SecurityClientServerLeak,
        code,
    )
}

fn has_leak_cause_suppression(scan: &LeakScanInput<'_>, file_id: FileId, code: &str) -> bool {
    scan.suppressions.has_security_file_suppression(
        file_id,
        IssueKind::SecurityClientServerLeak,
        code,
    )
}

/// The mutable state of one cone walk.
struct ConeWalk<'w> {
    visited: &'w mut FxHashSet<FileId>,
    parent: &'w mut FxHashMap<FileId, (FileId, Option<u32>)>,
    queue: &'w mut VecDeque<FileId>,
    /// For each secret source in the cone, the names that the
    /// cone imports from it.
    cone_imports: &'w mut FxHashMap<FileId, ConeImports>,
    /// Each server-only module that the cone reaches only through imports
    /// from suppressed modules, with the suppressed importer of its trace.
    suppressed_only: &'w mut FxHashMap<FileId, FileId>,
}

fn record_client_cone_module(
    scan: &LeakScanInput<'_>,
    current: FileId,
    result: &mut ClientConeResult,
) {
    if let Some(current_module) = scan.modules_by_id.get(&current)
        && !current_module.dynamic_import_patterns.is_empty()
    {
        result.had_unresolved_edge = true;
    }
}

/// Enqueue the cone edges of `current`. `excluded` holds the import span
/// starts whose edges do not ship to the client: the `next/dynamic
/// ssr:false` imports of `current` (the client-only escape hatch) and, for a
/// React Router route module, the imports of its server-only exports.
fn enqueue_client_cone_edges(
    scan: &LeakScanInput<'_>,
    current: FileId,
    excluded: &FxHashSet<u32>,
    walk: &mut ConeWalk<'_>,
) {
    for (target, all_type_only, span_start, all_client_only) in scan
        .graph
        .outgoing_edge_summaries_with_exclusions(current, excluded)
    {
        if all_type_only {
            continue; // type-only imports are erased at build; cannot leak.
        }
        if all_client_only {
            // Reached only via next/dynamic ssr:false: the sanctioned
            // client-only escape hatch, not a leak edge.
            continue;
        }
        if !scan.framework_roots.is_server_sink(target)
            && scan
                .modules_by_id
                .get(&target)
                .is_some_and(|m| m.directives().iter().any(|d| d == USE_SERVER))
        {
            // A top-level "use server" module: Next.js and RSC bundlers
            // replace client imports with RPC stubs, so the module body and
            // its imports stay on the server. Framework server sinks (such as
            // React Router `.server` modules) still fail the client build.
            continue;
        }
        let suppressed_edge = scan.server_only_sources.contains(&target)
            && has_leak_cause_suppression(scan, current, SERVER_ONLY_CATEGORY);
        if scan.secret_sources.contains_key(&target) {
            walk.cone_imports.entry(target).or_default().add(
                scan.graph
                    .value_import_names_with_exclusions(current, target, excluded),
            );
        }
        if walk.visited.insert(target) {
            walk.parent.insert(target, (current, span_start));
            walk.queue.push_back(target);
            if suppressed_edge {
                walk.suppressed_only.insert(target, current);
            }
        } else if !suppressed_edge
            && walk.suppressed_only.contains_key(&target)
            && !is_cone_ancestor(walk.parent, target, current)
        {
            // An import from an unsuppressed module also reaches the
            // server-only module, so the trace goes through that import.
            walk.parent.insert(target, (current, span_start));
            walk.suppressed_only.remove(&target);
        }
    }
}

/// Whether `ancestor` is `file_id` or on the parent chain of `file_id` in the
/// cone walk. A module that imports itself is its own ancestor, so the walk
/// never makes a module its own parent.
fn is_cone_ancestor(
    parent: &FxHashMap<FileId, (FileId, Option<u32>)>,
    ancestor: FileId,
    file_id: FileId,
) -> bool {
    if file_id == ancestor {
        return true;
    }
    let mut cursor = file_id;
    while let Some(&(prev, _)) = parent.get(&cursor) {
        if prev == ancestor {
            return true;
        }
        cursor = prev;
    }
    false
}

fn find_client_server_leaks(
    sources: &LeakSources<'_>,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> (Vec<SecurityFinding>, LeakScanStats) {
    let mut findings = Vec::new();
    let mut stats = LeakScanStats::default();

    // Per-file set of `next/dynamic(..., { ssr: false })` dynamic-import span
    // starts. The BFS excludes an edge reached ONLY through one of these so a
    // server-only (or secret) module pulled in via the sanctioned client-only
    // escape hatch is not flagged. Empty sets are skipped at the call site.
    let mut excluded_spans: FxHashMap<FileId, FxHashSet<u32>> = sources
        .modules_by_id
        .iter()
        .filter(|(_, m)| !m.client_only_dynamic_import_spans().is_empty())
        .map(|(&id, m)| {
            (
                id,
                m.client_only_dynamic_import_spans()
                    .iter()
                    .copied()
                    .collect(),
            )
        })
        .collect();
    // React Router removes the server-only exports of a route module from the
    // client build wherever the module is imported, so the cone skips their
    // imports at every route module, not only at a root.
    for (file_id, split) in sources.framework_roots.route_splits() {
        excluded_spans
            .entry(file_id)
            .or_default()
            .extend(split.server_only_spans.iter().copied());
    }
    let empty_spans: FxHashSet<u32> = FxHashSet::default();

    let scan = LeakScanInput {
        graph: sources.graph,
        modules_by_id: sources.modules_by_id,
        dynamic_imports_by_id: sources.dynamic_imports_by_id,
        secret_sources: sources.secret_sources,
        read_reaches: sources.read_reaches,
        server_only_sources: sources.server_only_sources,
        framework_roots: sources.framework_roots,
        suppressions,
        line_offsets_by_file,
        excluded_spans: &excluded_spans,
        empty_spans: &empty_spans,
    };

    for node in sources.graph.modules() {
        scan_client_file_for_leaks(&scan, node, &mut findings, &mut stats);
    }

    findings.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.category.cmp(&b.category))
    });
    (findings, stats)
}

/// Shared immutable inputs for the per-client-file leak scan.
struct LeakScanInput<'a> {
    graph: &'a ModuleGraph,
    modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
    dynamic_imports_by_id: &'a DynamicImportsById<'a>,
    secret_sources: &'a SecretSources,
    read_reaches: &'a ReadReaches<'a>,
    server_only_sources: &'a FxHashSet<FileId>,
    framework_roots: &'a FrameworkClientRoots,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    /// Per file, the import span starts whose edges the cone does not follow.
    excluded_spans: &'a FxHashMap<FileId, FxHashSet<u32>>,
    empty_spans: &'a FxHashSet<u32>,
}

/// Emit direct and transitive client-server leak findings for one module when it
/// is a non-suppressed `"use client"` file. Non-client and file-suppressed nodes
/// are skipped. Direct secret / server-only reads and transitive cone reaches
/// each emit at most one finding, never double-flagging the same file.
fn scan_client_file_for_leaks(
    scan: &LeakScanInput<'_>,
    node: &ModuleNode,
    findings: &mut Vec<SecurityFinding>,
    stats: &mut LeakScanStats,
) {
    let Some(module) = scan.modules_by_id.get(&node.file_id) else {
        return;
    };
    let kind = if module.directives().iter().any(|d| d == USE_CLIENT) {
        ClientRootKind::UseClient
    } else if let Some(kind) = scan.framework_roots.root_kind(node.file_id) {
        kind
    } else {
        return;
    };
    stats.client_roots += 1;
    let client_id = node.file_id;
    // A file-level `// fallow-ignore-file security-client-server-leak`
    // (or a blanket file ignore) opts the whole client file out. Routed
    // through the SuppressionContext so the marker is recorded as consumed
    // (otherwise a working suppression would later be flagged stale).
    if scan
        .suppressions
        .is_file_suppressed(client_id, IssueKind::SecurityClientServerLeak)
    {
        return;
    }

    emit_direct_client_file_leaks(scan, client_id, kind, findings);
    emit_transitive_client_file_leaks(scan, client_id, kind, findings, stats);
}

fn emit_direct_client_file_leaks(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
    findings: &mut Vec<SecurityFinding>,
) {
    // Direct case: the client file itself reads a non-public secret. The
    // most direct leak; no import hop needed.
    if scan.secret_sources.contains_key(&client_id)
        && !scan.suppressions.is_security_file_suppressed(
            client_id,
            IssueKind::SecurityClientServerLeak,
            SECRET_LEAK_CATEGORY,
        )
    {
        findings.push(build_direct_finding(scan, client_id, kind));
        // Still count its dynamic-import blind spot below.
    }

    // Direct server-only case: the client file itself IS a server-only sink
    // (imports a server-only package or a server-only next/headers
    // API). The most direct server-only leak; no
    // import hop needed. The transitive server-only emit below is gated so a
    // file that is both a direct AND a transitive sink is flagged once.
    if scan.server_only_sources.contains(&client_id)
        && !scan.suppressions.is_security_file_suppressed(
            client_id,
            IssueKind::SecurityClientServerLeak,
            SERVER_ONLY_CATEGORY,
        )
    {
        findings.push(build_direct_server_only_finding(scan, client_id, kind));
    }
}

fn emit_transitive_client_file_leaks(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
    findings: &mut Vec<SecurityFinding>,
    stats: &mut LeakScanStats,
) {
    // Transitive case: BFS the import cone.
    let cone = walk_client_cone(scan, client_id);

    if cone.had_unresolved_edge {
        stats.client_files_with_unresolved_edges += 1;
    }

    // Only emit a transitive secret finding when the client is not ALREADY
    // flagged by the direct case (avoid double-flagging the same file).
    if let Some((secret_id, reads)) = &cone.reached_secret
        && !scan.secret_sources.contains_key(&client_id)
        && !scan.suppressions.is_security_file_suppressed(
            client_id,
            IssueKind::SecurityClientServerLeak,
            SECRET_LEAK_CATEGORY,
        )
    {
        findings.push(build_leak_finding(
            scan,
            client_id,
            kind,
            (*secret_id, reads),
            &cone.parent,
        ));
    }

    // The server-only sink is a DISTINCT category, independent of the secret
    // case: a client cone can reach BOTH a secret reader and a server-only
    // module, and a reviewer wants to see both. Only emit a transitive
    // server-only finding when the client is not ALREADY flagged by the
    // direct server-only case above (avoid double-flagging the same file).
    if let Some(server_id) = cone.reached_server_only
        && !scan.server_only_sources.contains(&client_id)
        && !scan.suppressions.is_security_file_suppressed(
            client_id,
            IssueKind::SecurityClientServerLeak,
            SERVER_ONLY_CATEGORY,
        )
    {
        findings.push(build_server_only_finding(
            scan,
            client_id,
            kind,
            server_id,
            &cone.parent,
        ));
    }
}

/// Walk the BFS parent map from `sink_id` back to `client_id`, building the
/// shortest-path trace. Each non-terminal hop's line is the import site in that
/// file (where it imports the NEXT hop). The terminal hop points at the first
/// secret read (`SecretSource`) or the first server-only import (`Sink`), and
/// falls back to the module start when the module has neither. Shared by the
/// secret-leak and server-only findings.
fn build_client_server_trace(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    sink_id: FileId,
    parent: &FxHashMap<FileId, (FileId, Option<u32>)>,
    terminal: TerminalHop<'_>,
) -> Vec<TraceHop> {
    let graph = scan.graph;
    let line_offsets_by_file = scan.line_offsets_by_file;
    // Walk parent pointers from the sink back to the client, then reverse.
    let mut chain: Vec<FileId> = vec![sink_id];
    let mut cursor = sink_id;
    while let Some(&(prev, _)) = parent.get(&cursor) {
        chain.push(prev);
        cursor = prev;
        if prev == client_id {
            break;
        }
    }
    chain.reverse();

    let mut trace: Vec<TraceHop> = Vec::with_capacity(chain.len());
    for (idx, &file_id) in chain.iter().enumerate() {
        let Some(&next) = chain.get(idx + 1) else {
            trace.push(terminal_hop(scan, sink_id, terminal));
            continue;
        };
        let role = if idx == 0 {
            TraceHopRole::ClientBoundary
        } else {
            TraceHopRole::Intermediate
        };
        // The line for a non-terminal hop is where it imports the NEXT hop.
        let (line, col) = parent
            .get(&next)
            .and_then(|&(_, span)| span)
            .map_or((1, 0), |s| {
                byte_offset_to_line_col(line_offsets_by_file, file_id, s)
            });
        trace.push(TraceHop {
            path: graph.modules()[file_id.0 as usize].path.clone(),
            line,
            col,
            role,
            secret_reads: Vec::new(),
        });
    }
    trace
}

/// The last hop of a transitive trace.
#[derive(Clone, Copy)]
enum TerminalHop<'r> {
    /// The module that reads the secret, with the reads that the cone runs.
    SecretSource(&'r [EnvRead]),
    /// The module that imports the server-only code.
    ServerOnly,
}

/// The last hop of a transitive trace: the module that reads the secret or
/// imports the server-only code.
fn terminal_hop(scan: &LeakScanInput<'_>, sink_id: FileId, terminal: TerminalHop<'_>) -> TraceHop {
    if let TerminalHop::SecretSource(reads) = terminal {
        return secret_source_hop(scan.graph, sink_id, reads, scan.line_offsets_by_file);
    }
    let ServerOnlySite { line, col, .. } = server_only_site(scan, sink_id);
    TraceHop {
        path: scan.graph.modules()[sink_id.0 as usize].path.clone(),
        line,
        col,
        role: TraceHopRole::Sink,
        secret_reads: Vec::new(),
    }
}

/// Reconstruct the shortest path `client -> ... -> secret` from the BFS parent
/// map and build the finding. Each non-terminal hop's line is the import site in
/// that file (where it imports the next hop); the secret-source hop points at
/// the first secret read.
fn build_leak_finding(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
    (secret_id, reads): (FileId, &[EnvRead]),
    parent: &FxHashMap<FileId, (FileId, Option<u32>)>,
) -> SecurityFinding {
    let trace = build_client_server_trace(
        scan,
        client_id,
        secret_id,
        parent,
        TerminalHop::SecretSource(reads),
    );

    let anchor = &trace[0];
    let var_list = secret_names(reads);
    let vars = var_list.join(", ");
    let word = secret_word(var_list.len());
    // Do NOT embed the secret file path in the message: the SecretSource trace
    // hop already names it (and is root-relativized by the CLI before display),
    // so embedding the absolute path here would leak it past relativization and
    // make output environment-dependent.
    let subject = kind.subject();
    let evidence = format!(
        "{subject} transitively imports a module that reads non-public \
         env {word}: {vars} (see the secret-source hop in the trace). Candidate for \
         verification: confirm the secret value actually reaches client-bundled code."
    );

    // The client-server-leak rule is graph-structural, not catalogue-driven:
    // no source kind, no callee, no CWE. The candidate's sink slot anchors on
    // the client boundary file; the boundary slot is filled by the ranking pass.
    let candidate = client_leak_candidate(
        anchor.path.clone(),
        anchor.line,
        anchor.col,
        Some(SECRET_LEAK_CATEGORY.to_owned()),
        None,
    );

    let mut finding = build_client_server_leak_finding(evidence, trace, candidate);
    finding.stable_id_input = Some(SecurityStableIdInput::SecretReads(var_list));
    finding
}

/// Build a finding for the SERVER-ONLY sink: a `"use client"` file whose
/// transitive import cone (static and dynamic) reaches a server-only module
/// (one importing a server-only package or API). Same rule, same suppress
/// kind, same `SecurityFinding` shape as the secret leak; distinguished by
/// `category: Some("server-only-import")` so consumers can tell the two apart.
/// The terminal trace hop carries the `Sink` role (the server-only module is the
/// sink of this candidate).
fn build_server_only_finding(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
    server_id: FileId,
    parent: &FxHashMap<FileId, (FileId, Option<u32>)>,
) -> SecurityFinding {
    let trace =
        build_client_server_trace(scan, client_id, server_id, parent, TerminalHop::ServerOnly);

    let anchor = &trace[0];
    // Do NOT embed the server module path in the message: the Sink trace hop
    // already names it (root-relativized by the CLI before display), so embedding
    // the absolute path here would leak it past relativization and make output
    // environment-dependent.
    let subject = kind.subject();
    let is_framework_sink = scan.framework_roots.is_server_sink(server_id);
    // A React Router `.server` module is a sink by its file name, so a
    // server-only import inside it is not the reason for the candidate.
    let specifier = if is_framework_sink {
        None
    } else {
        server_only_site(scan, server_id).specifier
    };
    // The advice follows the origin of the sink. React Router has no
    // `next/dynamic`, Server Actions or "use server" modules, so a `.server`
    // sink gets React Router advice. The shared phrase lets the `Next:` step
    // pick the same advice.
    let evidence = if is_framework_sink {
        let phrase = fallow_types::security_next_step::REACT_ROUTER_SERVER_SINK;
        format!(
            "{subject} transitively {phrase} (see the sink hop in the trace). React Router \
             fails the client build for this import. Candidate for verification: confirm \
             that client code reaches the import and that the import is not type-only."
        )
    } else {
        let imported = specifier.unwrap_or(
            "server-only code such as server-only, next/headers, next/server, or \
             node:fs / node:child_process",
        );
        format!(
            "{subject} transitively imports a SERVER-ONLY module \
             (it imports {imported}; see the sink hop in the trace). Candidate for \
             verification: confirm whether this server-only code is meant to run on the client. \
             If it is pulled in only through next/dynamic(..., {{ ssr: false }}), it is the \
             sanctioned client-only escape hatch and is a false positive. fallow excludes \
             modules with a top-level \"use server\" directive because the bundler replaces \
             client imports of Server Actions with RPC stubs."
        )
    };

    let candidate = client_leak_candidate(
        anchor.path.clone(),
        anchor.line,
        anchor.col,
        Some(SERVER_ONLY_CATEGORY.to_owned()),
        specifier.map(str::to_owned),
    );

    build_client_server_leak_finding(evidence, trace, candidate)
}

/// Build the candidate record for a `client-server-leak` finding. These findings
/// carry no source kind (graph-structural, not source-to-sink). The sink slot
/// anchors on the client boundary file, and `category` mirrors the top-level
/// `category` of the finding. `callee` is the server-only import specifier of a
/// `server-only-import` finding, so a consumer can name the module without a
/// parse of the source. The boundary slot starts at its default and is filled
/// by the post-detection ranking pass.
fn client_leak_candidate(
    path: std::path::PathBuf,
    line: u32,
    col: u32,
    category: Option<String>,
    callee: Option<String>,
) -> SecurityCandidate {
    SecurityCandidate {
        source_kind: None,
        sink: SecurityCandidateSink {
            path,
            line,
            col,
            category,
            cwe: None,
            callee,
            url_shape: None,
            imported_callee: None,
        },
        boundary: SecurityCandidateBoundary::default(),
        network: None,
    }
}

/// Build a finding for the direct case: a `"use client"` file that itself reads
/// a non-public secret. Trace is a single hop on the client file, which is both
/// the boundary and the secret source. The finding points at the first read.
fn build_direct_finding(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
) -> SecurityFinding {
    let reads = scan
        .secret_sources
        .get(&client_id)
        .map_or(&[][..], Vec::as_slice);
    let var_list = secret_names(reads);
    let vars = var_list.join(", ");
    let word = secret_word(var_list.len());
    let subject = kind.subject();
    let evidence = format!(
        "{subject} directly reads non-public env {word}: {vars}. \
         Candidate for verification: confirm the secret value actually reaches client-bundled \
         code (it may be guarded, server-only, or build-time-stripped)."
    );
    let hop = secret_source_hop(scan.graph, client_id, reads, scan.line_offsets_by_file);
    let candidate = client_leak_candidate(
        hop.path.clone(),
        hop.line,
        hop.col,
        Some(SECRET_LEAK_CATEGORY.to_owned()),
        None,
    );
    let mut finding = build_client_server_leak_finding(evidence, vec![hop], candidate);
    finding.stable_id_input = Some(SecurityStableIdInput::SecretReads(var_list));
    finding
}

/// Build a finding for the direct SERVER-ONLY case: a `"use client"` file that is
/// itself a server-only sink (imports a server-only package or a server-only
/// `next/headers` API). No import hop is needed,
/// so the trace is a single self-hop on the client file, which is both the client
/// boundary and the server-only sink. Mirrors [`build_direct_finding`] for the
/// secret case; distinguished by `category: Some("server-only-import")`. The
/// finding points at the first server-only import.
fn build_direct_server_only_finding(
    scan: &LeakScanInput<'_>,
    client_id: FileId,
    kind: ClientRootKind,
) -> SecurityFinding {
    let path = scan.graph.modules()[client_id.0 as usize].path.clone();
    let ServerOnlySite {
        line,
        col,
        specifier,
    } = server_only_site(scan, client_id);
    let subject = kind.subject();
    let imported = specifier.map_or_else(
        || {
            " (server-only code such as server-only, next/headers, next/server, or \
             node:fs / node:child_process)"
                .to_owned()
        },
        |specifier| format!(": {specifier}"),
    );
    let evidence = format!(
        "{subject} directly imports SERVER-ONLY code{imported}. Candidate for verification: \
         confirm whether this server-only code is meant to run on the client."
    );
    let candidate = client_leak_candidate(
        path.clone(),
        line,
        col,
        Some(SERVER_ONLY_CATEGORY.to_owned()),
        specifier.map(str::to_owned),
    );
    let trace = vec![TraceHop {
        path,
        line,
        col,
        role: TraceHopRole::Sink,
        secret_reads: Vec::new(),
    }];
    build_client_server_leak_finding(evidence, trace, candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_env_vars_are_not_secrets() {
        assert!(is_public_env_var("NODE_ENV"));
        assert!(is_public_env_var("NEXT_PUBLIC_API_URL"));
        assert!(is_public_env_var("VITE_TITLE"));
        assert!(is_public_env_var("PUBLIC_SITE_NAME"));
        assert!(is_public_env_var("EXPO_PUBLIC_KEY"));
    }

    #[test]
    fn real_secrets_are_not_public() {
        assert!(!is_public_env_var("DATABASE_URL"));
        assert!(!is_public_env_var("STRIPE_SECRET_KEY"));
        assert!(!is_public_env_var("SESSION_SECRET"));
        // A var that merely contains a public token mid-name is still a secret.
        assert!(!is_public_env_var("MY_NEXT_PUBLIC_FAKE"));
    }

    #[test]
    fn import_source_matches_node_prefix() {
        assert!(import_source_matches("node:child_process", "child_process"));
        assert!(import_source_matches("child_process", "node:child_process"));
        assert!(!import_source_matches("child_process", "node:vm"));
    }

    #[test]
    fn import_source_matches_package_subpath() {
        assert!(import_source_matches("mysql2/promise", "mysql2"));
        assert!(import_source_matches("@scope/pkg/subpath", "@scope/pkg"));
        assert!(!import_source_matches("mysql2-promise", "mysql2"));
    }
}
