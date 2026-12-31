//! The opt-in `constant-parameter` rule.
//!
//! The rule reads the function contract facts of each module. It joins the
//! calls of each function across the project, with each import resolved to
//! its origin export through re-export chains. It reports a parameter only
//! when the world is closed: each caller of the function is visible, and
//! each visible call passes the parameter in the same way. Each condition
//! that can hide a caller makes the rule abstain for the function, with one
//! [`Abstain`] reason.

use std::path::{Path, PathBuf};

#[path = "unused_argument_key.rs"]
mod unused_argument_key;
#[path = "unused_return_key.rs"]
mod unused_return_key;
use fallow_types::extract::{
    CallResultReads, CallSite, CallTarget, ExportInfo, ExportName, FunctionCalls, FunctionContract,
    FunctionContractFacts, ImportBindingReferenceKind, ImportedName, ModuleInfo, OpaqueLoads,
    ParamFact, ParamKind, VisibilityTag,
};
use fallow_types::suppress::Rule;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{LineOffsetsMap, byte_offset_to_line_col};
use crate::discover::FileId;
use crate::graph::{
    EffectiveExportBinding, EffectiveExportResolution, ExportNamespace, ModuleGraph,
};
use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
use crate::results::{
    ConstantParameter, ConstantParameterCallSite, ConstantParameterCandidates,
    ConstantParameterReason, MAX_INSPECTED_CALL_SITES, constant_parameter_explanation,
};

/// The fewest calls that the rule reads for one parameter. With one call,
/// each literal argument is "constant", and the finding has no value. A
/// read of public projects found findings with two calls as useful as
/// findings with more calls.
const MIN_CALL_SITES: usize = 2;

/// Why the rule abstains for one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Abstain {
    /// A module of the project has a parse error or a parse panic.
    ParseIncomplete,
    /// The contract of the function is open, for example a read of
    /// `arguments` or a reassigned binding.
    OpenContract,
    /// The function is part of the public API of a package.
    PublicApi,
    /// The function is an export of an entry point, or a plugin or a
    /// side effect marks the export as used.
    EntryExport,
    /// A dynamic import or a dynamic import pattern reaches the module.
    DynamicImport,
    /// A module of the analysis has a dynamic import or a `require` call
    /// whose source does not resolve to a file or a pattern. The code reads
    /// the export name of the function on the loaded value, or the value
    /// escapes, so the load can call the function.
    OpaqueModuleLoad,
    /// The module has CommonJS exports, or a `require` reads it.
    CommonJs,
    /// A namespace import of the module escapes as a value.
    NamespaceEscape,
    /// A reference to the function is not a plain call.
    ValueReference,
    /// A call target with the name of the function does not resolve, or
    /// resolves to more than one export.
    UnresolvedTarget,
    /// A template, an inline script, or a file that is not a JavaScript
    /// module can call the function.
    TemplateCallers,
    /// A direct `eval` in the module can call the function.
    DirectEval,
    /// The module can be a classic script, whose functions are globals.
    ClassicScript,
    /// A framework convention imports the module with no import statement.
    AutoImport,
    /// An import with a query, such as `?raw` or `?url`, or with a webpack
    /// inline loader reads the module as text or as a file. A copy of the
    /// code can run with callers that the project does not hold.
    AssetImport,
    /// A test file declares the function. A test helper exists to pass
    /// fixed values, so a constant argument is its purpose. A test file
    /// stays a caller of the functions of other files.
    TestFile,
    /// The function has fewer than [`MIN_CALL_SITES`] calls.
    TooFewCalls,
}

impl Abstain {
    /// Each reason, in declaration order.
    const ALL: [Self; 17] = [
        Self::ParseIncomplete,
        Self::OpenContract,
        Self::PublicApi,
        Self::EntryExport,
        Self::DynamicImport,
        Self::OpaqueModuleLoad,
        Self::CommonJs,
        Self::NamespaceEscape,
        Self::ValueReference,
        Self::UnresolvedTarget,
        Self::TemplateCallers,
        Self::DirectEval,
        Self::ClassicScript,
        Self::AutoImport,
        Self::AssetImport,
        Self::TestFile,
        Self::TooFewCalls,
    ];

    const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// A stable kebab-case code for the reason.
    #[must_use]
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::ParseIncomplete => "parse-incomplete",
            Self::OpenContract => "open-contract",
            Self::PublicApi => "public-api",
            Self::EntryExport => "entry-export",
            Self::DynamicImport => "dynamic-import",
            Self::OpaqueModuleLoad => "opaque-module-load",
            Self::CommonJs => "commonjs",
            Self::NamespaceEscape => "namespace-escape",
            Self::ValueReference => "value-reference",
            Self::UnresolvedTarget => "unresolved-target",
            Self::TemplateCallers => "template-callers",
            Self::DirectEval => "direct-eval",
            Self::ClassicScript => "classic-script",
            Self::AutoImport => "auto-import",
            Self::AssetImport => "asset-import",
            Self::TestFile => "test-file",
            Self::TooFewCalls => "too-few-calls",
        }
    }
}

// `Reasons` holds one bit for each reason.
const _: () = assert!(Abstain::ALL.len() <= u32::BITS as usize);

/// A function contract: the module and the index of its declaration.
type FnId = (FileId, u32);

/// Each [`Abstain`] reason that applies to one function, one bit for each
/// reason.
#[derive(Debug, Clone, Copy, Default)]
struct Reasons(u32);

impl Reasons {
    const fn insert(&mut self, reason: Abstain) {
        self.0 |= reason.bit();
    }

    const fn contains(self, reason: Abstain) -> bool {
        self.0 & reason.bit() != 0
    }

    const fn is_only(self, reason: Abstain) -> bool {
        self.0 == reason.bit()
    }
}

/// The counts of one reason over the functions in runtime-reachable modules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ReasonCount {
    /// Functions where the rule records this reason first.
    pub first: usize,
    /// Functions where this reason is one of the reasons.
    pub any: usize,
    /// Functions where this reason is the only reason. Each of them passes
    /// the gate when the condition does not apply.
    pub only: usize,
}

/// The counts of the gate for one run, for `RUST_LOG=fallow_core=debug`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct GateStats {
    /// Function contracts in each module.
    pub contracts: usize,
    /// Function contracts in runtime-reachable modules. The other counts
    /// cover only these.
    pub reachable: usize,
    /// Functions that pass the gate, with enough calls.
    pub passed: usize,
    /// Findings of the run.
    pub findings: usize,
    /// The counts of each reason that applies to at least one function.
    pub reasons: Vec<(Abstain, ReasonCount)>,
}

/// Inputs of the rule.
struct ConstantParameterInput<'a> {
    /// The project root. Test file patterns match the path below it.
    root: &'a Path,
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    resolved_modules: &'a [ResolvedModule],
    public_api_entry_points: &'a FxHashSet<FileId>,
    /// Modules whose exports a plugin `used_exports` rule names.
    plugin_used_export_files: &'a FxHashSet<FileId>,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    /// The dependency names of each `package.json` of the project.
    declared_deps: &'a FxHashSet<String>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    /// `true` when a `constant-parameter` suppression covers the line.
    is_suppressed: &'a dyn Fn(FileId, u32) -> bool,
    /// The files that take no part in the analysis in production mode.
    excluded: &'a FxHashSet<FileId>,
    /// `true` when the run has type-aware mode on. The gate then also reads
    /// exported classes, and the rule collects the candidates that need
    /// type evidence.
    type_aware: bool,
    /// The JSDoc visibility tags that mark an export as public API. The
    /// extraction results hold each tag as written, so the rule filters them.
    keep_export_tags: &'a fallow_config::KeepExportTags,
    /// Non-excluded analyzed code modules matched by `dynamicallyLoaded`.
    /// When non-empty, unknown-source `import()` and `require()` loads are
    /// scoped to these modules instead of blocking every export in the project.
    dynamically_loaded_modules: &'a [FileId],
}

