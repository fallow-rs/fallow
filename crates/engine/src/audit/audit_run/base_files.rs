//! Base-side file reads, and the check that lets an audit reuse the head run
//! as its base snapshot.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::project_text::read_project_text;

/// Whether the head run can stand in for the base snapshot.
///
/// True when no changed file can change a finding: each one is a Fallow cache
/// artifact, a documentation file, or a JS/TS source whose base version has
/// the same token stream (whitespace and comment changes). The audit then
/// reuses the head keys as the base keys, which attributes every finding as
/// inherited, without a base worktree.
///
/// With `compare_line_counts`, a JS/TS source must also keep its line count.
/// The file-length check (`health.maxFileLines`) counts blank and comment
/// lines, so a comment-only change can make a file-length finding introduced
/// or worsened.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn can_reuse_current_as_base(
    root: &Path,
    cache_dir: Option<&Path>,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    compare_line_counts: bool,
) -> bool {
    let options = BaseReuseOptions {
        compare_line_counts,
        compare_markdown_css: false,
    };
    can_reuse_current_as_base_with_options(root, cache_dir, base_ref, changed_files, options)
}

/// The text changes that block the reuse of the head run as the base.
#[derive(Debug, Clone, Copy, Default)]
pub struct BaseReuseOptions {
    /// A JS/TS source must keep its line count, see
    /// [`can_reuse_current_as_base`].
    pub compare_line_counts: bool,
    /// A `.md` file must keep its text. The CSS analysis reads class names
    /// from Markdown, so an edit can make a CSS class unreferenced.
    pub compare_markdown_css: bool,
}

impl BaseReuseOptions {
    /// Every check except the Markdown text.
    #[must_use]
    pub const fn without_markdown(self) -> Self {
        Self {
            compare_markdown_css: false,
            ..self
        }
    }
}

/// [`can_reuse_current_as_base`] with each [`BaseReuseOptions`] check.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn can_reuse_current_as_base_with_options(
    root: &Path,
    cache_dir: Option<&Path>,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    options: BaseReuseOptions,
) -> bool {
    let Ok(git_root) = crate::changed_files::resolve_git_toplevel(root) else {
        return false;
    };
    let canonical_git_root = dunce::canonicalize(&git_root).unwrap_or_else(|_| git_root.clone());
    let canonical_cache_dir = cache_dir.and_then(|dir| dunce::canonicalize(dir).ok());
    // Spawn the batched base-file reader lazily: a changeset of only cache
    // artifacts or docs never touches git, so it spawns zero processes.
    let mut reader: Option<BaseFileReader> = None;
    for path in changed_files {
        if cache_dir
            .is_some_and(|dir| is_fallow_cache_artifact(path, dir, canonical_cache_dir.as_deref()))
        {
            continue;
        }
        let compares_markdown = options.compare_markdown_css && is_markdown_doc(path);
        if !compares_markdown && !is_analysis_input(path) {
            if is_non_behavioral_doc(path) {
                continue;
            }
            return false;
        }
        // A refused file costs a base pass, which gives the correct result.
        let Ok(current) = read_project_text(
            root,
            path,
            Some(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES),
        ) else {
            return false;
        };
        let Some(relative) = strip_git_root(path, &canonical_git_root, &git_root) else {
            return false;
        };
        let Some(reader) = base_reader(&mut reader, root) else {
            return false;
        };
        let base = match reader.read(base_ref, relative) {
            BaseRead::Content(base) => base,
            BaseRead::Missing | BaseRead::Error => return false,
        };
        if !is_equivalent_text(path, &current, &base, options) {
            return false;
        }
    }
    true
}

fn is_equivalent_text(path: &Path, current: &str, base: &str, options: BaseReuseOptions) -> bool {
    current == base
        || ((!options.compare_line_counts || current.lines().count() == base.lines().count())
            && js_ts_tokens_equivalent(path, current, base))
}

