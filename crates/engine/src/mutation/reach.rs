//! The files that a test file, a runner setup file or a runner config module
//! reaches through static imports. The result cache of a mutation run keys
//! on their content.
//!
//! The traversal follows each graph edge and ignores `vi.mock`. The result is
//! a superset of the files that a test loads, so a change to a replaced
//! module also changes the key. Dynamic imports that the graph does not
//! resolve, and files that a test reads, are not in the result.
//!
//! The result also holds each file inside the project that a reached module
//! imports but that has no graph node, for example a JSON file. Such a file
//! is an external file: the traversal does not continue from it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_types::discover::FileId;
use rustc_hash::FxHashMap;

use super::RUNNER_CONFIG_MODULES;
use crate::graph::{ImportedSymbolRef, ModuleGraph};
use crate::module_graph::relative_key_path;
use crate::source::ModuleInfo;

/// The reach of the test files of a plan. Each test file maps to indices
/// into one shared, sorted file list, so a large project does not repeat
/// each path for each test file.
#[derive(Debug, Default)]
pub(super) struct TestReach {
    pub(super) files: Vec<String>,
    pub(super) reach: BTreeMap<String, Vec<u32>>,
    /// The external files of `files`, sorted.
    pub(super) external: Vec<String>,
}

/// A sorted list of reached files, and the external files of the list.
#[derive(Debug, Default)]
pub(super) struct ReachedFiles {
    pub(super) files: Vec<String>,
    pub(super) external: Vec<String>,
}

/// The root-relative path of each external file that the modules at
/// `indices` import. See [`key_path`] for the files that count;
/// `canonical_root` holds the canonical root once it is needed.
fn external_files(
    graph: &ModuleGraph,
    root: &Path,
    canonical_root: &std::cell::OnceCell<Option<PathBuf>>,
    indices: &[usize],
) -> BTreeSet<String> {
    indices
        .iter()
        .flat_map(|&index| {
            graph.external_files_of(FileId(u32::try_from(index).unwrap_or(u32::MAX)))
        })
        .filter_map(|path| {
            key_path(path, root, || {
                canonical_root
                    .get_or_init(|| dunce::canonicalize(root).ok())
                    .as_deref()
            })
        })
        .collect()
}

/// The root-relative path of the external file `path`, or `None` for a file
/// outside `root` or below `node_modules`. The resolver can spell a path
/// with the canonical root, so the root that `canonical` gives counts too.
fn key_path<'a>(
    path: &Path,
    root: &Path,
    canonical: impl FnOnce() -> Option<&'a Path>,
) -> Option<String> {
    let relative = path
        .strip_prefix(root)
        .ok()
        .or_else(|| canonical().and_then(|canonical| path.strip_prefix(canonical).ok()))?;
    let inside = relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(name) if name != "node_modules"));
    (inside && !relative.as_os_str().is_empty())
        .then(|| relative.to_string_lossy().replace('\\', "/"))
}

/// The root-relative paths of the graph modules at `indices` and their
/// external files, sorted.
fn with_external_files(graph: &ModuleGraph, root: &Path, indices: &[usize]) -> ReachedFiles {
    let external = external_files(graph, root, &std::cell::OnceCell::new(), indices);
    let mut files: BTreeSet<String> = indices
        .iter()
        .filter_map(|&index| graph.modules().get(index))
        .map(|node| relative_key_path(&node.path, root))
        .collect();
    files.extend(external.iter().cloned());
    ReachedFiles {
        files: files.into_iter().collect(),
        external: external.into_iter().collect(),
    }
}

/// The graph indices that `starts` reach, including `starts`. `seen` must
/// have one `false` slot for each module, and is `false` again on return.
fn reached(graph: &ModuleGraph, starts: &[FileId], seen: &mut [bool]) -> Vec<usize> {
    reached_through(starts, seen, |file| graph.edges_for(file))
}

/// The graph indices that `starts` reach through the targets that `edges`
/// gives for each file, including `starts`. See [`reached`] for `seen`.
pub(super) fn reached_through(
    starts: &[FileId],
    seen: &mut [bool],
    edges: impl Fn(FileId) -> Vec<FileId>,
) -> Vec<usize> {
    let mut visited: Vec<usize> = Vec::new();
    for &start in starts {
        let index = start.0 as usize;
        if index < seen.len() && !seen[index] {
            seen[index] = true;
            visited.push(index);
        }
    }
    let mut next = 0;
    while next < visited.len() {
        let file = FileId(u32::try_from(visited[next]).unwrap_or(u32::MAX));
        next += 1;
        for target in edges(file) {
            let index = target.0 as usize;
            if index < seen.len() && !seen[index] {
                seen[index] = true;
                visited.push(index);
            }
        }
    }
    for &index in &visited {
        seen[index] = false;
    }
    visited
}

