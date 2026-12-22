//! Syntactic export contract deltas for changed files on the review brief.
//!
//! Compares exported declarations between the base ref and head using Oxc
//! syntactic parsing and the retained module graph. Reports changed shapes
//! with normalized old and new signatures, distinct added and removed exports,
//! uncapped consumer lists resolved through barrel re-exports, and explicit
//! incomplete entries when syntactic analysis cannot decide whether a shape
//! changed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_graph::graph::{ImportedNameRef, ModuleGraph, ReferenceKind};
use fallow_output::{
    AddedContract, ChangedContract, ContractDeltas, ContractIncompleteReason, DiffIndex,
    IncompleteContract, RemovedContract,
};
use fallow_types::discover::FileId;
use fallow_types::extract::{byte_offset_to_line_col, compute_line_offsets};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, ClassElement, Declaration, ExportDefaultDeclarationKind, Expression,
    FormalParameter, FormalParameters, Function, MethodDefinitionKind, PropertyKey, Statement,
    TSAccessibility, TSEnumDeclaration, TSInterfaceDeclaration, TSType, TSTypeAliasDeclaration,
    TSTypeName, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use xxhash_rust::xxh3::xxh3_64;

use crate::audit::audit_run::{BaseFileReader, BaseRead};
use crate::module_graph::{RetainedModuleGraph, relative_key_path};

/// Built-in TypeScript and JavaScript type names that never refer to a local
/// or imported user declaration.
const BUILTIN_TYPE_NAMES: &[&str] = &[
    "Array",
    "ArrayBuffer",
    "ArrayLike",
    "Awaited",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "Buffer",
    "Capitalize",
    "ConstructorParameters",
    "DataView",
    "Date",
    "Error",
    "Exclude",
    "Extract",
    "Float32Array",
    "Float64Array",
    "Function",
    "InstanceType",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Iterable",
    "IterableIterator",
    "Iterator",
    "Lowercase",
    "Map",
    "NoInfer",
    "NonNullable",
    "Number",
    "Object",
    "Omit",
    "OmitThisParameter",
    "Parameters",
    "Partial",
    "Pick",
    "Promise",
    "PromiseLike",
    "Readonly",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "RegExp",
    "Required",
    "ReturnType",
    "Set",
    "String",
    "Symbol",
    "ThisParameterType",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Uncapitalize",
    "Uppercase",
    "WeakMap",
    "WeakSet",
];

/// Extracted syntactic contract of one exported symbol in a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportContract {
    pub(crate) name: String,
    pub(crate) line: u32,
    pub(crate) signature: String,
    /// Hash of normalized non-comment tokens for each unannotated body or
    /// initializer whose inferred type could change when edited.
    pub(crate) inferred_bodies: Vec<(ContractIncompleteReason, u64)>,
    /// Unqualified type identifiers referenced in the signature, excluding
    /// built-ins and the declaration's own generic type parameters.
    pub(crate) referenced_types: BTreeSet<String>,
    /// True when the export is an explicit re-export statement from another
    /// module (`export { x } from "./other"`).
    pub(crate) is_re_export: bool,
}

/// Extracted local type/interface/enum/class declaration for indirect-change
/// tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalTypeDecl {
    signature: String,
    referenced_types: BTreeSet<String>,
}

/// All syntactic contracts extracted from one JS/TS source file.
#[derive(Debug, Clone, Default)]
pub(crate) struct FileContracts {
    pub(crate) exports: BTreeMap<String, ExportContract>,
    local_types: FxHashMap<String, LocalTypeDecl>,
    has_cjs_exports: bool,
    full_file_tokens_hash: u64,
}

/// Compute syntactic export contract deltas for changed JS/TS files against
/// `base_ref`.
///
/// When `scope_to_diff` is true and `diff_index` is present (for example with
/// `--diff-stdin` or `--diff-file`), only files present in `diff_index` are
/// compared and treated as in-diff when collecting consumers.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "engine graph helpers use FxHashSet consistently"
)]
pub fn compute_contract_deltas(
    root: &Path,
    base_ref: &str,
    graph: &RetainedModuleGraph,
    changed_files: &FxHashSet<PathBuf>,
    diff_index: Option<&DiffIndex>,
    scope_to_diff: bool,
) -> ContractDeltas {
    let graph = graph.as_graph();
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path_to_id = build_path_index(graph);

    let scoped_changed: Vec<(PathBuf, String, Option<FileId>)> = collect_scoped_changed_files(
        root,
        &canonical_root,
        changed_files,
        diff_index,
        scope_to_diff,
        &path_to_id,
    );

    if scoped_changed.is_empty() {
        return ContractDeltas::default();
    }

    let in_diff_ids: FxHashSet<FileId> =
        scoped_changed.iter().filter_map(|(_, _, id)| *id).collect();

    let git_root = crate::changed_files::resolve_git_toplevel(&canonical_root)
        .ok()
        .map(|p| dunce::canonicalize(&p).unwrap_or(p));
    let commit = crate::diff_risk::merge_base(&canonical_root, base_ref);
    let mut base_reader = git_root
        .as_ref()
        .and_then(|_| BaseFileReader::spawn(&canonical_root));

    // Pass 1: extract base and head contracts for every scoped changed file.
    let mut parsed_files: Vec<ComparedFile> = Vec::with_capacity(scoped_changed.len());
    for (abs_path, rel_path, file_id) in scoped_changed {
        let head_source = std::fs::read_to_string(&abs_path).ok();
        let base_rel = diff_index
            .and_then(|idx| idx.old_path_for_root_relative(&rel_path))
            .map_or_else(|| rel_path.clone(), std::borrow::Cow::into_owned);
        let base_source = read_base_source(
            base_reader.as_mut(),
            git_root.as_deref(),
            &canonical_root,
            &commit,
            &base_rel,
        );

        let head_parsed = head_source
            .as_deref()
            .map(|src| extract_file_contracts(&abs_path, src));
        let base_parsed = match &base_source {
            BaseSource::Content(src) => {
                Some(extract_file_contracts(&canonical_root.join(&base_rel), src))
            }
            BaseSource::Missing => Some(Ok(FileContracts::default())),
            BaseSource::Error => None,
        };

        parsed_files.push(ComparedFile {
            rel_path,
            file_id,
            head: head_parsed,
            base: base_parsed,
        });
    }

    // Pass 2: record exported types/declarations that changed, were removed,
    // or are incomplete so cross-file type references can be flagged.
    let mut changed_exported_types: FxHashSet<(FileId, String)> = FxHashSet::default();
    for file in &parsed_files {
        let Some(file_id) = file.file_id else {
            continue;
        };
        if let (Some(Ok(head)), Some(Ok(base))) = (&file.head, &file.base) {
            for (name, head_exp) in &head.exports {
                match base.exports.get(name) {
                    Some(base_exp) if base_exp.signature != head_exp.signature => {
                        changed_exported_types.insert((file_id, name.clone()));
                    }
                    Some(base_exp) if base_exp.inferred_bodies != head_exp.inferred_bodies => {
                        changed_exported_types.insert((file_id, name.clone()));
                    }
                    _ => {}
                }
            }
            for name in base.exports.keys() {
                if !head.exports.contains_key(name) {
                    changed_exported_types.insert((file_id, name.clone()));
                }
            }
        }
    }

    // Pass 3: classify changed, added, removed, and incomplete contracts.
    let mut deltas = ContractDeltas::default();
    for file in &parsed_files {
        classify_file_deltas(
            file,
            graph,
            &canonical_root,
            &in_diff_ids,
            &changed_exported_types,
            &mut deltas,
        );
    }

    sort_contract_deltas(&mut deltas);
    deltas
}

enum BaseSource {
    Content(String),
    Missing,
    Error,
}

struct ComparedFile {
    rel_path: String,
    file_id: Option<FileId>,
    head: Option<Result<FileContracts, ContractIncompleteReason>>,
    base: Option<Result<FileContracts, ContractIncompleteReason>>,
}