fn base_reader<'a>(
    slot: &'a mut Option<BaseFileReader>,
    root: &Path,
) -> Option<&'a mut BaseFileReader> {
    if slot.is_none() {
        *slot = BaseFileReader::spawn(root);
    }
    slot.as_mut()
}

/// Result of inspecting changed files against `base_ref` in one batched
/// `git cat-file --batch` pass for in-memory base execution.
pub enum InMemoryBaseFiles {
    /// Every changed file is non-behavioral or token-equivalent to `base_ref`,
    /// so HEAD's snapshot can stand in for the base.
    ReuseHead,
    /// Every analysis input is a modified existing standard JS/TS source file
    /// whose base content was read in memory, alongside optional base contents
    /// of modified markdown files and newly added non-behavioral docs.
    Eligible {
        /// Modified JS/TS source files mapped to their base text.
        sources: FxHashMap<PathBuf, String>,
        /// Modified `.md` files that existed at `base_ref`, mapped to their
        /// base text. Newly added `.md` files are omitted.
        markdown_sources: FxHashMap<PathBuf, String>,
        /// Non-behavioral doc files added in HEAD (absent at `base_ref`).
        added_docs: Vec<PathBuf>,
    },
    /// At least one changed file prevents in-memory base execution.
    Ineligible,
}

/// Fast, zero-I/O path pre-filter checking whether every changed path is a
/// candidate for in-memory base execution (cache artifact, non-behavioral doc,
/// or standard non-config JS/TS source).
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn is_in_memory_base_path_candidate(
    changed_files: &FxHashSet<PathBuf>,
    cache_dir: Option<&Path>,
) -> bool {
    if changed_files.is_empty() {
        return false;
    }
    let canonical_cache_dir = cache_dir.and_then(|dir| dunce::canonicalize(dir).ok());
    changed_files.iter().all(|path| {
        cache_dir
            .is_some_and(|dir| is_fallow_cache_artifact(path, dir, canonical_cache_dir.as_deref()))
            || is_non_behavioral_doc(path)
            || (is_standard_js_ts_source(path) && !is_likely_config_source(path))
    })
}