/// One parameter, or one option key of a parameter, that the rule reads.
struct Subject<'s> {
    index: u32,
    /// The parameter name, the local binding of the key, or the key.
    name: &'s str,
    option_key: Option<&'s str>,
    /// `true` when the parameter has the TypeScript `?` marker.
    optional: bool,
    span_start: u32,
    has_default: bool,
    condition_reads: u32,
}

/// One call of a function, with the module that holds it.
#[derive(Clone, Copy)]
struct Call<'a> {
    file: FileId,
    site: &'a CallSite,
}

/// The result of one run: the findings and the reason of each function that
/// the rule abstained for.
struct Evaluation {
    findings: Vec<ConstantParameter>,
    /// The candidates that need type evidence, empty without type-aware mode.
    candidates: ConstantParameterCandidates,
    #[cfg(test)]
    abstained: FxHashMap<FnId, Abstain>,
    /// Present when debug logging or a test reads it.
    stats: Option<GateStats>,
}

struct Gate<'a> {
    input: &'a ConstantParameterInput<'a>,
    modules: FxHashMap<FileId, &'a ModuleInfo>,
    resolved: FxHashMap<FileId, &'a ResolvedModule>,
    /// Each exported contract by its export name, for a target that does not
    /// resolve to one export.
    by_export_name: FxHashMap<&'a str, Vec<FnId>>,
    /// The contract of each export, by its file, name and position. A module
    /// can have thousands of exports, so a search for each one is too slow.
    by_export: FxHashMap<ExportKey<'a>, u32>,
    /// The class targets of type-aware mode.
    classes: ClassTargets<'a>,
    blocked: FxHashMap<FnId, Abstain>,
    reasons: FxHashMap<FnId, Reasons>,
    calls: FxHashMap<FnId, Vec<Call<'a>>>,
    /// The reads of the call results of each function, with the module of
    /// the calls. Loaders and returned objects use different read criteria.
    results: FxHashMap<FnId, Vec<(FileId, &'a CallResultReads)>>,
    /// `true` when a framework convention imports a module with no import
    /// statement somewhere in the project.
    has_auto_imports: bool,
    /// The module paths for specifier matching, built on first use.
    module_index: Option<specifiers::ModuleIndex>,
    /// The reasons for which each export is already blocked.
    all_exports_blocked: Reasons,
}

/// Resolve calls for each rule before a rule applies its own call threshold.
fn closed_callers<'a>(input: &'a ConstantParameterInput<'a>) -> Gate<'a> {
    let mut gate = Gate::new(input);
    let broken: Vec<&ModuleInfo> = input
        .modules
        .iter()
        .filter(|module| module.parse_error_count > 0 || module.parse_panicked())
        .collect();
    log_broken_modules(input.graph, &broken);
    for module in broken {
        gate.block_broken_module(module.file_id);
    }
    gate.block_surfaces();
    for module in input.modules {
        gate.scan_module(module);
    }
    // A loader passes the loaded value to its callers. The callers are
    // complete only after each module is scanned.
    gate.block_opaque_loads();
    gate
}

fn find_constant_parameters(mut gate: Gate<'_>) -> Evaluation {
    let findings = gate.emit();
    let candidates = if gate.input.type_aware {
        gate.type_candidates()
    } else {
        ConstantParameterCandidates::default()
    };
    gate.finish(findings, candidates)
}

impl<'a> Gate<'a> {
    fn new(input: &'a ConstantParameterInput<'a>) -> Self {
        let modules: FxHashMap<FileId, &ModuleInfo> =
            input.modules.iter().map(|m| (m.file_id, m)).collect();
        let resolved = input
            .resolved_modules
            .iter()
            .map(|m| (m.file_id, m))
            .collect();
        let classes = if input.type_aware {
            class_targets(input.modules)
        } else {
            ClassTargets::default()
        };
        let mut by_export_name: FxHashMap<&str, Vec<FnId>> = FxHashMap::default();
        let mut by_export = FxHashMap::default();
        for module in input.modules {
            for (contract, export) in exported_contracts(module, &classes) {
                by_export
                    .entry((module.file_id, &export.name, export.span.start))
                    .or_insert(contract);
                let name = match &export.name {
                    ExportName::Named(name) => name.as_str(),
                    ExportName::Default => "default",
                };
                by_export_name
                    .entry(name)
                    .or_default()
                    .push((module.file_id, contract));
            }
        }
        Self {
            input,
            modules,
            resolved,
            by_export_name,
            by_export,
            classes,
            blocked: FxHashMap::default(),
            reasons: FxHashMap::default(),
            calls: FxHashMap::default(),
            results: FxHashMap::default(),
            has_auto_imports: input.resolved_modules.iter().any(|module| {
                module
                    .resolved_imports
                    .iter()
                    .any(|import| import.target.is_synthetic_auto_import())
            }),
            module_index: None,
            all_exports_blocked: Reasons::default(),
        }
    }

    fn finish(
        self,
        findings: Vec<ConstantParameter>,
        candidates: ConstantParameterCandidates,
    ) -> Evaluation {
        let stats = (cfg!(test) || tracing::enabled!(tracing::Level::DEBUG))
            .then(|| self.stats(findings.len()));
        Evaluation {
            findings,
            candidates,
            #[cfg(test)]
            abstained: self.blocked,
            stats,
        }
    }

    fn stats(&self, findings: usize) -> GateStats {
        let contracts = self.all_contracts();
        let reachable: Vec<FnId> = contracts
            .iter()
            .copied()
            .filter(|(file, _)| {
                self.input
                    .graph
                    .modules()
                    .get(file.0 as usize)
                    .is_some_and(|node| node.is_runtime_reachable())
            })
            .collect();
        let mut counts = [ReasonCount::default(); Abstain::ALL.len()];
        let mut passed = 0;
        for id in &reachable {
            let Some(first) = self.blocked.get(id) else {
                passed += 1;
                continue;
            };
            let reasons = self.reasons.get(id).copied().unwrap_or_default();
            for (count, reason) in counts.iter_mut().zip(Abstain::ALL) {
                count.first += usize::from(*first == reason);
                count.any += usize::from(reasons.contains(reason));
                count.only += usize::from(reasons.is_only(reason));
            }
        }
        GateStats {
            contracts: contracts.len(),
            reachable: reachable.len(),
            passed,
            findings,
            reasons: Abstain::ALL
                .into_iter()
                .zip(counts)
                .filter(|(_, count)| count.any > 0)
                .collect(),
        }
    }

    fn all_contracts(&self) -> Vec<FnId> {
        self.input
            .modules
            .iter()
            .flat_map(|module| {
                let count = facts(module).map_or(0, |facts| facts.declarations.len());
                (0..count).filter_map(move |index| {
                    u32::try_from(index)
                        .ok()
                        .map(|index| (module.file_id, index))
                })
            })
            .collect()
    }