fn build_path_index(graph: &ModuleGraph) -> FxHashMap<PathBuf, FileId> {
    let mut map = FxHashMap::default();
    for module in graph.modules() {
        map.insert(module.path.clone(), module.file_id);
        if let Ok(canon) = dunce::canonicalize(&module.path) {
            map.insert(canon, module.file_id);
        }
    }
    map
}

fn collect_scoped_changed_files(
    root: &Path,
    canonical_root: &Path,
    changed_files: &FxHashSet<PathBuf>,
    diff_index: Option<&DiffIndex>,
    scope_to_diff: bool,
    path_to_id: &FxHashMap<PathBuf, FileId>,
) -> Vec<(PathBuf, String, Option<FileId>)> {
    let mut out = Vec::new();
    for path in changed_files {
        if !is_js_ts_source(path) {
            continue;
        }
        let rel = relative_key_path(path, canonical_root);
        let rel = if rel == path.to_string_lossy().replace('\\', "/") {
            relative_key_path(path, root)
        } else {
            rel
        };
        if scope_to_diff && let Some(idx) = diff_index {
            let key = idx.key_for_root_relative(&rel);
            if !idx.changes_path(&key) {
                continue;
            }
        }
        let canon = dunce::canonicalize(path).unwrap_or_else(|_| path.clone());
        let file_id = path_to_id
            .get(&canon)
            .or_else(|| path_to_id.get(path))
            .copied();
        out.push((canon, rel, file_id));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn read_base_source(
    reader: Option<&mut BaseFileReader>,
    git_root: Option<&Path>,
    canonical_root: &Path,
    commit: &str,
    base_rel: &str,
) -> BaseSource {
    let (Some(reader), Some(git_root)) = (reader, git_root) else {
        return BaseSource::Error;
    };
    let abs = canonical_root.join(base_rel);
    let Ok(relative) = abs.strip_prefix(git_root) else {
        return BaseSource::Error;
    };
    match reader.read(commit, relative) {
        BaseRead::Content(src) => BaseSource::Content(src),
        BaseRead::Missing => BaseSource::Missing,
        BaseRead::Error => BaseSource::Error,
    }
}

fn classify_file_deltas(
    file: &ComparedFile,
    graph: &ModuleGraph,
    root: &Path,
    in_diff_ids: &FxHashSet<FileId>,
    changed_exported_types: &FxHashSet<(FileId, String)>,
    deltas: &mut ContractDeltas,
) {
    let (head_contracts, base_contracts) = match (&file.head, &file.base) {
        (Some(Ok(h)), Some(Ok(b))) => (h, b),
        (None, Some(Ok(b))) => {
            // File deleted at head: every base export is removed.
            for exp in b.exports.values() {
                let consumers = file
                    .file_id
                    .map(|id| removed_export_consumers(graph, root, id, &exp.name, in_diff_ids))
                    .unwrap_or_default();
                deltas.removed.push(RemovedContract {
                    file: file.rel_path.clone(),
                    export_name: exp.name.clone(),
                    line: exp.line,
                    old_signature: exp.signature.clone(),
                    consumer_count: consumers.len(),
                    consumers,
                });
            }
            return;
        }
        (Some(Err(reason)), _) | (_, Some(Err(reason))) => {
            let consumers = file
                .file_id
                .map(|id| all_file_consumers(graph, root, id, in_diff_ids))
                .unwrap_or_default();
            deltas.incomplete.push(IncompleteContract {
                file: file.rel_path.clone(),
                export_name: "*".to_string(),
                line: 1,
                signature: None,
                reason: *reason,
                detail: Some("source could not be parsed cleanly".to_string()),
                consumer_count: consumers.len(),
                consumers,
            });
            return;
        }
        (None, None) => return,
        (_, None) => {
            // Base read failed: report incomplete rather than silently unchanged.
            let consumers = file
                .file_id
                .map(|id| all_file_consumers(graph, root, id, in_diff_ids))
                .unwrap_or_default();
            deltas.incomplete.push(IncompleteContract {
                file: file.rel_path.clone(),
                export_name: "*".to_string(),
                line: 1,
                signature: None,
                reason: ContractIncompleteReason::ParseError,
                detail: Some("base file could not be read from git".to_string()),
                consumer_count: consumers.len(),
                consumers,
            });
            return;
        }
    };

    // CommonJS exports whose tokens changed cannot be decided syntactically.
    if (head_contracts.has_cjs_exports || base_contracts.has_cjs_exports)
        && head_contracts.full_file_tokens_hash != base_contracts.full_file_tokens_hash
    {
        let consumers = file
            .file_id
            .map(|id| all_file_consumers(graph, root, id, in_diff_ids))
            .unwrap_or_default();
        deltas.incomplete.push(IncompleteContract {
            file: file.rel_path.clone(),
            export_name: "default".to_string(),
            line: 1,
            signature: None,
            reason: ContractIncompleteReason::UnsupportedSyntax,
            detail: Some("CommonJS exports changed".to_string()),
            consumer_count: consumers.len(),
            consumers,
        });
    }

    let changed_types_in_scope = collect_changed_types_in_scope(
        file.file_id,
        head_contracts,
        base_contracts,
        graph,
        changed_exported_types,
    );

    // Exports present at head: changed, incomplete, or added.
    for (name, head_exp) in &head_contracts.exports {
        match base_contracts.exports.get(name) {
            Some(base_exp) => {
                if head_exp.signature != base_exp.signature {
                    let consumers = file
                        .file_id
                        .map(|id| export_consumers(graph, root, id, name, in_diff_ids))
                        .unwrap_or_default();
                    deltas.changed.push(ChangedContract {
                        file: file.rel_path.clone(),
                        export_name: name.clone(),
                        line: head_exp.line,
                        old_signature: base_exp.signature.clone(),
                        new_signature: head_exp.signature.clone(),
                        consumer_count: consumers.len(),
                        consumers,
                    });
                } else if let Some(reason) = differing_inferred_body_reason(
                    &base_exp.inferred_bodies,
                    &head_exp.inferred_bodies,
                ) {
                    let consumers = file
                        .file_id
                        .map(|id| export_consumers(graph, root, id, name, in_diff_ids))
                        .unwrap_or_default();
                    deltas.incomplete.push(IncompleteContract {
                        file: file.rel_path.clone(),
                        export_name: name.clone(),
                        line: head_exp.line,
                        signature: Some(head_exp.signature.clone()),
                        reason,
                        detail: None,
                        consumer_count: consumers.len(),
                        consumers,
                    });
                } else if let Some(ref_type) = head_exp
                    .referenced_types
                    .iter()
                    .find(|ty| changed_types_in_scope.contains(ty.as_str()))
                {
                    let consumers = file
                        .file_id
                        .map(|id| export_consumers(graph, root, id, name, in_diff_ids))
                        .unwrap_or_default();
                    deltas.incomplete.push(IncompleteContract {
                        file: file.rel_path.clone(),
                        export_name: name.clone(),
                        line: head_exp.line,
                        signature: Some(head_exp.signature.clone()),
                        reason: ContractIncompleteReason::ReferencedTypeChanged,
                        detail: Some(ref_type.clone()),
                        consumer_count: consumers.len(),
                        consumers,
                    });
                }
            }
            None => {
                let consumers = file
                    .file_id
                    .map(|id| export_consumers(graph, root, id, name, in_diff_ids))
                    .unwrap_or_default();
                deltas.added.push(AddedContract {
                    file: file.rel_path.clone(),
                    export_name: name.clone(),
                    line: head_exp.line,
                    signature: head_exp.signature.clone(),
                    consumer_count: consumers.len(),
                    consumers,
                });
            }
        }
    }

    // Exports present at base and absent at head: removed.
    for (name, base_exp) in &base_contracts.exports {
        if !head_contracts.exports.contains_key(name) {
            let consumers = file
                .file_id
                .map(|id| removed_export_consumers(graph, root, id, name, in_diff_ids))
                .unwrap_or_default();
            deltas.removed.push(RemovedContract {
                file: file.rel_path.clone(),
                export_name: name.clone(),
                line: base_exp.line,
                old_signature: base_exp.signature.clone(),
                consumer_count: consumers.len(),
                consumers,
            });
        }
    }
}

fn differing_inferred_body_reason(
    base: &[(ContractIncompleteReason, u64)],
    head: &[(ContractIncompleteReason, u64)],
) -> Option<ContractIncompleteReason> {
    if base == head {
        return None;
    }
    for (i, (reason, hash)) in head.iter().enumerate() {
        if base.get(i).is_none_or(|(_, old_hash)| old_hash != hash) {
            return Some(*reason);
        }
    }
    base.first().map(|(r, _)| *r)
}

fn collect_changed_types_in_scope(
    file_id: Option<FileId>,
    head: &FileContracts,
    base: &FileContracts,
    graph: &ModuleGraph,
    changed_exported_types: &FxHashSet<(FileId, String)>,
) -> FxHashSet<String> {
    let mut changed: FxHashSet<String> = FxHashSet::default();

    // 1. Local types whose declaration changed between base and head.
    for (name, head_decl) in &head.local_types {
        if base
            .local_types
            .get(name)
            .is_none_or(|base_decl| base_decl.signature != head_decl.signature)
        {
            changed.insert(name.clone());
        }
    }

    // 2. Imported types resolved through the module graph whose source export
    // changed in this diff.
    if let Some(fid) = file_id {
        for (target_id, symbols) in graph.outgoing_symbol_edges(fid) {
            for sym in symbols {
                let imported = match sym.imported_name {
                    ImportedNameRef::Named(name) => name,
                    ImportedNameRef::Default => "default",
                    ImportedNameRef::Namespace => "*",
                    ImportedNameRef::SideEffect => continue,
                };
                let target_changed = if imported == "*" {
                    changed_exported_types.iter().any(|(f, _)| *f == target_id)
                } else {
                    resolve_export_origin(graph, target_id, imported)
                        .into_iter()
                        .any(|origin| changed_exported_types.contains(&origin))
                };
                if target_changed {
                    let local = if sym.local_name.is_empty() {
                        imported
                    } else {
                        sym.local_name
                    };
                    changed.insert(local.to_string());
                }
            }
        }
    }

    // 3. Fixed-point propagation through local type aliases and interfaces.
    loop {
        let mut added_any = false;
        for (name, decl) in &head.local_types {
            if !changed.contains(name)
                && decl
                    .referenced_types
                    .iter()
                    .any(|ref_ty| changed.contains(ref_ty))
            {
                changed.insert(name.clone());
                added_any = true;
            }
        }
        if !added_any {
            break;
        }
    }

    changed
}

/// Follow barrel re-exports from `(file_id, name)` to the declaring module(s).
fn resolve_export_origin(
    graph: &ModuleGraph,
    start_file: FileId,
    start_name: &str,
) -> Vec<(FileId, String)> {
    let mut results = Vec::new();
    let mut visited: FxHashSet<(FileId, String)> = FxHashSet::default();
    let mut stack = vec![(start_file, start_name.to_string())];
    let mut steps = 0usize;

    while let Some((fid, name)) = stack.pop() {
        steps += 1;
        if steps > 64 || !visited.insert((fid, name.clone())) {
            continue;
        }
        results.push((fid, name.clone()));
        let Some(module) = graph.module(fid) else {
            continue;
        };
        for re in &module.re_exports {
            let exported = re.exported_name(graph);
            let imported = re.imported_name(graph);
            if exported == name {
                stack.push((re.source_file, imported.to_string()));
            } else if imported == "*" {
                stack.push((re.source_file, name.clone()));
            }
        }
    }
    results
}

/// Collect all uncapped, sorted non-diff consumer paths for an export on
/// `file_id`, following re-exports through barrels to the real consumers.
fn export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> Vec<String> {
    let Some(module) = graph.module(file_id) else {
        return Vec::new();
    };
    let mut consumers: Vec<String> = Vec::new();
    let mut seen: FxHashSet<FileId> = FxHashSet::default();
    for export in &module.exports {
        if !export.name.matches_str(export_name) {
            continue;
        }
        for reference in &export.references {
            if reference.kind == ReferenceKind::ReExport {
                continue;
            }
            if in_diff_ids.contains(&reference.from_file) || !seen.insert(reference.from_file) {
                continue;
            }
            if let Some(consumer_mod) = graph.module(reference.from_file) {
                consumers.push(relative_key_path(&consumer_mod.path, root));
            }
        }
    }
    consumers.sort_unstable();
    consumers.dedup();
    consumers
}

/// Collect all uncapped, sorted non-diff consumers that still import a removed
/// export from `file_id` (directly or through barrel re-exports).
fn removed_export_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    export_name: &str,
    in_diff_ids: &FxHashSet<FileId>,
) -> Vec<String> {
    let mut consumers: Vec<String> = Vec::new();
    let mut seen_consumers: FxHashSet<FileId> = FxHashSet::default();
    let mut visited_exposers: FxHashSet<(FileId, String)> = FxHashSet::default();
    let mut stack = vec![(file_id, export_name.to_string())];

    while let Some((exposer_id, exposed_name)) = stack.pop() {
        if !visited_exposers.insert((exposer_id, exposed_name.clone())) {
            continue;
        }
        for &importer_id in graph.reverse_deps(exposer_id) {
            let Some(importer) = graph.module(importer_id) else {
                continue;
            };
            let mut forwards = false;
            for re in &importer.re_exports {
                if re.source_file != exposer_id {
                    continue;
                }
                let imp_name = re.imported_name(graph);
                if imp_name == exposed_name {
                    forwards = true;
                    stack.push((importer_id, re.exported_name(graph).to_string()));
                } else if imp_name == "*" {
                    forwards = true;
                    stack.push((importer_id, exposed_name.clone()));
                }
            }
            let imports_symbol = graph
                .outgoing_symbol_edges(importer_id)
                .filter(|(target, _)| *target == exposer_id)
                .flat_map(|(_, syms)| syms)
                .any(|sym| match sym.imported_name {
                    ImportedNameRef::Named(n) => n == exposed_name,
                    ImportedNameRef::Default => exposed_name == "default",
                    ImportedNameRef::Namespace => true,
                    ImportedNameRef::SideEffect => false,
                });
            if imports_symbol
                && !forwards
                && !in_diff_ids.contains(&importer_id)
                && seen_consumers.insert(importer_id)
            {
                consumers.push(relative_key_path(&importer.path, root));
            }
        }
    }

    consumers.sort_unstable();
    consumers.dedup();
    consumers
}

/// Fallback consumer list for file-level incomplete entries (parse error or
/// CommonJS): all non-diff modules that reference any export of `file_id`.
fn all_file_consumers(
    graph: &ModuleGraph,
    root: &Path,
    file_id: FileId,
    in_diff_ids: &FxHashSet<FileId>,
) -> Vec<String> {
    let mut consumers: Vec<String> = Vec::new();
    let mut seen: FxHashSet<FileId> = FxHashSet::default();
    if let Some(module) = graph.module(file_id) {
        for export in &module.exports {
            for reference in &export.references {
                if reference.kind == ReferenceKind::ReExport {
                    continue;
                }
                if !in_diff_ids.contains(&reference.from_file)
                    && seen.insert(reference.from_file)
                    && let Some(consumer_mod) = graph.module(reference.from_file)
                {
                    consumers.push(relative_key_path(&consumer_mod.path, root));
                }
            }
        }
    }
    for &importer_id in graph.reverse_deps(file_id) {
        if !in_diff_ids.contains(&importer_id)
            && seen.insert(importer_id)
            && let Some(consumer_mod) = graph.module(importer_id)
        {
            consumers.push(relative_key_path(&consumer_mod.path, root));
        }
    }
    consumers.sort_unstable();
    consumers.dedup();
    consumers
}

fn sort_contract_deltas(deltas: &mut ContractDeltas) {
    deltas.changed.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.export_name.cmp(&b.export_name))
    });
    deltas.added.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.export_name.cmp(&b.export_name))
    });
    deltas.removed.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.export_name.cmp(&b.export_name))
    });
    deltas.incomplete.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.export_name.cmp(&b.export_name))
    });
}