/// Whether `base_ref` is an ancestor of `HEAD` in the repository at `root`.
#[must_use]
pub fn is_git_ancestor(root: &Path, base_ref: &str) -> bool {
    crate::changed_files::git_command_in(root)
        .args(["merge-base", "--is-ancestor", base_ref, "HEAD"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Inspect changed files against `base_ref` in a single batched `git cat-file`
/// pass, returning either [`InMemoryBaseFiles::ReuseHead`], the in-memory base
/// sources for delta replay, or [`InMemoryBaseFiles::Ineligible`].
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn inspect_base_files_for_in_memory(
    root: &Path,
    cache_dir: Option<&Path>,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    compare_line_counts: bool,
) -> InMemoryBaseFiles {
    let options = BaseReuseOptions {
        compare_line_counts,
        compare_markdown_css: false,
    };
    inspect_base_files_for_in_memory_with_options(root, cache_dir, base_ref, changed_files, options)
}

/// [`inspect_base_files_for_in_memory`] with each [`BaseReuseOptions`] check.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn inspect_base_files_for_in_memory_with_options(
    root: &Path,
    cache_dir: Option<&Path>,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    options: BaseReuseOptions,
) -> InMemoryBaseFiles {
    let Ok(git_root) = crate::changed_files::resolve_git_toplevel(root) else {
        return InMemoryBaseFiles::Ineligible;
    };
    let ctx = BaseInspectContext {
        root,
        base_ref,
        cache_dir,
        canonical_cache_dir: cache_dir.and_then(|dir| dunce::canonicalize(dir).ok()),
        canonical_git_root: dunce::canonicalize(&git_root).unwrap_or_else(|_| git_root.clone()),
        git_root,
        options,
    };
    if !changed_files.is_empty() && crate::churn::prefetch::repo_has_promisor_pack(&ctx.git_root) {
        prefetch_base_blobs_for_partial_clone(&ctx, changed_files);
    }
    let mut state = BaseInspectState::default();
    for path in changed_files {
        if !inspect_one_base_file(&ctx, path, &mut state) {
            return InMemoryBaseFiles::Ineligible;
        }
    }
    if !state.base_paths_to_verify.is_empty()
        && !all_base_paths_are_regular_files(ctx.root, ctx.base_ref, &state.base_paths_to_verify)
    {
        return InMemoryBaseFiles::Ineligible;
    }
    if state.all_reusable {
        InMemoryBaseFiles::ReuseHead
    } else {
        InMemoryBaseFiles::Eligible {
            sources: state.sources,
            markdown_sources: state.markdown_sources,
            added_docs: state.added_docs,
        }
    }
}

struct BaseInspectContext<'a> {
    root: &'a Path,
    base_ref: &'a str,
    cache_dir: Option<&'a Path>,
    canonical_cache_dir: Option<PathBuf>,
    git_root: PathBuf,
    canonical_git_root: PathBuf,
    options: BaseReuseOptions,
}

struct BaseInspectState {
    reader: Option<BaseFileReader>,
    all_reusable: bool,
    sources: FxHashMap<PathBuf, String>,
    markdown_sources: FxHashMap<PathBuf, String>,
    added_docs: Vec<PathBuf>,
    base_paths_to_verify: Vec<PathBuf>,
}

impl Default for BaseInspectState {
    fn default() -> Self {
        Self {
            reader: None,
            all_reusable: true,
            sources: FxHashMap::default(),
            markdown_sources: FxHashMap::default(),
            added_docs: Vec::new(),
            base_paths_to_verify: Vec::new(),
        }
    }
}

fn inspect_one_base_file(
    ctx: &BaseInspectContext<'_>,
    path: &Path,
    state: &mut BaseInspectState,
) -> bool {
    if ctx
        .cache_dir
        .is_some_and(|dir| is_fallow_cache_artifact(path, dir, ctx.canonical_cache_dir.as_deref()))
    {
        return true;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return false;
    }
    if is_non_behavioral_doc(path) {
        return inspect_non_behavioral_doc(ctx, path, state);
    }
    if !is_standard_js_ts_source(path) || is_likely_config_source(path) {
        return false;
    }
    let Ok(current) = read_project_text(
        ctx.root,
        path,
        Some(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES),
    ) else {
        return false;
    };
    let Some(relative) = strip_git_root(path, &ctx.canonical_git_root, &ctx.git_root) else {
        return false;
    };
    let Some(base) = read_base_content(ctx, relative, &mut state.reader) else {
        return false;
    };
    state.base_paths_to_verify.push(relative.to_path_buf());
    if current == base {
        return true;
    }
    if !is_equivalent_text(path, &current, &base, ctx.options) {
        state.all_reusable = false;
    }
    state.sources.insert(path.to_path_buf(), base);
    true
}

fn inspect_non_behavioral_doc(
    ctx: &BaseInspectContext<'_>,
    path: &Path,
    state: &mut BaseInspectState,
) -> bool {
    let Some(relative) = strip_git_root(path, &ctx.canonical_git_root, &ctx.git_root) else {
        return false;
    };
    let Some(reader) = ensure_base_reader(&mut state.reader, ctx.root) else {
        return false;
    };
    match reader.read(ctx.base_ref, relative) {
        BaseRead::Content(text) => {
            state.base_paths_to_verify.push(relative.to_path_buf());
            if is_markdown_doc(path) {
                if ctx.options.compare_markdown_css && state.all_reusable {
                    let Ok(current) = read_project_text(
                        ctx.root,
                        path,
                        Some(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES),
                    ) else {
                        return false;
                    };
                    state.all_reusable = current == text;
                }
                state.markdown_sources.insert(path.to_path_buf(), text);
            }
            true
        }
        BaseRead::Missing => {
            state.all_reusable = false;
            state.added_docs.push(path.to_path_buf());
            true
        }
        BaseRead::Error => false,
    }
}

fn read_base_content(
    ctx: &BaseInspectContext<'_>,
    relative: &Path,
    reader_slot: &mut Option<BaseFileReader>,
) -> Option<String> {
    let reader = ensure_base_reader(reader_slot, ctx.root)?;
    match reader.read(ctx.base_ref, relative) {
        // A base file that is not UTF-8 has replacement characters here. A
        // run in the base worktree does not parse such a file, so its text
        // must not serve the in-memory base run.
        BaseRead::Content(base) if !base.contains(char::REPLACEMENT_CHARACTER) => Some(base),
        BaseRead::Content(_) | BaseRead::Missing | BaseRead::Error => None,
    }
}

fn prefetch_base_blobs_for_partial_clone(
    ctx: &BaseInspectContext<'_>,
    changed_files: &FxHashSet<PathBuf>,
) {
    let mut relatives: Vec<String> = changed_files
        .iter()
        .filter_map(|path| {
            let rel = strip_git_root(path, &ctx.canonical_git_root, &ctx.git_root)?;
            Some(rel.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    if relatives.is_empty() {
        return;
    }
    relatives.sort_unstable();
    relatives.dedup();
    let mut ids = Vec::new();
    for chunk in relatives.chunks(128) {
        let mut cmd = crate::changed_files::git_command_in(&ctx.git_root);
        cmd.args(["ls-tree", "-z", ctx.base_ref, "--"])
            .args(chunk)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let Ok(output) = cmd.output() else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for record in output.stdout.split(|&b| b == 0) {
            if record.is_empty() {
                continue;
            }
            let Some(meta) = record.split(|&b| b == b'\t').next() else {
                continue;
            };
            let mut parts = meta.split(|&b| b == b' ');
            let _mode = parts.next();
            let kind = parts.next();
            let oid = parts.next();
            if kind == Some(b"blob")
                && let Some(oid_bytes) = oid
                && let Ok(oid_str) = std::str::from_utf8(oid_bytes)
            {
                ids.push(oid_str.to_owned());
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let _ = crate::churn::prefetch::prefetch_missing_blobs(&ctx.git_root, &ids);
}

fn all_base_paths_are_regular_files(root: &Path, base_ref: &str, relatives: &[PathBuf]) -> bool {
    let mut unique: Vec<String> = relatives
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    unique.sort_unstable();
    unique.dedup();
    let mut cmd = crate::changed_files::git_command_in(root);
    cmd.args(["ls-tree", "-z", base_ref, "--"])
        .args(&unique)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let Ok(output) = cmd.output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let mut count = 0usize;
    for record in output.stdout.split(|&b| b == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(meta) = record.split(|&b| b == b'\t').next() else {
            return false;
        };
        let mut parts = meta.split(|&b| b == b' ');
        let mode = parts.next();
        let kind = parts.next();
        if !matches!(mode, Some(b"100644" | b"100755")) || kind != Some(b"blob") {
            return false;
        }
        count += 1;
    }
    count == unique.len()
}

fn strip_git_root<'a>(path: &'a Path, canonical: &Path, raw: &Path) -> Option<&'a Path> {
    path.strip_prefix(canonical)
        .or_else(|_| path.strip_prefix(raw))
        .ok()
}

fn ensure_base_reader<'a>(
    slot: &'a mut Option<BaseFileReader>,
    root: &Path,
) -> Option<&'a mut BaseFileReader> {
    if slot.is_none() {
        *slot = BaseFileReader::spawn(root);
    }
    slot.as_mut()
}

fn is_standard_js_ts_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "mts" | "cjs" | "cts")
    )
}

