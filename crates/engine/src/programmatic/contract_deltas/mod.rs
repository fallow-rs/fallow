//! Syntactic export contract deltas for changed files on the review brief.
//!
//! Compares exported declarations between the base ref and head using Oxc
//! syntactic parsing and the retained module graph. Incomplete is the default:
//! an export of a changed file is absent from the output only when syntactic
//! analysis proves its shape is unchanged.

mod consumers;
mod extract;
mod members;
mod normalize;

use std::path::{Path, PathBuf};

use fallow_graph::graph::ModuleGraph;
use fallow_io::read_guard::{ReadRefusal, ReadRoot};
use fallow_output::{
    AddedContract, ChangedContract, ContractDeltas, ContractIncompleteReason, DiffIndex,
    IncompleteContract, RemovedContract,
};
use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;
use fallow_types::output_dead_code::UnresolvedImportFinding;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::audit_run::{BaseFileReader, BaseRead};
use crate::module_graph::{RetainedModuleGraph, relative_key_path};

use consumers::{
    ChangedScope, ConsumerSplit, UnchangedContracts, all_file_consumers, collect_changed_scope,
    deleted_file_consumers, export_consumers, inline_import_targets_changed,
    removed_export_consumers,
};
use extract::{ExportContract, FileContracts, extract_file_contracts, is_contract_source};

/// Inputs for computing syntactic export contract deltas on a review brief.
#[derive(Clone, Copy)]
pub struct ContractDeltaInput<'a> {
    /// Repository root path.
    pub root: &'a Path,
    /// Git base ref used to read base file contents.
    pub base_ref: &'a str,
    /// Retained head module graph for consumer and multi-hop type lookup.
    pub graph: &'a RetainedModuleGraph,
    /// Absolute paths of files changed since `base_ref`.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// Unresolved imports from the head analysis, used for deleted-file consumers.
    pub unresolved_imports: &'a [UnresolvedImportFinding],
    /// Optional parsed head modules for deleted-file consumer fallback.
    pub parsed_modules: Option<&'a [ModuleInfo]>,
    /// Optional unified diff index for `--diff-stdin` / `--diff-file` scoping.
    pub diff_index: Option<&'a DiffIndex>,
    /// Whether to restrict compared files and in-diff consumers to `diff_index`.
    pub scope_to_diff: bool,
    /// The size limit of a changed file in the worktree. `None` is no limit.
    pub max_file_size_bytes: Option<u64>,
}

/// Compute syntactic export contract deltas for changed source files against
/// `base_ref`.
///
/// When `scope_to_diff` is true and `diff_index` is present (for example with
/// `--diff-stdin` or `--diff-file`), only files present in `diff_index` are
/// compared and treated as in-diff when partitioning consumers.
#[must_use]
pub fn compute_contract_deltas(input: ContractDeltaInput<'_>) -> ContractDeltas {
    let ContractDeltaInput {
        root,
        base_ref,
        graph,
        changed_files,
        unresolved_imports,
        parsed_modules,
        diff_index,
        scope_to_diff,
        max_file_size_bytes,
    } = input;
    let graph = graph.as_graph();
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path_to_id = build_path_index(graph);

    let scoped_changed = collect_scoped_changed_files(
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
    let in_diff_paths: FxHashSet<String> = scoped_changed
        .iter()
        .map(|(_, rel, _)| rel.clone())
        .collect();

    let read_root = ReadRoot::new(&fallow_config::project_scope_base(&canonical_root));
    let parsed_files = parse_compared_files(
        &canonical_root,
        &read_root,
        base_ref,
        &scoped_changed,
        diff_index,
        max_file_size_bytes,
    );
    let changed_exported = collect_changed_exported_keys(&parsed_files);
    let mut unchanged_cache = UnchangedContracts::new(read_root);

    let ctx = ClassifyContext {
        graph,
        root: &canonical_root,
        in_diff_ids: &in_diff_ids,
        in_diff_paths: &in_diff_paths,
        unresolved_imports,
        parsed_modules,
        changed_exported: &changed_exported,
    };

    let mut deltas = ContractDeltas::default();
    for file in &parsed_files {
        classify_file_deltas(file, &ctx, &mut unchanged_cache, &mut deltas);
    }

    sort_contract_deltas(&mut deltas);
    deltas
}

enum BaseSource {
    Content(String),
    Missing,
    Error,
}

/// A source that exists but gives no contracts to compare.
#[derive(Clone, Copy)]
struct UncomparedSource {
    reason: ContractIncompleteReason,
    detail: &'static str,
}

impl UncomparedSource {
    const REFUSED_HEAD: Self = Self {
        reason: ContractIncompleteReason::ParseError,
        detail: "head file is not a readable UTF-8 file inside the project",
    };

    const fn unparsed(reason: ContractIncompleteReason) -> Self {
        Self {
            reason,
            detail: "source could not be parsed cleanly",
        }
    }
}

struct ComparedFile {
    rel_path: String,
    file_id: Option<FileId>,
    /// `None` when the change deleted the file.
    head: Option<Result<FileContracts, UncomparedSource>>,
    base: Option<Result<FileContracts, UncomparedSource>>,
}

struct ClassifyContext<'a> {
    graph: &'a ModuleGraph,
    root: &'a Path,
    in_diff_ids: &'a FxHashSet<FileId>,
    in_diff_paths: &'a FxHashSet<String>,
    unresolved_imports: &'a [UnresolvedImportFinding],
    parsed_modules: Option<&'a [ModuleInfo]>,
    changed_exported: &'a FxHashSet<(FileId, String)>,
}

