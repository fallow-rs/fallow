//! Compose edits without changing the source that the analysis saw.
pub(super) use super::SkipReason;
use super::{
    ConfigHost, EditPlan, FileCreation, FileEdits, SourceReader, SourceSnapshots, classify_source,
};
use fallow_types::output_dead_code::ReachabilityCaveat;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};

/// The help of an enum member that a test-side file reads.
pub(super) const TEST_READ_MEMBER_HELP: &str = "Preserved because a test, story, fixture or other file that production mode excludes reads this enum member. Change or remove that read first, then run `fallow fix --production --dry-run` and review the new preview.";

/// The help of a dependency that a test-side file imports.
pub(super) const TEST_IMPORTED_DEPENDENCY_HELP: &str = "Preserved because a test, story, fixture or other file that production mode excludes imports this package. Move the package to `devDependencies`, or change or remove that import first, then run `fallow fix --production --dry-run` and review the new preview.";

impl SkipReason {
    /// Explain how to obtain a new preview without bypassing a safety skip.
    pub fn help(self) -> &'static str {
        match self {
            Self::ContentChanged => {
                "Save a new preview with `fallow fix --dry-run --format json`. After approval, apply it with `fallow fix --plan <FILE>`."
            }
            Self::MixedLineEndings => {
                "Normalize this file to consistent LF or CRLF line endings, then run `fallow fix --dry-run` and review the new preview."
            }
            Self::LowConfidenceOffGraph => {
                "Preserved because consumer coverage is incomplete. Check entry points and workspace coverage, then run `fallow fix --dry-run` and review the new preview."
            }
            Self::LowConfidenceUnresolvedImports => {
                "Preserved because imports could not be resolved. Resolve import and configuration diagnostics, then run `fallow fix --dry-run` and review the new preview."
            }
            Self::LowConfidenceIncompleteAnalysis => {
                "Preserved because the import graph is incomplete. Run `fallow dead-code --format json` and resolve each `workspace_diagnostics` entry that leaves a source file unanalyzed (`skipped-source-dotdir`, `skipped-large-file`, `skipped-minified-file`, `source-read-failure`, `source-parse-degraded` or `source-nesting-too-deep`), then run `fallow fix --dry-run` and review the new preview."
            }
            Self::KeptReExport => {
                "Preserved because a re-export that this run keeps still names this export. Remove that re-export first, then run `fallow fix --dry-run` and review the new preview."
            }
            Self::SharedDeclarationInUse => {
                "Preserved because this export shares its export status with another declaration that is in use (a multi-name declaration or a TypeScript declaration merge). Keep the export while the sibling is used, or separate or remove the unused declaration by hand, then run `fallow fix --dry-run` and review the new preview."
            }
            Self::GeneratedSource => {
                "Preserved because this file is generated code, and its generator writes it again. Change the input of the generator, or add the file to `ignoreExports` in the fallow config."
            }
            Self::TestImporters => {
                "Preserved because a test, story, fixture or other file that production mode excludes imports this export. Change or remove that import first, then run `fallow fix --production --dry-run` and review the new preview."
            }
            Self::KeptImport => {
                "Preserved because an import that nothing else uses belongs to this export, and fix cannot safely remove that import. Removing an import in TypeScript can drop module side effects depending on `tsconfig` (`verbatimModuleSyntax`), so convert it to a bare side-effect import (`import '...'`) if side effects are needed or remove it if the target has no side effects, then run `fallow fix --dry-run` and review the new preview. When an `export { }` list uses the import, remove its entry too."
            }
        }
    }

    /// Explain a file skip to a user.
    pub fn human_message(self, path: &Path) -> String {
        let display =
            fallow_types::display_text::display_text(&path.to_string_lossy().replace('\\', "/"))
                .into_owned();
        match self {
            Self::ContentChanged => format!(
                "Skipping {display}: file content changed since `fallow dead-code` ran. Re-run `fallow fix` to refresh the analysis first.",
            ),
            Self::MixedLineEndings => format!(
                "Skipping {display}: file has mixed CRLF/LF line endings or a bare CR line ending. Normalize it, then re-run `fallow fix`.",
            ),
            Self::LowConfidenceOffGraph => format!(
                "Kept unused export(s) in {display}: consumer coverage is incomplete, so the export was preserved.",
            ),
            Self::LowConfidenceUnresolvedImports => format!(
                "Kept unused export(s) in {display}: unresolved imports make the usage graph incomplete.",
            ),
            Self::LowConfidenceIncompleteAnalysis => format!(
                "Kept unused export(s) in {display}: a source file was not fully analyzed, so this run flagged the verdict itself as resting on an incomplete import graph.",
            ),
            Self::KeptReExport => format!(
                "Kept unused export(s) in {display}: a re-export that this run keeps still names them.",
            ),
            Self::SharedDeclarationInUse => format!(
                "Kept unused export(s) in {display}: this export shares its export status with a declaration that is in use.",
            ),
            Self::GeneratedSource => format!(
                "Kept {display} as it is: the file is generated code, and its generator writes it again.",
            ),
            Self::TestImporters => format!(
                "Kept unused export(s) in {display}: a file that production mode excludes imports them.",
            ),
            Self::KeptImport => format!(
                "Kept unused export(s) in {display}: a file imports them, and fix cannot safely remove that import.",
            ),
        }
    }
}