fn is_likely_config_source(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    lower.contains(".config.")
        || (lower.starts_with('.') && lower.contains("rc."))
        || lower.starts_with("fallow.")
}

fn is_markdown_doc(path: &Path) -> bool {
    matches!(path.extension().and_then(|ext| ext.to_str()), Some("md"))
}

/// The export names of changed files at the merge base of `base_ref` and
/// `HEAD`, the base side of the audit diff.
///
/// `files` pairs the head path of each file with its base path (the path
/// before a rename), both relative to `root`. The result maps each head path
/// that git could read to the export names of its base version. A file that
/// did not exist at the base maps to an empty set. A file that git cannot
/// read is left out, and a read error stops the remaining reads, so a broken
/// pipe never reads as a file without exports.
#[must_use]
pub fn export_names_at_base(
    root: &Path,
    base_ref: &str,
    files: &[(String, String)],
) -> FxHashMap<String, FxHashSet<String>> {
    let mut names = FxHashMap::default();
    if files.is_empty() {
        return names;
    }
    let Ok(git_root) = crate::changed_files::resolve_git_toplevel(root) else {
        return names;
    };
    let git_root = dunce::canonicalize(&git_root).unwrap_or(git_root);
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let Some(mut reader) = BaseFileReader::spawn(&root) else {
        return names;
    };
    let commit = crate::diff_risk::merge_base(&root, base_ref);
    for (head, base) in files {
        let base_path = root.join(base);
        let Ok(relative) = base_path.strip_prefix(&git_root) else {
            continue;
        };
        let exports = match reader.read(&commit, relative) {
            BaseRead::Content(source) => {
                crate::module_graph::export_names_in_source(&base_path, &source)
            }
            BaseRead::Missing => FxHashSet::default(),
            BaseRead::Error => break,
        };
        names.insert(head.clone(), exports);
    }
    names
}

