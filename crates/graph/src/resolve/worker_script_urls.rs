//! Edges for the string URL of a worker script.
//!
//! A browser resolves the URL of `new Worker("worker.js")` against the URL of
//! the document, not of the script that holds the call. So this pass resolves
//! the URL from each HTML document that runs the module: a document that
//! loads it through a `<script src>`, a `modulepreload` link, an inline
//! script or a chain of static imports. One script can serve documents in
//! different directories, so each document that resolves the URL adds an
//! edge.
//!
//! A framework can render the document, so no HTML file is known. It can also
//! serve the script from a public directory (`/sw.js` is `public/sw.js`).
//! So this pass also looks in the public directory of each app that runs the
//! module. The URL of a `navigator.serviceWorker.register` call resolves in
//! the same way.
//!
//! The edges credit the worker file and no export, and load the target out
//! of thread. A URL that resolves to no project file adds no edge and no
//! `unresolved-import`: the file can be a build output or a server route.
//!
//! Two limits keep the pass simple. A `<base href>` element of a document is
//! not read, so the base is the directory of the document. A document that no
//! entry reaches still counts as a base, because reachability is not known
//! at resolve time. Both limits can only credit a file too many.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::discover::FileId;
use fallow_types::extract::{
    ImportInfo, ImportedName, SemanticFact, StyleImport, WorkerScriptUrlFact,
};
use oxc_span::Span;

use super::root_relative::{nearest_package_dir, resolve_public_dir_file};
use super::specifier::resolve_import_specifier;
use super::static_dirs::{
    resolve_through_app_mounts, resolve_through_mounts, static_mount_url_path,
};
use super::types::{ResolveContext, ResolveResult, ResolvedImport, ResolvedModule};

/// Add an edge for each worker script URL that resolves from a document that
/// runs the module, or from a public directory.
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
    let mut app_dirs = AppDirs::default();
    let mut edges_of_module: Vec<(usize, Vec<ResolvedImport>)> = Vec::new();
    for index in worker_modules {
        let module = &resolved[index];
        let runners = modules_that_run(index, resolved, &importers);
        let apps = apps_that_run(ctx, resolved, &importers, &runners, &mut app_dirs);

        let mut edges: Vec<ResolvedImport> = Vec::new();
        for url in worker_script_urls(module) {
            for target in url_targets(ctx, &apps, &url.source) {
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
        edges_of_module.push((index, edges));
    }
    for (index, edges) in edges_of_module {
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

/// The modules that load each project file at run time: through an `import`
/// declaration, a re-export, a `<script src>`, a `modulepreload` link or an
/// import of an inline script. Each importer is a module index, in index
/// order.
///
/// A dynamic `import()` is left out: it can also be a `new URL()` edge of a
/// worker, and a worker runs in its own context with its own base URL.
fn static_importers(resolved: &[ResolvedModule]) -> FxHashMap<FileId, Vec<usize>> {
    let mut importers: FxHashMap<FileId, Vec<usize>> = FxHashMap::default();
    for (index, module) in resolved.iter().enumerate() {
        let imports = module
            .resolved_imports
            .iter()
            .filter(|import| !import.info.is_type_only)
            .map(|import| &import.target);
        let re_exports = module
            .re_exports
            .iter()
            .filter(|re_export| !re_export.info.is_type_only)
            .map(|re_export| &re_export.target);
        for target in imports.chain(re_exports) {
            if let Some(target_id) = target.internal_file_id() {
                let list = importers.entry(target_id).or_default();
                if list.last() != Some(&index) {
                    list.push(index);
                }
            }
        }
    }
    importers
}

/// The app directory of each source directory. Many modules share a directory,
/// and the package lookup reads the disk.
type AppDirs<'a> = FxHashMap<&'a Path, &'a Path>;

/// The runners of one package.
#[derive(Default)]
struct PackageRunners<'a> {
    documents: Vec<&'a Path>,
    /// Whether one runner has no runtime importer, so it starts a page itself.
    has_entry: bool,
    /// Whether another package imports one of the runners.
    is_imported: bool,
}

/// The apps among the packages that hold one of the `runners`: the directory
/// of the nearest `package.json`, else the project root, with the HTML
/// documents among the runners of that app.
///
/// A library that only other packages run serves no page, so its own `public/`
/// directory is no base. When packages import each other in a cycle, no package
/// is an app by that rule, and each of them counts.
fn apps_that_run<'a>(
    ctx: &'a ResolveContext<'_>,
    resolved: &'a [ResolvedModule],
    importers: &FxHashMap<FileId, Vec<usize>>,
    runners: &[usize],
    app_dirs: &mut AppDirs<'a>,
) -> BTreeMap<&'a Path, Vec<&'a Path>> {
    let mut app_dir_of = |index: usize| {
        let path = resolved[index].path.as_path();
        let dir = path.parent().unwrap_or(ctx.root);
        *app_dirs
            .entry(dir)
            .or_insert_with(|| nearest_package_dir(ctx.root, dir).unwrap_or(ctx.root))
    };
    let mut packages: BTreeMap<&Path, PackageRunners<'_>> = BTreeMap::new();
    for &runner in runners {
        let module = &resolved[runner];
        let app_dir = app_dir_of(runner);
        let package = packages.entry(app_dir).or_default();
        if is_html_document(&module.path) {
            package.documents.push(&module.path);
            continue;
        }
        let sources = importers
            .get(&module.file_id)
            .map_or(&[][..], Vec::as_slice);
        package.has_entry |= sources.is_empty();
        package.is_imported |= sources.iter().any(|&source| app_dir_of(source) != app_dir);
    }
    let is_app = |package: &PackageRunners<'_>| {
        !package.documents.is_empty() || package.has_entry || !package.is_imported
    };
    let has_app = packages.values().any(is_app);
    packages
        .into_iter()
        .filter(|(_, package)| !has_app || is_app(package))
        .map(|(app_dir, package)| (app_dir, package.documents))
        .collect()
}

