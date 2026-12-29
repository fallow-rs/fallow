//! Check consumers outside the analysis graph before a batch changes source files.

use std::path::{Path, PathBuf};

use fallow_config::{PackageJson, ResolvedConfig, ResolvedConfigFlags, WorkspaceInfo};
use fallow_graph::resolve::{
    ResolveAllImportsInput, ResolveResult, is_path_alias, resolve_all_imports,
};
use fallow_io::read_guard::{ReadRefusal, read_bytes_inside_resolved};
use fallow_types::discover::{DiscoveredFile, DiscoveredSymlinks, FileId};
use fallow_types::extract::{ImportedName, MemberAccess, ModuleInfo};
use fallow_types::output_dead_code::MutationEvidence;
use fallow_types::path_util::display_relative;
use fallow_types::results::{AnalysisResults, UnusedMember};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::{ExportCandidates, PlanRequest, SkipReason, class_members};
use crate::discover::SOURCE_EXTENSIONS;
use crate::module_graph::{ImportTarget, NamedReExport, RetainedModuleGraph};

/// The entry type of an enum member removal.
pub(super) const REMOVE_ENUM_MEMBER: &str = "remove_enum_member";

const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

// Flush after either threshold. A large file can exceed the byte threshold by itself.
const BATCH_FILES: usize = 64;
const BATCH_BYTES: usize = 1024 * 1024;

#[derive(Default)]
struct Imports {
    all: Option<String>,
    named: FxHashMap<String, String>,
    accesses: FxHashMap<String, String>,
}

impl Imports {
    fn importer(&self, name: &str) -> Option<&str> {
        self.all
            .as_deref()
            .or_else(|| self.named.get(name).map(String::as_str))
    }
}

type ImportMap = FxHashMap<PathBuf, Imports>;

#[derive(Default)]
pub(super) struct Consumers {
    excluded: ImportMap,
    tests: ImportMap,
    /// The part of `tests` whose path alias has no resolved target. The
    /// test-side scan of a production run cannot see these imports.
    unresolved_tests: ImportMap,
}

/// The normal export check only needs named re-exports. An excluded
/// consumer can also reach the owner of a member through a star re-export.
pub(super) fn include_star_exports(graph: &RetainedModuleGraph, edges: &mut Vec<NamedReExport>) {
    let graph = graph.as_graph();
    for node in graph.modules() {
        for edge in node.re_exports.iter().filter(|edge| edge.imports_star()) {
            if let Some(source) = graph.module(edge.source_file) {
                edges.push(NamedReExport {
                    path: node.path.clone(),
                    exported_name: edge.exported_name(graph).to_owned(),
                    source_path: source.path.clone(),
                    imported_name: "*".to_owned(),
                    target: ImportTarget::Value,
                });
            }
        }
    }
}

type Routes<'a> = FxHashMap<&'a Path, Vec<&'a NamedReExport>>;

/// Include only barrels that can lead to a removal. The reverse walk
/// finds those barrels. The forward edges retain each public alias.
fn routes<'a>(targets: &mut FxHashSet<&'a PathBuf>, edges: &'a [NamedReExport]) -> Routes<'a> {
    let mut incoming = Routes::default();
    for edge in edges {
        incoming.entry(&edge.source_path).or_default().push(edge);
    }
    let mut routes = Routes::default();
    let mut pending: Vec<_> = targets.iter().copied().collect();
    while let Some(path) = pending.pop() {
        if let Some(parents) = incoming.remove(path.as_path()) {
            for edge in parents {
                routes.entry(&edge.path).or_default().push(edge);
                if targets.insert(&edge.path) {
                    pending.push(&edge.path);
                }
            }
        }
    }
    routes
}

fn record(
    imports: &mut ImportMap,
    routes: &Routes<'_>,
    path: &Path,
    name: ImportedName<&str>,
    importer: &str,
    accesses: &[&str],
) {
    let name = match name {
        ImportedName::Named(name) => Some(name),
        ImportedName::Default => Some("default"),
        ImportedName::Namespace => None,
        ImportedName::SideEffect => return,
    };
    let mut pending = vec![(path, name)];
    while let Some((path, name)) = pending.pop() {
        let seen = imports.entry(path.to_owned()).or_default();
        for &access in accesses {
            seen.accesses
                .entry(access.to_owned())
                .or_insert_with(|| importer.to_owned());
        }
        if seen.all.is_some() || name.is_some_and(|name| seen.named.contains_key(name)) {
            continue;
        }
        if let Some(name) = name {
            seen.named.insert(name.to_owned(), importer.to_owned());
        } else {
            seen.all = Some(importer.to_owned());
        }
        for edge in routes.get(path).into_iter().flatten() {
            if edge.exported_name == "*" {
                if name != Some("default") {
                    pending.push((&edge.source_path, name));
                }
            } else if name.is_none_or(|name| name == edge.exported_name) {
                let source = edge.imported_name.as_str();
                pending.push((&edge.source_path, (source != "*").then_some(source)));
            }
        }
    }
}

