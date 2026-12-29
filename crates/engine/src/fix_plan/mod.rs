//! Check source edits and their consumers before a write.

use fallow_config::OutputFormat;
use fallow_types::output_dead_code::{MutationEvidence, ReachabilityCaveat};
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub mod catalog;
mod class_members;
pub mod confidence;
mod config;
mod deps;
mod directives;
mod document;
mod enum_members;
mod erased_imports;
mod excluded_importers;
mod export_list;
mod hidden_readers;
mod patches;
mod plan;
mod script_binaries;
mod snapshot_input;
mod suggestion;
mod unplanned;
pub use document::plan_at;
use exports::{ExportCandidates, blocked_export_names};
pub use hidden_readers::HiddenReader;
use plan::FixPlan;
pub use plan::{CapturedHashes, SkippedFile};
use snapshot_input::{read_source_snapshot, withdraw_dropped_fixes};

mod encoding;
pub mod exports;
mod snapshots;
mod star_forwards;

use encoding::bytes_with_optional_bom;
pub use encoding::{EncodingError, EncodingMetadata, classify_source};
pub use snapshots::SourceEdit;
use snapshots::{
    DroppedEdit, PostEditInput, QueueOutcome, SourceSnapshots, line_deletions, line_edit,
    unused_export_names,
};

/// Why a file was skipped during a fix run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The file changed after analysis, so the offsets are stale.
    ContentChanged,
    /// The file mixes CRLF and LF line endings, or has a bare CR line ending.
    MixedLineEndings,
    /// Conservative skip for files whose consumers may be off-graph.
    LowConfidenceOffGraph,
    /// Conservative skip for files with unresolved imports.
    LowConfidenceUnresolvedImports,
    /// The analysis found an incomplete import graph.
    LowConfidenceIncompleteAnalysis,
    /// A re-export still needs the name.
    KeptReExport,
    /// The same keyword exports a name that the caller must keep.
    SharedDeclarationInUse,
    /// The file is generated code. Its generator writes the file again on its
    /// next run, so an edit of the file does not last.
    GeneratedSource,
    /// A file outside the production scope uses this export, enum member or
    /// package.
    TestImporters,
    /// An import that the caller cannot remove still needs this name.
    KeptImport,
}

impl SkipReason {
    /// The stable value for the skip reason in a report.
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::ContentChanged => "content_changed",
            Self::MixedLineEndings => "mixed_line_endings",
            Self::LowConfidenceOffGraph => "low_confidence_off_graph",
            Self::LowConfidenceUnresolvedImports => "low_confidence_unresolved_imports",
            Self::LowConfidenceIncompleteAnalysis => "low_confidence_incomplete_analysis",
            Self::KeptReExport => "kept_re_export",
            Self::SharedDeclarationInUse => "shared_declaration_in_use",
            Self::GeneratedSource => "generated_source",
            Self::TestImporters => "test_importers",
            Self::KeptImport => "kept_import",
        }
    }

    /// True for conservative skips rather than recoverable failures.
    pub fn is_intentional(self) -> bool {
        matches!(
            self,
            Self::LowConfidenceOffGraph
                | Self::LowConfidenceUnresolvedImports
                | Self::LowConfidenceIncompleteAnalysis
                | Self::KeptReExport
                | Self::SharedDeclarationInUse
                | Self::GeneratedSource
                | Self::TestImporters
                | Self::KeptImport
        )
    }
}

/// The host supplies the exact bytes that an edit must replace.
pub trait SourceReader: Sync {
    /// Read a source snapshot. Return an error if the host denies access.
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
}

impl<F> SourceReader for F
where
    F: Fn(&Path) -> std::io::Result<Vec<u8>> + Sync,
{
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        self(path)
    }
}

/// Project discovery and preview formatting provided by the host.
#[derive(Clone, Copy)]
pub struct ConfigHost {
    /// Build the initial config for the project.
    pub seed: fn(&Path) -> String,
    /// Render the preview of a config update.
    pub diff: fn(&str, &str, &str) -> String,
}