/// A long-lived `git cat-file --batch` child process that reads the base
/// version of changed files without one `git show` for each file.
///
/// Requests and responses are strictly lockstep (one request line, one
/// response), so the pipe buffers cannot deadlock. A missing object yields
/// [`BaseRead::Missing`], and content is read with lossy UTF-8 conversion.
///
/// The child is a [`fallow_process::ScopedChild`], so an interrupt
/// (SIGINT/SIGTERM) during a large read loop kills the `cat-file` process
/// through the signal registry instead of leaving it orphaned.
pub struct BaseFileReader {
    /// The registered `cat-file --batch` child. `Drop` closes both pipes,
    /// waits briefly for a normal exit, and lets [`fallow_process::ScopedChild`]
    /// terminate and reap the process when it does not exit.
    child: Option<fallow_process::ScopedChild>,
    /// Closed in `Drop` before waiting so the child observes EOF.
    stdin: Option<std::process::ChildStdin>,
    /// Closed in `Drop` before waiting so a full stdout pipe cannot block exit.
    stdout: Option<std::io::BufReader<std::process::ChildStdout>>,
}

impl BaseFileReader {
    /// Spawn one `git cat-file --batch` process in `root`.
    ///
    /// Returns `None` when the spawn fails or the stdio pipes are not
    /// available. The caller then treats the files as not reusable.
    #[must_use]
    pub fn spawn(root: &Path) -> Option<Self> {
        let mut command = crate::changed_files::git_command_in(root);
        command
            .args(["cat-file", "--batch"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        // The child waits for requests while other threads run git, so it
        // must not hold a pipe that it inherited from them (issue #6461).
        fallow_process::close_inherited_descriptors(&mut command);
        let mut child = fallow_process::ScopedChild::spawn(&mut command).ok()?;
        let stdin = child.take_stdin()?;
        let stdout = child.take_stdout()?;
        Some(Self {
            child: Some(child),
            stdin: Some(stdin),
            stdout: Some(std::io::BufReader::new(stdout)),
        })
    }

    /// Read the base version of the repository-relative path `relative` at
    /// `base_ref`.
    ///
    /// Writes one `<base_ref>:<path>` request line (forward slashes) and reads
    /// exactly one response. A ` missing` header yields [`BaseRead::Missing`].
    /// A parse or IO error, or a path with a newline (which would corrupt the
    /// request stream), yields [`BaseRead::Error`].
    pub fn read(&mut self, base_ref: &str, relative: &Path) -> BaseRead {
        use std::io::{BufRead, Read};

        let relative = relative.to_string_lossy().replace('\\', "/");
        if relative.contains('\n') {
            return BaseRead::Error;
        }

        let Some(stdin) = self.stdin.as_mut() else {
            return BaseRead::Error;
        };
        let Some(stdout) = self.stdout.as_mut() else {
            return BaseRead::Error;
        };
        if writeln!(stdin, "{base_ref}:{relative}").is_err() || stdin.flush().is_err() {
            return BaseRead::Error;
        }

        let mut header = String::new();
        if !matches!(stdout.read_line(&mut header), Ok(n) if n > 0) {
            return BaseRead::Error;
        }
        // `git cat-file --batch` reports a missing object as `<spec> missing\n`.
        if header.trim_end().ends_with(" missing") {
            return BaseRead::Missing;
        }
        // Otherwise the header is `<oid> <type> <size>\n`.
        let Some(size) = header
            .trim_end()
            .rsplit(' ')
            .next()
            .and_then(|raw| raw.parse::<usize>().ok())
        else {
            return BaseRead::Error;
        };
        let mut buf = vec![0u8; size];
        if stdout.read_exact(&mut buf).is_err() {
            return BaseRead::Error;
        }
        // Consume the one newline after the object content. An off-by-one
        // here corrupts every later read in the batch.
        let mut newline = [0u8; 1];
        if stdout.read_exact(&mut newline).is_err() {
            return BaseRead::Error;
        }

        BaseRead::Content(String::from_utf8_lossy(&buf).into_owned())
    }
}

/// Outcome of one batched base-file read. "The object does not exist at base"
/// and "the pipe or parse failed" stay apart, so a transient `git cat-file`
/// failure never reads as an empty base file.
#[derive(Debug, PartialEq, Eq)]
pub enum BaseRead {
    /// The object exists at base; lossy UTF-8 content.
    Content(String),
    /// `git cat-file` reported the object as ` missing`: the file is new
    /// relative to base.
    Missing,
    /// A pipe write or read, or a header parse, failed (or the path cannot be
    /// requested). Later reads from this reader are not reliable.
    Error,
}

impl Drop for BaseFileReader {
    fn drop(&mut self) {
        // Close both pipes so the child sees EOF on stdin and EPIPE on any
        // unread stdout. Wait briefly for a clean exit, then let ScopedChild
        // terminate and reap a stuck child instead of blocking indefinitely.
        self.stdin.take();
        self.stdout.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.wait_timeout(std::time::Duration::from_millis(200));
        }
    }
}

fn is_fallow_cache_artifact(
    path: &Path,
    cache_dir: &Path,
    canonical_cache_dir: Option<&Path>,
) -> bool {
    path.starts_with(cache_dir)
        || canonical_cache_dir.is_some_and(|canonical| path.starts_with(canonical))
}

pub(super) fn is_analysis_input(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "js" | "jsx"
                | "ts"
                | "tsx"
                | "mjs"
                | "mts"
                | "cjs"
                | "cts"
                | "vue"
                | "svelte"
                | "astro"
                | "mdx"
                | "css"
                | "scss"
        )
    )
}