    /// Record a reason for a function. The first reason stays the reason
    /// of the function.
    fn block(&mut self, id: FnId, reason: Abstain) {
        self.blocked.entry(id).or_insert(reason);
        self.reasons.entry(id).or_default().insert(reason);
    }

    fn block_module(&mut self, file: FileId, reason: Abstain) {
        let count = self
            .modules
            .get(&file)
            .map_or(0, |module| target_count(module, &self.classes));
        for index in 0..count {
            if let Ok(index) = u32::try_from(index) {
                self.block((file, index), reason);
            }
        }
    }

    fn block_all_exports(&mut self, reason: Abstain) {
        if self.all_exports_blocked.contains(reason) {
            return;
        }
        self.all_exports_blocked.insert(reason);
        let ids: Vec<FnId> = self.by_export_name.values().flatten().copied().collect();
        for id in ids {
            self.block(id, reason);
        }
    }

    fn block_name(&mut self, name: &str, reason: Abstain) {
        let ids = self.by_export_name.get(name).cloned().unwrap_or_default();
        for id in ids {
            self.block(id, reason);
        }
    }

    /// Block what a module with a parse error can call. Its facts can miss
    /// each import and each call, so the rule reads its import specifiers
    /// from the source text. A declaration file has no code that runs.
    fn block_broken_module(&mut self, file: FileId) {
        self.block_module(file, Abstain::ParseIncomplete);
        let Some(node) = self.input.graph.module(file) else {
            self.block_all_exports(Abstain::ParseIncomplete);
            return;
        };
        if is_declaration_path(&node.path) {
            return;
        }
        // A framework auto-import, or a component template, can call a
        // function with no import specifier in the text.
        if self.has_auto_imports || !is_script_path(&node.path) {
            self.block_all_exports(Abstain::ParseIncomplete);
            return;
        }
        self.block_scanned_targets(file, Abstain::ParseIncomplete);
    }

    /// Block each function that an import specifier in the source text of
    /// `file` can reach. A text that the rule cannot read, or a specifier
    /// that can name any module, blocks each export.
    fn block_scanned_targets(&mut self, file: FileId, reason: Abstain) {
        let Some(node) = self.input.graph.module(file) else {
            self.block_all_exports(reason);
            return;
        };
        let Ok(text) = std::fs::read_to_string(&node.path) else {
            self.block_all_exports(reason);
            return;
        };
        let specifiers::Scan::Specifiers(found) = specifiers::scan(&text) else {
            self.block_all_exports(reason);
            return;
        };
        let mut targets = Vec::new();
        for specifier in &found {
            let Some(files) = self.specifier_targets(&node.path, specifier) else {
                self.block_all_exports(reason);
                return;
            };
            targets.extend(files);
        }
        for target in targets {
            self.block_surface(target, reason);
        }
    }

    /// The modules that `specifier` in the module at `from` can name, or
    /// `None` when it can name each module.
    fn specifier_targets(&mut self, from: &Path, specifier: &str) -> Option<Vec<FileId>> {
        let graph = self.input.graph;
        let index = self.module_index.get_or_insert_with(|| {
            specifiers::ModuleIndex::new(
                graph
                    .modules()
                    .iter()
                    .map(|node| (node.file_id, node.path.as_path())),
            )
        });
        match specifiers::target(from, specifier) {
            specifiers::Target::External => Some(Vec::new()),
            specifiers::Target::Unknown => None,
            specifiers::Target::Path(path) => Some(index.under_path(&path)),
            specifiers::Target::RootRelative(rooted) => Some(index.with_suffix(&rooted)),
            specifiers::Target::Bare { specifier, package } => {
                let workspaces = self.input.workspaces;
                let roots: Vec<PathBuf> = workspaces
                    .iter()
                    .filter(|ws| ws.name == package)
                    .map(|ws| ws.root.clone())
                    .chain(linked_package_dir(from, &package))
                    .collect();
                if !roots.is_empty() {
                    return Some(
                        roots
                            .iter()
                            .flat_map(|root| index.under_path(root))
                            .collect(),
                    );
                }
                let external = self.input.declared_deps.contains(&package)
                    || super::predicates::is_builtin_module(&package);
                // A path alias or a `baseUrl` import can reuse the name of a
                // dependency or a built-in module.
                (external && index.with_suffix(&specifier).is_empty()).then(Vec::new)
            }
        }
    }

    /// Block each function that the value surface of `file` exposes, also
    /// through namespace re-exports.
    fn block_surface(&mut self, file: FileId, reason: Abstain) {
        let bindings = self
            .input
            .graph
            .unique_export_bindings(file, ExportNamespace::Value);
        for id in self.surface_functions(bindings) {
            self.block(id, reason);
        }
    }

    /// The functions that `bindings` name, also through a namespace export.
    fn surface_functions(
        &self,
        bindings: impl IntoIterator<Item = EffectiveExportBinding>,
    ) -> Vec<FnId> {
        let graph = self.input.graph;
        let mut functions = Vec::new();
        let mut stack: Vec<_> = bindings.into_iter().collect();
        let mut visited = FxHashSet::default();
        while let Some(binding) = stack.pop() {
            if !visited.insert(binding) {
                continue;
            }
            if let Some(source) = binding.namespace_source() {
                stack.extend(graph.unique_export_bindings(source, ExportNamespace::Value));
            } else if let Some(id) = self.binding_contract(binding) {
                functions.push(id);
            }
        }
        functions
    }

    /// The function contract that a unique export binding names.
    fn binding_contract(&self, binding: EffectiveExportBinding) -> Option<FnId> {
        let origin = self.input.graph.export_binding_origin(binding)?;
        let file = binding.origin_file();
        let symbol = origin.export();
        let contract = self
            .by_export
            .get(&(file, &symbol.name, symbol.span.start))?;
        Some((file, *contract))
    }

    /// Block the surfaces that callers outside the facts can reach: package
    /// public API, entry points, dynamic imports, `require` reads and
    /// framework auto-imports.
    fn block_surfaces(&mut self) {
        let public: Vec<FileId> = self.input.public_api_entry_points.iter().copied().collect();
        for file in public {
            self.block_surface(file, Abstain::PublicApi);
        }
        let graph = self.input.graph;
        let entries: Vec<FileId> = graph
            .modules()
            .iter()
            .filter(|node| node.is_entry_point())
            .map(|node| node.file_id)
            .collect();
        for file in entries {
            self.block_surface(file, Abstain::EntryExport);
        }
        for resolved in self.input.resolved_modules {
            self.block_hidden_imports(resolved);
        }
    }

    /// Block each function that the value surface of `file` exposes, including
    /// namespace re-exports and ambiguous `export *` contributors.
    fn block_surface_with_ambiguities(&mut self, file: FileId, reason: Abstain) {
        let graph = self.input.graph;
        let mut stack = vec![file];
        let mut visited_files = FxHashSet::default();
        let mut visited_bindings = FxHashSet::default();
        while let Some(current) = stack.pop() {
            if !visited_files.insert(current) {
                continue;
            }
            let bindings = graph
                .unique_export_bindings(current, ExportNamespace::Value)
                .into_iter()
                .chain(graph.ambiguous_star_export_bindings_on(current, ExportNamespace::Value));
            for binding in bindings {
                if !visited_bindings.insert(binding) {
                    continue;
                }
                if let Some(source) = binding.namespace_source() {
                    stack.push(source);
                } else if let Some(id) = self.binding_contract(binding) {
                    self.block(id, reason);
                }
            }
        }
    }