fn parse_compared_files(
    canonical_root: &Path,
    read_root: &ReadRoot,
    base_ref: &str,
    scoped_changed: &[(PathBuf, String, Option<FileId>)],
    diff_index: Option<&DiffIndex>,
    max_file_size_bytes: Option<u64>,
) -> Vec<ComparedFile> {
    let git_root = crate::changed_files::resolve_git_toplevel(canonical_root)
        .ok()
        .map(|p| dunce::canonicalize(&p).unwrap_or(p));
    let commit = crate::diff_risk::merge_base(canonical_root, base_ref);
    let mut base_reader = git_root
        .as_ref()
        .and_then(|_| BaseFileReader::spawn(canonical_root));

    let mut parsed_files = Vec::with_capacity(scoped_changed.len());
    for (abs_path, rel_path, file_id) in scoped_changed {
        let base_rel = diff_index
            .and_then(|idx| idx.old_path_for_root_relative(rel_path))
            .map_or_else(|| rel_path.clone(), std::borrow::Cow::into_owned);
        let base_source = read_base_source(
            base_reader.as_mut(),
            git_root.as_deref(),
            canonical_root,
            &commit,
            &base_rel,
        );

        // Git also names a changed link, so the target must be in the project.
        let max_bytes = crate::project_text::read_limit(abs_path, max_file_size_bytes);
        let head = match read_root.read_to_string(abs_path, max_bytes) {
            Ok(src) => {
                Some(extract_file_contracts(abs_path, &src).map_err(UncomparedSource::unparsed))
            }
            Err(refusal) if is_deleted(&canonical_root.join(rel_path), &refusal) => None,
            Err(_) => Some(Err(UncomparedSource::REFUSED_HEAD)),
        };
        let base = match &base_source {
            BaseSource::Content(src) => Some(
                extract_file_contracts(&canonical_root.join(&base_rel), src)
                    .map_err(UncomparedSource::unparsed),
            ),
            BaseSource::Missing => Some(Ok(FileContracts::default())),
            BaseSource::Error => None,
        };

        parsed_files.push(ComparedFile {
            rel_path: rel_path.clone(),
            file_id: *file_id,
            head,
            base,
        });
    }
    parsed_files
}

/// Whether the change deleted the file at `path`, whose read gave `refusal`.
/// A directory in its place, or a file in the place of one of its
/// directories, also means a deleted file. A link is never a deleted file, so
/// `path` must be the path of the change and not the target of a link.
fn is_deleted(path: &Path, refusal: &ReadRefusal) -> bool {
    match refusal {
        ReadRefusal::NotRegularFile { .. } => {
            path.symlink_metadata().is_ok_and(|entry| entry.is_dir())
        }
        ReadRefusal::Io { source, .. } => {
            refusal.is_not_found() || source.kind() == std::io::ErrorKind::NotADirectory
        }
        ReadRefusal::OutsideRoot { .. } | ReadRefusal::TooLarge { .. } => false,
    }
}