pub(super) enum Scan {
    Complete(Consumers),
    Incomplete(String),
}

impl Default for Scan {
    fn default() -> Self {
        Self::Complete(Consumers::default())
    }
}

impl Scan {
    pub(super) fn run(
        opts: &PlanRequest<'_>,
        results: &AnalysisResults,
        exports: &ExportCandidates<'_>,
    ) -> Self {
        let classes: FxHashSet<_> = results
            .unused_class_members
            .iter()
            .filter(|finding| {
                class_members::candidate(finding) && finding.may_auto_apply_mutation()
            })
            .map(|finding| (&finding.member.path, &finding.member.parent_name))
            .collect();
        let mut targets: FxHashSet<_> = results
            .unused_enum_members
            .iter()
            .filter(|finding| finding.may_auto_apply_mutation())
            .map(|finding| &finding.member.path)
            .chain(classes.iter().map(|(path, _)| *path))
            .collect();
        let check_members = !targets.is_empty();
        targets.extend(
            exports
                .by_file
                .keys()
                .filter(|path| !exports.caveats_by_file.contains_key(*path)),
        );
        if targets.is_empty() {
            return Self::default();
        }
        // A consumer of a subclass or an exported instance can call a
        // method without a direct import of the class that declares it.
        let class_imports = opts
            .graph
            .imports
            .iter()
            .filter(|edge| classes.contains(&(&edge.source_path, &edge.imported_name)));
        targets.extend(class_imports.clone().map(|edge| &edge.path));
        let routes = routes(&mut targets, &opts.graph.re_exports);
        let mut consumers = match scan(opts, &targets, &routes, check_members) {
            Ok(consumers) => consumers,
            Err(help) => return Self::Incomplete(help),
        };
        for edge in class_imports {
            for map in [&mut consumers.excluded, &mut consumers.tests] {
                if let Some(uses) = map.get(&edge.path).map(|imports| imports.accesses.clone()) {
                    map.entry(edge.source_path.clone())
                        .or_default()
                        .accesses
                        .extend(uses);
                }
            }
        }
        Self::Complete(consumers)
    }

    pub(super) fn protect_exports(
        &self,
        root: &Path,
        exports: &mut ExportCandidates<'_>,
        fixes: &mut Vec<Value>,
    ) {
        for (path, names) in super::in_path_order(&mut exports.by_file) {
            if exports.caveats_by_file.contains_key(path) {
                continue;
            }
            names.retain(|export| {
                let reason = match self {
                    Self::Incomplete(help) => Refusal::Incomplete(help),
                    Self::Complete(consumers) => {
                        let Some(importer) = consumers
                            .excluded
                            .get(path)
                            .and_then(|imports| imports.importer(&export.export_name))
                        else {
                            return true;
                        };
                        Refusal::Imported(importer)
                    }
                };
                fixes.push(reason.record(
                    root,
                    path,
                    export.line,
                    "remove_export",
                    &export.export_name,
                ));
                false
            });
        }
        exports.by_file.retain(|_, names| !names.is_empty());
    }

    pub(super) fn withhold_member(
        &self,
        root: &Path,
        kind: &str,
        member: &UnusedMember,
        fixes: &mut Vec<Value>,
    ) -> bool {
        let reason = match self {
            Self::Incomplete(help) => Refusal::Incomplete(help),
            Self::Complete(consumers) => {
                // The test-side scan names the test files that read an enum
                // member, so a resolved import of the enum withholds nothing.
                let tests = if kind == REMOVE_ENUM_MEMBER {
                    &consumers.unresolved_tests
                } else {
                    &consumers.tests
                };
                let importer = [&consumers.excluded, tests]
                    .into_iter()
                    .filter_map(|map| map.get(&member.path))
                    .find_map(|imports| {
                        imports.importer(&member.parent_name).or_else(|| {
                            imports
                                .accesses
                                .get(&member.member_name)
                                .map(String::as_str)
                        })
                    });
                let Some(importer) = importer else {
                    return false;
                };
                Refusal::Imported(importer)
            }
        };
        let mut record = reason.record(root, &member.path, member.line, kind, &member.member_name);
        record["parent"] = json!(member.parent_name);
        fixes.push(record);
        true
    }
}

