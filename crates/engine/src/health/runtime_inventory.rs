//! Static information for the runtime coverage provider.
use super::{RuntimeCoverageOptions, scoring::IstanbulCoverage};
use crate::workspace_scope::WorkspaceScope;

use fallow_output::runtime_coverage_wire::{
    RuntimeCoverageRequest, RuntimeStaticFile, RuntimeStaticFunction,
};
use globset::GlobSet;
use runtime_static_signals::{
    StaticSignalIndex, build_static_signal_index, function_static_used, function_test_covered,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};
#[path = "caller_attribution.rs"]
pub mod caller_attribution;
#[path = "coverage_callers.rs"]
mod coverage_callers;
#[path = "runtime_static_signals.rs"]
mod runtime_static_signals;

/// Inputs the runtime coverage seam needs from the analysis core.
pub struct RuntimeInventoryInput<'a> {
    /// Project root the analysis ran against.
    pub root: &'a Path,
    /// Parsed modules from the extract phase, for correlating trace symbols.
    pub modules: &'a [fallow_types::extract::ModuleInfo],
    /// Retained dead-code artifacts (graph plus results) the sidecar joins
    /// runtime traces against.
    pub analysis_output: &'a crate::dead_code::DeadCodeAnalysisArtifacts,
    /// Parsed Istanbul test coverage when the run also supplied it.
    pub istanbul_coverage: Option<&'a IstanbulCoverage>,
    /// `FileId` to absolute-path lookup for resolving finding locations.
    pub file_paths: &'a FxHashMap<fallow_types::discover::FileId, &'a PathBuf>,
    /// Compiled ignore globs; matching files are excluded from verdicts.
    pub ignore_set: &'a GlobSet,
    /// Diff scope when the run is limited to changed files.
    pub changed_files: Option<&'a FxHashSet<PathBuf>>,
    /// Workspace roots when the run is workspace-scoped.
    pub ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    /// Cap on rendered findings, forwarded from `--top`.
    pub top: Option<usize>,
    /// CODEOWNERS override path for ownership attribution on findings.
    pub codeowners_path: Option<&'a str>,
    /// Suppress progress notes on stderr.
    pub quiet: bool,
    /// Full-project graph for test reachability in production mode. `None`
    /// outside production mode: then `analysis_output` holds the test files.
    pub test_reach: Option<&'a crate::health::TestReachGraph>,
}

/// Prepare the scoped inventory before the provider reads any capture.
pub fn build_runtime_request(
    options: &RuntimeCoverageOptions,
    input: &RuntimeInventoryInput<'_>,
) -> Result<RuntimeCoverageRequest, String> {
    let signals = build_static_signal_index(
        input.modules,
        input.analysis_output,
        input.file_paths,
        input.test_reach,
    )?;
    request_with_signals(options, input, &signals)
}

fn request_with_signals(
    options: &RuntimeCoverageOptions,
    input: &RuntimeInventoryInput<'_>,
    signals: &StaticSignalIndex,
) -> Result<RuntimeCoverageRequest, String> {
    let project_root = match input.ws_roots.map(WorkspaceScope::roots) {
        Some([only]) => only.as_path(),
        _ => input.root,
    };
    Ok(RuntimeCoverageRequest {
        root: input.root.to_owned(),
        project_root: project_root.to_owned(),
        path: std::path::absolute(&options.path).map_err(|err| err.to_string())?,
        min_invocations_hot: options.min_invocations_hot,
        min_observation_volume: options.min_observation_volume,
        low_traffic_threshold: options.low_traffic_threshold,
        top: input.top,
        quiet: input.quiet,
        files: build_static_files(input, signals),
    })
}