/// The root-relative path of each graph module, by graph index.
fn relative_paths(graph: &ModuleGraph, root: &Path) -> Vec<String> {
    graph
        .modules()
        .iter()
        .map(|node| relative_key_path(&node.path, root))
        .collect()
}

/// The reach of each test file of `test_files`, without the test file. The
/// reach of a test file includes the reach of its child roots.
pub(super) fn test_reach(
    graph: &ModuleGraph,
    root: &Path,
    test_files: &[String],
    child_roots: &FxHashMap<FileId, Vec<FileId>>,
) -> TestReach {
    if test_files.is_empty() {
        return TestReach::default();
    }
    let paths = relative_paths(graph, root);
    let wanted: BTreeSet<&str> = test_files.iter().map(String::as_str).collect();
    let ids: FxHashMap<&str, usize> = paths
        .iter()
        .enumerate()
        .filter(|(_, path)| wanted.contains(path.as_str()))
        .map(|(index, path)| (path.as_str(), index))
        .collect();
    let mut seen = vec![false; graph.module_count()];
    let canonical_root = std::cell::OnceCell::new();
    let per_test: Vec<(&String, Vec<usize>, BTreeSet<String>)> = test_files
        .iter()
        .map(|test| {
            let Some(&index) = ids.get(test.as_str()) else {
                return (test, Vec::new(), BTreeSet::new());
            };
            let start = FileId(u32::try_from(index).unwrap_or(u32::MAX));
            let mut starts = vec![start];
            starts.extend(child_roots.get(&start).into_iter().flatten().copied());
            let mut reach = reached(graph, &starts, &mut seen);
            let external = external_files(graph, root, &canonical_root, &reach);
            reach.retain(|&other| other != index);
            (test, reach, external)
        })
        .collect();
    let external: BTreeSet<&str> = per_test
        .iter()
        .flat_map(|(_, _, external)| external.iter().map(String::as_str))
        .collect();
    let union: BTreeSet<&str> = per_test
        .iter()
        .flat_map(|(_, reach, _)| reach.iter().map(|&index| paths[index].as_str()))
        .chain(external.iter().copied())
        .collect();
    let files: Vec<String> = union.iter().map(|&path| path.to_owned()).collect();
    let position: FxHashMap<&str, u32> = union
        .iter()
        .enumerate()
        .map(|(position, &path)| (path, u32::try_from(position).unwrap_or(u32::MAX)))
        .collect();
    let reach = per_test
        .iter()
        .map(|(test, indices, external)| {
            let mut positions: Vec<u32> = indices
                .iter()
                .map(|&index| paths[index].as_str())
                .chain(external.iter().map(String::as_str))
                .filter_map(|path| position.get(path).copied())
                .collect();
            positions.sort_unstable();
            positions.dedup();
            ((*test).clone(), positions)
        })
        .collect();
    TestReach {
        files,
        reach,
        external: external.into_iter().map(str::to_owned).collect(),
    }
}

/// The graph file of a setup path: the same path, or the same path with a
/// source extension.
fn setup_module(graph: &ModuleGraph, resolved: &Path) -> Option<FileId> {
    graph
        .modules()
        .iter()
        .find(|node| node.path == resolved || node.path.with_extension("") == resolved)
        .map(|node| node.file_id)
}

/// The graph files of the runner config modules at `root`, plus an explicit
/// `extra_config` path when set.
fn config_modules(graph: &ModuleGraph, root: &Path, extra_config: Option<&str>) -> Vec<FileId> {
    let mut configs: Vec<PathBuf> = RUNNER_CONFIG_MODULES
        .iter()
        .map(|name| root.join(name))
        .collect();
    if let Some(extra) = extra_config {
        configs.push(root.join(extra));
    }
    graph
        .modules()
        .iter()
        .filter(|node| configs.contains(&node.path))
        .map(|node| node.file_id)
        .collect()
}

/// Extensions tried when resolving a relative specifier of a config file
/// outside the module graph.
const CONFIG_EXTENSIONS: [&str; 9] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "json"];