enum Refusal<'a> {
    Imported(&'a str),
    Incomplete(&'a str),
}

impl Refusal<'_> {
    fn record(self, root: &Path, path: &Path, line: u32, kind: &str, name: &str) -> Value {
        let (reason, help) = match self {
            Self::Imported(importer) => (
                fallow_output::FixJsonOutput::EXCLUDED_IMPORTER,
                format!(
                    "The excluded file `{importer}` imports this code. Check that import before you remove the code."
                ),
            ),
            Self::Incomplete(help) => (
                SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str(),
                help.to_owned(),
            ),
        };
        json!({
            "type": kind,
            "path": display_relative(root, path),
            "line": line,
            "name": name,
            "skipped": true,
            "skip_reason": reason,
            "help": help,
        })
    }
}

/// The production check uses a second graph for the test uses of exports and
/// enum members. The class member check still needs to see these files.
fn production_graph(config: Option<&ResolvedConfig>) -> FxHashSet<PathBuf> {
    let Some(config) = config.filter(|config| config.production()) else {
        return FxHashSet::default();
    };
    let mut full = config.clone();
    full.runtime = full.runtime.without(ResolvedConfigFlags::PRODUCTION);
    crate::discover::discover_files_and_config_candidates(&full, &[])
        .0
        .into_iter()
        .map(|file| file.path)
        .collect()
}

/// Only a package that contains a target can supply a package name for it.
/// Check each directory once, including a member above the analysis root.
fn packages(base: &Path, targets: &FxHashSet<&PathBuf>) -> Vec<WorkspaceInfo> {
    let mut seen = FxHashSet::default();
    let mut packages = Vec::new();
    for target in targets {
        for dir in target
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(base))
        {
            if !seen.insert(dir) {
                break;
            }
            let manifest = dir.join("package.json");
            if manifest.is_file()
                && let Ok(pkg) = PackageJson::load_inside(base, &manifest)
                && let Some(name) = pkg.name
            {
                packages.push(WorkspaceInfo {
                    root: dir.to_owned(),
                    name,
                    is_internal_dependency: false,
                });
            }
        }
    }
    packages.sort_by(|a, b| a.root.cmp(&b.root));
    packages
}

/// An index file can also occur under its directory name. A package entry
/// can have a public name that has no part of the target path.
fn needles<'a>(
    targets: &FxHashSet<&'a PathBuf>,
    packages: &'a [WorkspaceInfo],
) -> Vec<memchr::memmem::Finder<'a>> {
    let mut words = FxHashSet::default();
    for target in targets {
        if let Some(stem) = target.file_stem() {
            words.insert(stem.as_encoded_bytes());
            if stem == "index"
                && let Some(dir) = target.parent().and_then(Path::file_name)
            {
                words.insert(dir.as_encoded_bytes());
                words.extend([b"\".".as_slice(), b"'.", b"`."]);
            }
        }
    }
    words.extend(packages.iter().map(|pkg| pkg.name.as_bytes()));
    // A package import, a path alias, a glob or an escape can hide the stem.
    words.extend([b"\\".as_slice(), b"`", b"import.meta.glob"]);
    words.into_iter().map(memchr::memmem::Finder::new).collect()
}