fn is_js_ts_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "mts" | "cjs" | "cts")
    )
}

// ---------------------------------------------------------------------------
// Syntactic extraction with Oxc
// ---------------------------------------------------------------------------

/// Extract all exported contracts and local type declarations from `source`.
pub(crate) fn extract_file_contracts(
    path: &Path,
    source: &str,
) -> Result<FileContracts, ContractIncompleteReason> {
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return Err(ContractIncompleteReason::ParseError);
    }

    let offsets = compute_line_offsets(source);
    let mut ctx = ExtractCtx {
        source,
        offsets: &offsets,
        local_decls: FxHashMap::default(),
        local_overloads: FxHashMap::default(),
        local_types: FxHashMap::default(),
        exports: BTreeMap::new(),
        export_overloads: FxHashMap::default(),
        has_cjs_exports: false,
    };

    // Pass 1: collect all top-level declarations (for `export { x }` and local type changes).
    for stmt in &parsed.program.body {
        ctx.collect_top_level(stmt);
    }

    // Pass 2: collect all exported declarations.
    for stmt in &parsed.program.body {
        ctx.collect_exports(stmt);
    }

    ctx.finalize_overloads();

    Ok(FileContracts {
        exports: ctx.exports,
        local_types: ctx.local_types,
        has_cjs_exports: ctx.has_cjs_exports,
        full_file_tokens_hash: normalized_tokens_hash(source),
    })
}