#[derive(Debug, Default)]
/// The module graph facts that the export fixer reads.
pub struct GraphFacts {
    /// Re-exports that connect a consumer to the original declaration.
    pub re_exports: Vec<crate::module_graph::NamedReExport>,
    /// The named and default imports of files with unused exports or methods, so
    /// the export fixer also removes each import binding that the file
    /// never reads (issue #5822).
    pub imports: Vec<crate::module_graph::NamedImport>,
    /// The package names that each file with unused exports imports, so the
    /// export fixer can tell a package from a path alias to a project file.
    pub package_imports: Vec<(PathBuf, String)>,
    /// The local names that each file with unused exports imports from a
    /// project file, so the export fixer keeps the load of that file.
    pub project_locals: Vec<(PathBuf, String)>,
    /// The unused exports that an unreachable file reads or that an
    /// unresolved import can name. The fixer keeps them.
    pub hidden_readers: Vec<HiddenReader>,
}

impl GraphFacts {
    /// Extract the re-exports and retained imports relevant to the unused
    /// exports and types in `results`.
    #[must_use]
    pub fn from_graph(
        graph: &crate::module_graph::RetainedModuleGraph,
        results: &AnalysisResults,
    ) -> Self {
        let mut re_exports = crate::module_graph::named_re_exports(graph);
        excluded_importers::include_star_exports(graph, &mut re_exports);
        star_forwards::follow_star_forwards(graph, results, &mut re_exports);
        let export_paths: FxHashSet<&Path> = results
            .unused_exports
            .iter()
            .map(|finding| finding.export.path.as_path())
            .chain(
                results
                    .unused_types
                    .iter()
                    .map(|finding| finding.export.path.as_path()),
            )
            .collect();
        let package_imports = crate::module_graph::package_imports_of(graph, &export_paths);
        let project_locals = crate::module_graph::project_locals_of(graph, &export_paths);
        let mut import_targets = export_paths;
        import_targets.extend(
            results
                .unused_class_members
                .iter()
                .map(|finding| finding.member.path.as_path()),
        );
        let imports = crate::module_graph::named_imports_of(graph, &import_targets);
        Self {
            re_exports,
            imports,
            package_imports,
            project_locals,
            hidden_readers: hidden_readers::hidden_readers(graph, results),
        }
    }
}

/// The project run or the kind of edit requested for one document.
#[derive(Clone, Copy)]
pub enum FixSelection<'a> {
    /// Plan the fixes for the whole run.
    Project(ConfigHost),
    /// Remove the export keyword and keep the declaration in the document.
    ExportKeywords,
    /// Remove a single pnpm catalog key.
    Catalog(catalog::CatalogTarget<'a>),
    /// Delete an unused file if the analysis permits it.
    DeleteFile,
    /// Check a single-line review suggestion for this rule.
    Suggestion(&'a str),
}

/// Inputs for a batch or a document. The graph describes the entire project.
#[derive(Clone, Copy)]
pub struct PlanRequest<'a> {
    /// Project root for relative paths and file guards.
    pub root: &'a Path,
    /// Findings with evidence from the analysis.
    pub results: &'a AnalysisResults,
    /// Which fixes to consider.
    pub selection: FixSelection<'a>,
    /// Project policy, when available.
    pub config: Option<&'a fallow_config::ResolvedConfig>,
    /// Optional filters for results that the host has not narrowed.
    pub scope: Option<crate::dead_code::DeadCodeScope<'a>>,
    /// Hashes of the text that supplied the analysis offsets.
    pub captured_hashes: &'a CapturedHashes,
    /// Imports and re-exports that must remain valid.
    pub graph: &'a GraphFacts,
    /// The source of the current file contents.
    pub reader: &'a dyn SourceReader,
    /// The host resolves the config path and checks the creation policy once.
    pub config_target: Option<&'a fallow_config::ConfigFixPlan>,
    /// Collect preview records for an approval.
    pub dry_run: bool,
    /// Select the human preview messages to include.
    pub output: OutputFormat,
}