/// Build the per-module `RuntimeStaticFile` list and the ambiguous-line location map.
fn build_static_files(
    input: &RuntimeInventoryInput<'_>,
    static_signals: &StaticSignalIndex,
) -> Vec<RuntimeStaticFile> {
    let mut files = Vec::new();
    let mut locations = FxHashMap::default();
    let callers = coverage_callers::CallerIndex::new(input, |module, path, relative| {
        module_is_eligible(input, module, path, relative)
    });
    let codeowners = crate::codeowners::CodeOwners::load(input.root, input.codeowners_path).ok();
    for module in input.modules {
        let Some(&path) = input.file_paths.get(&module.file_id) else {
            continue;
        };
        let relative = path.strip_prefix(input.root).unwrap_or(path);
        if !module_is_eligible(input, module, path, relative) {
            continue;
        }
        let canonical_path = input
            .istanbul_coverage
            .map(|_| dunce::canonicalize(path).unwrap_or_else(|_| path.clone()));
        let owner_count = codeowners
            .as_ref()
            .map(|co| co.owner_count_of(relative).unwrap_or(0));
        let relative_posix = relative.to_string_lossy().replace('\\', "/");
        let functions = module
            .complexity
            .iter()
            // The synthetic module-scope unit has no runtime identity: it would
            // be a phantom function per file that never matches a runtime
            // sample and only depresses the reported match rate.
            .filter(|function| !fallow_types::extract::is_synthetic_module_unit(&function.name))
            .map(|function| {
                mark_ambiguous_function_line(
                    &mut locations,
                    path,
                    function.identity_name(),
                    function.line,
                );
                build_static_function(&BuildStaticFunctionInput {
                    function,
                    path,
                    canonical_path: canonical_path.as_deref(),
                    static_signals,
                    istanbul_coverage: input.istanbul_coverage,

                    caller_count: callers.caller_count(module.file_id, function),
                    owner_count,
                })
            })
            .collect();
        files.push(RuntimeStaticFile {
            path: relative_posix,
            functions,
        });
    }
    files
}

/// Whether a module should contribute functions to the request.
fn module_is_eligible(
    input: &RuntimeInventoryInput<'_>,
    module: &fallow_types::extract::ModuleInfo,
    path: &Path,
    relative: &Path,
) -> bool {
    if input.ignore_set.is_match(relative) {
        return false;
    }
    if let Some(changed) = input.changed_files
        && !changed.contains(path)
    {
        return false;
    }
    if input.ws_roots.is_some_and(|scope| !scope.contains(path)) {
        return false;
    }
    !module.complexity.is_empty()
}

/// Per-function inputs threaded from `build_static_files` into `static_function`.
struct BuildStaticFunctionInput<'a> {
    function: &'a fallow_types::extract::FunctionComplexity,
    path: &'a Path,
    canonical_path: Option<&'a Path>,
    static_signals: &'a StaticSignalIndex,
    istanbul_coverage: Option<&'a IstanbulCoverage>,

    caller_count: u32,
    owner_count: Option<u32>,
}

/// Derive a `StaticFunction` from one parsed function plus static signals.
fn build_static_function(input: &BuildStaticFunctionInput<'_>) -> RuntimeStaticFunction {
    let static_used = function_static_used(input.path, input.function, input.static_signals);
    let test_covered = function_test_covered(
        input.path,
        input.canonical_path,
        input.function,
        input.static_signals,
        input.istanbul_coverage,
    );
    RuntimeStaticFunction {
        name: input.function.identity_name().to_owned(),
        start_line: input.function.line,
        line_count: input.function.line_count,
        cyclomatic: input.function.cyclomatic,
        cognitive: input.function.cognitive,
        static_used,
        test_covered,
        caller_count: input.caller_count,
        owner_count: input.owner_count,
        source_hash: input.function.source_hash.clone(),
    }
}

type FunctionLocations = FxHashMap<(String, String), Option<u32>>;
fn mark_ambiguous_function_line(
    locations: &mut FunctionLocations,
    path: &Path,
    function_name: &str,
    line: u32,
) {
    let key = (
        path.to_string_lossy().into_owned(),
        function_name.to_owned(),
    );
    match locations.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut entry) => {
            if entry.get().is_some_and(|existing| existing != line) {
                entry.insert(None);
            }
        }
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(Some(line));
        }
    }
}

const SUPPORTED_EXTENSIONS: &[&str] = &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"];
/// Whether the inventory walker can parse this file. Shared with the cloud
/// analyze path, which walks the same tree to index instrumenter names.
pub fn extension_supported(path: &Path) -> bool {
    if is_typescript_declaration(path) {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|s| s.eq_ignore_ascii_case(ext))
        })
}