struct ExtractCtx<'a> {
    source: &'a str,
    offsets: &'a [u32],
    local_decls: FxHashMap<String, ExportContract>,
    local_overloads: FxHashMap<String, Vec<ExportContract>>,
    local_types: FxHashMap<String, LocalTypeDecl>,
    exports: BTreeMap<String, ExportContract>,
    export_overloads: FxHashMap<String, Vec<ExportContract>>,
    has_cjs_exports: bool,
}

impl<'a> ExtractCtx<'a> {
    fn line_of(&self, span: Span) -> u32 {
        byte_offset_to_line_col(self.offsets, span.start).0
    }

    fn slice(&self, span: Span) -> &'a str {
        let start = span.start as usize;
        let end = span.end as usize;
        self.source.get(start..end).unwrap_or("")
    }

    fn collect_top_level(&mut self, stmt: &Statement<'a>) {
        match stmt {
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    let name = id.name.to_string();
                    let contract = self.extract_function(&name, func, func.span);
                    if func.body.is_none() {
                        self.local_overloads.entry(name).or_default().push(contract);
                    } else {
                        self.local_decls.insert(name, contract);
                    }
                }
            }
            Statement::VariableDeclaration(var_decl) => {
                for contract in self.extract_var_decl(var_decl) {
                    self.local_decls.insert(contract.name.clone(), contract);
                }
            }
            Statement::TSTypeAliasDeclaration(ta) => {
                let contract = self.extract_type_alias(ta);
                self.local_types.insert(
                    contract.name.clone(),
                    LocalTypeDecl {
                        signature: contract.signature.clone(),
                        referenced_types: contract.referenced_types.clone(),
                    },
                );
                self.local_decls.insert(contract.name.clone(), contract);
            }
            Statement::TSInterfaceDeclaration(iface) => {
                let contract = self.extract_interface(iface);
                self.local_types.insert(
                    contract.name.clone(),
                    LocalTypeDecl {
                        signature: contract.signature.clone(),
                        referenced_types: contract.referenced_types.clone(),
                    },
                );
                self.local_decls.insert(contract.name.clone(), contract);
            }
            Statement::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    let contract = self.extract_class(&name, cls, cls.span);
                    self.local_types.insert(
                        name.clone(),
                        LocalTypeDecl {
                            signature: contract.signature.clone(),
                            referenced_types: contract.referenced_types.clone(),
                        },
                    );
                    self.local_decls.insert(name, contract);
                }
            }
            Statement::TSEnumDeclaration(en) => {
                let contract = self.extract_enum(en);
                self.local_types.insert(
                    contract.name.clone(),
                    LocalTypeDecl {
                        signature: contract.signature.clone(),
                        referenced_types: contract.referenced_types.clone(),
                    },
                );
                self.local_decls.insert(contract.name.clone(), contract);
            }
            Statement::ExportDeclaration(export_decl) => {
                self.record_local_type_from_decl(&export_decl.declaration);
            }
            Statement::ExpressionStatement(expr_stmt) => {
                if is_cjs_export_assignment(&expr_stmt.expression) {
                    self.has_cjs_exports = true;
                }
            }
            _ => {}
        }
    }

    fn record_local_type_from_decl(&mut self, decl: &Declaration<'a>) {
        match decl {
            Declaration::TSTypeAliasDeclaration(ta) => {
                let c = self.extract_type_alias(ta);
                self.local_types.insert(
                    c.name.clone(),
                    LocalTypeDecl {
                        signature: c.signature,
                        referenced_types: c.referenced_types,
                    },
                );
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                let c = self.extract_interface(iface);
                self.local_types.insert(
                    c.name.clone(),
                    LocalTypeDecl {
                        signature: c.signature,
                        referenced_types: c.referenced_types,
                    },
                );
            }
            Declaration::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    let c = self.extract_class(&name, cls, cls.span);
                    self.local_types.insert(
                        name,
                        LocalTypeDecl {
                            signature: c.signature,
                            referenced_types: c.referenced_types,
                        },
                    );
                }
            }
            Declaration::TSEnumDeclaration(en) => {
                let c = self.extract_enum(en);
                self.local_types.insert(
                    c.name.clone(),
                    LocalTypeDecl {
                        signature: c.signature,
                        referenced_types: c.referenced_types,
                    },
                );
            }
            _ => {}
        }
    }

    fn collect_exports(&mut self, stmt: &Statement<'a>) {
        match stmt {
            Statement::ExportDeclaration(export_decl) => {
                self.collect_exported_decl(&export_decl.declaration, export_decl.span);
            }
            Statement::ExportFromDeclaration(export_decl) => {
                let from = export_decl.source.value.as_str().unwrap_or("");
                for spec in &export_decl.specifiers {
                    let exported = spec.exported.name().to_string();
                    let local = spec.local.name().to_string();
                    let sig = if local == exported {
                        format!("export {{ {local} }} from \"{from}\"")
                    } else {
                        format!("export {{ {local} as {exported} }} from \"{from}\"")
                    };
                    self.insert_export(ExportContract {
                        name: exported,
                        line: self.line_of(spec.span),
                        signature: sig,
                        inferred_bodies: Vec::new(),
                        referenced_types: BTreeSet::new(),
                        is_re_export: true,
                    });
                }
            }
            Statement::ExportNamedDeclaration(export_decl) => {
                for spec in &export_decl.specifiers {
                    let local = spec.local.name().to_string();
                    let exported = spec.exported.name().to_string();
                    if let Some(overloads) = self.local_overloads.get(&local).cloned() {
                        for mut ov in overloads {
                            ov.name = exported.clone();
                            self.export_overloads
                                .entry(exported.clone())
                                .or_default()
                                .push(ov);
                        }
                    } else if let Some(mut contract) = self.local_decls.get(&local).cloned() {
                        contract.name = exported;
                        self.insert_export(contract);
                    } else {
                        self.insert_export(ExportContract {
                            name: exported,
                            line: self.line_of(spec.span),
                            signature: format!("export {{ {local} }}"),
                            inferred_bodies: Vec::new(),
                            referenced_types: BTreeSet::new(),
                            is_re_export: false,
                        });
                    }
                }
            }
            Statement::ExportDefaultDeclaration(default_decl) => {
                let line = self.line_of(default_decl.span);
                let contract = match &default_decl.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                        let c = self.extract_function("default", func, default_decl.span);
                        if func.body.is_none() {
                            self.export_overloads
                                .entry("default".to_string())
                                .or_default()
                                .push(c);
                            return;
                        }
                        c
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(cls) => {
                        self.extract_class("default", cls, default_decl.span)
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                        let mut c = self.extract_interface(iface);
                        c.name = "default".to_string();
                        c
                    }
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        let local = id.name.as_str();
                        if let Some(overloads) = self.local_overloads.get(local).cloned() {
                            for mut ov in overloads {
                                ov.name = "default".to_string();
                                self.export_overloads
                                    .entry("default".to_string())
                                    .or_default()
                                    .push(ov);
                            }
                            return;
                        }
                        if let Some(mut c) = self.local_decls.get(local).cloned() {
                            c.name = "default".to_string();
                            c
                        } else {
                            ExportContract {
                                name: "default".to_string(),
                                line,
                                signature: format!("export default {local}"),
                                inferred_bodies: vec![(
                                    ContractIncompleteReason::InferredType,
                                    normalized_tokens_hash(self.slice(default_decl.span)),
                                )],
                                referenced_types: BTreeSet::new(),
                                is_re_export: false,
                            }
                        }
                    }
                    ExportDefaultDeclarationKind::ArrowFunctionExpression(arrow) => {
                        self.extract_arrow("default", arrow, default_decl.span, "export default")
                    }
                    ExportDefaultDeclarationKind::FunctionExpression(func) => {
                        self.extract_function("default", func, default_decl.span)
                    }
                    other => ExportContract {
                        name: "default".to_string(),
                        line,
                        signature: "export default".to_string(),
                        inferred_bodies: vec![(
                            ContractIncompleteReason::InferredType,
                            normalized_tokens_hash(self.slice(other.span())),
                        )],
                        referenced_types: BTreeSet::new(),
                        is_re_export: false,
                    },
                };
                self.insert_export(contract);
            }
            _ => {}
        }
    }

    fn collect_exported_decl(&mut self, decl: &Declaration<'a>, export_span: Span) {
        match decl {
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    let name = id.name.to_string();
                    let contract = self.extract_function(&name, func, export_span);
                    if func.body.is_none() {
                        self.export_overloads
                            .entry(name)
                            .or_default()
                            .push(contract);
                    } else {
                        self.insert_export(contract);
                    }
                }
            }
            Declaration::VariableDeclaration(var_decl) => {
                for contract in self.extract_var_decl(var_decl) {
                    self.insert_export(contract);
                }
            }
            Declaration::TSTypeAliasDeclaration(ta) => {
                let contract = self.extract_type_alias(ta);
                self.insert_export(contract);
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                let contract = self.extract_interface(iface);
                self.insert_export(contract);
            }
            Declaration::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    let contract = self.extract_class(&name, cls, export_span);
                    self.insert_export(contract);
                }
            }
            Declaration::TSEnumDeclaration(en) => {
                let contract = self.extract_enum(en);
                self.insert_export(contract);
            }
            _ => {}
        }
    }

    fn insert_export(&mut self, contract: ExportContract) {
        if let Some(existing) = self.exports.get_mut(&contract.name) {
            // Declaration merging (e.g. interface + const, or merged interfaces).
            existing.signature.push_str("; ");
            existing.signature.push_str(&contract.signature);
            existing.inferred_bodies.extend(contract.inferred_bodies);
            existing.referenced_types.extend(contract.referenced_types);
        } else {
            self.exports.insert(contract.name.clone(), contract);
        }
    }

    fn finalize_overloads(&mut self) {
        let overloads = std::mem::take(&mut self.export_overloads);
        for (name, list) in overloads {
            let line = list.first().map_or(1, |c| c.line);
            let signature = list
                .iter()
                .map(|c| c.signature.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            let mut referenced_types = BTreeSet::new();
            for c in &list {
                referenced_types.extend(c.referenced_types.iter().cloned());
            }
            // Overload signatures replace the implementation signature.
            self.exports.insert(
                name.clone(),
                ExportContract {
                    name,
                    line,
                    signature,
                    inferred_bodies: Vec::new(),
                    referenced_types,
                    is_re_export: false,
                },
            );
        }
    }

    fn extract_function(
        &self,
        export_name: &str,
        func: &Function<'a>,
        line_span: Span,
    ) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = BTreeSet::new();
        let tp_str = if let Some(tp) = &func.type_parameters {
            for p in &tp.params {
                own_generics.insert(p.name.name.as_str());
            }
            collect_type_refs_from_type_params(tp, &own_generics, &mut refs);
            normalize_ts_fragment(self.slice(tp.span))
        } else {
            String::new()
        };

        let mut inferred_bodies = Vec::new();
        let params_str = self.format_formal_params(
            &func.params,
            &own_generics,
            &mut refs,
            &mut inferred_bodies,
            false,
        );

        let ret_str = if let Some(ret) = &func.return_type {
            collect_type_refs(&ret.type_annotation, &own_generics, &mut refs);
            format!(
                ": {}",
                normalize_ts_fragment(self.slice(ret.type_annotation.span()))
            )
        } else {
            if let Some(body) = &func.body {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredReturnType,
                    normalized_tokens_hash(self.slice(body.span)),
                ));
            }
            String::new()
        };

        let async_prefix = if func.r#async { "async " } else { "" };
        let star = if func.generator { "*" } else { "" };
        let fn_name = func.id.as_ref().map_or(export_name, |id| id.name.as_str());
        let signature =
            format!("{async_prefix}function{star} {fn_name}{tp_str}({params_str}){ret_str}");

        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature,
            inferred_bodies,
            referenced_types: refs,
            is_re_export: false,
        }
    }

    fn extract_arrow(
        &self,
        export_name: &str,
        arrow: &oxc_ast::ast::ArrowFunctionExpression<'a>,
        line_span: Span,
        prefix: &str,
    ) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = BTreeSet::new();
        let tp_str = if let Some(tp) = &arrow.type_parameters {
            for p in &tp.params {
                own_generics.insert(p.name.name.as_str());
            }
            collect_type_refs_from_type_params(tp, &own_generics, &mut refs);
            normalize_ts_fragment(self.slice(tp.span))
        } else {
            String::new()
        };

        let mut inferred_bodies = Vec::new();
        let params_str = self.format_formal_params(
            &arrow.params,
            &own_generics,
            &mut refs,
            &mut inferred_bodies,
            false,
        );

        let ret_str = if let Some(ret) = &arrow.return_type {
            collect_type_refs(&ret.type_annotation, &own_generics, &mut refs);
            format!(
                " => {}",
                normalize_ts_fragment(self.slice(ret.type_annotation.span()))
            )
        } else {
            inferred_bodies.push((
                ContractIncompleteReason::InferredReturnType,
                normalized_tokens_hash(self.slice(arrow.body.span())),
            ));
            String::new()
        };

        let async_prefix = if arrow.r#async { "async " } else { "" };
        let signature = format!("{prefix} {async_prefix}{tp_str}({params_str}){ret_str}");

        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature,
            inferred_bodies,
            referenced_types: refs,
            is_re_export: false,
        }
    }

    fn extract_var_decl(&self, var_decl: &VariableDeclaration<'a>) -> Vec<ExportContract> {
        let kw = match var_decl.kind {
            VariableDeclarationKind::Const => "const",
            VariableDeclarationKind::Let => "let",
            VariableDeclarationKind::Var => "var",
            VariableDeclarationKind::Using => "using",
            VariableDeclarationKind::AwaitUsing => "await using",
        };
        let mut out = Vec::new();
        for decl in &var_decl.declarations {
            self.extract_declarator(kw, decl, var_decl.span, &mut out);
        }
        out
    }

    fn extract_declarator(
        &self,
        kw: &str,
        decl: &VariableDeclarator<'a>,
        stmt_span: Span,
        out: &mut Vec<ExportContract>,
    ) {
        let line = self.line_of(stmt_span);
        match &decl.id {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.to_string();
                let own_generics = FxHashSet::default();
                let mut refs = BTreeSet::new();
                if let Some(ta) = &decl.type_annotation {
                    collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
                    let ty = normalize_ts_fragment(self.slice(ta.type_annotation.span()));
                    out.push(ExportContract {
                        name: name.clone(),
                        line,
                        signature: format!("{kw} {name}: {ty}"),
                        inferred_bodies: Vec::new(),
                        referenced_types: refs,
                        is_re_export: false,
                    });
                    return;
                }
                if let Some(init) = &decl.init {
                    match init.without_parentheses() {
                        Expression::ArrowFunctionExpression(arrow) => {
                            out.push(self.extract_arrow(
                                &name,
                                arrow,
                                stmt_span,
                                &format!("{kw} {name}:"),
                            ));
                            return;
                        }
                        Expression::FunctionExpression(func) => {
                            let mut c = self.extract_function(&name, func, stmt_span);
                            c.signature = format!("{kw} {name}: {}", c.signature);
                            out.push(c);
                            return;
                        }
                        _ => {
                            out.push(ExportContract {
                                name: name.clone(),
                                line,
                                signature: format!("{kw} {name}"),
                                inferred_bodies: vec![(
                                    ContractIncompleteReason::InferredType,
                                    normalized_tokens_hash(self.slice(init.span())),
                                )],
                                referenced_types: BTreeSet::new(),
                                is_re_export: false,
                            });
                            return;
                        }
                    }
                }
                out.push(ExportContract {
                    name: name.clone(),
                    line,
                    signature: format!("{kw} {name}"),
                    inferred_bodies: Vec::new(),
                    referenced_types: BTreeSet::new(),
                    is_re_export: false,
                });
            }
            BindingPattern::ObjectPattern(obj) => {
                let init_hash = decl
                    .init
                    .as_ref()
                    .map(|init| normalized_tokens_hash(self.slice(init.span())));
                for prop in &obj.properties {
                    if let BindingPattern::BindingIdentifier(id) = &prop.value {
                        let name = id.name.to_string();
                        out.push(ExportContract {
                            name: name.clone(),
                            line,
                            signature: format!("{kw} {name}"),
                            inferred_bodies: init_hash
                                .map(|h| vec![(ContractIncompleteReason::InferredType, h)])
                                .unwrap_or_default(),
                            referenced_types: BTreeSet::new(),
                            is_re_export: false,
                        });
                    }
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                let init_hash = decl
                    .init
                    .as_ref()
                    .map(|init| normalized_tokens_hash(self.slice(init.span())));
                for elem in arr.elements.iter().flatten() {
                    if let BindingPattern::BindingIdentifier(id) = elem {
                        let name = id.name.to_string();
                        out.push(ExportContract {
                            name: name.clone(),
                            line,
                            signature: format!("{kw} {name}"),
                            inferred_bodies: init_hash
                                .map(|h| vec![(ContractIncompleteReason::InferredType, h)])
                                .unwrap_or_default(),
                            referenced_types: BTreeSet::new(),
                            is_re_export: false,
                        });
                    }
                }
            }
            BindingPattern::AssignmentPattern(_) => {}
        }
    }

    fn extract_type_alias(&self, ta: &TSTypeAliasDeclaration<'a>) -> ExportContract {
        let name = ta.id.name.to_string();
        let mut own_generics = FxHashSet::default();
        let mut refs = BTreeSet::new();
        let tp_str = if let Some(tp) = &ta.type_parameters {
            for p in &tp.params {
                own_generics.insert(p.name.name.as_str());
            }
            collect_type_refs_from_type_params(tp, &own_generics, &mut refs);
            normalize_ts_fragment(self.slice(tp.span))
        } else {
            String::new()
        };
        collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
        let rhs = normalize_ts_fragment(self.slice(ta.type_annotation.span()));
        ExportContract {
            name: name.clone(),
            line: self.line_of(ta.span),
            signature: format!("type {name}{tp_str} = {rhs}"),
            inferred_bodies: Vec::new(),
            referenced_types: refs,
            is_re_export: false,
        }
    }

    fn extract_interface(&self, iface: &TSInterfaceDeclaration<'a>) -> ExportContract {
        let name = iface.id.name.to_string();
        let mut own_generics = FxHashSet::default();
        let mut refs = BTreeSet::new();
        let tp_str = if let Some(tp) = &iface.type_parameters {
            for p in &tp.params {
                own_generics.insert(p.name.name.as_str());
            }
            collect_type_refs_from_type_params(tp, &own_generics, &mut refs);
            normalize_ts_fragment(self.slice(tp.span))
        } else {
            String::new()
        };
        let extends_str = if iface.extends.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = iface
                .extends
                .iter()
                .map(|ext| {
                    collect_ts_type_name(&ext.type_name, &own_generics, &mut refs);
                    if let Some(args) = &ext.type_arguments {
                        for arg in &args.params {
                            collect_type_refs(arg, &own_generics, &mut refs);
                        }
                    }
                    normalize_ts_fragment(self.slice(ext.span))
                })
                .collect();
            format!(" extends {}", list.join(", "))
        };
        for member in &iface.body.body {
            let mut collector = TypeRefCollector {
                own_generics: &own_generics,
                refs: &mut refs,
            };
            collector.visit_ts_signature(member);
        }
        let body = normalize_ts_fragment(self.slice(iface.body.span));
        ExportContract {
            name: name.clone(),
            line: self.line_of(iface.span),
            signature: format!("interface {name}{tp_str}{extends_str} {body}"),
            inferred_bodies: Vec::new(),
            referenced_types: refs,
            is_re_export: false,
        }
    }

    fn extract_enum(&self, en: &TSEnumDeclaration<'a>) -> ExportContract {
        let name = en.id.name.to_string();
        let const_prefix = if en.r#const { "const " } else { "" };
        let members: Vec<String> = en
            .body
            .members
            .iter()
            .map(|m| normalize_ts_fragment(self.slice(m.span)))
            .collect();
        ExportContract {
            name: name.clone(),
            line: self.line_of(en.span),
            signature: format!("{const_prefix}enum {name} {{ {} }}", members.join(", ")),
            inferred_bodies: Vec::new(),
            referenced_types: BTreeSet::new(),
            is_re_export: false,
        }
    }

    fn extract_class(&self, export_name: &str, cls: &Class<'a>, line_span: Span) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = BTreeSet::new();
        let tp_str = if let Some(tp) = &cls.type_parameters {
            for p in &tp.params {
                own_generics.insert(p.name.name.as_str());
            }
            collect_type_refs_from_type_params(tp, &own_generics, &mut refs);
            normalize_ts_fragment(self.slice(tp.span))
        } else {
            String::new()
        };

        let extends_str = if let Some(heritage) = &cls.heritage {
            if let Expression::Identifier(id) = &heritage.expression {
                record_type_name(id.name.as_str(), &own_generics, &mut refs);
            }
            let super_tp = heritage
                .type_arguments
                .as_ref()
                .map(|args| {
                    for arg in &args.params {
                        collect_type_refs(arg, &own_generics, &mut refs);
                    }
                    normalize_ts_fragment(self.slice(args.span))
                })
                .unwrap_or_default();
            format!(
                " extends {}{super_tp}",
                normalize_ts_fragment(self.slice(heritage.expression.span()))
            )
        } else {
            String::new()
        };

        let impl_str = if cls.implements.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = cls
                .implements
                .iter()
                .map(|imp| {
                    collect_ts_type_name(&imp.expression, &own_generics, &mut refs);
                    if let Some(args) = &imp.type_arguments {
                        for arg in &args.params {
                            collect_type_refs(arg, &own_generics, &mut refs);
                        }
                    }
                    normalize_ts_fragment(self.slice(imp.span))
                })
                .collect();
            format!(" implements {}", list.join(", "))
        };

        let mut members = Vec::new();
        let mut inferred_bodies = Vec::new();
        for elem in &cls.body.body {
            match elem {
                ClassElement::MethodDefinition(method) => {
                    if is_non_public(method.accessibility, &method.key) {
                        continue;
                    }
                    let mut m_generics = own_generics.clone();
                    let m_tp = if let Some(tp) = &method.value.type_parameters {
                        for p in &tp.params {
                            m_generics.insert(p.name.name.as_str());
                        }
                        collect_type_refs_from_type_params(tp, &m_generics, &mut refs);
                        normalize_ts_fragment(self.slice(tp.span))
                    } else {
                        String::new()
                    };
                    let is_ctor = method.kind == MethodDefinitionKind::Constructor;
                    let params = self.format_formal_params(
                        &method.value.params,
                        &m_generics,
                        &mut refs,
                        &mut inferred_bodies,
                        is_ctor,
                    );
                    let ret = if let Some(r) = &method.value.return_type {
                        collect_type_refs(&r.type_annotation, &m_generics, &mut refs);
                        format!(
                            ": {}",
                            normalize_ts_fragment(self.slice(r.type_annotation.span()))
                        )
                    } else {
                        if !matches!(
                            method.kind,
                            MethodDefinitionKind::Constructor | MethodDefinitionKind::Set
                        ) && let Some(body) = &method.value.body
                        {
                            inferred_bodies.push((
                                ContractIncompleteReason::InferredReturnType,
                                normalized_tokens_hash(self.slice(body.span)),
                            ));
                        }
                        String::new()
                    };
                    let mut parts = Vec::new();
                    if method.r#static {
                        parts.push("static".to_string());
                    }
                    if method.r#type
                        == oxc_ast::ast::MethodDefinitionType::TSAbstractMethodDefinition
                    {
                        parts.push("abstract".to_string());
                    }
                    if method.value.r#async {
                        parts.push("async".to_string());
                    }
                    match method.kind {
                        MethodDefinitionKind::Get => parts.push("get".to_string()),
                        MethodDefinitionKind::Set => parts.push("set".to_string()),
                        _ => {}
                    }
                    let key = normalize_ts_fragment(self.slice(method.key.span()));
                    let opt = if method.optional { "?" } else { "" };
                    let prefix = if parts.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", parts.join(" "))
                    };
                    members.push(format!("{prefix}{key}{opt}{m_tp}({params}){ret}"));
                }
                ClassElement::PropertyDefinition(prop) => {
                    if is_non_public(prop.accessibility, &prop.key) {
                        continue;
                    }
                    let mut parts = Vec::new();
                    if prop.r#static {
                        parts.push("static".to_string());
                    }
                    if prop.r#type
                        == oxc_ast::ast::PropertyDefinitionType::TSAbstractPropertyDefinition
                    {
                        parts.push("abstract".to_string());
                    }
                    if prop.readonly {
                        parts.push("readonly".to_string());
                    }
                    let key = normalize_ts_fragment(self.slice(prop.key.span()));
                    let opt = if prop.optional { "?" } else { "" };
                    let ty = if let Some(ta) = &prop.type_annotation {
                        collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
                        format!(
                            ": {}",
                            normalize_ts_fragment(self.slice(ta.type_annotation.span()))
                        )
                    } else {
                        if let Some(val) = &prop.value {
                            inferred_bodies.push((
                                ContractIncompleteReason::InferredType,
                                normalized_tokens_hash(self.slice(val.span())),
                            ));
                        }
                        String::new()
                    };
                    let prefix = if parts.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", parts.join(" "))
                    };
                    members.push(format!("{prefix}{key}{opt}{ty}"));
                }
                ClassElement::AccessorProperty(prop) => {
                    if is_non_public(prop.accessibility, &prop.key) {
                        continue;
                    }
                    let key = normalize_ts_fragment(self.slice(prop.key.span()));
                    let ty = if let Some(ta) = &prop.type_annotation {
                        collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
                        format!(
                            ": {}",
                            normalize_ts_fragment(self.slice(ta.type_annotation.span()))
                        )
                    } else {
                        if let Some(val) = &prop.value {
                            inferred_bodies.push((
                                ContractIncompleteReason::InferredType,
                                normalized_tokens_hash(self.slice(val.span())),
                            ));
                        }
                        String::new()
                    };
                    let static_prefix = if prop.r#static { "static " } else { "" };
                    members.push(format!("{static_prefix}accessor {key}{ty}"));
                }
                ClassElement::TSIndexSignature(idx) => {
                    let mut collector = TypeRefCollector {
                        own_generics: &own_generics,
                        refs: &mut refs,
                    };
                    collector.visit_ts_index_signature(idx);
                    members.push(normalize_ts_fragment(self.slice(idx.span)));
                }
                ClassElement::StaticBlock(_) => {}
            }
        }

        let abstract_prefix = if cls.r#abstract { "abstract " } else { "" };
        let cls_name = cls.id.as_ref().map_or(export_name, |id| id.name.as_str());
        let body = if members.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {} }}", members.join("; "))
        };
        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature: format!(
                "{abstract_prefix}class {cls_name}{tp_str}{extends_str}{impl_str} {body}"
            ),
            inferred_bodies,
            referenced_types: refs,
            is_re_export: false,
        }
    }

    fn format_formal_params(
        &self,
        params: &FormalParameters<'a>,
        own_generics: &FxHashSet<&str>,
        refs: &mut BTreeSet<String>,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
        is_constructor: bool,
    ) -> String {
        let mut parts = Vec::new();
        for param in &params.items {
            parts.push(self.format_formal_param(
                param,
                own_generics,
                refs,
                inferred_bodies,
                is_constructor,
            ));
        }
        if let Some(rest) = &params.rest {
            let pat = normalize_ts_fragment(self.slice(rest.rest.argument.span()));
            let ty = if let Some(ta) = &rest.type_annotation {
                collect_type_refs(&ta.type_annotation, own_generics, refs);
                format!(
                    ": {}",
                    normalize_ts_fragment(self.slice(ta.type_annotation.span()))
                )
            } else {
                String::new()
            };
            parts.push(format!("...{pat}{ty}"));
        }
        parts.join(", ")
    }

    fn format_formal_param(
        &self,
        param: &FormalParameter<'a>,
        own_generics: &FxHashSet<&str>,
        refs: &mut BTreeSet<String>,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
        is_constructor: bool,
    ) -> String {
        let mut prefix = String::new();
        if is_constructor && param.accessibility == Some(TSAccessibility::Public) {
            prefix.push_str("public ");
            if param.readonly {
                prefix.push_str("readonly ");
            }
        }
        let has_default = param.initializer.is_some();
        let optional = param.optional || has_default;
        let opt_mark = if optional { "?" } else { "" };
        let pat_str = normalize_ts_fragment(self.slice(param.pattern.span()));
        let ty_str = if let Some(ta) = &param.type_annotation {
            collect_type_refs(&ta.type_annotation, own_generics, refs);
            format!(
                ": {}",
                normalize_ts_fragment(self.slice(ta.type_annotation.span()))
            )
        } else {
            if let Some(init) = &param.initializer {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredType,
                    normalized_tokens_hash(self.slice(init.span())),
                ));
            }
            String::new()
        };
        format!("{prefix}{pat_str}{opt_mark}{ty_str}")
    }
}

