//! Edges for the string URL of a worker script.
//!
//! A browser resolves the URL of `new Worker("worker.js")` against the URL of
//! the document, not of the script that holds the call. So this pass resolves
//! the URL from each HTML document that runs the module: a document that
//! loads it through a `<script src>`, a `modulepreload` link, an inline
//! script or a chain of static imports. One script can serve documents in
//! different directories, so each document that resolves the URL adds an
//! edge. A module that no known document runs gets no edge, because its base
//! URL is unknown.
//!
//! The edges credit the worker file and no export, and load the target out
//! of thread. A URL that resolves to no project file adds no edge and no
//! `unresolved-import`: the file can be a build output or a server route.
//!
//! Two limits keep the pass simple. A `<base href>` element of a document is
//! not read, so the base is the directory of the document. A document that no
//! entry reaches still counts as a base, because reachability is not known
//! at resolve time. Both limits can only credit a file too many.

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ImportedName, SemanticFact, WorkerScriptUrlFact};
use oxc_span::Span;

use super::specifier::resolve_import_specifier;
use super::types::{ResolveContext, ResolvedImport, ResolvedModule};

/// Add an edge for each worker script URL of each module that a known HTML
/// document runs.
pub(super) fn synthesize_worker_script_url_edges(
    resolved: &mut [ResolvedModule],
    ctx: &ResolveContext<'_>,
) {
    let worker_modules: Vec<usize> = resolved
        .iter()
        .enumerate()
        .filter(|(_, module)| worker_script_urls(module).next().is_some())
        .map(|(index, _)| index)
        .collect();
    if worker_modules.is_empty() {
        return;
    }

    let importers = static_importers(resolved);
    for index in worker_modules {
        let module = &resolved[index];
        let bases = documents_that_run(index, resolved, &importers);
        if bases.is_empty() {
            continue;
        }

        let mut edges: Vec<ResolvedImport> = Vec::new();
        for url in worker_script_urls(module) {
            for &base in &bases {
                let document = resolved[base].path.as_path();
                let target = resolve_import_specifier(ctx, document, &url.source, false);
                let Some(target_id) = target.internal_file_id() else {
                    continue;
                };
                let already_credited = edges.iter().any(|edge| {
                    edge.target.internal_file_id() == Some(target_id)
                        && edge.info.span.start == url.span_start
                });
                if already_credited || target_id == module.file_id {
                    continue;
                }
                edges.push(worker_edge(url, target));
            }
        }
        resolved[index].resolved_dynamic_imports.extend(edges);
    }
}

/// The worker script URLs of a module.
fn worker_script_urls(module: &ResolvedModule) -> impl Iterator<Item = &WorkerScriptUrlFact> {
    module.semantic_facts.iter().filter_map(|fact| match fact {
        SemanticFact::WorkerScriptUrl(url) => Some(url),
        _ => None,
    })
}

/// The modules that statically import each project file: through an
/// `import` declaration, a `<script src>`, a `modulepreload` link or an import
/// of an inline script. Each importer is a module index, in index order.
///
/// A dynamic `import()` is left out: it can also be a `new URL()` edge of a
/// worker, and a worker runs in its own context with its own base URL.
fn static_importers(resolved: &[ResolvedModule]) -> FxHashMap<FileId, Vec<usize>> {
    let mut importers: FxHashMap<FileId, Vec<usize>> = FxHashMap::default();
    for (index, module) in resolved.iter().enumerate() {
        for import in &module.resolved_imports {
            if let Some(target_id) = import.target.internal_file_id() {
                let list = importers.entry(target_id).or_default();
                if list.last() != Some(&index) {
                    list.push(index);
                }
            }
        }
    }
    importers
}

/// The HTML documents that run the module at `start`, sorted by index: the
/// module itself when it is a document, and each document that reaches the
/// module through static imports. The walk stops at a document, because a
/// document runs in its own browsing context.
fn documents_that_run(
    start: usize,
    resolved: &[ResolvedModule],
    importers: &FxHashMap<FileId, Vec<usize>>,
) -> Vec<usize> {
    let mut documents = Vec::new();
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut stack = vec![start];
    seen.insert(start);
    while let Some(index) = stack.pop() {
        let module = &resolved[index];
        if is_html_document(&module.path) {
            documents.push(index);
            continue;
        }
        for &importer in importers.get(&module.file_id).into_iter().flatten() {
            if seen.insert(importer) {
                stack.push(importer);
            }
        }
    }
    documents.sort_unstable();
    documents
}

/// `true` for an HTML document. A browser loads such a file as a page, so
/// its URL is the base URL of the scripts that it runs.
fn is_html_document(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "html")
}

/// A side-effect edge to a worker file, at the span of the URL literal. The
/// extractor records an out-of-thread load kind for that span.
fn worker_edge(url: &WorkerScriptUrlFact, target: super::ResolveResult) -> ResolvedImport {
    let span = Span::new(url.span_start, url.span_end);
    ResolvedImport {
        info: ImportInfo {
            source: url.source.clone(),
            imported_name: ImportedName::SideEffect,
            local_name: String::new(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span,
            source_span: span,
            statement_span: span,
        },
        target,
    }
}