fn collect_changed_exported_keys(parsed_files: &[ComparedFile]) -> FxHashSet<(FileId, String)> {
    let mut changed = FxHashSet::default();
    for file in parsed_files {
        let Some(file_id) = file.file_id else {
            continue;
        };
        if let (Some(Ok(head)), Some(Ok(base))) = (&file.head, &file.base) {
            for (name, head_exp) in &head.exports {
                match base.exports.get(name) {
                    Some(base_exp)
                        if base_exp.signature != head_exp.signature
                            || base_exp.inferred_bodies != head_exp.inferred_bodies =>
                    {
                        changed.insert((file_id, name.clone()));
                    }
                    _ => {}
                }
            }
            for name in base.exports.keys() {
                if !head.exports.contains_key(name) {
                    changed.insert((file_id, name.clone()));
                }
            }
        }
    }
    changed
}

fn classify_file_deltas(
    file: &ComparedFile,
    ctx: &ClassifyContext<'_>,
    unchanged_cache: &mut UnchangedContracts,
    deltas: &mut ContractDeltas,
) {
    let (head, base) = match (&file.head, &file.base) {
        (Some(Ok(h)), Some(Ok(b))) => (h, b),
        (None, Some(Ok(b))) => {
            classify_deleted_file(file, b, ctx, deltas);
            return;
        }
        (Some(Err(source)), _) | (_, Some(Err(source))) => {
            push_file_incomplete(file, ctx, source.reason, source.detail, deltas);
            return;
        }
        (None, None) => return,
        (_, None) => {
            push_file_incomplete(
                file,
                ctx,
                ContractIncompleteReason::ParseError,
                "base file could not be read from git",
                deltas,
            );
            return;
        }
    };

    let before_counts = delta_counts(deltas);
    classify_unmodeled_and_cjs(file, head, base, ctx, deltas);

    let scope = collect_changed_scope(
        file.file_id,
        head,
        base,
        ctx.graph,
        ctx.changed_exported,
        unchanged_cache,
    );

    classify_head_exports(file, head, base, &scope, ctx, deltas);
    classify_removed_exports(file, head, base, ctx, deltas);

    // SFC/Astro fallback: if the component changed without any extracted script
    // contract delta, report incomplete rather than silently unchanged.
    if (head.is_sfc_or_astro || base.is_sfc_or_astro)
        && head.full_file_tokens_hash != base.full_file_tokens_hash
        && before_counts == delta_counts(deltas)
    {
        push_file_incomplete(
            file,
            ctx,
            ContractIncompleteReason::UnsupportedSyntax,
            "component props or template changed",
            deltas,
        );
    }
}

fn delta_counts(deltas: &ContractDeltas) -> (usize, usize, usize, usize) {
    (
        deltas.changed.len(),
        deltas.added.len(),
        deltas.removed.len(),
        deltas.incomplete.len(),
    )
}

fn classify_unmodeled_and_cjs(
    file: &ComparedFile,
    head: &FileContracts,
    base: &FileContracts,
    ctx: &ClassifyContext<'_>,
    deltas: &mut ContractDeltas,
) {
    if head.full_file_tokens_hash == base.full_file_tokens_hash {
        return;
    }
    if head.has_cjs_exports || base.has_cjs_exports {
        push_file_incomplete(
            file,
            ctx,
            ContractIncompleteReason::UnsupportedSyntax,
            "CommonJS exports changed",
            deltas,
        );
    }
    for (name, line, detail) in &head.unmodeled_exports {
        let split = file_consumers(file, ctx);
        deltas.incomplete.push(IncompleteContract {
            file: file.rel_path.clone(),
            export_name: name.clone(),
            line: *line,
            signature: None,
            reason: ContractIncompleteReason::UnsupportedSyntax,
            detail: Some(detail.clone()),
            consumer_count: split.outside_diff.len(),
            consumers: split.outside_diff,
            consumers_in_diff: split.in_diff,
        });
    }
}

fn classify_deleted_file(
    file: &ComparedFile,
    base: &FileContracts,
    ctx: &ClassifyContext<'_>,
    deltas: &mut ContractDeltas,
) {
    let split = deleted_file_consumers(
        ctx.graph,
        ctx.root,
        &file.rel_path,
        ctx.unresolved_imports,
        ctx.parsed_modules,
        ctx.in_diff_paths,
    );
    for exp in base.exports.values() {
        deltas.removed.push(RemovedContract {
            file: file.rel_path.clone(),
            export_name: exp.name.clone(),
            line: exp.line,
            old_signature: exp.signature.clone(),
            consumer_count: split.outside_diff.len(),
            consumers: split.outside_diff.clone(),
            consumers_in_diff: split.in_diff.clone(),
        });
    }
}