fn may_import(bytes: &[u8], words: &[memchr::memmem::Finder<'_>]) -> bool {
    let mut quotes = memchr::memchr3_iter(b'\'', b'"', b'`', bytes).peekable();
    quotes.peek().is_some()
        && (words.iter().any(|word| word.find(bytes).is_some())
            || quotes.any(|i| matches!(bytes.get(i + 1), Some(b'#' | b'@' | b'~' | b'$'))))
}

fn parse(path: &Path, source: &str) -> Option<ModuleInfo> {
    // The scan assigns graph IDs in path order after it drops files without imports.
    let module = fallow_extract::parse_source_with_request(
        FileId(0),
        path,
        source,
        &fallow_extract::ParseRequest {
            needs: fallow_extract::ParseNeeds::default(),
            flag_patterns: &fallow_extract::FlagPatterns::default(),
            cancellation: None,
            mode: fallow_types::shared_state::ExtractionMode::default(),
            observer: None,
        },
    );
    (!module.parse_panicked() && !module.parse_nesting_too_deep()).then_some(module)
}

fn file_limit() -> usize {
    #[cfg(feature = "testing")]
    if let Ok(value) = std::env::var("FALLOW_TEST_EXCLUDED_IMPORTER_LIMIT")
        && let Ok(limit) = value.parse::<usize>()
    {
        return limit.min(MAX_FILES);
    }
    MAX_FILES
}

fn scan_error(base: &Path, path: &Path, why: &str) -> String {
    format!(
        "Fallow could not check `{}` for imports. {why}",
        display_relative(base, path)
    )
}

fn scan(
    opts: &PlanRequest<'_>,
    targets: &FxHashSet<&PathBuf>,
    routes: &Routes<'_>,
    check_members: bool,
) -> Result<Consumers, String> {
    let base = fallow_config::project_scope_base(opts.root);
    let packages = packages(&base, targets);
    let words = needles(targets, &packages);
    let full = production_graph(opts.config);
    let mut files = Vec::new();
    let mut modules = Vec::new();
    let mut batch = Vec::new();
    let mut batch_bytes = 0;
    let mut files_left = file_limit();
    let mut bytes_left = MAX_BYTES;
    let mut walk = ignore::WalkBuilder::new(&base)
        .standard_filters(false)
        .filter_entry(|entry| entry.file_name() != "node_modules" && entry.file_name() != ".git")
        .sort_by_file_path(Path::cmp)
        .build();
    let read: Result<(), String> = walk.try_for_each(|entry| {
        let entry =
            entry.map_err(|error| format!("Fallow could not check excluded files. {error}"))?;
        let path = entry.path();
        if entry.file_type().is_some_and(|kind| kind.is_dir())
            || !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| SOURCE_EXTENSIONS.contains(&ext))
            || opts.captured_hashes.contains_key(path)
            || (!check_members && full.contains(path))
        {
            return Ok(());
        }
        let stopped = |why: &str| scan_error(&base, path, why);
        files_left = files_left
            .checked_sub(1)
            .ok_or_else(|| stopped("The scan reached its file limit."))?;
        let bytes = read_bytes_inside_resolved(&base, &base, path, bytes_left).map_err(
            |error| match error {
                ReadRefusal::TooLarge { .. } => stopped("The scan reached its 256 MiB limit."),
                _ => stopped("Check that Fallow can read this file."),
            },
        )?;
        bytes_left -= bytes.len() as u64;
        if !may_import(&bytes, &words) {
            return Ok(());
        }
        let source =
            String::from_utf8(bytes).map_err(|_| stopped("The file contains invalid UTF-8."))?;
        batch_bytes += source.len();
        batch.push((entry.into_path(), source));
        if batch.len() >= BATCH_FILES || batch_bytes >= BATCH_BYTES {
            parse_batch(&base, &mut batch, check_members, &mut files, &mut modules)?;
            batch_bytes = 0;
        }
        Ok(())
    });
    // Report a parse error in the last batch before a later read error.
    parse_batch(&base, &mut batch, check_members, &mut files, &mut modules)?;
    read?;
    if modules.is_empty() {
        return Ok(Consumers::default());
    }
    for path in targets {
        files.push(DiscoveredFile {
            id: next_id(&files)?,
            path: (*path).clone(),
            size_bytes: 0,
        });
    }
    Ok(resolve(&base, &packages, &files, &modules, routes, &full))
}

/// Use the analysis pool for independent parses. Keep the order of the
/// walk for file IDs, the first failure and the importer in each message.
fn parse_batch(
    base: &Path,
    batch: &mut Vec<(PathBuf, String)>,
    check_members: bool,
    files: &mut Vec<DiscoveredFile>,
    modules: &mut Vec<ModuleInfo>,
) -> Result<(), String> {
    if batch.is_empty() {
        return Ok(());
    }
    let parsed: Vec<_> = batch
        .par_iter()
        .map(|(path, source)| parse(path, source))
        .collect();
    for ((path, source), module) in batch.drain(..).zip(parsed) {
        let module =
            module.ok_or_else(|| scan_error(base, &path, "Fallow could not parse the file."))?;
        if module.imports.is_empty()
            && module.re_exports.is_empty()
            && module.dynamic_imports.is_empty()
            && module.dynamic_import_patterns.is_empty()
            && module.require_calls.is_empty()
        {
            continue;
        }
        let id = next_id(files)?;
        files.push(DiscoveredFile {
            id,
            path,
            size_bytes: source.len() as u64,
        });
        // Keep only the edges and member reads.
        modules.push(ModuleInfo {
            imports: module.imports,
            re_exports: module.re_exports,
            dynamic_imports: module.dynamic_imports,
            dynamic_import_patterns: module.dynamic_import_patterns,
            require_calls: module.require_calls,
            member_accesses: if check_members {
                module.member_accesses
            } else {
                std::sync::Arc::default()
            },
            ..ModuleInfo::empty(id)
        });
    }
    Ok(())
}