/// One file's skip record.
pub struct SkippedFile {
    /// Path of the source that could not be changed.
    pub path: PathBuf,
    /// Safety check that prevented the edit.
    pub reason: SkipReason,
    /// The caveats the withheld findings carried, surfaced on the fix entry so
    /// a caller can gate on the marker instead of inferring it from the reason.
    pub caveats: Vec<ReachabilityCaveat>,
}

/// A stderr line of a source fixer about one planned edit.
struct PreviewLine {
    path: PathBuf,
    /// The 1-based line of the edit in the analysed text.
    line: usize,
    text: String,
    /// True for a line about a planned edit, which goes when the post-edit
    /// check drops that edit. False for a line about a kept text.
    edit: bool,
}

pub(super) struct FixPlan<'r> {
    reader: &'r dyn SourceReader,
    pub(super) host: ConfigHost,
    pub(super) messages: Vec<String>,
    files: Vec<FileEdits>,
    creations: Vec<FileCreation>,
    skipped: Vec<SkippedFile>,
    sources: SourceSnapshots,
    previews: Vec<PreviewLine>,
}

impl<'r> FixPlan<'r> {
    /// The reader of the host snapshot.
    pub(super) fn reader(&self) -> &'r dyn SourceReader {
        self.reader
    }

    pub(super) fn new(reader: &'r dyn SourceReader, host: ConfigHost) -> Self {
        Self {
            reader,
            host,
            messages: Vec::new(),
            files: Vec::new(),
            creations: Vec::new(),
            skipped: Vec::new(),
            sources: SourceSnapshots::default(),
            previews: Vec::new(),
        }
    }

    pub(super) fn read_document(&mut self, path: &Path) -> std::io::Result<Option<String>> {
        let raw = self.read_text(path)?;
        if classify_source(&raw).is_err() {
            self.skip(path.to_owned(), SkipReason::MixedLineEndings);
            return Ok(None);
        }
        Ok(Some(raw))
    }

    fn read_text(&self, path: &Path) -> std::io::Result<String> {
        String::from_utf8(self.reader.read(path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    }

    /// Record one stderr line for the host, with control characters escaped.
    pub(super) fn message(&mut self, text: impl AsRef<str>) {
        self.messages
            .push(fallow_types::display_text::display_text(text.as_ref()).into_owned());
    }

    /// Keep `text`, a stderr line about the planned edit on the 1-based
    /// `line` of `path`, until the post-edit check decides on the edit.
    pub(super) fn preview(&mut self, path: &Path, line: usize, text: String) {
        let text = match fallow_types::display_text::display_text(&text) {
            std::borrow::Cow::Borrowed(_) => text,
            std::borrow::Cow::Owned(escaped) => escaped,
        };
        self.previews.push(PreviewLine {
            path: path.to_path_buf(),
            line,
            text,
            edit: true,
        });
    }

    /// Keep `text`, a stderr line about text on the 1-based `line` of `path`
    /// that the run keeps, such as a withheld removal.
    pub(super) fn note(&mut self, path: &Path, line: usize, text: String) {
        let text = match fallow_types::display_text::display_text(&text) {
            std::borrow::Cow::Borrowed(_) => text,
            std::borrow::Cow::Owned(escaped) => escaped,
        };
        self.previews.push(PreviewLine {
            path: path.to_path_buf(),
            line,
            text,
            edit: false,
        });
    }

    /// Each stderr line in the order of its path and line, except the edit
    /// lines of the edits that `dropped` names. Lines of one line keep the
    /// order of the fixers.
    pub(super) fn take_previews(&mut self, dropped: impl Fn(&Path, usize) -> bool) -> Vec<String> {
        let mut previews: Vec<PreviewLine> = std::mem::take(&mut self.previews)
            .into_iter()
            .filter(|preview| !preview.edit || !dropped(&preview.path, preview.line))
            .collect();
        previews.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        previews.into_iter().map(|preview| preview.text).collect()
    }

    /// The source snapshots and their queued edits.
    pub(super) fn sources_mut(&mut self) -> &mut super::SourceSnapshots {
        &mut self.sources
    }

    /// Queue a replacement for an existing target. The last replacement wins,
    /// while the first fixer's disk baseline remains authoritative.
    pub(super) fn stage_existing(
        &mut self,
        path: PathBuf,
        original_content: &[u8],
        content: Vec<u8>,
    ) {
        if let Some(file) = self.files.iter_mut().find(|f| f.path == path) {
            file.replace(content);
            return;
        }
        let Ok(raw) = std::str::from_utf8(original_content) else {
            return;
        };
        let Ok((_, encoding)) = classify_source(raw) else {
            self.skip(path, SkipReason::MixedLineEndings);
            return;
        };
        let mut file = FileEdits {
            path,
            before: original_content.to_vec(),
            after: Vec::new(),
            encoding,
            edits: Vec::new(),
            fixes: Vec::new(),
        };
        file.replace(content);
        self.files.push(file);
    }

    pub(super) fn stage_creation(&mut self, path: PathBuf, content: Vec<u8>) {
        self.creations.push(FileCreation { path, content });
    }

    fn staged_content(&self, path: &Path) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.after.as_slice())
    }

    /// Record that a file was skipped. Deduped on `(path, reason)`.
    pub(super) fn skip(&mut self, path: PathBuf, reason: SkipReason) {
        self.skip_with_caveats(path, reason, Vec::new());
    }

    /// Record a skip that carries the reachability caveats behind it.
    pub(super) fn skip_with_caveats(
        &mut self,
        path: PathBuf,
        reason: SkipReason,
        caveats: Vec<ReachabilityCaveat>,
    ) {
        if self
            .skipped
            .iter()
            .any(|existing| existing.path == path && existing.reason == reason)
        {
            return;
        }
        self.skipped.push(SkippedFile {
            path,
            reason,
            caveats,
        });
    }

    pub(super) fn skipped(&self) -> &[SkippedFile] {
        &self.skipped
    }

    pub(super) fn finish(mut self) -> EditPlan {
        self.files.extend(self.sources.into_files());
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        // A whole-file rewrite and queued spans both replace the original
        // bytes. Neither can safely use the other as its input.
        if self
            .files
            .windows(2)
            .any(|pair| pair[0].path == pair[1].path)
        {
            return EditPlan {
                had_error: true,
                previews: vec![
                    "Cannot combine whole-file and source edits for the same file.".into(),
                ],
                ..EditPlan::default()
            };
        }
        EditPlan {
            files: self.files,
            creations: self.creations,
            skipped: self.skipped,
            previews: self
                .messages
                .into_iter()
                .map(|message| fallow_types::display_text::display_text(&message).into_owned())
                .collect(),
            ..EditPlan::default()
        }
    }
}

