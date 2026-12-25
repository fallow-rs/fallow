//! The static index of `fallow coverage analyze`: each function of the project
//! with its reachability and cost, in the lookup tiers of the cloud join.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::PlannedAnalysis;
use fallow_cov_protocol::function_identity_id;
use fallow_engine::health::runtime_inventory::UnusedFunctionIndex;
use fallow_engine::instrumented_inventory::walk_instrumented_source;
use fallow_engine::source::inventory::{InventoryComplexity, InventoryEntry};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::static_run::{command_run, run_static_analysis, static_run};
use super::{normalize_runtime_path, path_file_name};
use crate::coverage::RunContext;
use crate::coverage::upload_inventory::extension_supported;
use crate::error::emit_input_error;
use crate::health::optimization_target::StaticCost;

#[derive(Debug, Clone)]
pub(in crate::coverage) struct StaticFunctionInfo {
    pub(in crate::coverage) path: PathBuf,
    pub(in crate::coverage) name: String,
    pub(in crate::coverage) start_line: u32,
    pub(in crate::coverage) end_line: u32,
    pub(in crate::coverage) static_used: bool,
    /// `Some(true)` when production mode dropped the only files that reference
    /// this function, so `static_used` reads `false` purely because the test,
    /// story, or fixture side of the tree is missing from the graph.
    /// `Some(false)` when both graphs were built and no such reference exists,
    /// `None` when the run was not filtered and there is no second answer.
    pub(in crate::coverage) test_only_reference: Option<bool>,
    pub(in crate::coverage) cyclomatic: u32,
    /// Static cost inputs for the hot-path optimization target. `None` when
    /// the source inventory carried no complexity for the function.
    pub(in crate::coverage) cost: Option<StaticCost>,
    pub(in crate::coverage) caller_count: u32,
    pub(in crate::coverage) owner_count: Option<u32>,
    /// Cross-surface join key (`fallow:fn:<hash>`) computed over the
    /// repo-relative `path`. Agrees with the static-inventory producer's
    /// `stable_id` for the same function, so a cloud function carrying a
    /// `stable_id` joins here directly.
    pub(in crate::coverage) stable_id: String,
    /// Content digest of the function's full-span source slice
    /// (`FunctionComplexity.source_hash`). Stable across line moves, so a
    /// finding built from this function carries a line-move-immune key for
    /// baseline suppression.
    pub(in crate::coverage) source_hash: Option<String>,
    /// Whether `name` is the callee this function was passed to
    /// (`arr.map(cb)` -> `map`) rather than a declared or bound name. The
    /// runtime instrumenter names callbacks that way, so the join key reads
    /// like a declaration while the source has no declaration to point at;
    /// the verdict copy says "callback passed to X" instead.
    pub(in crate::coverage) is_callback: bool,
}

#[derive(Default)]
pub(in crate::coverage) struct StaticIndex {
    pub(in crate::coverage) by_key: FxHashMap<(String, String, u32), StaticFunctionInfo>,
    pub(in crate::coverage) by_path_name: FxHashMap<(String, String), Vec<StaticFunctionInfo>>,
    /// Stable-id join tier: the strongest match, tried before
    /// `(path, name, line)` and the fuzzy line fallback.
    pub(super) by_stable_id: FxHashMap<String, StaticFunctionInfo>,
    /// Positional join tier, keyed by `(path, start_line)` and deliberately
    /// name-free. Runtime instrumentation names a function from its
    /// surroundings (an anonymous callback takes the callee's name, an
    /// accessor keeps its `get`/`set` prefix), so a name comparison drops
    /// exactly the callback-heavy, high-traffic functions. Position is the
    /// part both sides agree on.
    pub(super) by_path_line: FxHashMap<(String, u32), Vec<StaticFunctionInfo>>,
    /// File name to repo-relative paths, used to rebase a runtime path that
    /// carries a container or bundle prefix onto the local tree.
    pub(in crate::coverage) paths_by_file_name: FxHashMap<String, Vec<String>>,
    /// Repo-relative path to the repo-relative paths of its direct importers.
    pub(in crate::coverage) importers: FxHashMap<String, Vec<String>>,
}