impl<'a> PlanRequest<'a> {
    fn scoped_results(&self) -> std::borrow::Cow<'a, AnalysisResults> {
        if let (Some(scope), Some(config)) = (&self.scope, self.config) {
            let mut results = self.results.clone();
            crate::dead_code::apply_scope(&mut results, scope, config);
            std::borrow::Cow::Owned(results)
        } else {
            std::borrow::Cow::Borrowed(self.results)
        }
    }

    /// A document uses the host buffer and the findings that the host displays.
    pub fn document(
        root: &'a Path,
        results: &'a AnalysisResults,
        reader: &'a dyn SourceReader,
        selection: FixSelection<'a>,
    ) -> Self {
        static HASHES: std::sync::LazyLock<CapturedHashes> =
            std::sync::LazyLock::new(CapturedHashes::default);
        static GRAPH: GraphFacts = GraphFacts {
            imports: Vec::new(),
            re_exports: Vec::new(),
            package_imports: Vec::new(),
            project_locals: Vec::new(),
            hidden_readers: Vec::new(),
        };
        Self {
            root,
            results,
            reader,
            selection,
            config: None,
            scope: None,
            captured_hashes: &HASHES,
            graph: &GRAPH,
            config_target: None,
            dry_run: true,
            output: OutputFormat::Json,
        }
    }

    /// Supply the module graph facts so single-document actions withhold
    /// exports that other files still import or re-export.
    #[must_use]
    pub const fn with_graph(mut self, graph: &'a GraphFacts) -> Self {
        self.graph = graph;
        self
    }
}

/// Byte offsets include any leading byte order mark.
pub struct FileEdits {
    /// The requested file path.
    pub path: PathBuf,
    /// Original bytes, including any byte order mark.
    pub before: Vec<u8>,
    /// Bytes after all accepted edits.
    pub after: Vec<u8>,
    /// Original byte order mark and line endings.
    pub encoding: EncodingMetadata,
    /// Non-overlapping replacements against the original bytes.
    pub edits: Vec<SourceEdit>,
    /// Fixes that use these replacements.
    pub fixes: Vec<AppliedFix>,
}

/// A batch record or the independent edits for an editor diagnostic.
pub enum AppliedFix {
    /// Index in the ordered records of the plan.
    Record(usize),
    /// An editor action for a single export.
    Export {
        /// The declaration to identify in the diagnostic.
        export: fallow_types::results::UnusedExport,
        /// The rule that reported the export.
        kind: exports::ExportKind,
        /// Indices of the replacements needed by this action.
        edits: Vec<usize>,
    },
}

/// A new file whose target must still be absent at commit time.
pub struct FileCreation {
    /// Requested location of the new file.
    pub path: PathBuf,
    /// Initial file bytes.
    pub content: Vec<u8>,
}

/// A checked plan. Files are in path order and records are in report order.
#[derive(Default)]
pub struct EditPlan {
    /// Checked replacements in path order.
    pub files: Vec<FileEdits>,
    /// Files to create if the target is still absent.
    pub creations: Vec<FileCreation>,
    /// Unused files for editor resource operations.
    pub deletions: Vec<PathBuf>,
    /// Files that failed a safety check.
    pub skipped: Vec<SkippedFile>,
    /// Messages for the host to show in order.
    pub previews: Vec<String>,
    /// Ordered fix records for reporting and approval.
    pub records: Vec<serde_json::Value>,
    /// Counts for the catalog summary.
    pub catalog: catalog::CatalogFixSummary,
    /// A planning failure prevents an approved write.
    pub had_error: bool,
}

impl EditPlan {
    fn bind_records(&mut self, root: &Path) {
        let mut files: FxHashMap<_, _> = self
            .files
            .iter_mut()
            .map(|file| {
                (
                    file.path
                        .strip_prefix(root)
                        .unwrap_or(&file.path)
                        .to_string_lossy()
                        .replace('\\', "/"),
                    &mut file.fixes,
                )
            })
            .collect();
        for (index, record) in self.records.iter().enumerate() {
            if record.get("skipped").is_none()
                && let Some(path) = record
                    .get("path")
                    .or_else(|| record.get("file"))
                    .and_then(serde_json::Value::as_str)
                && let Some(fixes) = files.get_mut(path)
            {
                fixes.push(AppliedFix::Record(index));
            }
        }
    }
}