fn classify_head_exports(
    file: &ComparedFile,
    head: &FileContracts,
    base: &FileContracts,
    scope: &ChangedScope,
    ctx: &ClassifyContext<'_>,
    deltas: &mut ContractDeltas,
) {
    for (name, head_exp) in &head.exports {
        match base.exports.get(name) {
            Some(base_exp) => {
                classify_existing_export(file, name, (base_exp, head_exp), scope, ctx, deltas);
            }
            None => {
                let split = export_split(file, name, ctx);
                deltas.added.push(AddedContract {
                    file: file.rel_path.clone(),
                    export_name: name.clone(),
                    line: head_exp.line,
                    signature: head_exp.signature.clone(),
                    consumer_count: split.outside_diff.len(),
                    consumers: split.outside_diff,
                    consumers_in_diff: split.in_diff,
                });
            }
        }
    }
}

fn classify_existing_export(
    file: &ComparedFile,
    name: &str,
    (base_exp, head_exp): (&ExportContract, &ExportContract),
    scope: &ChangedScope,
    ctx: &ClassifyContext<'_>,
    deltas: &mut ContractDeltas,
) {
    if head_exp.signature != base_exp.signature {
        let split = export_split(file, name, ctx);
        deltas.changed.push(ChangedContract {
            file: file.rel_path.clone(),
            export_name: name.to_string(),
            line: head_exp.line,
            old_signature: base_exp.signature.clone(),
            new_signature: head_exp.signature.clone(),
            consumer_count: split.outside_diff.len(),
            consumers: split.outside_diff,
            consumers_in_diff: split.in_diff,
        });
        return;
    }

    if let Some((reason, detail)) =
        unprovable_export_reason(file, base_exp, head_exp, scope, ctx.in_diff_paths)
    {
        let split = export_split(file, name, ctx);
        deltas.incomplete.push(IncompleteContract {
            file: file.rel_path.clone(),
            export_name: name.to_string(),
            line: head_exp.line,
            signature: Some(head_exp.signature.clone()),
            reason,
            detail,
            consumer_count: split.outside_diff.len(),
            consumers: split.outside_diff,
            consumers_in_diff: split.in_diff,
        });
    }
}

fn unprovable_export_reason(
    file: &ComparedFile,
    base_exp: &ExportContract,
    head_exp: &ExportContract,
    scope: &ChangedScope,
    in_diff_paths: &FxHashSet<String>,
) -> Option<(ContractIncompleteReason, Option<String>)> {
    if let Some(reason) =
        differing_inferred_body_reason(&base_exp.inferred_bodies, &head_exp.inferred_bodies)
    {
        return Some((reason, None));
    }
    if let Some(ref_type) = head_exp
        .refs
        .types
        .iter()
        .find(|ty| scope.types.contains(ty.as_str()))
    {
        return Some((
            ContractIncompleteReason::ReferencedTypeChanged,
            Some(ref_type.clone()),
        ));
    }
    if let Some(ref_val) = head_exp
        .refs
        .values
        .iter()
        .find(|val| scope.values.contains(val.as_str()))
    {
        let reason = head_exp
            .inferred_bodies
            .first()
            .map_or(ContractIncompleteReason::ReferencedTypeChanged, |(r, _)| *r);
        return Some((reason, Some(ref_val.clone())));
    }
    if let Some(spec) = head_exp
        .refs
        .import_type_specifiers
        .iter()
        .find(|spec| inline_import_targets_changed(&file.rel_path, spec, in_diff_paths))
    {
        return Some((
            ContractIncompleteReason::ReferencedTypeChanged,
            Some(format!("import(\"{spec}\")")),
        ));
    }
    None
}

fn classify_removed_exports(
    file: &ComparedFile,
    head: &FileContracts,
    base: &FileContracts,
    ctx: &ClassifyContext<'_>,
    deltas: &mut ContractDeltas,
) {
    for (name, base_exp) in &base.exports {
        if !head.exports.contains_key(name) {
            let split = file
                .file_id
                .map(|id| removed_export_consumers(ctx.graph, ctx.root, id, name, ctx.in_diff_ids))
                .unwrap_or_default();
            deltas.removed.push(RemovedContract {
                file: file.rel_path.clone(),
                export_name: name.clone(),
                line: base_exp.line,
                old_signature: base_exp.signature.clone(),
                consumer_count: split.outside_diff.len(),
                consumers: split.outside_diff,
                consumers_in_diff: split.in_diff,
            });
        }
    }
}