/// The static index uses the dead-code production mode of the command.
pub(super) fn build_static_index(
    ctx: &RunContext<'_>,
    production: bool,
) -> Result<StaticIndex, ExitCode> {
    let command = command_run(ctx, production)?;
    let production = *command.production(PlannedAnalysis::DeadCode).value();
    // Production mode drops test, spec, story, and fixture files from
    // discovery, so an export that only a test references reads as statically
    // unused and, with zero production invocations, as safe to delete. A
    // second unfiltered run answers "is anything left referencing it", which
    // separates a genuinely dead export from a test-only one. It runs only in
    // production mode, where the first answer is the ambiguous one.
    let full_tree = if production {
        let full = static_run(ctx, Some(false))?;
        Some(UnusedFunctionIndex::from_results(
            &run_static_analysis(&full, ctx.output)?.artifacts.results,
        ))
    } else {
        None
    };
    let run = run_static_analysis(&command, ctx.output)?;
    let analysis_output = &run.artifacts;
    let Some(modules) = analysis_output.modules.as_deref() else {
        return Err(emit_input_error(
            "analysis failed: engine did not retain parsed modules",
            ctx.output,
        ));
    };
    let Some(files) = analysis_output.files.as_deref() else {
        return Err(emit_input_error(
            "analysis failed: engine did not retain discovered files",
            ctx.output,
        ));
    };
    let file_paths: FxHashMap<_, _> = files.iter().map(|file| (file.id, &file.path)).collect();
    let codeowners = crate::codeowners::CodeOwners::load(
        run.session.root(),
        crate::codeowners::CodeOwnersPath::of(run.session.config()),
    )
    .ok();
    Ok(build_index_from_analysis(
        run.session.root(),
        modules,
        analysis_output,
        &file_paths,
        codeowners.as_ref(),
        full_tree.as_ref(),
    ))
}

fn build_index_from_analysis(
    root: &Path,
    modules: &[fallow_types::extract::ModuleInfo],
    analysis_output: &fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
    file_paths: &FxHashMap<fallow_types::discover::FileId, &PathBuf>,
    codeowners: Option<&crate::codeowners::CodeOwners>,
    full_tree: Option<&UnusedFunctionIndex>,
) -> StaticIndex {
    let reachability = Reachability {
        analysed: UnusedFunctionIndex::from_results(&analysis_output.results),
        full_tree,
    };
    let mut out = StaticIndex::default();
    let graph = analysis_output.graph.as_ref();
    let mut walked = Vec::with_capacity(modules.len());
    for module in modules {
        let Some(path) = file_paths.get(&module.file_id) else {
            continue;
        };
        let rel = normalize_runtime_path(path.strip_prefix(root).unwrap_or(path));
        let sources = graph.map_or(&[][..], |g| g.direct_importers(module.file_id));
        let caller_count = u32::try_from(sources.len()).unwrap_or(u32::MAX);
        let importers = sources.iter().filter_map(|id| file_paths.get(id));
        let importers =
            importers.map(|p| normalize_runtime_path(p.strip_prefix(root).unwrap_or(p)));
        out.importers.insert(rel.clone(), importers.collect());
        let owner_count = codeowners.map(|co| co.owner_count_of(Path::new(&rel)).unwrap_or(0));
        for function in &module.complexity {
            let info = static_function_info(
                function,
                path.as_path(),
                &rel,
                &reachability,
                caller_count,
                owner_count,
            );
            index_static_function(&mut out, &rel, info);
        }
        walked.push(ModuleIndexContext {
            path: (*path).clone(),
            rel,
            caller_count,
            owner_count,
        });
    }
    index_instrumenter_functions(&mut out, &walked, &reachability);
    out
}

/// The per-file facts the instrumenter-name pass needs after the complexity
/// pass has consumed the parsed module.
struct ModuleIndexContext {
    /// Absolute path of the file on disk, re-read by the inventory walker.
    path: PathBuf,
    /// Repo-relative posix path, the one the identity hash is taken over.
    rel: String,
    caller_count: u32,
    owner_count: Option<u32>,
}

/// Index every function the runtime instrumenter would name, on top of the
/// complexity pass.
///
/// The health/complexity pass enumerates declarations, so a callback passed to
/// a call (`sqliteTable("t", {}, (table) => [...])`, `.references(() => ...)`,
/// `rows.map(...)`), an object-literal method, and an accessor never enter the
/// index. A cloud row for one of those carries the instrumenter's name, so it
/// has nothing to join against and the hottest functions in a service are
/// dropped from `findings` and `hot_paths`. The inventory walker already
/// reproduces `oxc-coverage-instrument`'s naming for exactly this contract, so
/// walking the same files with it closes the gap on the identity the cloud
/// stores. Complexity-pass entries win every collision; only identities the
/// first pass never produced are added.
fn index_instrumenter_functions(
    out: &mut StaticIndex,
    contexts: &[ModuleIndexContext],
    reachability: &Reachability<'_>,
) {
    let per_file: Vec<Vec<StaticFunctionInfo>> = contexts
        .par_iter()
        .map(|context| instrumenter_functions_for_file(context, reachability))
        .collect();
    for (context, functions) in contexts.iter().zip(per_file) {
        for info in functions {
            if out.by_stable_id.contains_key(&info.stable_id) {
                continue;
            }
            index_static_function(out, &context.rel, info);
        }
    }
}