impl FileEdits {
    fn replace(&mut self, after: Vec<u8>) {
        self.edits = vec![super::SourceEdit {
            start: 0,
            end: self.before.len(),
            replacement: String::from_utf8_lossy(&after).into_owned(),
        }];
        self.after = after;
    }
}

/// Map of absolute file path to the xxh3 content hash captured during the
/// in-process analysis run. Source files (TS / JS / Vue / Svelte / Astro)
/// are present; package.json and pnpm-workspace.yaml are NOT (those layers
/// re-parse and look up by key rather than by byte offset, so the race
/// window is naturally narrower).
pub type CapturedHashes = FxHashMap<PathBuf, u64>;

/// Check the bytes that supplied the analysis offsets. A staged rewrite
/// already passed this check when the first fixer read its source.
pub(super) fn checked_source(
    raw: &str,
    hash: Option<&u64>,
) -> Result<(String, super::EncodingMetadata), SkipReason> {
    let (source, meta) = classify_source(raw).map_err(|_| SkipReason::MixedLineEndings)?;
    if hash.is_some_and(|expected| *expected != xxhash_rust::xxh3::xxh3_64(source.as_bytes())) {
        return Err(SkipReason::ContentChanged);
    }
    Ok((source, meta))
}

/// Each fixer reads the previous fixer's output when both target one file.
pub(super) fn read_source_with_hash_check(
    root: &Path,
    path: &Path,
    hashes: &CapturedHashes,
    plan: &mut FixPlan<'_>,
) -> Option<(String, super::EncodingMetadata)> {
    if !path.starts_with(root) {
        return None;
    }
    let source = if let Some(staged) = plan.staged_content(path) {
        checked_source(std::str::from_utf8(staged).ok()?, None)
    } else {
        checked_source(&plan.read_text(path).ok()?, hashes.get(path))
    };
    match source {
        Ok(source) => Some(source),
        Err(reason) => {
            plan.skip(path.to_owned(), reason);
            None
        }
    }
}