    /// Scope unknown-source loads to the matched `dynamicallyLoaded` modules.
    fn block_scoped_opaque_loads(&mut self, reason: Abstain) {
        let has_opaque_load = self.input.modules.iter().any(|module| {
            !self.input.excluded.contains(&module.file_id)
                && facts(module).is_some_and(|facts| !facts.opaque_loads.is_empty())
        });
        if !has_opaque_load {
            return;
        }
        tracing::debug!(
            modules = self.input.dynamically_loaded_modules.len(),
            "constant-parameter: scoping unknown-source loads to dynamicallyLoaded modules"
        );
        for &file in self.input.dynamically_loaded_modules {
            self.block_surface_with_ambiguities(file, reason);
        }
    }

    /// Block each function that a load with an unknown source in a module
    /// of the analysis can call. When `dynamicallyLoaded` matches at least one
    /// non-excluded code module, unknown-source loads are scoped to those
    /// matched modules. Otherwise, a name that the code reads on the loaded
    /// value blocks each export of that name, also through a re-export, and a
    /// value that escapes blocks each export.
    ///
    /// A function that returns a loaded value is a loader. Each call of a
    /// loader gives the loaded value, so the rule reads the call results
    /// with the same rules. A loader with a caller that the facts do not
    /// hold is an escape.
    fn block_opaque_loads(&mut self) {
        let reason = Abstain::OpaqueModuleLoad;
        if !self.input.dynamically_loaded_modules.is_empty() {
            self.block_scoped_opaque_loads(reason);
            return;
        }
        let mut names: FxHashSet<&'a str> = FxHashSet::default();
        let mut pending: Vec<(FnId, bool)> = Vec::new();
        for module in self.input.modules {
            let Some(loads) = facts(module).map(|facts| &facts.opaque_loads) else {
                continue;
            };
            if loads.is_empty() || self.input.excluded.contains(&module.file_id) {
                continue;
            }
            self.read_loads(module.file_id, loads, &mut names, &mut pending);
        }
        let mut loaders: FxHashSet<(FnId, bool)> = FxHashSet::default();
        while let Some((id, promise)) = pending.pop() {
            if self.all_exports_blocked.contains(reason) {
                return;
            }
            if !loaders.insert((id, promise)) {
                continue;
            }
            let results = self.results.get(&id).cloned().unwrap_or_default();
            for (file, reads) in results {
                if self.input.excluded.contains(&file) {
                    continue;
                }
                let reads = if promise {
                    &reads.promise
                } else {
                    &reads.value
                };
                self.read_loads(file, reads, &mut names, &mut pending);
            }
        }
        self.block_read_names(names);
        // A loader with a hidden caller, also one that a read name blocks,
        // gives the loaded value to code that the rule does not see.
        let hidden: Vec<FileId> = loaders
            .iter()
            .filter(|(id, _)| self.has_hidden_callers(*id))
            .map(|((file, _), _)| *file)
            .collect();
        if !hidden.is_empty() {
            self.log_escape(hidden);
            self.block_all_exports(reason);
        }
    }

    /// Record the reads of loaded values in the module `file`. An escape
    /// blocks each export.
    fn read_loads(
        &mut self,
        file: FileId,
        loads: &'a OpaqueLoads,
        names: &mut FxHashSet<&'a str>,
        pending: &mut Vec<(FnId, bool)>,
    ) {
        if loads.escapes {
            self.log_escape(vec![file]);
            self.block_all_exports(Abstain::OpaqueModuleLoad);
        }
        names.extend(loads.names.iter().map(String::as_str));
        pending.extend(
            loads
                .loaders
                .iter()
                .map(|loader| ((file, loader.contract), loader.promise)),
        );
    }

    fn log_escape(&self, mut files: Vec<FileId>) {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        files.sort_unstable_by_key(|file| file.0);
        files.dedup();
        for file in files {
            if let Some(node) = self.input.graph.module(file) {
                tracing::debug!(
                    path = %node.path.display(),
                    "constant-parameter: the value of an unknown-source load escapes"
                );
            }
        }
    }

    /// `true` when a caller of the function can be outside the facts. Each
    /// reason other than a test file can hide a caller or a use.
    fn has_hidden_callers(&self, id: FnId) -> bool {
        let reasons = self.reasons.get(&id).copied().unwrap_or_default();
        reasons.0 & !Abstain::TestFile.bit() != 0
    }

    /// Block each export with a name that the code reads on a loaded value,
    /// also through a re-export.
    fn block_read_names(&mut self, names: FxHashSet<&str>) {
        let reason = Abstain::OpaqueModuleLoad;
        let graph = self.input.graph;
        if names.is_empty() || self.all_exports_blocked.contains(reason) {
            return;
        }
        let mut names: Vec<&str> = names.into_iter().collect();
        names.sort_unstable();
        let files: Vec<FileId> = graph.modules().iter().map(|node| node.file_id).collect();
        for name in names {
            for &file in &files {
                match graph.resolve_export(file, name, ExportNamespace::Value) {
                    EffectiveExportResolution::Unique(binding) => {
                        if let Some(source) = binding.namespace_source() {
                            self.block_surface(source, reason);
                        } else if let Some(id) = self.binding_contract(binding) {
                            self.block(id, reason);
                        }
                    }
                    EffectiveExportResolution::Ambiguous => self.block_name(name, reason),
                    EffectiveExportResolution::Missing => {}
                }
            }
        }
    }

    fn block_hidden_imports(&mut self, resolved: &ResolvedModule) {
        let imports = resolved
            .resolved_imports
            .iter()
            .chain(&resolved.resolved_dynamic_imports)
            .filter(|import| !import.info.is_type_only && reads_as_asset(&import.info.source))
            .filter_map(|import| import.target.internal_file_id());
        let re_exports = resolved
            .re_exports
            .iter()
            .filter(|re_export| {
                !re_export.info.is_type_only && reads_as_asset(&re_export.info.source)
            })
            .filter_map(|re_export| re_export.target.internal_file_id());
        for target in imports.chain(re_exports) {
            self.block_module(target, Abstain::AssetImport);
        }
        for import in &resolved.resolved_dynamic_imports {
            if let Some(target) = import.target.internal_file_id() {
                self.block_surface(target, Abstain::DynamicImport);
            }
        }
        for (_, targets) in &resolved.resolved_dynamic_patterns {
            for target in targets {
                self.block_surface(*target, Abstain::DynamicImport);
            }
        }
        let static_count = self
            .modules
            .get(&resolved.file_id)
            .map_or(0, |module| module.imports.len());
        for import in resolved.resolved_imports.iter().skip(static_count) {
            let Some(target) = import.target.internal_file_id() else {
                continue;
            };
            let reason = if import.target.is_synthetic_auto_import() {
                Abstain::AutoImport
            } else {
                Abstain::CommonJs
            };
            self.block_surface(target, reason);
        }
    }