fn is_typescript_declaration(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".d.ts")
                || lower.ends_with(".d.mts")
                || lower.ends_with(".d.cts")
                || lower.ends_with(".d.tsx")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{FallowConfig, OutputFormat};
    use globset::{Glob, GlobSetBuilder};
    use std::time::{SystemTime, UNIX_EPOCH};
    fn empty_analysis_output() -> crate::dead_code::DeadCodeAnalysisArtifacts {
        crate::dead_code::DeadCodeAnalysisArtifacts {
            results: fallow_types::results::AnalysisResults::default(),
            timings: None,
            graph: None,
            modules: None,
            files: None,
            script_used_packages: FxHashSet::default(),
            trace_provenance: crate::trace::TraceProvenance::default(),
            file_hashes: rustc_hash::FxHashMap::default(),
        }
    }

    #[test]
    fn build_request_uses_workspace_root_for_sidecar_project_root() {
        let root = PathBuf::from("/repo");
        let ws_root = root.join("packages/app");
        let ws_roots: crate::workspace_scope::WorkspaceScope = vec![ws_root.clone()].into();
        let options = RuntimeCoverageOptions {
            path: root.join("coverage"),
            min_invocations_hot: 100,
            min_observation_volume: None,
            low_traffic_threshold: None,
        };
        let ignore_set = GlobSetBuilder::new()
            .build()
            .unwrap_or_else(|err| panic!("failed to build empty globset: {err}"));
        let analysis_output = empty_analysis_output();
        let file_paths = FxHashMap::default();

        let request = request_with_signals(
            &options,
            &RuntimeInventoryInput {
                root: &root,
                modules: &[],
                analysis_output: &analysis_output,
                istanbul_coverage: None,
                file_paths: &file_paths,
                ignore_set: &ignore_set,
                changed_files: None,
                ws_roots: Some(&ws_roots),
                top: None,
                codeowners_path: None,
                quiet: true,
                test_reach: None,
            },
            &StaticSignalIndex::default(),
        )
        .unwrap_or_else(|err| panic!("{err}"));

        assert_eq!(request.project_root, ws_root);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test fixture; linear setup/assert, length is not a maintainability concern"
    )]
    fn build_request_joins_dead_code_and_direct_test_signals() {
        let root = make_temp_dir("coverage-static-signals");
        let src_dir = root.join("src");
        std::fs::create_dir_all(&src_dir)
            .unwrap_or_else(|err| panic!("failed to create {}: {err}", src_dir.display()));
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"demo","main":"src/index.ts"}"#,
        )
        .unwrap_or_else(|err| panic!("failed to write package.json: {err}"));
        std::fs::write(
            src_dir.join("index.ts"),
            "import { tested } from './app';\ntested();\n",
        )
        .unwrap_or_else(|err| panic!("failed to write index.ts: {err}"));
        std::fs::write(
            src_dir.join("app.ts"),
            "export function tested() { return 1; }\n\
             export function cold() { return 2; }\n\
             function internal() { return 3; }\n",
        )
        .unwrap_or_else(|err| panic!("failed to write app.ts: {err}"));
        std::fs::write(
            src_dir.join("app.test.ts"),
            "import { tested } from './app';\ntested();\n",
        )
        .unwrap_or_else(|err| panic!("failed to write app.test.ts: {err}"));

        let session = crate::session::AnalysisSession::from_resolved_config(
            FallowConfig::default().resolve(root.clone(), OutputFormat::Json, 1, true, true, None),
        )
        .expect("session");
        let parsed = session.parsed_parts(true);
        let files = parsed.files;
        let modules = parsed.modules;
        let file_paths: FxHashMap<_, _> = files.iter().map(|file| (file.id, &file.path)).collect();
        let analysis_output = session
            .analyze_dead_code_with_parsed_modules(&modules)
            .unwrap_or_else(|err| panic!("failed to analyze temp project: {err}"));
        let static_signals =
            build_static_signal_index(&modules, &analysis_output, &file_paths, None)
                .unwrap_or_else(|err| panic!("failed to build static signal index: {err}"));
        let app_path = src_dir.join("app.ts");
        let tested_line = modules
            .iter()
            .find_map(|module| {
                file_paths.get(&module.file_id).and_then(|path| {
                    if **path == app_path {
                        module
                            .complexity
                            .iter()
                            .find(|function| function.name == "tested")
                            .map(|function| function.line)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or_else(|| panic!("expected tested function line in parsed module"));
        let mut static_signals = static_signals;
        static_signals
            .test_referenced_export_names
            .entry(app_path.clone())
            .or_default()
            .insert("tested".to_owned());
        static_signals
            .test_referenced_export_lines
            .entry(app_path)
            .or_default()
            .insert(tested_line);

        let options = RuntimeCoverageOptions {
            path: root.join("coverage"),
            min_invocations_hot: 100,
            min_observation_volume: None,
            low_traffic_threshold: None,
        };
        let ignore_set = GlobSetBuilder::new()
            .build()
            .unwrap_or_else(|err| panic!("failed to build empty globset: {err}"));

        let request = request_with_signals(
            &options,
            &RuntimeInventoryInput {
                root: &root,
                modules: &modules,
                analysis_output: &analysis_output,
                istanbul_coverage: None,
                file_paths: &file_paths,
                ignore_set: &ignore_set,
                changed_files: None,
                ws_roots: None,
                top: None,
                codeowners_path: None,
                quiet: true,
                test_reach: None,
            },
            &static_signals,
        )
        .unwrap_or_else(|err| panic!("{err}"));

        let app_file = request
            .files
            .iter()
            .find(|file| file.path.ends_with("src/app.ts"))
            .unwrap_or_else(|| panic!("expected src/app.ts in sidecar request"));
        let tested = app_file
            .functions
            .iter()
            .find(|function| function.name == "tested")
            .unwrap_or_else(|| panic!("expected tested function in sidecar request"));
        let cold = app_file
            .functions
            .iter()
            .find(|function| function.name == "cold")
            .unwrap_or_else(|| panic!("expected cold function in sidecar request"));
        let internal = app_file
            .functions
            .iter()
            .find(|function| function.name == "internal")
            .unwrap_or_else(|| panic!("expected internal function in sidecar request"));

        assert!(tested.static_used);
        assert!(tested.test_covered);
        assert!(!cold.static_used);
        assert!(!cold.test_covered);
        assert!(internal.static_used);
        assert!(!internal.test_covered);

        std::fs::remove_dir_all(&root)
            .unwrap_or_else(|err| panic!("failed to clean temp dir {}: {err}", root.display()));
    }

    #[test]
    fn build_request_applies_changed_workspace_and_ignore_filters() {
        let root = make_temp_dir("coverage-request-filters");
        let app_dir = root.join("packages").join("app");
        let other_dir = root.join("packages").join("other");
        std::fs::create_dir_all(app_dir.join("src"))
            .unwrap_or_else(|err| panic!("failed to create app src dir: {err}"));
        std::fs::create_dir_all(other_dir.join("src"))
            .unwrap_or_else(|err| panic!("failed to create other src dir: {err}"));
        std::fs::write(root.join("package.json"), r#"{"name":"demo"}"#)
            .unwrap_or_else(|err| panic!("failed to write package.json: {err}"));
        std::fs::write(
            app_dir.join("src").join("app.ts"),
            "export function included() { return 1; }\n",
        )
        .unwrap_or_else(|err| panic!("failed to write app.ts: {err}"));
        std::fs::write(
            app_dir.join("src").join("ignored.ts"),
            "export function ignored() { return 2; }\n",
        )
        .unwrap_or_else(|err| panic!("failed to write ignored.ts: {err}"));
        std::fs::write(
            other_dir.join("src").join("other.ts"),
            "export function outside() { return 3; }\n",
        )
        .unwrap_or_else(|err| panic!("failed to write other.ts: {err}"));

        let session = crate::session::AnalysisSession::from_resolved_config(
            FallowConfig::default().resolve(root.clone(), OutputFormat::Json, 1, true, true, None),
        )
        .expect("session");
        let parsed = session.parsed_parts(true);
        let files = parsed.files;
        let modules = parsed.modules;
        let file_paths: FxHashMap<_, _> = files.iter().map(|file| (file.id, &file.path)).collect();
        let analysis_output = empty_analysis_output();
        let mut changed_files = FxHashSet::default();
        changed_files.insert(app_dir.join("src").join("app.ts"));
        changed_files.insert(app_dir.join("src").join("ignored.ts"));
        changed_files.insert(other_dir.join("src").join("other.ts"));
        let ws_roots: crate::workspace_scope::WorkspaceScope = vec![app_dir].into();
        let mut ignore_builder = GlobSetBuilder::new();
        ignore_builder.add(
            Glob::new("packages/app/src/ignored.ts")
                .unwrap_or_else(|err| panic!("failed to build ignore glob: {err}")),
        );
        let ignore_set = ignore_builder
            .build()
            .unwrap_or_else(|err| panic!("failed to build ignore set: {err}"));
        let options = RuntimeCoverageOptions {
            path: root.join("coverage"),
            min_invocations_hot: 100,
            min_observation_volume: None,
            low_traffic_threshold: None,
        };

        let request = request_with_signals(
            &options,
            &RuntimeInventoryInput {
                root: &root,
                modules: &modules,
                analysis_output: &analysis_output,
                istanbul_coverage: None,
                file_paths: &file_paths,
                ignore_set: &ignore_set,
                changed_files: Some(&changed_files),
                ws_roots: Some(&ws_roots),
                top: None,
                codeowners_path: None,
                quiet: true,
                test_reach: None,
            },
            &StaticSignalIndex::default(),
        )
        .unwrap_or_else(|err| panic!("{err}"));

        let paths = request
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(paths, vec!["packages/app/src/app.ts"]);

        std::fs::remove_dir_all(&root)
            .unwrap_or_else(|err| panic!("failed to clean temp dir {}: {err}", root.display()));
    }

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|err| panic!("clock went backwards: {err}"))
            .as_nanos();
        std::env::temp_dir().join(format!("fallow-cli-{name}-{}-{nanos}", std::process::id()))
    }
}