/// Record a [`SkipReason::GeneratedSource`] skip when `content` is generated
/// code, and return whether it is. The path rule reads the path below `root`,
/// so a project that lives under a folder named `generated` is not a match.
pub(super) fn skip_generated_source(
    root: &Path,
    path: &Path,
    content: &str,
    plan: &mut FixPlan<'_>,
) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let generated = crate::source::is_generated_file(relative, content);
    if generated {
        plan.skip(path.to_path_buf(), SkipReason::GeneratedSource);
    }
    generated
}

/// Join modified lines, preserve the original trailing newline, re-prepend
/// the UTF-8 BOM when the source had one, and stage the result on `plan`.
/// Replaces the `write_fixed_content` direct-write shape with a queued one;
/// the orchestrator commits the plan after all fixers have run.
///
/// `original_content` is the post-BOM-strip view returned by
/// `read_source_with_hash_check`; the BOM bytes are reconstructed here on
/// the wire from `meta.had_bom` so the round-trip preserves whatever the
/// source file had on disk. Issue #475.
pub(super) fn stage_fixed_content(
    plan: &mut FixPlan<'_>,
    path: &Path,
    lines: &[String],
    meta: &super::EncodingMetadata,
    original_content: &str,
) {
    let mut result = lines.join(meta.line_ending);
    if original_content.ends_with(meta.line_ending) && !result.ends_with(meta.line_ending) {
        result.push_str(meta.line_ending);
    }
    let bytes = super::bytes_with_optional_bom(result, meta);
    let original_bytes = super::bytes_with_optional_bom(original_content.to_owned(), meta);
    plan.stage_existing(path.to_path_buf(), &original_bytes, bytes);
}

#[cfg(test)]
pub(super) struct TestOutcome {
    pub failed: Vec<(PathBuf, std::io::Error)>,
    pub written: Vec<PathBuf>,
}