/// Script extensions parsed for transitive imports outside the module graph.
const CONFIG_SCRIPT_EXTENSIONS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Resolves a path on disk, trying direct match, JS-to-TS extension swaps,
/// appended source/JSON extensions, and directory `index.*` files.
fn resolve_file_path(base: &Path) -> Option<PathBuf> {
    if base.is_file() {
        return Some(base.to_path_buf());
    }
    if let Some(ext) = base.extension().and_then(|e| e.to_str()) {
        let alts: &[&str] = match ext {
            "js" => &["ts", "tsx"],
            "jsx" => &["tsx"],
            "mjs" => &["mts"],
            "cjs" => &["cts"],
            _ => &[],
        };
        for alt in alts {
            let candidate = base.with_extension(alt);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for ext in CONFIG_EXTENSIONS {
        let mut os = base.as_os_str().to_os_string();
        os.push(".");
        os.push(ext);
        let candidate = PathBuf::from(os);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    for ext in CONFIG_EXTENSIONS {
        let candidate = base.join(format!("index.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Resolves a relative specifier (`./` or `../`) from `parent` on disk.
fn resolve_relative_file(parent: &Path, specifier: &str) -> Option<PathBuf> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let clean = specifier.split(['?', '#']).next()?;
    resolve_file_path(&parent.join(clean))
}

/// Extracts relative specifiers from a script file outside the graph.
/// Keeps all static imports and re-exports (including inline `type`
/// specifiers, which can still load the module under `verbatimModuleSyntax`).
fn ungraphed_specifiers(file: &Path) -> Vec<String> {
    let is_script = file
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| CONFIG_SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
    if !is_script {
        return Vec::new();
    }
    let Ok(source) = fallow_io::read_guard::read_regular_text(file) else {
        return Vec::new();
    };
    let module = fallow_extract::parse_source_to_module(FileId(0), file, &source, 0, false);
    module
        .imports
        .into_iter()
        .map(|imp| imp.source)
        .chain(module.re_exports.into_iter().map(|re| re.source))
        .chain(module.dynamic_imports.into_iter().map(|imp| imp.source))
        .chain(module.require_calls.into_iter().map(|req| req.source))
        .collect()
}

/// Walks relative imports of config files that are outside `graph` (for
/// example a `--runner-config` path excluded from discovery, or an excluded
/// helper that a config imports). Returns the root-relative paths of those
/// ungraphed files and any in-graph `FileId`s that they import.
fn walk_ungraphed_config(
    graph: &ModuleGraph,
    root: &Path,
    seeds: impl IntoIterator<Item = String>,
) -> (Vec<FileId>, Vec<String>) {
    let graph_paths: FxHashMap<&Path, FileId> = graph
        .modules()
        .iter()
        .map(|node| (node.path.as_path(), node.file_id))
        .collect();
    let canonical_root = std::cell::OnceCell::new();
    let mut visited = rustc_hash::FxHashSet::default();
    let mut stack: Vec<PathBuf> = Vec::new();
    let mut found_graph = Vec::new();
    let mut found_files = BTreeSet::new();

    for rel in seeds {
        let path = root.join(&rel);
        if let Some(&id) = graph_paths.get(path.as_path()) {
            found_graph.push(id);
            continue;
        }
        found_files.insert(rel);
        if path.is_file() && visited.insert(path.clone()) {
            stack.push(path);
        }
    }

    while let Some(file) = stack.pop() {
        let Some(parent) = file.parent() else {
            continue;
        };
        for specifier in ungraphed_specifiers(&file) {
            let Some(resolved) = resolve_relative_file(parent, &specifier) else {
                continue;
            };
            let canonical = dunce::canonicalize(&resolved).unwrap_or(resolved);
            let Some(rel) = key_path(&canonical, root, || {
                canonical_root
                    .get_or_init(|| dunce::canonicalize(root).ok())
                    .as_deref()
            }) else {
                continue;
            };
            let joined = root.join(&rel);
            if let Some(&id) = graph_paths
                .get(joined.as_path())
                .or_else(|| graph_paths.get(canonical.as_path()))
            {
                found_graph.push(id);
                continue;
            }
            found_files.insert(rel);
            if visited.insert(canonical.clone()) {
                stack.push(canonical);
            }
        }
    }

    (found_graph, found_files.into_iter().collect())
}

/// Support files separated into the full closure (for the result cache) and
/// the worker-setup-only closure (excluding config-only and type-only config
/// imports, for reach selection).
pub(super) struct SupportFiles {
    pub all: ReachedFiles,
    pub setup: Vec<String>,
}

/// True when `path` has a script extension that can hold Vitest config options.
fn is_config_script(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| CONFIG_SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Converts a lexically normalized `path` inside `root` to a root-relative
/// forward-slash key, even when the file does not exist yet on disk.
fn relative_under_root(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let text = rel.to_string_lossy().replace('\\', "/");
    let text = text.trim_start_matches("./");
    (!text.is_empty()).then(|| text.to_owned())
}

/// Scans one config-closure script file for Vitest `globalSetup`, optional
/// `setupFiles`, and non-default Vite `.env*` files.
struct ConfigFileDiscovery {
    global_setup: Vec<PathBuf>,
    setup_files: Vec<PathBuf>,
    env_files: Vec<String>,
}

fn scan_vitest_config_file(
    root: &Path,
    rel: &str,
    include_setup_files: bool,
) -> ConfigFileDiscovery {
    let config_path = root.join(rel);
    if !is_config_script(&config_path) {
        return ConfigFileDiscovery {
            global_setup: Vec::new(),
            setup_files: Vec::new(),
            env_files: Vec::new(),
        };
    }
    let Ok(source) = fallow_io::read_guard::read_to_string_bounded(
        &config_path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) else {
        return ConfigFileDiscovery {
            global_setup: Vec::new(),
            setup_files: Vec::new(),
            env_files: Vec::new(),
        };
    };
    let global_setup = crate::core_backend::vitest_global_setup_files(&source, &config_path, root);
    let setup_files = if include_setup_files {
        crate::core_backend::vitest_setup_files(&source, &config_path, root)
    } else {
        Vec::new()
    };
    let env_files = crate::core_backend::vitest_env_files(&source, &config_path, root)
        .into_iter()
        .filter_map(|path| relative_under_root(&path, root))
        .collect();
    ConfigFileDiscovery {
        global_setup,
        setup_files,
        env_files,
    }
}

/// Splits setup paths into in-graph start nodes and root-relative paths of
/// existing files outside the module graph. Missing paths add nothing.
fn partition_setup_seeds(
    graph: &ModuleGraph,
    root: &Path,
    paths: &[PathBuf],
) -> (Vec<FileId>, Vec<String>) {
    let canonical_root = std::cell::OnceCell::new();
    let mut starts = Vec::new();
    let mut ungraphed = Vec::new();
    for path in paths {
        let resolved = if path.is_absolute() {
            path.clone()
        } else {
            root.join(path)
        };
        if let Some(id) = setup_module(graph, &resolved) {
            starts.push(id);
            continue;
        }
        let Some(existing) = resolve_file_path(&resolved) else {
            continue;
        };
        let canonical = dunce::canonicalize(&existing).unwrap_or(existing);
        if let Some(rel) = key_path(&canonical, root, || {
            canonical_root
                .get_or_init(|| dunce::canonicalize(root).ok())
                .as_deref()
        }) {
            ungraphed.push(rel);
        }
    }
    (starts, ungraphed)
}

/// Extends a graph traversal result with transitive relative imports of any
/// ungraphed seed files (such as an excluded custom runner config, an excluded
/// setup file, or an excluded script imported by a config), feeding newly
/// reached graph nodes back through `traverse`.
fn complete_config_closure(
    graph: &ModuleGraph,
    root: &Path,
    mut starts: Vec<FileId>,
    extra_seeds: Vec<String>,
    mut traverse: impl FnMut(&[FileId]) -> ReachedFiles,
) -> ReachedFiles {
    let mut seen_starts: rustc_hash::FxHashSet<FileId> = starts.iter().copied().collect();
    let mut seen_external = rustc_hash::FxHashSet::default();
    let mut pending_seeds = extra_seeds;
    let mut ungraphed_files = BTreeSet::new();
    let mut reached = ReachedFiles::default();

    loop {
        if !pending_seeds.is_empty() {
            let (more_starts, more_files) =
                walk_ungraphed_config(graph, root, std::mem::take(&mut pending_seeds));
            for id in more_starts {
                if seen_starts.insert(id) {
                    starts.push(id);
                }
            }
            ungraphed_files.extend(more_files);
        }
        if starts.is_empty() {
            break;
        }
        reached = traverse(&starts);
        for ext in &reached.external {
            if seen_external.insert(ext.clone()) {
                pending_seeds.push(ext.clone());
            }
        }
        if pending_seeds.is_empty() {
            break;
        }
    }

    let mut files: BTreeSet<String> = reached.files.into_iter().collect();
    let mut external: BTreeSet<String> = reached.external.into_iter().collect();
    for file in ungraphed_files {
        files.insert(file.clone());
        external.insert(file);
    }
    ReachedFiles {
        files: files.into_iter().collect(),
        external: external.into_iter().collect(),
    }
}

/// Expands the runner config closure to a fixed point by scanning each newly
/// reached config module (including re-exported or imported config fragments)
/// for Vitest `globalSetup`, optional `setupFiles`, and custom Vite `.env*`
/// paths. Returns the reached closure (with env files in both `files` and
/// `external`) and any discovered worker `setupFiles` paths.
fn expand_vitest_config_closure(
    graph: &ModuleGraph,
    root: &Path,
    extra_config: Option<&str>,
    include_setup_files: bool,
    mut traverse: impl FnMut(&[FileId]) -> ReachedFiles,
) -> (ReachedFiles, Vec<PathBuf>) {
    let mut starts = config_modules(graph, root, extra_config);
    let mut seen_starts: rustc_hash::FxHashSet<FileId> = starts.iter().copied().collect();
    let mut extra_seeds: Vec<String> = extra_config.into_iter().map(str::to_owned).collect();
    let mut seen_seeds: rustc_hash::FxHashSet<String> = extra_seeds.iter().cloned().collect();
    let mut scanned: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut env_files = BTreeSet::new();
    let mut discovered_setup = Vec::new();

    let mut reached = loop {
        let current = complete_config_closure(
            graph,
            root,
            starts.clone(),
            extra_seeds.clone(),
            &mut traverse,
        );
        let mut added = false;
        let mut new_global = Vec::new();
        for rel in &current.files {
            if !scanned.insert(rel.clone()) {
                continue;
            }
            let discovery = scan_vitest_config_file(root, rel, include_setup_files);
            new_global.extend(discovery.global_setup);
            discovered_setup.extend(discovery.setup_files);
            env_files.extend(discovery.env_files);
        }
        let (more_starts, more_seeds) = partition_setup_seeds(graph, root, &new_global);
        for id in more_starts {
            if seen_starts.insert(id) {
                starts.push(id);
                added = true;
            }
        }
        for seed in more_seeds {
            if seen_seeds.insert(seed.clone()) {
                extra_seeds.push(seed);
                added = true;
            }
        }
        if !added {
            break current;
        }
    };

    if !env_files.is_empty() {
        let mut files: BTreeSet<String> = reached.files.into_iter().collect();
        let mut external: BTreeSet<String> = reached.external.into_iter().collect();
        for env_file in env_files {
            files.insert(env_file.clone());
            external.insert(env_file);
        }
        reached.files = files.into_iter().collect();
        reached.external = external.into_iter().collect();
    }
    (reached, discovered_setup)
}

/// The setup files, the runner config modules at the root (and an explicit
/// `extra_config`), Vitest `globalSetup` and custom `envDir` env files, and
/// their reach, sorted. A setup path that matches no graph file or file on
/// disk adds nothing.
pub(super) fn support_files(
    graph: &ModuleGraph,
    root: &Path,
    setup_files: &[PathBuf],
    extra_config: Option<&str>,
) -> SupportFiles {
    let mut traverse = |nodes: &[FileId]| {
        let mut seen = vec![false; graph.module_count()];
        with_external_files(graph, root, &reached(graph, nodes, &mut seen))
    };
    let (config_reached, discovered_setup) =
        expand_vitest_config_closure(graph, root, extra_config, true, &mut traverse);
    let mut worker_setup_paths: Vec<PathBuf> = setup_files.to_vec();
    worker_setup_paths.extend(discovered_setup);
    let (setup_starts, setup_seeds) = partition_setup_seeds(graph, root, &worker_setup_paths);
    let setup_reached = complete_config_closure(graph, root, setup_starts, setup_seeds, traverse);

    let mut all_files: BTreeSet<String> = config_reached.files.into_iter().collect();
    all_files.extend(setup_reached.files.iter().cloned());
    let mut all_external: BTreeSet<String> = config_reached.external.into_iter().collect();
    all_external.extend(setup_reached.external);

    SupportFiles {
        all: ReachedFiles {
            files: all_files.into_iter().collect(),
            external: all_external.into_iter().collect(),
        },
        setup: setup_reached.files,
    }
}

/// The runner config modules at `root`, an explicit `extra_config` when set,
/// Vitest `globalSetup` modules, custom `envDir` env files, and the files that
/// they load when the runner loads them in the main process, with their
/// external files, sorted.
///
/// The walk follows each import except one that the TypeScript transform
/// always removes: an `import type` or `export type` declaration, and an
/// `import()` type. An import with inline `type` names (`import { type A }`)
/// can keep its module under `verbatimModuleSyntax`, so the walk follows it.
/// A file that the config reaches only through removed imports never runs
/// in the main process of the runner.
pub(super) fn config_files(
    graph: &ModuleGraph,
    root: &Path,
    modules: &[ModuleInfo],
    extra_config: Option<&str>,
) -> Vec<String> {
    let infos: FxHashMap<FileId, &ModuleInfo> = modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    let loads = |file: FileId| -> Vec<FileId> {
        let Some(node) = graph.modules().get(file.0 as usize) else {
            return Vec::new();
        };
        let text = std::fs::read_to_string(&node.path).unwrap_or_default();
        // The extracted spans count from the text after the byte order mark.
        let source = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let info = infos.get(&file).copied();
        graph
            .outgoing_symbol_edges(file)
            .filter(|(_, symbols)| {
                symbols.is_empty()
                    || symbols
                        .iter()
                        .any(|symbol| !is_removed_type_import(symbol, source, info))
            })
            .map(|(target, _)| target)
            .collect()
    };
    let (reached, _) = expand_vitest_config_closure(graph, root, extra_config, false, |nodes| {
        let mut seen = vec![false; graph.module_count()];
        with_external_files(graph, root, &reached_through(nodes, &mut seen, loads))
    });
    reached.files
}

/// True for a symbol of an import that the TypeScript transform always
/// removes. `source` is the text of the importing file and `info` its
/// extracted facts.
///
/// A symbol of an import declaration has the span of its specifier: an
/// inline `type` name starts with `type`. A symbol of a re-export has no
/// span, so a type-only re-export counts as removed only when the file has
/// no re-export with an inline `type` name. A span that does not hold the
/// local name (the text moved) counts as kept.
fn is_removed_type_import(
    symbol: ImportedSymbolRef<'_>,
    source: &str,
    info: Option<&ModuleInfo>,
) -> bool {
    if !symbol.is_type_only {
        return false;
    }
    let span = symbol.import_span;
    if span.start == 0 && span.end == 0 {
        return info.is_some_and(|info| {
            !info
                .re_exports
                .iter()
                .any(|re_export| re_export.is_type_only && is_inline_type(source, re_export.span))
        });
    }
    let Some(text) = source.get(span.start as usize..span.end as usize) else {
        return false;
    };
    if symbol.local_name.is_empty() || !text.ends_with(symbol.local_name) {
        // An `import()` type has no local name and no specifier.
        return symbol.local_name.is_empty() && text.trim_start().starts_with("import");
    }
    !is_inline_type(source, span)
}

/// True when the specifier at `span` of `source` starts with an inline
/// `type` keyword, or when the span is outside the text.
fn is_inline_type(source: &str, span: oxc_span::Span) -> bool {
    source
        .get(span.start as usize..span.end as usize)
        .is_none_or(|text| {
            text.strip_prefix("type")
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::key_path;

    #[test]
    fn an_external_file_counts_only_inside_the_root_and_outside_node_modules() {
        let root = std::env::temp_dir().join("link");
        let canonical = std::env::temp_dir().join("real");
        let key = |path: PathBuf| key_path(&path, &root, || Some(canonical.as_path()));
        assert_eq!(
            key(root.join("src").join("data.json")).as_deref(),
            Some("src/data.json")
        );
        assert_eq!(
            key(canonical.join("src").join("data.json")).as_deref(),
            Some("src/data.json"),
            "the resolver spells the path with the canonical root"
        );
        assert_eq!(
            key(root.join("node_modules").join("pkg").join("data.json")),
            None
        );
        assert_eq!(
            key(root.join("..").join("other").join("data.json")),
            None,
            "a path that leaves the root"
        );
        assert_eq!(key(std::env::temp_dir().join("data.json")), None);
        assert_eq!(key_path(Path::new(""), &root, || None), None);
    }
}