    fn scan_module(&mut self, module: &'a ModuleInfo) {
        let file = module.file_id;
        let node = self.input.graph.module(file);
        let has_cjs = node.is_some_and(|node| node.has_cjs_exports());
        let facts = facts(module);
        let script = node.is_none_or(|node| is_script_path(&node.path));
        if node.is_some_and(|node| self.is_test_file(&node.path)) {
            self.block_module(file, Abstain::TestFile);
        }
        if let Some(reason) = module_reason(module, facts, has_cjs, script) {
            self.block_module(file, reason);
            if matches!(reason, Abstain::TemplateCallers | Abstain::DirectEval) {
                self.block_import_targets(module, reason);
            }
        }
        let html = node.is_some_and(|node| node.path.extension().is_some_and(|ext| ext == "html"));
        if html && facts.is_some_and(|facts| facts.template_callers) {
            // Extraction records no import of an inline script.
            self.block_scanned_targets(file, Abstain::TemplateCallers);
        }
        self.block_exports(module);
        self.block_import_references(module);
        let Some(facts) = facts else {
            self.block_unrecorded_imports(module, None);
            return;
        };
        for (index, contract) in facts.declarations.iter().enumerate() {
            if contract.incomplete.is_some()
                && let Ok(index) = u32::try_from(index)
            {
                self.block((file, index), Abstain::OpenContract);
            }
        }
        for escape in &facts.escapes {
            self.block((file, escape.contract), Abstain::ValueReference);
        }
        self.block_import_aliases(module, facts);
        self.collect_calls(module, facts);
        self.block_unrecorded_imports(module, Some(facts));
    }

    /// `true` when `path` matches a test pattern of production mode, below
    /// the project root.
    fn is_test_file(&self, path: &Path) -> bool {
        let relative = path.strip_prefix(self.input.root).unwrap_or(path);
        super::predicates::is_test_or_spec_file(relative)
    }

    /// Block exports that a caller outside the import graph can use.
    fn block_exports(&mut self, module: &ModuleInfo) {
        let file = module.file_id;
        let plugin = self.input.plugin_used_export_files.contains(&file);
        for export in module.exports.iter() {
            let Some(contract) = export_local_name(export)
                .and_then(|local| local_target(module, local, &self.classes))
            else {
                continue;
            };
            if plugin || export.is_side_effect_used() {
                self.block((file, contract), Abstain::EntryExport);
            } else if export.visibility != VisibilityTag::None
                && self.input.keep_export_tags.retains(export.visibility)
            {
                self.block((file, contract), Abstain::PublicApi);
            }
        }
    }

    /// Block each function that an import of `module` can name.
    fn block_import_targets(&mut self, module: &ModuleInfo, reason: Abstain) {
        let Some(resolved) = self.resolved.get(&module.file_id).copied() else {
            return;
        };
        for import in &resolved.resolved_imports {
            let Some(target) = import.target.internal_file_id() else {
                continue;
            };
            match import_export_name(import.info.imported_name()) {
                Some(name) => self.block_export(target, name, reason),
                None => {
                    self.block_surface(target, reason);
                    self.block_module(target, reason);
                }
            }
        }
    }

    /// Block the function that `target` exports as `name`, or each function
    /// with that export name when the name does not resolve to one export.
    fn block_export(&mut self, target: FileId, name: &str, reason: Abstain) {
        match self
            .input
            .graph
            .resolve_export(target, name, ExportNamespace::Value)
        {
            EffectiveExportResolution::Unique(binding) => {
                if let Some(source) = binding.namespace_source() {
                    self.block_surface(source, reason);
                } else if let Some(id) = self.binding_contract(binding) {
                    self.block(id, reason);
                }
            }
            EffectiveExportResolution::Ambiguous | EffectiveExportResolution::Missing => {
                self.block_name(name, Abstain::UnresolvedTarget);
            }
        }
    }