/// The files that `url` names in the `apps`. Each app resolves the URL on its
/// own: from its documents, or in its public directory and the static
/// directories of its framework when no document of the app is known. When no
/// app has the file, the public directory of the project root and the static
/// directories of each framework are tried.
fn url_targets(
    ctx: &ResolveContext<'_>,
    apps: &BTreeMap<&Path, Vec<&Path>>,
    url: &str,
) -> Vec<ResolveResult> {
    let mut targets: Vec<ResolveResult> = Vec::new();
    for (app_dir, documents) in apps {
        if documents.is_empty() {
            targets.extend(resolve_public_dir_file(ctx, app_dir, url).or_else(|| {
                resolve_through_app_mounts(ctx, app_dir, &static_mount_url_path(url)?)
            }));
        }
        targets.extend(
            documents
                .iter()
                .filter_map(|document| document_target(ctx, app_dir, document, url)),
        );
    }
    // A relative URL of a known document names no other file.
    let has_base = url.starts_with('/') || apps.values().all(Vec::is_empty);
    if targets.is_empty() && has_base {
        targets.extend(resolve_public_dir_file(ctx, ctx.root, url).or_else(|| {
            let url_path = static_mount_url_path(url)?;
            resolve_through_mounts(ctx, ctx.framework_static_dir_mappings, &url_path)
        }));
    }
    targets
}

/// The file that `url` names when the page `document` runs the script: a file
/// next to the page, or a file of a public directory. The root of the site is
/// a directory between the page and `app_dir`, and its `public/` directory
/// serves files at the same URL path as the page.
fn document_target(
    ctx: &ResolveContext<'_>,
    app_dir: &Path,
    document: &Path,
    url: &str,
) -> Option<ResolveResult> {
    let source = resolve_import_specifier(ctx, document, url, StyleImport::None);
    if source.internal_file_id().is_some() {
        return Some(source);
    }
    let page_dir = document.parent()?;
    page_dir
        .ancestors()
        .take_while(|site_root| site_root.starts_with(app_dir))
        .find_map(|site_root| {
            if url.starts_with('/') {
                return resolve_public_dir_file(ctx, site_root, url);
            }
            let page_path = page_dir.strip_prefix(site_root).ok()?;
            resolve_public_dir_file(ctx, site_root, &site_path(page_path, url)?)
        })
}

/// The site path of the relative `url` on a page in the directory `page_path`.
/// `None` when the URL goes above the root of the site, so the root is a
/// directory further up.
fn site_path(page_path: &Path, url: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in page_path.iter().map(OsStr::to_str) {
        segments.push(segment?);
    }
    for segment in url.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            name => segments.push(name),
        }
    }
    Some(segments.join("/"))
}

/// The module at `start` and each module that reaches it through static
/// imports and re-exports, sorted by index. The walk stops at an HTML document,
/// because a document runs in its own browsing context.
fn modules_that_run(
    start: usize,
    resolved: &[ResolvedModule],
    importers: &FxHashMap<FileId, Vec<usize>>,
) -> Vec<usize> {
    let mut runners = Vec::new();
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut stack = vec![start];
    seen.insert(start);
    while let Some(index) = stack.pop() {
        let module = &resolved[index];
        runners.push(index);
        if is_html_document(&module.path) {
            continue;
        }
        for &importer in importers.get(&module.file_id).into_iter().flatten() {
            if seen.insert(importer) {
                stack.push(importer);
            }
        }
    }
    runners.sort_unstable();
    runners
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
fn worker_edge(url: &WorkerScriptUrlFact, target: ResolveResult) -> ResolvedImport {
    let span = Span::new(url.span_start, url.span_end);
    ResolvedImport {
        info: ImportInfo::new(url.source.clone(), ImportedName::SideEffect, String::new())
            .with_spans(span, span, span),
        target,
    }
}