/// Walk one file with the inventory walker and build static info for every
/// function it names. A file the walker cannot parse, or cannot read, yields
/// nothing: the complexity-pass entries for it stay as they are.
fn instrumenter_functions_for_file(
    context: &ModuleIndexContext,
    reachability: &Reachability<'_>,
) -> Vec<StaticFunctionInfo> {
    if !extension_supported(&context.path) {
        return Vec::new();
    }
    let Ok(source) = std::fs::read_to_string(&context.path) else {
        return Vec::new();
    };
    let (entries, complexity) = walk_instrumented_source(&context.path, &source);
    entries
        .into_iter()
        .map(|entry| {
            // Complexity pairs by `source_hash`; an entry without one has no metrics.
            let hash = entry.source_hash.as_deref();
            let metrics = hash.and_then(|hash| complexity.get(hash)).copied();
            instrumenter_function_info(entry, metrics, context, reachability)
        })
        .collect()
}

/// Build a `StaticFunctionInfo` for one inventory entry.
fn instrumenter_function_info(
    entry: InventoryEntry,
    metrics: Option<InventoryComplexity>,
    context: &ModuleIndexContext,
    reachability: &Reachability<'_>,
) -> StaticFunctionInfo {
    let static_used = !reachability
        .analysed
        .is_unused(&context.path, entry.declaration_line);
    let stable_id = function_identity_id(&context.rel, &entry.name, entry.line);
    let test_only_reference = reachability
        .full_tree
        .map(|full| !static_used && !full.is_unused(&context.path, entry.declaration_line));
    StaticFunctionInfo {
        path: PathBuf::from(&context.rel),
        name: entry.name,
        start_line: entry.line,
        end_line: entry.end_line,
        static_used,
        test_only_reference,
        cyclomatic: metrics.map_or(0, |metrics| u32::from(metrics.cyclomatic)),
        cost: metrics.map(|metrics| StaticCost {
            cognitive: metrics.cognitive,
            cyclomatic: metrics.cyclomatic,
            // `end_line` is inclusive, as in the complexity pass.
            line_count: entry
                .end_line
                .saturating_sub(entry.declaration_line)
                .saturating_add(1),
        }),
        caller_count: context.caller_count,
        owner_count: context.owner_count,
        stable_id,
        source_hash: entry.source_hash,
        is_callback: entry.is_callback,
    }
}

/// The reachability answers a function is scored against: the sets the run's
/// own analysis produced, plus the unfiltered sets when that analysis applied
/// the production file filter.
struct Reachability<'a> {
    analysed: UnusedFunctionIndex,
    full_tree: Option<&'a UnusedFunctionIndex>,
}

/// Build a `StaticFunctionInfo` for one extracted function.
fn static_function_info(
    function: &fallow_types::extract::FunctionComplexity,
    path: &Path,
    rel: &str,
    reachability: &Reachability<'_>,
    caller_count: u32,
    owner_count: Option<u32>,
) -> StaticFunctionInfo {
    let static_used = !reachability.analysed.is_unused(path, function.line);
    StaticFunctionInfo {
        path: PathBuf::from(rel),
        name: function.identity_name().to_owned(),
        start_line: function.line,
        end_line: function.line.saturating_add(function.line_count),
        static_used,
        test_only_reference: reachability
            .full_tree
            .map(|full| !static_used && !full.is_unused(path, function.line)),
        cyclomatic: u32::from(function.cyclomatic),
        cost: Some(StaticCost {
            cognitive: function.cognitive,
            cyclomatic: function.cyclomatic,
            line_count: function.line_count,
        }),
        caller_count,
        owner_count,
        stable_id: function_identity_id(rel, function.identity_name(), function.line),
        source_hash: function.source_hash.clone(),
        // The complexity pass only enumerates declarations and bindings, so
        // nothing it produces is a callee-named callback.
        is_callback: false,
    }
}

/// Insert a function's static info into every lookup tier of the index.
pub(in crate::coverage) fn index_static_function(
    out: &mut StaticIndex,
    rel: &str,
    info: StaticFunctionInfo,
) {
    out.by_key.insert(
        (rel.to_string(), info.name.clone(), info.start_line),
        info.clone(),
    );
    out.by_stable_id
        .insert(info.stable_id.clone(), info.clone());
    out.by_path_line
        .entry((rel.to_string(), info.start_line))
        .or_default()
        .push(info.clone());
    let file_name = path_file_name(rel).to_owned();
    let paths = out.paths_by_file_name.entry(file_name).or_default();
    if !paths.iter().any(|path| path == rel) {
        paths.push(rel.to_string());
    }
    out.by_path_name
        .entry((rel.to_string(), info.name.clone()))
        .or_default()
        .push(info);
}