    /// The resolved import at `index`, when it matches the static import.
    fn resolved_import(&self, module: &ModuleInfo, index: usize) -> Option<&'a ResolvedImport> {
        let import = module.imports.get(index)?;
        let resolved = self
            .resolved
            .get(&module.file_id)?
            .resolved_imports
            .get(index)?;
        (resolved.info.local_name() == import.local_name() && resolved.info.span == import.span)
            .then_some(resolved)
    }

    /// Each import binding reference that is not a plain call is an escape.
    fn block_import_references(&mut self, module: &ModuleInfo) {
        for reference in module.import_binding_references.iter() {
            if reference.through.is_some()
                || matches!(
                    reference.kind,
                    ImportBindingReferenceKind::InitializerCall | ImportBindingReferenceKind::Call
                )
            {
                continue;
            }
            let index = reference.import_index as usize;
            let Some(import) = module.imports.get(index) else {
                continue;
            };
            let first = reference.member_path.split('.').next().unwrap_or("");
            let name = match import.imported_name() {
                ImportedName::Namespace if first.is_empty() => {
                    self.block_import_surface(module, index, Abstain::NamespaceEscape);
                    continue;
                }
                ImportedName::Namespace => first,
                other => match import_export_name(other) {
                    Some(name) => name,
                    None => continue,
                },
            };
            self.block_import_name(module, index, name, Abstain::ValueReference);
        }
    }

    /// The facts do not hold the calls through `import alias = tax.getTax`,
    /// so the alias is an escape of each function that it names.
    fn block_import_aliases(&mut self, module: &ModuleInfo, facts: &FunctionContractFacts) {
        for alias in facts.type_queries.iter().filter(|query| query.is_alias) {
            let index = match alias.target {
                CallTarget::Local(contract) => {
                    self.block((module.file_id, contract), Abstain::ValueReference);
                    continue;
                }
                CallTarget::Import(index) => index as usize,
            };
            let Some(import) = module.imports.get(index) else {
                continue;
            };
            // A type-only import gives no value to call.
            if import.is_type_only {
                continue;
            }
            let member = alias.member_path.split('.').next();
            match import_export_name(import.imported_name())
                .or_else(|| member.filter(|name| !name.is_empty()))
            {
                Some(name) => self.block_import_name(module, index, name, Abstain::ValueReference),
                None => self.block_import_surface(module, index, Abstain::NamespaceEscape),
            }
        }
    }

    fn block_import_surface(&mut self, module: &ModuleInfo, index: usize, reason: Abstain) {
        match self.resolved_import(module, index) {
            Some(resolved) => {
                if let Some(target) = resolved.target.internal_file_id() {
                    self.block_surface(target, reason);
                }
            }
            None => self.block_module_imports(module, reason),
        }
    }

    fn block_import_name(
        &mut self,
        module: &ModuleInfo,
        index: usize,
        name: &str,
        reason: Abstain,
    ) {
        let Some(resolved) = self.resolved_import(module, index) else {
            self.block_name(name, Abstain::UnresolvedTarget);
            return;
        };
        match &resolved.target {
            ResolveResult::Unresolvable(_) => self.block_name(name, Abstain::UnresolvedTarget),
            target => {
                if let Some(target) = target.internal_file_id() {
                    self.block_export(target, name, reason);
                }
            }
        }
    }

    /// Block each import of a module whose resolution does not line up with
    /// its facts.
    fn block_module_imports(&mut self, module: &ModuleInfo, reason: Abstain) {
        for (index, import) in module.imports.iter().enumerate() {
            match import_export_name(import.imported_name()) {
                Some(name) => self.block_import_name(module, index, name, reason),
                None if import.imported_name() == ImportedName::Namespace => {
                    self.block_import_surface(module, index, reason);
                }
                None => {}
            }
        }
    }

    fn collect_calls(&mut self, module: &'a ModuleInfo, facts: &'a FunctionContractFacts) {
        let file = module.file_id;
        for group in &facts.calls {
            match group.target {
                CallTarget::Local(contract) => self.add_calls((file, contract), file, group),
                CallTarget::Import(index) => {
                    self.collect_import_calls(module, index as usize, group);
                }
            }
        }
    }

    fn add_calls(&mut self, id: FnId, file: FileId, group: &'a FunctionCalls) {
        self.calls
            .entry(id)
            .or_default()
            .extend(group.sites.iter().map(|site| Call { file, site }));
        self.results
            .entry(id)
            .or_default()
            .push((file, &group.results));
    }

    fn collect_import_calls(
        &mut self,
        module: &ModuleInfo,
        index: usize,
        group: &'a FunctionCalls,
    ) {
        let Some(import) = module.imports.get(index) else {
            return;
        };
        let member_path = &*group.member_path;
        let (name, rest) = match import.imported_name() {
            ImportedName::Namespace => {
                let (head, rest) = member_path.split_once('.').unwrap_or((member_path, ""));
                if head.is_empty() {
                    return;
                }
                (head, rest)
            }
            other => match import_export_name(other) {
                Some(name) => (name, member_path),
                None => return,
            },
        };
        let Some(resolved) = self.resolved_import(module, index) else {
            self.block_name(name, Abstain::UnresolvedTarget);
            return;
        };
        let target = match &resolved.target {
            ResolveResult::Unresolvable(_) => {
                self.block_name(name, Abstain::UnresolvedTarget);
                return;
            }
            target => match target.internal_file_id() {
                Some(target) => target,
                None => return,
            },
        };
        let binding = match self
            .input
            .graph
            .resolve_export(target, name, ExportNamespace::Value)
        {
            EffectiveExportResolution::Unique(binding) => binding,
            EffectiveExportResolution::Ambiguous | EffectiveExportResolution::Missing => {
                self.block_name(name, Abstain::UnresolvedTarget);
                return;
            }
        };
        if let Some(source) = binding.namespace_source() {
            self.block_surface(source, Abstain::NamespaceEscape);
            return;
        }
        let Some(id) = self.binding_contract(binding) else {
            return;
        };
        if rest.is_empty() {
            self.add_calls(id, module.file_id, group);
        } else {
            // `f.call(...)`, `f.apply(...)` or `f.bind(...)` shift or hide
            // the arguments.
            self.block(id, Abstain::ValueReference);
        }
    }

    /// Block the target of an import whose uses the facts do not hold.
    ///
    /// The facts record a call or a reference only for an admitted import
    /// binding. A binding that is used but has no recorded use, and a call
    /// that the visitor saw but the call facts do not hold, hide a caller.
    fn block_unrecorded_imports(
        &mut self,
        module: &ModuleInfo,
        facts: Option<&FunctionContractFacts>,
    ) {
        let Some(resolved) = self.resolved.get(&module.file_id).copied() else {
            return;
        };
        let recorded: FxHashSet<(u32, u32)> = facts
            .into_iter()
            .flat_map(FunctionContractFacts::call_sites)
            .filter_map(|(target, _, site)| match target {
                CallTarget::Import(index) => Some((index, site.span_start)),
                CallTarget::Local(_) => None,
            })
            .collect();
        let referenced: FxHashSet<u32> = module
            .import_binding_references
            .iter()
            .map(|reference| reference.import_index)
            .chain(recorded.iter().map(|(index, _)| *index))
            .collect();
        for (index, import) in module.imports.iter().enumerate() {
            let Ok(index_u32) = u32::try_from(index) else {
                break;
            };
            if import.is_type_only || import.local_name().is_empty() {
                continue;
            }
            let used = !resolved
                .unused_import_bindings
                .iter()
                .any(|name| name == import.local_name());
            let missed_call = module.imported_call_sites.iter().any(|call| {
                call.local_name == import.local_name()
                    && !recorded.contains(&(index_u32, call.span_start))
            });
            if (used && !referenced.contains(&index_u32)) || missed_call {
                self.block_module_import(module, index, Abstain::ValueReference);
            }
        }
    }

    fn block_module_import(&mut self, module: &ModuleInfo, index: usize, reason: Abstain) {
        let Some(import) = module.imports.get(index) else {
            return;
        };
        match import_export_name(import.imported_name()) {
            Some(name) => self.block_import_name(module, index, name, reason),
            None => self.block_import_surface(module, index, reason),
        }
    }

    fn emit(&mut self) -> Vec<ConstantParameter> {
        let mut findings = Vec::new();
        for module in self.input.modules {
            let Some(facts) = facts(module) else {
                continue;
            };
            let reachable = self
                .input
                .graph
                .modules()
                .get(module.file_id.0 as usize)
                .is_some_and(|node| node.is_runtime_reachable());
            if !reachable {
                continue;
            }
            for (index, contract) in facts.declarations.iter().enumerate() {
                let Ok(index) = u32::try_from(index) else {
                    break;
                };
                let id = (module.file_id, index);
                if self.blocked.contains_key(&id) {
                    continue;
                }
                let calls = self.calls.get(&id).map_or(&[][..], Vec::as_slice);
                if calls.len() < MIN_CALL_SITES {
                    self.block(id, Abstain::TooFewCalls);
                    continue;
                }
                findings.extend(self.contract_findings(module, contract, calls));
            }
        }
        findings
    }

    fn contract_findings(
        &self,
        module: &ModuleInfo,
        contract: &FunctionContract,
        calls: &[Call<'a>],
    ) -> Vec<ConstantParameter> {
        let mut findings = Vec::new();
        for (index, param) in contract.params.iter().enumerate() {
            let Ok(index) = u32::try_from(index) else {
                break;
            };
            if param.is_rest {
                continue;
            }
            match (param.kind, param.name.as_deref()) {
                (ParamKind::Identifier, Some(name)) if !param.written => {
                    let counted: Vec<Call<'a>> = calls
                        .iter()
                        .copied()
                        .filter(|call| !values::is_pass_through(call.site, index))
                        .collect();
                    let verdict = self.parameter_verdict(param, index, &counted);
                    // Each call omits the whole object or passes one value, so
                    // a finding for each key repeats this verdict.
                    if verdict
                        .as_ref()
                        .is_none_or(|(reason, _)| *reason == ConstantParameterReason::UnusedDefault)
                    {
                        findings.extend(self.key_findings(module, contract, param, index, calls));
                    }
                    let subject = Subject {
                        index,
                        name,
                        option_key: None,
                        optional: param.optional,
                        span_start: param.span_start,
                        has_default: param.has_default,
                        condition_reads: param.condition_reads,
                    };
                    findings.extend(self.checked_finding(
                        module, contract, param, &subject, verdict, &counted, calls,
                    ));
                }
                (ParamKind::Object, _) => {
                    findings.extend(self.key_findings(module, contract, param, index, calls));
                }
                _ => {}
            }
        }
        findings
    }

    /// The findings for the option keys of one parameter. A named parameter
    /// gives only `never-passed`.
    fn key_findings(
        &self,
        module: &ModuleInfo,
        contract: &FunctionContract,
        param: &ParamFact,
        index: u32,
        calls: &[Call<'a>],
    ) -> Vec<ConstantParameter> {
        let mut findings = Vec::new();
        for key in param.keys.iter().filter(|key| !key.written) {
            let counted: Vec<Call<'a>> = calls
                .iter()
                .copied()
                .filter(|call| !values::is_key_pass_through(call.site, index, &key.key))
                .collect();
            let verdict = self
                .key_verdict(param, key, index, &counted)
                .filter(|(reason, _)| {
                    param.kind == ParamKind::Object
                        || *reason == ConstantParameterReason::NeverPassed
                });
            let subject = Subject {
                index,
                name: &key.binding,
                option_key: Some(&key.key),
                optional: param.optional,
                span_start: key.span_start,
                has_default: key.has_default,
                condition_reads: key.condition_reads,
            };
            findings.extend(
                self.checked_finding(module, contract, param, &subject, verdict, &counted, calls),
            );
        }
        findings
    }

    /// The finding for one subject, unless too few calls count, a self-call
    /// passes a never-passed subject on, or a suppression covers it.
    #[expect(
        clippy::too_many_arguments,
        reason = "the subject, its verdict and both call lists belong together"
    )]
    fn checked_finding(
        &self,
        module: &ModuleInfo,
        contract: &FunctionContract,
        param: &ParamFact,
        subject: &Subject<'_>,
        verdict: Option<(ConstantParameterReason, Option<values::Value<'a>>)>,
        counted: &[Call<'a>],
        calls: &[Call<'a>],
    ) -> Option<ConstantParameter> {
        if counted.len() < MIN_CALL_SITES {
            return None;
        }
        let (reason, value) = verdict?;
        // A self-call that passes the subject on carries a value that the
        // function made, such as a cycle cache, so the default is not the
        // only value.
        if reason == ConstantParameterReason::NeverPassed && counted.len() < calls.len() {
            return None;
        }
        if self.suppressed(module.file_id, subject.span_start)
            || self.suppressed(module.file_id, param.span_start)
            || self.suppressed(module.file_id, contract.span_start)
        {
            return None;
        }
        Some(self.finding(module, contract, subject, (reason, value), counted))
    }

    fn suppressed(&self, file: FileId, offset: u32) -> bool {
        let (line, _) = byte_offset_to_line_col(self.input.line_offsets_by_file, file, offset);
        (self.input.is_suppressed)(file, line)
    }

    fn finding(
        &self,
        module: &ModuleInfo,
        contract: &FunctionContract,
        subject: &Subject<'_>,
        (reason, value): (ConstantParameterReason, Option<values::Value<'a>>),
        calls: &[Call<'_>],
    ) -> ConstantParameter {
        let offsets = self.input.line_offsets_by_file;
        let (line, col) = byte_offset_to_line_col(offsets, module.file_id, subject.span_start);
        let mut sites: Vec<ConstantParameterCallSite> = calls
            .iter()
            .filter_map(|call| {
                let node = self.input.graph.module(call.file)?;
                let (line, col) = byte_offset_to_line_col(offsets, call.file, call.site.span_start);
                Some(ConstantParameterCallSite {
                    path: node.path.clone(),
                    line,
                    col,
                })
            })
            .collect();
        sites.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(a.line.cmp(&b.line))
                .then(a.col.cmp(&b.col))
        });
        sites.dedup();
        sites.truncate(MAX_INSPECTED_CALL_SITES);
        let path = self
            .input
            .graph
            .modules()
            .get(module.file_id.0 as usize)
            .map_or_else(|| Path::new("").to_path_buf(), |node| node.path.clone());
        ConstantParameter {
            path,
            function_name: contract.binding_name.to_string(),
            parameter_name: subject.name.to_string(),
            parameter_index: subject.index,
            option_key: subject.option_key.map(str::to_string),
            line,
            col,
            reason,
            evidence: None,
            value: value.map(values::Value::wire),
            optional: subject.optional,
            has_default: subject.has_default,
            condition_reads: subject.condition_reads,
            call_site_count: u32::try_from(calls.len()).unwrap_or(u32::MAX),
            inspected_call_sites: sites,
            explanation: constant_parameter_explanation(reason, subject.option_key.is_some(), None),
        }
    }
}

/// `true` when an import specifier can read its module as text, as a file
/// or through a loader: a query such as `./op.ts?raw`, or a webpack inline
/// loader request such as `raw-loader!./op.ts`. A `!` can also be part of a
/// plain file name, so the check can only hide a finding, never add one.
fn reads_as_asset(specifier: &str) -> bool {
    specifier.contains(['?', '!'])
}

fn facts(module: &ModuleInfo) -> Option<&FunctionContractFacts> {
    module.function_contracts.as_deref()
}

/// The real directory of an installed package that is local source, such as
/// a `link:` or `file:` dependency, from the nearest `node_modules` above
/// `from`.
fn linked_package_dir(from: &Path, package: &str) -> Option<PathBuf> {
    let installed = fallow_io::audit_snapshot::lookup_ancestors(from)
        .skip(1)
        .map(|dir| dir.join("node_modules").join(package))
        .find(|candidate| candidate.exists())?;
    let real = dunce::canonicalize(installed).ok()?;
    let in_node_modules = real
        .components()
        .any(|component| component.as_os_str() == "node_modules");
    (!in_node_modules).then_some(real)
}

/// `true` for a TypeScript declaration file, which holds no code that runs.
fn is_declaration_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [".d.ts", ".d.mts", ".d.cts"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        })
}