fn next_id(files: &[DiscoveredFile]) -> Result<FileId, String> {
    u32::try_from(files.len())
        .map(FileId)
        .map_err(|_| "The project has too many modules.".to_owned())
}

/// A framework can supply a path prefix outside the TypeScript config.
/// If the resolver has no target, keep matches for the path below the prefix.
fn alias_matches(path: &Path, source: &str) -> bool {
    let Some((_, rest)) = source.split_once('/') else {
        return false;
    };
    let stem = path.with_extension("");
    let suffix = Path::new(rest).with_extension("");
    !suffix.as_os_str().is_empty()
        && (stem.ends_with(&suffix)
            || (path.file_stem().is_some_and(|name| name == "index")
                && path.parent().is_some_and(|dir| dir.ends_with(&suffix))))
}

/// The members that a module reads, by the local name of the object.
fn member_reads(accesses: &[MemberAccess]) -> FxHashMap<&str, Vec<&str>> {
    let mut reads = FxHashMap::<&str, Vec<&str>>::default();
    for access in accesses {
        reads
            .entry(&access.object)
            .or_default()
            .push(&access.member);
    }
    reads
}

/// Use the graph resolver for extension substitution, directory entries,
/// package subpaths and conditional exports. Do not populate the graph cache.
fn resolve(
    base: &Path,
    packages: &[WorkspaceInfo],
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    routes: &Routes<'_>,
    full: &FxHashSet<PathBuf>,
) -> Consumers {
    let project = resolve_all_imports(&ResolveAllImportsInput {
        modules,
        files,
        workspaces: packages,
        root: base,
        active_plugins: &[],
        path_aliases: &[],
        scoped_path_aliases: &[],
        wildcard_aliases: &[],
        auto_imports: &[],
        jsx_import_sources: &[],
        scss_include_paths: &[],
        style_load_paths: &[],
        static_dir_mappings: &[],
        framework_static_dir_mappings: &[],
        extra_conditions: &[],
        discovered_symlinks: &DiscoveredSymlinks::Unknown,
        record_cache_probes: false,
    });
    let mut consumers = Consumers::default();
    for module in project.modules {
        let importer = display_relative(base, &module.path);
        let is_test = full.contains(&module.path);
        let map = if is_test {
            &mut consumers.tests
        } else {
            &mut consumers.excluded
        };
        let unresolved_tests = &mut consumers.unresolved_tests;
        let reads = member_reads(&module.member_accesses);
        let mut credit = |target: &ResolveResult, source: &str, name, local: &str| {
            let accesses = reads.get(local).map_or(&[][..], Vec::as_slice);
            if let Some(id) = target.internal_file_id() {
                if id.0 as usize >= modules.len() {
                    let path = &files[id.0 as usize].path;
                    record(map, routes, path, name, &importer, accesses);
                }
            } else if matches!(target, ResolveResult::Unresolvable(_)) && is_path_alias(source) {
                for file in &files[modules.len()..] {
                    if alias_matches(&file.path, source) {
                        record(map, routes, &file.path, name, &importer, accesses);
                        if is_test {
                            record(
                                unresolved_tests,
                                routes,
                                &file.path,
                                name,
                                &importer,
                                accesses,
                            );
                        }
                    }
                }
            }
        };
        for edge in &module.resolved_imports {
            let name = if edge.target.is_commonjs_require() {
                ImportedName::Namespace
            } else {
                edge.info.imported_name()
            };
            credit(
                &edge.target,
                &edge.info.source,
                name,
                edge.info.local_name(),
            );
        }
        for edge in &module.resolved_dynamic_imports {
            credit(
                &edge.target,
                &edge.info.source,
                ImportedName::Namespace,
                edge.info.local_name(),
            );
        }
        for (_, targets) in &module.resolved_dynamic_patterns {
            for id in targets {
                credit(
                    &ResolveResult::InternalModule(*id),
                    "",
                    ImportedName::Namespace,
                    "",
                );
            }
        }
        for edge in &module.re_exports {
            let name = match edge.info.imported_name.as_str() {
                "*" => ImportedName::Namespace,
                name => ImportedName::Named(name),
            };
            credit(&edge.target, &edge.info.source, name, "");
        }
    }
    consumers
}