#[cfg(test)]
impl FixPlan<'static> {
    pub(super) fn for_root(root: &Path) -> std::io::Result<Self> {
        std::fs::canonicalize(root)?;
        Ok(Self::new(
            &|path: &Path| std::fs::read(path),
            ConfigHost {
                seed: |_| "{}".to_owned(),
                diff: |path, current, proposed| {
                    format!("--- {path} (current)\n+++ {path} (proposed)\n{current}\n{proposed}")
                },
            },
        ))
    }
    fn stage(&mut self, path: PathBuf, content: Vec<u8>) {
        let original = self.reader.read(&path).unwrap();
        self.stage_existing(path, &original, content);
    }

    // Exercise the file bytes in fixtures, including the original span oracle.
    pub(super) fn commit(self) -> TestOutcome {
        let plan = self.finish();
        let mut outcome = TestOutcome {
            written: vec![],
            failed: vec![],
        };
        let files = plan
            .files
            .into_iter()
            .map(|file| (file.path, Some(file.before), file.after));
        let creations = plan
            .creations
            .into_iter()
            .map(|file| (file.path, None, file.content));
        for (path, before, after) in files.chain(creations) {
            if std::fs::read(&path).ok() != before {
                outcome
                    .failed
                    .push((path, std::io::Error::other("fixture changed")));
            } else if let Err(error) = std::fs::write(&path, after) {
                outcome.failed.push((path, error));
            } else {
                outcome.written.push(path);
            }
        }
        outcome
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn take_previews_leaves_out_the_lines_of_dropped_edits() {
        let dir = tempfile::tempdir().unwrap();
        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        let path = dir.path().join("a.ts");
        plan.preview(&path, 1, "Would remove export from a.ts:1 `a`".to_owned());
        plan.preview(&path, 3, "Would remove export from a.ts:3 `c`".to_owned());
        plan.note(&path, 2, "Would keep export in a.ts:2 `b`".to_owned());
        plan.note(&path, 1, "Kept a.ts:1 as it is".to_owned());
        let kept = plan.take_previews(|dropped, line| dropped == path && line == 1);
        assert_eq!(
            kept,
            [
                "Kept a.ts:1 as it is",
                "Would keep export in a.ts:2 `b`",
                "Would remove export from a.ts:3 `c`",
            ]
        );
        assert!(plan.take_previews(|_, _| false).is_empty());
    }

    use super::*;
    #[test]
    fn skip_reason_wire_value_is_stable() {
        assert_eq!(SkipReason::ContentChanged.as_wire_str(), "content_changed");
        assert_eq!(
            SkipReason::LowConfidenceOffGraph.as_wire_str(),
            "low_confidence_off_graph"
        );
        assert_eq!(
            SkipReason::LowConfidenceUnresolvedImports.as_wire_str(),
            "low_confidence_unresolved_imports"
        );
    }

    #[test]
    fn low_confidence_skips_are_intentional_others_are_not() {
        assert!(SkipReason::LowConfidenceOffGraph.is_intentional());
        assert!(SkipReason::LowConfidenceUnresolvedImports.is_intentional());
        assert!(!SkipReason::ContentChanged.is_intentional());
        assert!(!SkipReason::MixedLineEndings.is_intentional());
    }

    #[test]
    fn read_source_with_hash_check_skips_on_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.ts");
        std::fs::write(&file, "const x = 1;\n").unwrap();
        let stale_hash: u64 = 0xDEAD_BEEF; // intentionally wrong
        let mut hashes = CapturedHashes::default();
        hashes.insert(file.clone(), stale_hash);

        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        let result = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan);
        assert!(result.is_none(), "mismatch must skip");
        assert_eq!(plan.skipped().len(), 1);
        assert_eq!(plan.skipped()[0].path, file);
        assert_eq!(plan.skipped()[0].reason, SkipReason::ContentChanged);
    }

    #[test]
    fn read_source_with_hash_check_proceeds_when_path_not_in_map() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("package.json");
        std::fs::write(&file, "{}").unwrap();
        let hashes = CapturedHashes::default();

        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        let result = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan);
        assert!(result.is_some(), "missing hash must proceed, not skip");
        assert!(plan.skipped().is_empty());
    }

    #[test]
    fn read_source_with_hash_check_passes_on_match() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.ts");
        let body = "const x = 1;\n";
        std::fs::write(&file, body).unwrap();
        let correct_hash = xxhash_rust::xxh3::xxh3_64(body.as_bytes());
        let mut hashes = CapturedHashes::default();
        hashes.insert(file.clone(), correct_hash);

        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        let result = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan);
        let (content, _) = result.expect("match must proceed");
        assert_eq!(content, body);
        assert!(plan.skipped().is_empty());
    }

    #[test]
    fn staged_content_lets_a_second_fixer_compose_on_top_of_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.ts");
        let original = "line a\nline b\nline c\n";
        std::fs::write(&file, original).unwrap();
        let mut hashes = CapturedHashes::default();
        hashes.insert(
            file.clone(),
            xxhash_rust::xxh3::xxh3_64(original.as_bytes()),
        );

        let mut plan = FixPlan::for_root(dir.path()).unwrap();

        let first_view = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan)
            .expect("first read succeeds");
        assert_eq!(first_view.0, original);
        plan.stage(file.clone(), b"line a\nline c\n".to_vec());

        let second_view = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan)
            .expect("second read sees staged content");
        assert_eq!(
            second_view.0, "line a\nline c\n",
            "second fixer must read the first fixer's staged rewrite, not the original disk bytes"
        );
        plan.stage(file.clone(), b"edited a\nline c\n".to_vec());

        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "edited a\nline c\n",
            "both fixers' edits must compose into the final commit",
        );
    }

    #[test]
    fn skip_deduplicates_repeat_entries_for_same_path_and_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut plan = FixPlan::for_root(dir.path()).unwrap();
        let path = PathBuf::from("/tmp/mixed.ts");
        plan.skip(path.clone(), SkipReason::MixedLineEndings);
        plan.skip(path.clone(), SkipReason::MixedLineEndings);
        plan.skip(path.clone(), SkipReason::MixedLineEndings);
        assert_eq!(
            plan.skipped().len(),
            1,
            "multiple skip calls for the same (path, reason) must dedupe to one entry",
        );
        plan.skip(path, SkipReason::ContentChanged);
        assert_eq!(
            plan.skipped().len(),
            2,
            "distinct reasons on the same path stay separate",
        );
        plan.skip(PathBuf::from("/tmp/other.ts"), SkipReason::MixedLineEndings);
        assert_eq!(plan.skipped().len(), 3);
    }

    #[test]
    fn read_source_with_hash_check_dedupes_mixed_eol_across_two_fixer_calls() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mixed.ts");
        std::fs::write(&file, "a\r\nb\nc\r\n").unwrap();
        let hashes = CapturedHashes::default();

        let mut plan = FixPlan::for_root(dir.path()).unwrap();

        let first = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan);
        assert!(first.is_none(), "first fixer call must skip");

        let second = read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan);
        assert!(second.is_none(), "second fixer call must also skip");

        assert_eq!(
            plan.skipped().len(),
            1,
            "two fixers hitting the same mixed-EOL file must produce ONE skip entry, not two",
        );
        assert_eq!(plan.skipped()[0].reason, SkipReason::MixedLineEndings);
    }

    #[test]
    fn skip_reason_mixed_line_endings_wire_value_is_stable() {
        assert_eq!(
            SkipReason::MixedLineEndings.as_wire_str(),
            "mixed_line_endings"
        );
    }

    #[test]
    fn human_message_normalizes_backslash_separators() {
        let path = Path::new("src\\util.ts");
        let message = SkipReason::ContentChanged.human_message(path);
        assert!(
            !message.contains('\\'),
            "the human-facing skip message must use forward slashes: {message}"
        );
        assert!(message.contains("src/util.ts"), "{message}");
    }

    #[test]
    fn staged_content_round_trip_through_second_fixer_preserves_bom() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bom-multi.ts");
        let body = "line a\nline b\nline c\n";
        std::fs::write(&file, format!("\u{FEFF}{body}")).unwrap();
        let mut hashes = CapturedHashes::default();
        hashes.insert(file.clone(), xxhash_rust::xxh3::xxh3_64(body.as_bytes()));

        let mut plan = FixPlan::for_root(dir.path()).unwrap();

        let (first_content, first_meta) =
            read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).unwrap();
        assert!(first_meta.had_bom);
        let first_new_lines: Vec<String> =
            vec!["line a".to_owned(), "line c".to_owned(), String::new()];
        stage_fixed_content(
            &mut plan,
            &file,
            &first_new_lines,
            &first_meta,
            &first_content,
        );

        let (second_content, second_meta) =
            read_source_with_hash_check(dir.path(), &file, &hashes, &mut plan).unwrap();
        assert!(
            second_meta.had_bom,
            "second fixer must re-detect BOM from staged bytes; had_bom dropped silently",
        );
        assert!(
            !second_content.starts_with('\u{FEFF}'),
            "second fixer content must be post-BOM-strip",
        );
        let second_new_lines: Vec<String> =
            vec!["edited a".to_owned(), "line c".to_owned(), String::new()];
        stage_fixed_content(
            &mut plan,
            &file,
            &second_new_lines,
            &second_meta,
            &second_content,
        );

        let outcome = plan.commit();
        assert!(outcome.failed.is_empty());
        let on_disk = std::fs::read(&file).unwrap();
        assert_eq!(
            &on_disk[..3],
            &[0xEF, 0xBB, 0xBF],
            "BOM must survive both fixers' round trips; got {:?}",
            &on_disk[..on_disk.len().min(8)],
        );
        let rest = std::str::from_utf8(&on_disk[3..]).unwrap();
        assert_eq!(rest, "edited a\nline c\n");
    }
}