/// The reason that opens each contract of a module.
fn module_reason(
    module: &ModuleInfo,
    facts: Option<&FunctionContractFacts>,
    has_cjs: bool,
    script: bool,
) -> Option<Abstain> {
    if facts.is_some_and(|facts| facts.template_callers) || !script {
        return Some(Abstain::TemplateCallers);
    }
    if facts.is_some_and(|facts| facts.direct_eval) {
        return Some(Abstain::DirectEval);
    }
    if has_cjs {
        return Some(Abstain::CommonJs);
    }
    if module.imports.is_empty() && module.exports.is_empty() && module.re_exports.is_empty() {
        return Some(Abstain::ClassicScript);
    }
    None
}

/// `true` for an analyzed JS, TS, or component module that can export runtime
/// code reached by `import()` or `require()`. Excludes declaration files and
/// non-code assets such as CSS, HTML, and GraphQL.
fn is_code_module_path(path: &Path) -> bool {
    !is_declaration_path(path)
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension,
                    "js" | "jsx"
                        | "mjs"
                        | "cjs"
                        | "gjs"
                        | "ts"
                        | "tsx"
                        | "mts"
                        | "cts"
                        | "gts"
                        | "vue"
                        | "svelte"
                        | "astro"
                        | "mdx"
                )
            })
}

/// `true` for a file that holds only JavaScript or TypeScript module code.
/// Another host, such as an HTML page, can call a function from markup or
/// an inline script that the facts do not see.
fn is_script_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
            )
        })
}

/// The export name that a named or default import reads.
fn import_export_name(imported: ImportedName<&str>) -> Option<&str> {
    match imported {
        ImportedName::Named(name) => Some(name),
        ImportedName::Default => Some("default"),
        ImportedName::Namespace | ImportedName::SideEffect => None,
    }
}