fn export_split(file: &ComparedFile, name: &str, ctx: &ClassifyContext<'_>) -> ConsumerSplit {
    file.file_id
        .map(|id| export_consumers(ctx.graph, ctx.root, id, name, ctx.in_diff_ids))
        .unwrap_or_default()
}

fn file_consumers(file: &ComparedFile, ctx: &ClassifyContext<'_>) -> ConsumerSplit {
    file.file_id
        .map(|id| all_file_consumers(ctx.graph, ctx.root, id, ctx.in_diff_ids))
        .unwrap_or_default()
}

fn push_file_incomplete(
    file: &ComparedFile,
    ctx: &ClassifyContext<'_>,
    reason: ContractIncompleteReason,
    detail: &str,
    deltas: &mut ContractDeltas,
) {
    let split = file_consumers(file, ctx);
    deltas.incomplete.push(IncompleteContract {
        file: file.rel_path.clone(),
        export_name: "*".to_string(),
        line: 1,
        signature: None,
        reason,
        detail: Some(detail.to_string()),
        consumer_count: split.outside_diff.len(),
        consumers: split.outside_diff,
        consumers_in_diff: split.in_diff,
    });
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
        if !is_contract_source(path) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_ts(src: &str) -> FileContracts {
        extract_file_contracts(Path::new("src/test.ts"), src).expect("valid ts")
    }

    #[test]
    fn body_comment_and_formatting_produce_identical_signatures() {
        let base = extract_ts(
            "export function quoteRefund(booking: Booking): number {\n  const fee = 0.1;\n  return booking.price * (1 - fee);\n}\n",
        );
        let head = extract_ts(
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
    fn formatting_union_quotes_and_member_separators_normalize_equal() {
        let base = extract_ts(
            "export type Mode = \"a\" | \"b\";\nexport interface Cfg { host: string; port: number; }\n",
        );
        let head = extract_ts(
            "export type Mode =\n  | 'a'\n  | 'b';\nexport interface Cfg {\n  host: string,\n  port: number\n}\n",
        );
        assert_eq!(
            base.exports["Mode"].signature,
            head.exports["Mode"].signature
        );
        assert_eq!(base.exports["Cfg"].signature, head.exports["Cfg"].signature);
    }

    #[test]
    fn regex_double_slash_in_inferred_body_changes_hash() {
        let base = extract_ts(
            "export function strip(s: string) { return s.replace(/^\\/\\//, \"\").length; }\n",
        );
        let head = extract_ts(
            "export function strip(s: string) { return s.replace(/^\\/\\//, \"\").split(\"\"); }\n",
        );
        assert_ne!(
            base.exports["strip"].inferred_bodies,
            head.exports["strip"].inferred_bodies
        );
    }

    #[test]
    fn class_keeps_protected_and_private_ctor_and_ignores_private_methods() {
        let base = extract_ts(
            "export class Svc {\n  private secret: number = 1;\n  protected hook(x: number): void {}\n  public run(x: string): void { console.log(x); }\n}\n",
        );
        let priv_edit = extract_ts(
            "export class Svc {\n  private secret: string = 'a';\n  protected hook(x: number): void {}\n  public run(x: string): void { console.log(x + '!'); }\n}\n",
        );
        let prot_edit = extract_ts(
            "export class Svc {\n  private secret: number = 1;\n  protected hook(x: string): void {}\n  public run(x: string): void { console.log(x); }\n}\n",
        );
        let ctor_edit = extract_ts(
            "export class Svc {\n  private constructor() {}\n  private secret: number = 1;\n  protected hook(x: number): void {}\n  public run(x: string): void { console.log(x); }\n}\n",
        );
        assert_eq!(
            base.exports["Svc"].signature,
            priv_edit.exports["Svc"].signature
        );
        assert_ne!(
            base.exports["Svc"].signature,
            prot_edit.exports["Svc"].signature
        );
        assert_ne!(
            base.exports["Svc"].signature,
            ctor_edit.exports["Svc"].signature
        );
    }
}