fn is_non_public(accessibility: Option<TSAccessibility>, key: &PropertyKey<'_>) -> bool {
    matches!(
        accessibility,
        Some(TSAccessibility::Private | TSAccessibility::Protected)
    ) || matches!(key, PropertyKey::PrivateIdentifier(_))
}

fn is_cjs_export_assignment(expr: &Expression<'_>) -> bool {
    let Expression::AssignmentExpression(assign) = expr else {
        return false;
    };
    let oxc_ast::ast::AssignmentTarget::StaticMemberExpression(member) = &assign.left else {
        return false;
    };
    match &member.object {
        Expression::Identifier(id) => {
            (id.name == "module" && member.property.name == "exports") || id.name == "exports"
        }
        Expression::StaticMemberExpression(inner) => {
            matches!(&inner.object, Expression::Identifier(id) if id.name == "module")
                && inner.property.name == "exports"
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Type reference collection
// ---------------------------------------------------------------------------

struct TypeRefCollector<'a, 'b> {
    own_generics: &'a FxHashSet<&'b str>,
    refs: &'a mut BTreeSet<String>,
}

impl<'a> Visit<'a> for TypeRefCollector<'_, '_> {
    fn visit_ts_type_reference(&mut self, it: &oxc_ast::ast::TSTypeReference<'a>) {
        collect_ts_type_name(&it.type_name, self.own_generics, self.refs);
        oxc_ast_visit::walk::walk_ts_type_reference(self, it);
    }
}

fn collect_type_refs(ty: &TSType<'_>, own_generics: &FxHashSet<&str>, refs: &mut BTreeSet<String>) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_type(ty);
}

fn collect_type_refs_from_type_params(
    tp: &oxc_ast::ast::TSTypeParameterDeclaration<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut BTreeSet<String>,
) {
    let mut collector = TypeRefCollector { own_generics, refs };
    collector.visit_ts_type_parameter_declaration(tp);
}

fn collect_ts_type_name(
    name: &TSTypeName<'_>,
    own_generics: &FxHashSet<&str>,
    refs: &mut BTreeSet<String>,
) {
    match name {
        TSTypeName::IdentifierReference(id) => {
            record_type_name(id.name.as_str(), own_generics, refs);
        }
        TSTypeName::QualifiedName(q) => {
            collect_ts_type_name(&q.left, own_generics, refs);
        }
        TSTypeName::ThisExpression(_) => {}
    }
}

fn record_type_name(name: &str, own_generics: &FxHashSet<&str>, refs: &mut BTreeSet<String>) {
    if !own_generics.contains(name) && BUILTIN_TYPE_NAMES.binary_search(&name).is_err() {
        refs.insert(name.to_string());
    }
}

// ---------------------------------------------------------------------------
// Token-level TypeScript fragment normalizer (strips comments & formatting)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Str(String),
    Punct(String),
}

fn lex_ts_tokens(input: &str) -> Vec<Tok> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        // Whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // String / template literal
        if b == b'\'' || b == b'"' || b == b'`' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            tokens.push(Tok::Str(input[start..i].to_string()));
            continue;
        }
        // Identifier / keyword / number
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80 {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || bytes[i] == b'$'
                    || bytes[i] >= 0x80)
            {
                i += 1;
            }
            tokens.push(Tok::Word(input[start..i].to_string()));
            continue;
        }
        // Multi-char operators
        let rest = &input[i..];
        let multi = [
            "...", "===", "!==", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.",
        ];
        if let Some(op) = multi.iter().find(|op| rest.starts_with(**op)) {
            tokens.push(Tok::Punct((*op).to_string()));
            i += op.len();
            continue;
        }
        // Single-char punctuation
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        tokens.push(Tok::Punct(input[i..i + ch_len].to_string()));
        i += ch_len;
    }

    tokens
}