pub(super) fn is_non_behavioral_doc(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("md" | "markdown" | "txt" | "rst" | "adoc")
    )
}

/// Text that fallow reads outside the token stream. The token comparison
/// skips comments, so a change to a suppression or threshold override
/// comment, a JSDoc visibility or `@deprecated` tag, a JSX runtime pragma, a
/// JSDoc `@import` tag or `import()` type, a triple-slash reference, or a
/// `@ts-expect-error` that asserts a type in a test can change the findings
/// with no token change. Keep `import(` for
/// imports in comments even though executable template literals are compared
/// by their source spans.
const REUSE_BLOCKING_MARKERS: &[&str] = &[
    "fallow-ignore",
    "@expected-unused",
    "@public",
    "@internal",
    "@beta",
    "@alpha",
    "@api",
    "@deprecated",
    "@jsxImportSource",
    "@jsxRuntime",
    "@import",
    "<reference",
    "fallow-override-threshold",
    "@ts-expect-error",
    "import(",
];

fn has_reuse_blocking_marker(source: &str) -> bool {
    REUSE_BLOCKING_MARKERS
        .iter()
        .any(|marker| source.contains(marker))
}

pub(super) fn js_ts_tokens_equivalent(path: &Path, current: &str, base: &str) -> bool {
    if has_reuse_blocking_marker(current) || has_reuse_blocking_marker(base) {
        return false;
    }
    if !matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "jsx" | "ts" | "tsx" | "mjs" | "mts" | "cjs" | "cts")
    ) {
        return false;
    }
    crate::duplication::source_token_kinds_equivalent(path, current, base, false)
        && crate::duplication::source_programs_equivalent(path, current, base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(root: &Path, args: &[&str]) {
        let status = crate::changed_files::git_command_in(root)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git command should run");
        assert!(status.success(), "git {args:?} failed");
    }

    /// A severed request pipe is an error, never a missing object or empty
    /// content, so a caller stops its scan instead of reading every later
    /// file as empty at base.
    #[test]
    fn a_severed_request_pipe_is_an_error() {
        let tmp = tempfile::TempDir::new().expect("temp dir should be created");
        let mut reader = BaseFileReader::spawn(tmp.path()).expect("reader should spawn");

        reader.stdin.take();

        assert_eq!(reader.read("HEAD", Path::new("README.md")), BaseRead::Error);
    }

    #[test]
    fn in_memory_base_path_candidate_accepts_sources_docs_and_cache_only() {
        let root = Path::new("/repo");
        let cache = root.join(".fallow-cache");
        let ok: FxHashSet<PathBuf> = [
            root.join("src/app.ts"),
            root.join("src/widget.tsx"),
            root.join("README.md"),
            cache.join("parse.bin"),
        ]
        .into_iter()
        .collect();
        assert!(is_in_memory_base_path_candidate(&ok, Some(&cache)));

        for rejected in [
            root.join("package.json"),
            root.join("src/styles.css"),
            root.join("vite.config.ts"),
            root.join(".eslintrc.js"),
            root.join("fallow.config.mjs"),
        ] {
            let mut set = ok.clone();
            set.insert(rejected.clone());
            assert!(
                !is_in_memory_base_path_candidate(&set, Some(&cache)),
                "expected {} to be rejected",
                rejected.display()
            );
        }
    }

    #[test]
    fn inspect_base_files_classifies_reuse_eligible_and_added_source() {
        let tmp = tempfile::TempDir::new().expect("temp dir should be created");
        let root = dunce::canonicalize(tmp.path()).expect("temp dir should canonicalize");
        let git = |args: &[&str]| run_git(&root, args);
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("src")).expect("src dir should be created");
        let src_a = root.join("src/a.ts");
        let readme = root.join("README.md");
        std::fs::write(&src_a, "export const a = 1;\n").expect("src/a.ts should write");
        std::fs::write(&readme, "# Base\n").expect("README.md should write");
        git(&["add", "."]);
        git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"]);

        // Comment-only change without line-count comparison -> ReuseHead.
        std::fs::write(&src_a, "export const a = 1; // note\n").expect("comment edit should write");
        let changed: FxHashSet<PathBuf> = std::iter::once(src_a.clone()).collect();
        assert!(matches!(
            inspect_base_files_for_in_memory(&root, None, "HEAD", &changed, false),
            InMemoryBaseFiles::ReuseHead
        ));

        // A base text that is not UTF-8 -> Ineligible.
        let latin1 = root.join("src/latin1.ts");
        std::fs::write(&latin1, b"// caf\xe9\nexport const l = 1;\n")
            .expect("src/latin1.ts should write");
        git(&["add", "src/latin1.ts"]);
        git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "latin1"]);
        std::fs::write(&latin1, "// caf\u{e9}\nexport const l = 2;\n")
            .expect("src/latin1.ts edit should write");
        let changed: FxHashSet<PathBuf> = std::iter::once(latin1).collect();
        assert!(matches!(
            inspect_base_files_for_in_memory(&root, None, "HEAD", &changed, false),
            InMemoryBaseFiles::Ineligible
        ));

        // Behavioral edit + modified README.md + newly added notes.md -> Eligible
        // with base texts for modified files and added markdown omitted.
        let added_md = root.join("notes.md");
        std::fs::write(&src_a, "export const a = 2;\nexport const b = 3;\n")
            .expect("behavioral edit should write");
        std::fs::write(&readme, "# Head\n").expect("README.md edit should write");
        std::fs::write(&added_md, "# New\n").expect("notes.md should write");
        let changed: FxHashSet<PathBuf> = [src_a.clone(), readme.clone(), added_md.clone()]
            .into_iter()
            .collect();
        match inspect_base_files_for_in_memory(&root, None, "HEAD", &changed, false) {
            InMemoryBaseFiles::Eligible {
                sources,
                markdown_sources,
                added_docs,
            } => {
                assert_eq!(
                    sources.get(&src_a).map(String::as_str),
                    Some("export const a = 1;\n")
                );
                assert_eq!(
                    markdown_sources.get(&readme).map(String::as_str),
                    Some("# Base\n")
                );
                assert!(!markdown_sources.contains_key(&added_md));
                assert_eq!(added_docs, vec![added_md]);
            }
            _ => panic!("expected Eligible"),
        }

        // Adding a new TS file -> Ineligible.
        let added_ts = root.join("src/new.ts");
        std::fs::write(&added_ts, "export const n = 1;\n").expect("src/new.ts should write");
        let changed: FxHashSet<PathBuf> = [src_a, added_ts].into_iter().collect();
        assert!(matches!(
            inspect_base_files_for_in_memory(&root, None, "HEAD", &changed, false),
            InMemoryBaseFiles::Ineligible
        ));
    }

    /// The CSS analysis reads class names from Markdown, so the head run does
    /// not stand in for the base after a Markdown edit or deletion.
    #[test]
    fn a_markdown_change_blocks_head_reuse_only_for_css() {
        let tmp = tempfile::TempDir::new().expect("temp dir should be created");
        let root = dunce::canonicalize(tmp.path()).expect("temp dir should canonicalize");
        let readme = root.join("README.md");
        run_git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(&readme, "Base\n").expect("README.md should write");
        run_git(&root, &["add", "."]);
        run_git(
            &root,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"],
        );
        let changed: FxHashSet<PathBuf> = std::iter::once(readme.clone()).collect();
        let options = |compare_markdown_css| BaseReuseOptions {
            compare_line_counts: false,
            compare_markdown_css,
        };
        let reuses = |css| {
            can_reuse_current_as_base_with_options(&root, None, "HEAD", &changed, options(css))
        };
        let inspect = |css| {
            inspect_base_files_for_in_memory_with_options(
                &root,
                None,
                "HEAD",
                &changed,
                options(css),
            )
        };

        assert!(reuses(true), "equal text keeps the head run");
        assert!(matches!(inspect(true), InMemoryBaseFiles::ReuseHead));

        std::fs::write(&readme, "Head\n").expect("README.md edit should write");
        assert!(reuses(false));
        assert!(!reuses(true));
        assert!(matches!(inspect(false), InMemoryBaseFiles::ReuseHead));
        assert!(matches!(inspect(true), InMemoryBaseFiles::Eligible { .. }));

        std::fs::remove_file(&readme).expect("README.md should be removed");
        assert!(reuses(false));
        assert!(!reuses(true));
        assert!(matches!(inspect(true), InMemoryBaseFiles::Ineligible));
    }
}