/// Plan all selected fixes and verify the combined source edits.
pub fn plan(opts: &PlanRequest<'_>) -> EditPlan {
    let FixSelection::Project(host) = opts.selection else {
        return EditPlan {
            had_error: true,
            ..EditPlan::default()
        };
    };
    let scoped = opts.scoped_results();
    let results = scoped.as_ref();
    let candidates = ExportCandidates::collect(results);
    let excluded = excluded_importers::Scan::run(opts, results, &candidates);
    let file_hashes = opts.captured_hashes;
    let graph_facts = opts.graph;
    let mut builder = FixPlan::new(opts.reader, host);
    let plan = &mut builder;
    let mut records = Vec::new();
    let fixes = &mut records;
    class_members::apply_class_member_fixes(class_members::ClassMemberFixInput {
        root: opts.root,
        findings: &results.unused_class_members,
        excluded: &excluded,
        hashes: file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    });

    apply_unused_export_fixes(
        &mut FixApplicationInput {
            root: opts.root,
            results,
            excluded: &excluded,
            file_hashes,
            plan: &mut *plan,
            output: opts.output,
            dry_run: opts.dry_run,
            fixes: &mut *fixes,
        },
        graph_facts,
        candidates,
    );

    deps::apply_dependency_fixes(&mut deps::DependencyFixInput {
        root: opts.root,
        results,
        hashes: file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    });

    let config_position = fixes.len();

    let enum_input = &mut FixApplicationInput {
        excluded: &excluded,
        root: opts.root,
        results,
        file_hashes,
        plan: &mut *plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes: &mut *fixes,
    };
    apply_unused_enum_member_fixes(enum_input, &graph_facts.hidden_readers);

    let catalog = catalog::apply_catalog_fixes(catalog::CatalogFixInput {
        root: opts.root,
        entries: &results.unused_catalog_entries,
        groups: &results.empty_catalog_groups,
        preceding_comment_policy: opts.config.map_or_else(Default::default, |config| {
            config.fix.catalog.delete_preceding_comments
        }),
        hashes: file_hashes,
        plan,
        output: opts.output,
        dry_run: opts.dry_run,
        fixes,
    });
    let dropped = check_source_edits(opts, (results, graph_facts), plan, fixes);
    let had_write_error = plan_config_fixes(opts, results, plan, fixes, config_position);
    unplanned::record_unplanned_findings(opts.root, results, opts.output, plan, fixes);
    let previews = plan.take_previews(|path, line| {
        dropped
            .iter()
            .any(|edit| edit.path == path && edit.lines.contains(&line))
    });
    plan.messages.extend(previews);
    let mut output = builder.finish();
    if output.had_error {
        return output;
    }
    output.records = records;
    output.had_error = had_write_error || catalog.write_error;
    output.catalog = catalog;
    output.bind_records(opts.root);
    output
}

fn plan_config_fixes(
    opts: &PlanRequest<'_>,
    results: &AnalysisResults,
    plan: &mut FixPlan<'_>,
    fixes: &mut Vec<serde_json::Value>,
    config_position: usize,
) -> bool {
    // Only the duplicate exports left after the source edits need config rules.
    let removed_exports = fixes
        .iter()
        .filter(|fix| fix["type"] == "remove_export" && fix.get("skipped").is_none())
        .filter_map(|fix| {
            Some((
                opts.root.join(fix["path"].as_str()?),
                fix["name"].as_str()?.to_owned(),
            ))
        })
        .collect();
    let mut config_fixes = Vec::new();
    let had_write_error = config::apply_config_fixes(config::ConfigFixInput {
        root: opts.root,
        target: opts.config_target,
        results,
        removed_exports: &removed_exports,
        output: opts.output,
        dry_run: opts.dry_run,
        plan: &mut *plan,
        fixes: &mut config_fixes,
    });

    fixes.splice(config_position..config_position, config_fixes);
    had_write_error
}