/// Strip comments and normalize whitespace/trailing delimiters in a TypeScript
/// signature fragment so formatting-only and comment-only edits compare equal.
pub(crate) fn normalize_ts_fragment(input: &str) -> String {
    let raw = lex_ts_tokens(input);
    // Drop trailing commas/semicolons before closing delimiters, and normalize
    // commas inside object type literals to semicolons when at top level of `{}`.
    let mut tokens: Vec<Tok> = Vec::with_capacity(raw.len());
    for (idx, tok) in raw.iter().enumerate() {
        let next = raw.get(idx + 1);
        if matches!(tok, Tok::Punct(p) if p == "," || p == ";")
            && matches!(next, Some(Tok::Punct(n)) if matches!(n.as_str(), "}" | ")" | "]" | ">"))
        {
            continue;
        }
        tokens.push(tok.clone());
    }

    let mut out = String::new();
    for (idx, tok) in tokens.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|i| tokens.get(i));
        if let Some(prev) = prev
            && needs_space(prev, tok)
        {
            out.push(' ');
        }
        match tok {
            Tok::Word(w) | Tok::Str(w) | Tok::Punct(w) => out.push_str(w),
        }
    }
    out
}

fn needs_space(prev: &Tok, next: &Tok) -> bool {
    match (prev, next) {
        (Tok::Word(_) | Tok::Str(_), Tok::Word(_) | Tok::Str(_)) => true,
        (Tok::Punct(p), _)
            if matches!(p.as_str(), "," | ";" | ":" | "=>" | "=" | "|" | "&" | "{") =>
        {
            true
        }
        (_, Tok::Punct(n)) if matches!(n.as_str(), "=>" | "=" | "|" | "&" | "{" | "}") => {
            !matches!(prev, Tok::Punct(p) if p == "{")
        }
        _ => false,
    }
}