/// The local binding that an export names.
fn export_local_name(export: &ExportInfo) -> Option<&str> {
    export.local_name().or(match &export.name {
        ExportName::Named(name) => Some(name.as_str()),
        ExportName::Default => None,
    })
}

/// The class targets of each module, by the local name of the class: the
/// index after the function contracts. Empty without type-aware mode.
type ClassTargets<'a> = FxHashMap<FileId, FxHashMap<&'a str, u32>>;

/// The file, the name and the position of an export.
type ExportKey<'a> = (FileId, &'a ExportName, u32);

fn class_targets(modules: &[ModuleInfo]) -> ClassTargets<'_> {
    let mut targets = ClassTargets::default();
    for module in modules {
        let offset = facts(module).map_or(0, |facts| facts.declarations.len());
        let classes: FxHashMap<&str, u32> = candidates::method_classes(module)
            .enumerate()
            .filter_map(|(at, class)| Some((class.local, u32::try_from(offset + at).ok()?)))
            .collect();
        if !classes.is_empty() {
            targets.insert(module.file_id, classes);
        }
    }
    targets
}

/// The function contract that `local` names, or the class target.
fn local_target(module: &ModuleInfo, local: &str, classes: &ClassTargets<'_>) -> Option<u32> {
    local_contract(module, local).or_else(|| {
        classes
            .get(&module.file_id)
            .and_then(|targets| targets.get(local).copied())
    })
}

/// The count of targets of a module: its function contracts and its class
/// targets.
fn target_count(module: &ModuleInfo, classes: &ClassTargets<'_>) -> usize {
    facts(module).map_or(0, |facts| facts.declarations.len())
        + classes.get(&module.file_id).map_or(0, FxHashMap::len)
}

fn local_contract(module: &ModuleInfo, local: &str) -> Option<u32> {
    let index = facts(module)?
        .declarations
        .iter()
        .position(|contract| &*contract.binding_name == local)?;
    u32::try_from(index).ok()
}

/// Each exported contract of a module, with its export. Each class target
/// counts as a contract too.
fn exported_contracts<'m>(
    module: &'m ModuleInfo,
    classes: &ClassTargets<'_>,
) -> impl Iterator<Item = (u32, &'m ExportInfo)> {
    module
        .exports
        .iter()
        .filter(|export| !export.is_type_only())
        .filter_map(|export| {
            let contract = local_target(module, export_local_name(export)?, classes)?;
            Some((contract, export))
        })
}

/// The most modules with a parse error that the debug log names.
const MAX_LOGGED_BROKEN_MODULES: usize = 20;

/// Log the modules whose parse error blocks each function, for
/// `RUST_LOG=fallow_core=debug`.
fn log_broken_modules(graph: &ModuleGraph, broken: &[&ModuleInfo]) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    tracing::debug!(
        modules = broken.len(),
        "constant-parameter blocked by parse errors"
    );
    for module in broken.iter().take(MAX_LOGGED_BROKEN_MODULES) {
        let Some(node) = graph.module(module.file_id) else {
            continue;
        };
        tracing::debug!(
            path = %node.path.display(),
            errors = module.parse_error_count,
            panicked = module.parse_panicked(),
            "constant-parameter parse error"
        );
    }
}

/// Log the counts of the gate, for `RUST_LOG=fallow_core=debug`.
fn log_stats(stats: Option<&GateStats>) {
    let Some(stats) = stats else {
        return;
    };
    tracing::debug!(
        contracts = stats.contracts,
        reachable = stats.reachable,
        passed = stats.passed,
        findings = stats.findings,
        "constant-parameter gate"
    );
    for (reason, count) in &stats.reasons {
        tracing::debug!(
            reason = reason.code(),
            first = count.first,
            any = count.any,
            only = count.only,
            "constant-parameter abstained"
        );
    }
}

/// Run the enabled rules that need a complete set of callers.
pub(super) fn populate(input: &mut super::PostDetectionInput<'_, '_>) {
    let config = input.config;
    let parameters = config.constant_parameters_enabled();
    let return_keys = config.unused_return_keys_enabled();
    let argument_keys = config.unused_argument_keys_enabled();
    if !parameters && !return_keys && !argument_keys {
        return;
    }
    let matchers = super::unused_exports::compile_plugin_matchers(input.plugin_result);
    let plugin_used_export_files: FxHashSet<FileId> = if matchers.is_empty() {
        FxHashSet::default()
    } else {
        input
            .graph
            .modules()
            .iter()
            .filter(|node| {
                let relative = node.path.strip_prefix(&config.root).unwrap_or(&node.path);
                let relative = relative.to_string_lossy().replace('\\', "/");
                matchers.any_match(&relative)
            })
            .map(|node| node.file_id)
            .collect()
    };
    let dynamically_loaded_modules: Vec<FileId> =
        crate::discover::compile_dynamically_loaded_glob_set(&config.dynamically_loaded)
            .map_or_else(Vec::new, |glob_set| {
                input
                    .modules
                    .iter()
                    .filter(|module| !input.excluded.contains(&module.file_id))
                    .filter(|module| {
                        input.graph.module(module.file_id).is_some_and(|node| {
                            if !is_code_module_path(&node.path) {
                                return false;
                            }
                            let relative =
                                node.path.strip_prefix(&config.root).unwrap_or(&node.path);
                            let relative = relative.to_string_lossy().replace('\\', "/");
                            glob_set.is_match(relative)
                        })
                    })
                    .map(|module| module.file_id)
                    .collect()
            });
    let suppressions = input.suppressions;
    let is_suppressed =
        |file: FileId, line: u32| suppressions.is_suppressed(file, line, Rule::ConstantParameter);
    let caller_input = ConstantParameterInput {
        root: &config.root,
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        public_api_entry_points: input.public_api_entry_points,
        plugin_used_export_files: &plugin_used_export_files,
        workspaces: input.workspaces,
        declared_deps: input.declared_deps,
        line_offsets_by_file: input.line_offsets_by_file,
        is_suppressed: &is_suppressed,
        excluded: input.excluded,
        type_aware: parameters && config.type_aware.enabled,
        keep_export_tags: &config.keep_export_tags,
        dynamically_loaded_modules: &dynamically_loaded_modules,
    };
    let gate = closed_callers(&caller_input);
    if return_keys {
        input.results.unused_return_keys = gate.unused_return_keys(suppressions);
    }
    if argument_keys {
        input.results.unused_argument_keys = gate.unused_argument_keys(suppressions);
    }
    if !parameters {
        return;
    }
    let evaluation = find_constant_parameters(gate);
    #[cfg(test)]
    tests::record(
        input.graph,
        input.modules,
        &evaluation.abstained,
        evaluation.stats.as_ref(),
    );
    log_stats(evaluation.stats.as_ref());
    input.results.constant_parameter_candidates = evaluation.candidates;
    input.results.constant_parameters = evaluation
        .findings
        .into_iter()
        .map(crate::results::ConstantParameterFinding::with_actions)
        .collect();
}

#[path = "constant_parameter_specifiers.rs"]
mod specifiers;

#[path = "constant_parameter_values.rs"]
mod values;

#[path = "constant_parameter_candidates.rs"]
mod candidates;

#[cfg(test)]
#[path = "constant_parameter_tests.rs"]
mod tests;