/// Keep a skip record for each rejected edit and mark files that stay modules.
fn check_source_edits(
    opts: &PlanRequest<'_>,
    (results, graph_facts): (&AnalysisResults, &GraphFacts),
    plan: &mut FixPlan<'_>,
    fixes: &mut [serde_json::Value],
) -> Vec<DroppedEdit> {
    let unused_exports = unused_export_names(results);
    let dropped = plan.sources_mut().check_edits(&PostEditInput {
        unused_exports: &unused_exports,
        re_exports: &graph_facts.re_exports,
        imports: &graph_facts.imports,
    });
    withdraw_dropped_fixes((opts.root, plan), fixes, &dropped, opts.output);
    snapshot_input::mark_module_markers(opts, plan, fixes);
    dropped
}

/// SHA-256 of the exact source bytes in a fix guard or approval record.
pub fn content_hash(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

/// The entries of a per-file grouping, sorted by path.
///
/// The fixers group their findings in hash maps, which have no order. Each
/// fixer walks its files in this order, so the `--dry-run` lines and the JSON
/// fix entries come out in path order on every run.
fn in_path_order<K: Ord, V>(grouping: impl IntoIterator<Item = (K, V)>) -> Vec<(K, V)> {
    let mut entries: Vec<(K, V)> = grouping.into_iter().collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    entries
}
struct FixApplicationInput<'a, 'reader> {
    excluded: &'a excluded_importers::Scan,
    root: &'a Path,
    results: &'a fallow_types::results::AnalysisResults,
    file_hashes: &'a CapturedHashes,
    plan: &'a mut FixPlan<'reader>,
    output: OutputFormat,
    dry_run: bool,
    fixes: &'a mut Vec<serde_json::Value>,
}

/// The files with an unresolved import, also when the rule severity, a
/// suppression comment or the scope of the run hides the finding.
fn unresolved_import_files(results: &AnalysisResults) -> FxHashSet<PathBuf> {
    results
        .unresolved_imports
        .iter()
        .map(|finding| &finding.import.path)
        .chain(
            results
                .unresolved_import_facts
                .iter()
                .filter(|fact| fact.is_unresolved)
                .map(|fact| &fact.path),
        )
        .cloned()
        .collect()
}

fn apply_unused_export_fixes(
    input: &mut FixApplicationInput<'_, '_>,
    graph_facts: &GraphFacts,
    mut candidates: ExportCandidates<'_>,
) {
    input
        .excluded
        .protect_exports(input.root, &mut candidates, input.fixes);
    exports::withhold_test_imported_exports(
        &mut exports::WithheldEntrySink {
            root: input.root,
            plan: input.plan,
            output: input.output,
            dry_run: input.dry_run,
            fixes: input.fixes,
        },
        &candidates.test_imported,
    );
    let unresolved_import_files = unresolved_import_files(input.results);
    exports::apply_export_fixes(&mut exports::ExportFixInput {
        root: input.root,
        exports_by_file: &candidates.by_file,
        hashes: input.file_hashes,
        unresolved_import_files: &unresolved_import_files,
        caveats_by_file: &candidates.caveats_by_file,
        re_exports: &graph_facts.re_exports,
        imports: &graph_facts.imports,
        package_imports: &graph_facts.package_imports,
        project_locals: &graph_facts.project_locals,
        hidden_readers: &graph_facts.hidden_readers,
        plan: input.plan,
        output: input.output,
        dry_run: input.dry_run,
        fixes: input.fixes,
    });
}

/// Plan the enum-member removals this run has the evidence to perform.
///
/// A member is reported unused when no module the run PARSED accesses it, so
/// a member whose only reference sits in a file the run never read reads as
/// unused exactly like an export does. The gate is asked once per finding via
/// [`MutationEvidence::may_auto_apply_mutation`]; a finding that fails it never
/// reaches the file grouping, and is reported as a withheld entry instead so
/// the JSON stream says what was not done and why.
fn apply_unused_enum_member_fixes(
    input: &mut FixApplicationInput<'_, '_>,
    hidden_readers: &[HiddenReader],
) {
    if input.results.unused_enum_members.is_empty() {
        return;
    }
    let mut enum_members_by_file: FxHashMap<PathBuf, Vec<&fallow_types::results::UnusedMember>> =
        FxHashMap::default();
    for finding in &input.results.unused_enum_members {
        if finding.test_importers.is_some() {
            push_test_read_enum_member_entry(input, &finding.member);
            continue;
        }
        if !finding.may_auto_apply_mutation() {
            push_withheld_enum_member_entry(input, finding);
            continue;
        }
        if input.excluded.withhold_member(
            input.root,
            excluded_importers::REMOVE_ENUM_MEMBER,
            &finding.member,
            input.fixes,
        ) {
            continue;
        }
        enum_members_by_file
            .entry(finding.member.path.clone())
            .or_default()
            .push(&finding.member);
    }
    if enum_members_by_file.is_empty() {
        return;
    }
    let unused_exports = unused_export_names(input.results);
    let blocked = blocked_export_names(input.results);
    let foldable = |path: &Path, name: &str| {
        !blocked.contains(&(path, name))
            && !hidden_readers.iter().any(|hidden| hidden.keeps(path, name))
            && unused_exports
                .values
                .get(path)
                .is_some_and(|names| names.contains(name))
    };
    enum_members::apply_enum_member_fixes(enum_members::EnumMemberFixInput {
        root: input.root,
        members_by_file: &enum_members_by_file,
        foldable: &foldable,
        hashes: input.file_hashes,
        plan: input.plan,
        output: input.output,
        dry_run: input.dry_run,
        fixes: input.fixes,
    });
}

/// Emit the skip entry for an enum member that a test-side file reads.
fn push_test_read_enum_member_entry(
    input: &mut FixApplicationInput<'_, '_>,
    member: &fallow_types::results::UnusedMember,
) {
    let relative = fallow_types::path_util::display_relative(input.root, &member.path);
    if input.dry_run && !matches!(input.output, OutputFormat::Json) {
        let text = format!(
            "Would keep enum member in {relative}:{} `{}.{}`: a file that production mode excludes reads it",
            member.line, member.parent_name, member.member_name,
        );
        input.plan.note(&member.path, member.line as usize, text);
    }
    input.fixes.push(serde_json::json!({
        "type": excluded_importers::REMOVE_ENUM_MEMBER,
        "path": relative,
        "line": member.line,
        "parent": member.parent_name,
        "name": member.member_name,
        "applied": false,
        "skipped": true,
        "skip_reason": SkipReason::TestImporters.as_wire_str(),
        "help": plan::TEST_READ_MEMBER_HELP,
    }));
}

/// Emit the skip entry for an enum member the gate withheld. Mirrors the
/// dependency entry: the shared `skip_reason` an agent already branches on,
/// plus the caveat tokens, so a caller gates on the marker rather than parsing
/// prose. Withholding is per member, not per file rewrite, so this never
/// reaches the plan's per-file skip list.
fn push_withheld_enum_member_entry(
    input: &mut FixApplicationInput<'_, '_>,
    finding: &fallow_types::output_dead_code::UnusedEnumMemberFinding,
) {
    let relative = finding
        .member
        .path
        .strip_prefix(input.root)
        .unwrap_or(&finding.member.path);
    let tokens: Vec<&str> = finding
        .reachability_caveats
        .iter()
        .map(|caveat| ReachabilityCaveat::token(*caveat))
        .collect();
    input.fixes.push(serde_json::json!({
        "type": "remove_enum_member",
        "path": relative.to_string_lossy().replace('\\', "/"),
        "line": finding.member.line,
        "parent": finding.member.parent_name,
        "name": finding.member.member_name,
        "applied": false,
        "skipped": true,
        "skip_reason": plan::SkipReason::LowConfidenceIncompleteAnalysis.as_wire_str(),
        "help": plan::SkipReason::LowConfidenceIncompleteAnalysis.help(),
        "reachability_caveats": tokens,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_batch_and_single_document_export_plans_agree() {
        use fallow_types::output_dead_code::{TestImporters, UnusedExportFinding};
        use fallow_types::results::{AnalysisResults, UnusedExport};
        use plan::SkipReason;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("module.ts");
        let prefix = "/* café */ ";
        let source = format!("{prefix}export const a = 1, b = 2;\r\n");
        std::fs::write(&path, &source).unwrap();
        let finding = |name: &str| {
            UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: name.to_owned(),
                line: 1,
                col: 0,
                span_start: 0,
                is_type_only: false,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            })
        };
        let mut imported = finding("b");
        imported.test_importers =
            TestImporters::from_files(vec![dir.path().join("module.test.ts")]);
        let mut caveated = finding("b");
        caveated.reachability_caveats = vec![ReachabilityCaveat::IncompleteImportGraph];

        for (findings, expected) in [
            (vec![finding("a"), finding("b")], None),
            (vec![finding("a")], Some(SkipReason::SharedDeclarationInUse)),
            (
                vec![finding("a"), imported],
                Some(SkipReason::TestImporters),
            ),
            (
                vec![finding("a"), caveated],
                Some(SkipReason::LowConfidenceIncompleteAnalysis),
            ),
        ] {
            let results = AnalysisResults {
                unused_exports: findings,
                ..Default::default()
            };
            let reader = |_: &Path| Ok(source.as_bytes().to_vec());
            let request =
                PlanRequest::document(dir.path(), &results, &reader, FixSelection::ExportKeywords);
            let single = plan_at(&request, &path, 0..1).files;
            let mut plan = FixPlan::for_root(dir.path()).unwrap();
            let mut fixes = Vec::new();
            apply_unused_export_fixes(
                &mut FixApplicationInput {
                    root: dir.path(),
                    results: &results,
                    excluded: &excluded_importers::Scan::default(),
                    file_hashes: &CapturedHashes::default(),
                    plan: &mut plan,
                    output: OutputFormat::Json,
                    dry_run: true,
                    fixes: &mut fixes,
                },
                &GraphFacts::default(),
                ExportCandidates::collect(&results),
            );
            let mut batch = std::mem::take(plan.sources_mut());
            assert!(
                batch
                    .check_edits(&PostEditInput {
                        unused_exports: &unused_export_names(&results),
                        re_exports: &[],
                        imports: &[],
                    })
                    .is_empty()
            );
            let rewrites = batch.into_rewrites();
            assert_eq!(single.is_empty(), rewrites.is_empty(), "{expected:?}");
            if let Some(reason) = expected {
                assert!(single.is_empty(), "{reason:?}");
                assert!(
                    plan.skipped().iter().any(|skip| skip.reason == reason)
                        || fixes
                            .iter()
                            .any(|fix| fix["skip_reason"] == reason.as_wire_str()),
                    "{reason:?}"
                );
            } else {
                assert_eq!(single[0].fixes.len(), results.unused_exports.len());
                assert_eq!(single[0].after, rewrites[0].2);
                assert_eq!(single[0].edits.len(), 2);
                let marker = &single[0].edits[1];
                assert_eq!(marker.start..marker.end, source.len()..source.len());
                assert_eq!(marker.replacement, "export {};\r\n");
                let edit = &single[0].edits[0];
                assert_eq!(
                    edit.start..edit.end,
                    prefix.len()..prefix.len() + "export ".len()
                );
            }
        }
    }

    #[test]
    fn content_changed_skip_reports_how_to_refresh_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.ts");
        let original = "export const value = 1;\n";
        std::fs::write(&file, original).unwrap();
        let mut hashes = CapturedHashes::default();
        hashes.insert(
            file.clone(),
            xxhash_rust::xxh3::xxh3_64(original.as_bytes()),
        );
        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        assert!(plan::read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).is_some());

        let changed = "export const value = 2;\n";
        std::fs::write(&file, changed).unwrap();
        assert!(plan::read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).is_none());
        let reason = plan.skipped()[0].reason;
        assert_eq!(reason.as_wire_str(), "content_changed");
        assert_eq!(
            reason.help(),
            "Save a new preview with `fallow fix --dry-run --format json`. After approval, apply it with `fallow fix --plan <FILE>`."
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), changed);
    }
}