fn normalized_tokens_hash(input: &str) -> u64 {
    let tokens = lex_ts_tokens(input);
    let mut buf = Vec::with_capacity(input.len());
    for tok in tokens {
        buf.push(0);
        match tok {
            Tok::Word(s) | Tok::Str(s) | Tok::Punct(s) => buf.extend_from_slice(s.as_bytes()),
        }
    }
    xxh3_64(&buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(src: &str) -> FileContracts {
        extract_file_contracts(Path::new("src/test.ts"), src).expect("valid ts")
    }

    #[test]
    fn body_comment_and_formatting_produce_identical_signatures() {
        let base = extract(
            "export function quoteRefund(booking: Booking): number {\n  const fee = 0.1;\n  return booking.price * (1 - fee);\n}\n",
        );
        let head = extract(
            "// changed comment\nexport function quoteRefund(\n  booking: Booking,\n): number {\n  const fee = 0.25;\n  return booking.price * (1 - fee);\n}\n",
        );
        assert_eq!(
            base.exports["quoteRefund"].signature,
            head.exports["quoteRefund"].signature
        );
        assert_eq!(
            base.exports["quoteRefund"].inferred_bodies,
            head.exports["quoteRefund"].inferred_bodies
        );
    }

    #[test]
    fn parameter_optionality_return_type_and_generic_changes_differ() {
        let base = extract("export function f<T>(a: T, b: number): string { return ''; }\n");
        let opt = extract("export function f<T>(a: T, b?: number): string { return ''; }\n");
        let ret = extract("export function f<T>(a: T, b: number): number { return 0; }\n");
        let generic = extract(
            "export function f<T extends string>(a: T, b: number): string { return ''; }\n",
        );
        assert_ne!(base.exports["f"].signature, opt.exports["f"].signature);
        assert_ne!(base.exports["f"].signature, ret.exports["f"].signature);
        assert_ne!(base.exports["f"].signature, generic.exports["f"].signature);
    }

    #[test]
    fn class_ignores_private_members_and_detects_public_member_changes() {
        let base = extract(
            "export class Svc {\n  private secret: number = 1;\n  public count: number = 0;\n  public run(x: string): void { console.log(x); }\n  private helper(): number { return 1; }\n}\n",
        );
        let private_edit = extract(
            "export class Svc {\n  private secret: string = 'a';\n  public count: number = 99;\n  public run(x: string): void { console.log(x + '!'); }\n  private helper(y: number): string { return String(y); }\n}\n",
        );
        let public_edit = extract(
            "export class Svc {\n  private secret: number = 1;\n  public count: string = '0';\n  public run(x: string): void { console.log(x); }\n}\n",
        );
        assert_eq!(
            base.exports["Svc"].signature,
            private_edit.exports["Svc"].signature
        );
        assert_eq!(
            base.exports["Svc"].inferred_bodies,
            private_edit.exports["Svc"].inferred_bodies
        );
        assert_ne!(
            base.exports["Svc"].signature,
            public_edit.exports["Svc"].signature
        );
    }

    #[test]
    fn enum_and_interface_member_changes_differ() {
        let base = extract(
            "export interface I { a: string; b: number; }\nexport enum E { A = 1, B = 2 }\n",
        );
        let head = extract(
            "export interface I { a: string; b?: number; }\nexport enum E { A = 1, B = 3 }\n",
        );
        assert_ne!(base.exports["I"].signature, head.exports["I"].signature);
        assert_ne!(base.exports["E"].signature, head.exports["E"].signature);
    }

    #[test]
    fn inferred_return_type_body_change_is_flagged_not_unchanged() {
        let base = extract("export function f(x: number) { return x + 1; }\n");
        let head = extract("export function f(x: number) { return String(x); }\n");
        assert_eq!(base.exports["f"].signature, head.exports["f"].signature);
        assert_eq!(
            differing_inferred_body_reason(
                &base.exports["f"].inferred_bodies,
                &head.exports["f"].inferred_bodies,
            ),
            Some(ContractIncompleteReason::InferredReturnType)
        );
    }
}
