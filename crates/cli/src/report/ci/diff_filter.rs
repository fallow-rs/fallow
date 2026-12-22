use fallow_types::sort_rows;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use fallow_output::{DiffIndex, MAX_DIFF_BYTES};

use fallow_output::CiFinding;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffFilterMode {
    Added,
    DiffContext,
    File,
    NoFilter,
}

impl DiffFilterMode {
    #[must_use]
    fn from_env() -> Self {
        match std::env::var("FALLOW_DIFF_FILTER")
            .unwrap_or_else(|_| "added".into())
            .as_str()
        {
            "diff_context" | "context" => Self::DiffContext,
            "file" => Self::File,
            "nofilter" | "none" => Self::NoFilter,
            _ => Self::Added,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SummaryScope {
    All,
    Diff,
}

impl SummaryScope {
    #[must_use]
    fn from_env() -> Self {
        std::env::var("FALLOW_SUMMARY_SCOPE")
            .ok()
            .as_deref()
            .map_or(Self::All, Self::from_value)
    }

    #[must_use]
    fn from_value(value: &str) -> Self {
        match value.trim() {
            "diff" => Self::Diff,
            _ => Self::All,
        }
    }
}

/// How a diff source was located. Tracked separately from the parsed
/// `DiffIndex` so callers can compose precedence + empty-parse warnings
/// that name the source the user actually supplied.
#[derive(Debug, Clone)]
pub enum DiffSource {
    /// `--diff-file <path>` (absolute after root-join).
    Flag(PathBuf),
    /// `--diff-stdin` or `--diff-file -`. Stdin is consumed exactly once;
    /// repeated calls to `resolve_diff_source` would observe EOF.
    Stdin,
    /// `$FALLOW_DIFF_FILE` (absolute after root-join). The env-var path is
    /// the load-bearing breadcrumb for the GitHub Action and the GitLab CI
    /// template, both of which set the var before invoking fallow.
    EnvVar(PathBuf),
}

impl DiffSource {
    /// Short, user-facing label for warning messages.
    #[must_use]
    fn label(&self) -> String {
        match self {
            Self::Flag(p) => format!("--diff-file {}", p.display()),
            Self::Stdin => "--diff-stdin".to_owned(),
            Self::EnvVar(p) => format!("$FALLOW_DIFF_FILE {}", p.display()),
        }
    }
}

/// Result of `load_diff_index_for_findings`. Carries the parsed
/// `DiffIndex`, the raw unified-diff text it was parsed from, and the
/// user-facing source label. The raw text is retained so the
/// walkthrough guide can derive per-hunk `change_anchors` from the SAME diff
/// source the finding filter used (a `--diff-stdin` staged diff, not the
/// committed `base...HEAD`), keeping emission and validation anchored to one
/// changed set.
#[derive(Debug)]
pub struct LoadedDiff {
    index: DiffIndex,
    raw: String,
    /// User-facing label of the source the diff was loaded from (for example
    /// `--diff-file pr.diff`), retained so downstream consumers can name the
    /// diff that decided a filtering or demotion outcome (issue #2220).
    source_label: String,
}

/// Resolve a diff source from CLI input.
///
/// Precedence (highest first):
///   1. `--diff-stdin` -> stdin
///   2. `--diff-file -` -> stdin
///   3. `--diff-file <path>` -> path (root-joined if relative)
///   4. `$FALLOW_DIFF_FILE` -> path (root-joined if relative)
///   5. None set -> returns `Ok(None)`
///
/// Returns `Err` only on a configuration conflict (e.g. `--diff-stdin`
/// combined with an explicit path), so callers can surface the precise
/// reason to the user via [`crate::error::emit_error`].
///
/// # Errors
///
/// Returns a human-readable message when the CLI input is internally
/// inconsistent (e.g. `--diff-stdin` and `--diff-file pr.diff` both set,
/// or `--diff-file ""` after env-var fallback failed).
pub(crate) fn resolve_diff_source(
    diff_file: Option<&Path>,
    diff_stdin: bool,
    root: &Path,
) -> Result<Option<DiffSource>, String> {
    let path_is_stdin_sentinel = diff_file.is_some_and(|p| p == Path::new("-"));

    if diff_stdin
        && let Some(path) = diff_file
        && !path_is_stdin_sentinel
    {
        return Err(format!(
            "--diff-stdin and --diff-file {} are mutually exclusive. \
             Pick one: --diff-stdin to pipe via stdin, --diff-file PATH \
             to point at a file on disk.",
            path.display()
        ));
    }

    if diff_stdin || path_is_stdin_sentinel {
        return Ok(Some(DiffSource::Stdin));
    }

    if let Some(path) = diff_file {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        return Ok(Some(DiffSource::Flag(abs)));
    }

    if let Some(env) = std::env::var_os("FALLOW_DIFF_FILE")
        && !env.is_empty()
    {
        let raw = PathBuf::from(env);
        let abs = if raw.is_absolute() {
            raw
        } else {
            root.join(raw)
        };
        return Ok(Some(DiffSource::EnvVar(abs)));
    }

    Ok(None)
}

/// Why a supplied diff could not be applied: the reason token for
/// `request_outcomes["diff-filter"].reason`, and the sentence for stderr and
/// for the `message` of that entry.
#[derive(Debug)]
pub(crate) struct DiffStandDown {
    reason: &'static str,
    message: String,
}

impl DiffStandDown {
    /// The text is not a unified diff, or a header in it does not parse.
    /// Changed lines are then missing from the index, so a filter would drop
    /// findings that the change added.
    fn not_a_diff(label: &str) -> Self {
        Self {
            reason: "unreadable",
            message: format!(
                "could not read {label} as a unified diff: it has no file header, or a file \
                 header or hunk header does not parse (line-level filtering disabled, reporting \
                 all findings). Regenerate the diff with plain `git diff`. `--no-prefix` and \
                 `diff.mnemonicPrefix` are supported; a custom prefix, a combined merge diff and \
                 colored output are not."
            ),
        }
    }
}

impl From<fallow_engine::diff_source::DiffStandDown> for DiffStandDown {
    fn from(stand_down: fallow_engine::diff_source::DiffStandDown) -> Self {
        let (reason, message) = stand_down.into_parts();
        Self { reason, message }
    }
}

/// Read + parse the resolved diff source into a `DiffIndex` for
/// finding-level filtering. Failure modes (file missing, oversize,
/// unreadable) return a [`DiffStandDown`] so the caller can both warn and
/// record, and the analysis then runs at full scope rather than failing for a
/// CI-script finding.
///
/// Stdin is consumed exactly once. The first call drains it; downstream
/// callers must reuse the returned `LoadedDiff` rather than re-loading.
fn load_diff_index_for_findings(
    source: &DiffSource,
    quiet: bool,
) -> Result<LoadedDiff, DiffStandDown> {
    match source {
        DiffSource::Stdin => load_diff_index_from_stdin(quiet),
        DiffSource::Flag(path) | DiffSource::EnvVar(path) => {
            load_diff_index_from_file(path, &source.label(), quiet)
        }
    }
}

/// Drain stdin once and parse it into a `LoadedDiff`.
fn load_diff_index_from_stdin(quiet: bool) -> Result<LoadedDiff, DiffStandDown> {
    let stdin = std::io::stdin();
    load_diff_index_from_reader(stdin.lock(), "--diff-stdin", MAX_DIFF_BYTES, quiet)
}

/// Read a diff file (respecting the size cap) and parse it into a `LoadedDiff`.
fn load_diff_index_from_file(
    path: &Path,
    label: &str,
    quiet: bool,
) -> Result<LoadedDiff, DiffStandDown> {
    let text = fallow_engine::diff_source::read_diff_file(path, label)?;
    loaded_from_text(text, label, quiet)
}

/// Whether the file at `path` has text that is not a unified diff.
pub(crate) fn is_unreadable_diff_file(path: &Path) -> bool {
    fallow_engine::diff_source::read_diff_file(path, "")
        .is_ok_and(|text| DiffIndex::from_unified_diff(&text).is_unreadable())
}

fn load_diff_index_from_reader(
    reader: impl std::io::Read,
    label: &str,
    limit: u64,
    quiet: bool,
) -> Result<LoadedDiff, DiffStandDown> {
    let text = fallow_engine::diff_source::read_diff_text(reader, label, limit)?;
    loaded_from_text(text, label, quiet)
}

fn loaded_from_text(text: String, label: &str, quiet: bool) -> Result<LoadedDiff, DiffStandDown> {
    let index = DiffIndex::from_unified_diff(&text);
    if index.is_unreadable() {
        return Err(DiffStandDown::not_a_diff(label));
    }
    // Not a stand-down: the filter is applied with no added line, so most
    // findings on a source line filter out. Manifest, catalog and override
    // findings bypass the filter. Advisory component findings bypass it too,
    // and so does a path that has no diff key. A finding anchored to a whole
    // file (an unused file, a cycle) passes when the diff touches that file,
    // for example through a rename. This warning is only advice.
    if !quiet && index.added_line_count() == 0 {
        eprintln!(
            "fallow: warning [diff-file]: {label} parsed 0 added lines, so most findings \
             on a source line filter out. Dependency findings, advisory component findings, \
             and findings on a whole touched file (an unused file, a cycle) still pass. \
             Empty, pure-rename, binary-only, and deletion-only diffs add no lines."
        );
    }
    Ok(LoadedDiff {
        index,
        raw: text,
        source_label: label.to_owned(),
    })
}

/// Process-wide cache for the diff index resolved at startup, so combined
/// runs do not re-read stdin (impossible) or re-parse the same file three
/// times across `check`, `duplication`, and `health`.
///
/// Populated once by `main()` via [`init_shared_diff`] after CLI parsing;
/// every subsystem queries it via [`shared_diff_index`] at filter time.
///
/// Programmatic and Node callers pass their own per-call diff index instead
/// of populating this cache; callers that never provide one see no line-level
/// filter. In every path, the diff filter is strictly opt-in.
static SHARED_DIFF: OnceLock<Option<LoadedDiff>> = OnceLock::new();

/// The opt-in shared diff (`--diff-file`, `--diff-stdin`, `$FALLOW_DIFF_FILE`)
/// of this run, when one is active.
pub(crate) fn shared_diff() -> Option<fallow_engine::audit::audit_run::SharedDiff<'static>> {
    shared_diff_index().map(|index| fallow_engine::audit::audit_run::SharedDiff {
        index,
        label: shared_diff_source_label().unwrap_or("shared diff"),
    })
}

/// What became of this run's diff-filter request, for the envelope's
/// `request_outcomes`.
///
/// A sibling of [`SHARED_DIFF`] rather than a widening of it: that cache's
/// three states each carry a documented correctness argument (see
/// [`filter_findings_from_env`]), and retyping it to carry the reason too would
/// put a reporting concern inside a filtering decision. `None` means the run
/// was given no diff at all.
static DIFF_REQUEST_OUTCOME: OnceLock<Option<fallow_output::RequestOutcome>> = OnceLock::new();

/// The resolved source, including explicit stdin when placement failed.
static DIFF_SOURCE: OnceLock<Option<DiffSource>> = OnceLock::new();

/// The source selected at startup, independent of whether its patch applied.
pub(crate) fn shared_diff_source() -> Option<&'static DiffSource> {
    DIFF_SOURCE.get().and_then(Option::as_ref)
}

/// Resolve, read, and parse the diff source once for the lifetime of the
/// process. Idempotent: only the first call populates the cache; later
/// calls observe the original value. Returns the resolved index for the
/// caller to inspect (e.g. to log "0 hunks" or to skip a filtering step
/// when nothing was loaded).
///
/// Pass `None` to lock the cache to "no diff" without reading anything,
/// so a subsequent errant load attempt cannot accidentally populate the
/// cache later.
///
/// `quiet` suppresses the stderr line only. The recorded outcome is identical
/// either way, so a `--quiet --format json` run (which is what both shipped CI
/// integrations use) still reports that its filter stood down.
pub(crate) fn init_shared_diff(
    source: Option<&DiffSource>,
    root: &Path,
    candidate_bases: &[PathBuf],
    quiet: bool,
) -> Option<&'static DiffIndex> {
    let _ = DIFF_SOURCE.set(source.cloned());
    let mut request = None;
    let loaded = source.and_then(|src| {
        let label = src.label();
        match place_diff(src, root, candidate_bases, quiet) {
            Ok(loaded) => {
                // The scope travels with the outcome, because `0` is the case a
                // report cannot state for itself: the filter applied, every
                // source-anchored finding dropped, and the clean document that
                // follows covered nothing (issue #2734). A touched file without
                // an added line counts, so a pure rename that keeps a
                // file-anchored finding is not an empty scope (issue #4974).
                request = Some(fallow_output::RequestOutcome::applied_with_scope_size(
                    fallow_output::RequestName::DiffFilter,
                    label,
                    loaded.index.filter_scope_size() as u64,
                ));
                Some(loaded)
            }
            Err(stand_down) => {
                if !quiet {
                    eprintln!("fallow: warning [diff-file]: {}", stand_down.message);
                }
                if !matches!(src, DiffSource::EnvVar(_)) {
                    crate::requests::incomplete_comparison();
                }
                request = Some(fallow_output::RequestOutcome::not_applied(
                    fallow_output::RequestName::DiffFilter,
                    label,
                    stand_down.reason,
                    stand_down.message,
                ));
                None
            }
        }
    });
    let _ = SHARED_DIFF.set(loaded);
    let _ = DIFF_REQUEST_OUTCOME.set(request);
    shared_diff_index()
}

/// Load a diff and decide which directory its paths are relative to.
///
/// `Err` is a stand-down: the caller reports at full scope. `Ok` covers both a
/// placed diff and a parsed-but-empty one, which are different scopes and not
/// different outcomes.
fn place_diff(
    source: &DiffSource,
    root: &Path,
    candidate_bases: &[PathBuf],
    quiet: bool,
) -> Result<LoadedDiff, DiffStandDown> {
    let loaded = load_diff_index_for_findings(source, quiet)?;
    let index = fallow_engine::diff_source::place_diff(
        loaded.index,
        root,
        candidate_bases,
        &source.label(),
    )?;
    Ok(LoadedDiff {
        index,
        raw: loaded.raw,
        source_label: loaded.source_label,
    })
}

/// Read the cached diff index populated by [`init_shared_diff`]. Returns
/// `None` when the cache is empty (no diff was supplied, or
/// `init_shared_diff` was never called).
#[must_use]
pub(crate) fn shared_diff_index() -> Option<&'static DiffIndex> {
    SHARED_DIFF.get().and_then(|v| v.as_ref()).map(|l| &l.index)
}

/// Read the RAW unified-diff text of the cached diff (the bytes
/// [`init_shared_diff`] parsed). `None` when no diff was supplied. Used by the
/// walkthrough guide to derive `change_anchors` from the same opt-in diff source
/// (e.g. a `--diff-stdin` staged diff) the finding filter used, rather than
/// recomputing a committed `base...HEAD` diff that would not match.
#[must_use]
pub(crate) fn shared_diff_raw() -> Option<&'static str> {
    SHARED_DIFF
        .get()
        .and_then(|v| v.as_ref())
        .map(|l| l.raw.as_str())
}

/// User-facing label of the source backing the shared diff index (for example
/// `--diff-file pr.diff` or `--diff-stdin`). `None` when no shared diff was
/// loaded.
#[must_use]
fn shared_diff_source_label() -> Option<&'static str> {
    SHARED_DIFF
        .get()
        .and_then(|v| v.as_ref())
        .map(|l| l.source_label.as_str())
}

/// What became of this run's diff-filter request, for the envelope's
/// `request_outcomes`. `None` when the run was given no diff, which is what
/// keeps the key off the wire for everyone who never asked (issue #2688).
#[must_use]
pub(crate) fn shared_diff_request_outcome() -> Option<&'static fallow_output::RequestOutcome> {
    DIFF_REQUEST_OUTCOME.get().and_then(Option::as_ref)
}

fn context_radius_from_env() -> u64 {
    std::env::var("FALLOW_DIFF_CONTEXT")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(3)
}

/// Filter findings against this run's diff.
///
/// Gated on the shared cache, not on `$FALLOW_DIFF_FILE`: `--diff-file` takes
/// precedence when resolving that cache, so gating on the env var would leave
/// `--diff-file --format review-gitlab` rendering unfiltered comments, and
/// would filter against the flag's diff while claiming to honour the env var's.
/// The shared index also carries the base its paths were written against;
/// re-parsing here would yield an unbased index whose every lookup misses for
/// an analysis root below that base.
///
/// The three cache states are distinct and must stay so. When `init_shared_diff`
/// discarded the diff (unplaceable base), that full-scope decision is
/// authoritative here too: re-reading the env var would re-filter and contradict
/// it. The env-var fallback is only for the case where `init_shared_diff` never
/// ran (an embedder or a test), so those callers keep working.
#[must_use]
pub(crate) fn filter_findings_from_env(findings: Vec<CiFinding>) -> Vec<CiFinding> {
    filter_findings_from_env_at(findings, Granularity::Line)
}

/// How the filter treats the rules of [`fallow_output::is_file_scoped_rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Granularity {
    /// Each finding needs its anchored line in the diff. Inline review
    /// comments use this, because a review comment must sit on a diff line.
    Line,
    /// A file-scoped finding stays when the diff touches any file of the
    /// finding, as in the diff-scoped analysis (`fallow_engine::diff_scope`).
    /// The sticky summary uses this, so it shows each finding that the
    /// analysis kept and that its gates counted.
    Summary,
}

fn filter_findings_from_env_at(
    findings: Vec<CiFinding>,
    granularity: Granularity,
) -> Vec<CiFinding> {
    let mode = DiffFilterMode::from_env();
    let radius = context_radius_from_env();
    match SHARED_DIFF.get() {
        // A diff was resolved for this run (a placed base, or a parsed-but-empty
        // scope). Filter against it; an empty-scope index drops every
        // source-anchored finding, matching the finding filter.
        Some(Some(loaded)) => {
            filter_findings_with_index(findings, &loaded.index, mode, radius, granularity)
        }
        // `init_shared_diff` ran and deliberately discarded the diff (foreign or
        // ambiguous base): report at full scope, the same decision the finding
        // filter made. Re-reading FALLOW_DIFF_FILE here would contradict it.
        Some(None) => findings,
        // `init_shared_diff` never ran: an embedder or a test, not a CLI run.
        // Honour the env var directly so those callers keep working.
        None => {
            let Some(raw_path) = std::env::var_os("FALLOW_DIFF_FILE") else {
                return findings;
            };
            filter_findings_from_path(findings, Path::new(&raw_path), mode, radius, granularity)
        }
    }
}

/// Filter for the typed PR-comment renderer (`print_pr_comment`).
///
/// With `FALLOW_SUMMARY_SCOPE=all` (the default), project-level rule findings
/// (dependency / catalog / override hygiene that lives in `package.json` /
/// `pnpm-workspace.yaml`) bypass the diff filter because the PR diff rarely
/// touches the anchored line even though the finding may be the reason CI
/// fails.
///
/// `FALLOW_SUMMARY_SCOPE=diff` applies the same diff filter to project-level
/// findings too, which is useful for advisory monorepo comments where
/// unrelated pre-existing dependency findings would otherwise dominate the
/// sticky summary.
///
/// Sorting is restored after the partition + merge so downstream rendering
/// sees the same `(path, line, fingerprint)` order as the unfiltered input.
#[must_use]
pub(crate) fn filter_findings_for_summary(findings: Vec<CiFinding>) -> Vec<CiFinding> {
    summary_filter_with_scope(findings, SummaryScope::from_env(), |findings| {
        filter_findings_from_env_at(findings, Granularity::Summary)
    })
}

/// Scope-aware helper for `filter_findings_for_summary`. Generic over the
/// source-level filter so tests can call it with `filter_findings_from_path`
/// against a tempdir diff without relying on a process-wide diff env var.
fn summary_filter_with_scope<F>(
    findings: Vec<CiFinding>,
    scope: SummaryScope,
    source_filter: F,
) -> Vec<CiFinding>
where
    F: FnOnce(Vec<CiFinding>) -> Vec<CiFinding>,
{
    if scope == SummaryScope::Diff {
        return source_filter(findings);
    }

    let (project_level, diff_relevant): (Vec<CiFinding>, Vec<CiFinding>) = findings
        .into_iter()
        .partition(|finding| fallow_output::is_project_level_rule(&finding.rule_id));
    let mut kept = source_filter(diff_relevant);
    kept.extend(project_level);
    sort_rows(&mut kept, |a, b| {
        (&a.path, a.line, &a.fingerprint).cmp(&(&b.path, b.line, &b.fingerprint))
    });
    kept
}

/// Filter against a diff read here rather than from the shared cache, for the
/// one caller [`filter_findings_from_env`] documents: a process where
/// `init_shared_diff` never ran.
///
/// Its three stand-downs print and record nothing, deliberately. This arm is
/// reachable only when [`DIFF_REQUEST_OUTCOME`] has no writer, so there is no
/// envelope being assembled in this process for an outcome to reach: an
/// embedder builds its own report, and `request_outcomes()` is a CLI-layer
/// projection. Recording here would file an outcome nobody reads while leaving
/// the CLI path's own entry, written by `init_shared_diff`, as the only one that
/// ever travels.
#[must_use]
fn filter_findings_from_path(
    findings: Vec<CiFinding>,
    path: &Path,
    mode: DiffFilterMode,
    radius: u64,
    granularity: Granularity,
) -> Vec<CiFinding> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_DIFF_BYTES => {
            eprintln!(
                "fallow: FALLOW_DIFF_FILE '{}' is {} bytes (cap {MAX_DIFF_BYTES}); \
                 skipping diff filter, reporting all findings",
                path.display(),
                meta.len()
            );
            return findings;
        }
        Ok(_) => {}
        Err(err) => {
            eprintln!(
                "fallow: FALLOW_DIFF_FILE '{}' could not be stat'd ({err}); \
                 skipping diff filter, reporting all findings",
                path.display()
            );
            return findings;
        }
    }

    let Ok(diff) = std::fs::read_to_string(path) else {
        eprintln!(
            "fallow: FALLOW_DIFF_FILE '{}' could not be read; \
             skipping diff filter, reporting all findings",
            path.display()
        );
        return findings;
    };
    let index = DiffIndex::from_unified_diff(&diff);
    if index.is_unreadable() {
        let label = format!("FALLOW_DIFF_FILE '{}'", path.display());
        eprintln!("fallow: {}", DiffStandDown::not_a_diff(&label).message);
        return findings;
    }
    filter_findings_with_index(findings, &index, mode, radius, granularity)
}

fn filter_findings_with_index(
    findings: Vec<CiFinding>,
    index: &DiffIndex,
    mode: DiffFilterMode,
    radius: u64,
    granularity: Granularity,
) -> Vec<CiFinding> {
    let mut kept = findings
        .into_iter()
        .filter_map(|mut finding| {
            if granularity == Granularity::Summary
                && mode != DiffFilterMode::NoFilter
                && fallow_output::is_file_scoped_rule(&finding.rule_id)
            {
                return touches_any_file(index, &finding).then_some(finding);
            }
            if mode == DiffFilterMode::Added {
                let key = index.key_for_root_relative(&finding.path);
                let end = finding
                    .end_line
                    .filter(|end| *end >= finding.line)
                    .unwrap_or(finding.line);
                finding.line = index.first_added_line_in_range(&key, finding.line, end)?;
                return Some(finding);
            }
            diff_index_keeps_finding(index, &finding, mode, radius).then_some(finding)
        })
        .collect::<Vec<_>>();
    if mode == DiffFilterMode::Added {
        sort_rows(&mut kept, |a, b| {
            (&a.path, a.line, &a.fingerprint).cmp(&(&b.path, b.line, &b.fingerprint))
        });
    }
    kept
}

fn touches_any_file(index: &DiffIndex, finding: &CiFinding) -> bool {
    std::iter::once(finding.path.as_str())
        .chain(
            finding
                .other_locations
                .iter()
                .map(|location| location.path.as_str()),
        )
        .any(|path| index.touches_file(&index.key_for_root_relative(path)))
}

fn diff_index_keeps_finding(
    index: &DiffIndex,
    finding: &CiFinding,
    mode: DiffFilterMode,
    radius: u64,
) -> bool {
    // `finding.path` is analysis-root-relative; the index's keys live in the
    // diff's own namespace. Presentation prefixes are applied later, at render.
    let key = index.key_for_root_relative(&finding.path);
    match mode {
        DiffFilterMode::NoFilter => true,
        DiffFilterMode::File => index.touches_file(&key),
        DiffFilterMode::DiffContext => index.line_within_added_context(&key, finding.line, radius),
        DiffFilterMode::Added => index.line_is_added(&key, finding.line),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use fallow_output::CiLocation;

    #[test]
    fn bounded_diff_reader_accepts_exact_limit() {
        let loaded =
            load_diff_index_from_reader(Cursor::new(b"+++ b/a\n"), "test diff", 8, true).unwrap();
        assert_eq!(loaded.raw, "+++ b/a\n");
    }

    #[test]
    fn bounded_diff_reader_rejects_limit_plus_one() {
        let stand_down =
            load_diff_index_from_reader(Cursor::new(b"123456789"), "test diff", 8, true)
                .expect_err("a diff over the cap stands the filter down");
        assert_eq!(stand_down.reason, "oversize");
        assert!(
            stand_down.message.contains("reporting all findings"),
            "the recorded sentence must say the report widened: {}",
            stand_down.message
        );
    }

    #[test]
    fn bounded_diff_reader_rejects_invalid_utf8() {
        let stand_down =
            load_diff_index_from_reader(Cursor::new([0xff, 0xfe]), "test diff", 8, true)
                .expect_err("a non-UTF-8 diff stands the filter down");
        assert_eq!(stand_down.reason, "not-utf8");
    }

    /// A reader failure and a cap breach are different remedies, so they must
    /// not collapse into one token on the wire.
    #[test]
    fn a_missing_diff_file_stands_down_as_unreadable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("absent.diff");
        let stand_down = load_diff_index_from_file(&missing, "--diff-file absent.diff", true)
            .expect_err("a missing diff stands the filter down");
        assert_eq!(stand_down.reason, "unreadable");
    }

    #[test]
    fn bounded_diff_reader_parses_valid_unified_diff() {
        let text = "diff --git a/src/a.ts b/src/a.ts\n\
                    --- a/src/a.ts\n\
                    +++ b/src/a.ts\n\
                    @@ -0,0 +1,1 @@\n\
                    +export const a = 1;\n";
        let loaded =
            load_diff_index_from_reader(Cursor::new(text), "test diff", 1024, true).unwrap();
        assert_eq!(loaded.index.added_line_count(), 1);
    }

    #[test]
    fn an_empty_diff_applies_with_no_added_line() {
        for text in ["", " \n\n"] {
            let loaded =
                load_diff_index_from_reader(Cursor::new(text), "test diff", 32, true).unwrap();
            assert_eq!(loaded.index.added_line_count(), 0);
        }
    }

    #[test]
    fn text_that_is_not_a_diff_stands_down_as_unreadable() {
        let stand_down =
            load_diff_index_from_reader(Cursor::new(b"not a diff"), "test diff", 32, true)
                .expect_err("text without a file header stands the filter down");
        assert_eq!(stand_down.reason, "unreadable");
        assert!(
            stand_down.message.contains("reporting all findings"),
            "{}",
            stand_down.message
        );
    }

    /// The retained source label is what `shared_diff_source_label()` serves
    /// to name the diff that decided a filtering or demotion outcome
    /// (issue #2220).
    #[test]
    fn bounded_diff_reader_retains_the_source_label() {
        let text = "diff --git a/src/a.ts b/src/a.ts\n\
                    --- a/src/a.ts\n\
                    +++ b/src/a.ts\n\
                    @@ -0,0 +1,1 @@\n\
                    +export const a = 1;\n";
        let loaded =
            load_diff_index_from_reader(Cursor::new(text), "--diff-file pr.diff", 1024, true)
                .unwrap();
        assert_eq!(loaded.source_label, "--diff-file pr.diff");
    }

    #[test]
    fn filter_findings_from_path_handles_missing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("does-not-exist.diff");
        let finding = CiFinding {
            rule_id: "r".into(),
            description: "d".into(),
            severity: "minor".into(),
            path: "src/a.ts".into(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "abc".into(),
            audit: None,
        };
        let kept = filter_findings_from_path(
            vec![finding],
            &path,
            DiffFilterMode::Added,
            3,
            Granularity::Line,
        );
        assert_eq!(kept.len(), 1, "missing diff must fall through unfiltered");
    }

    #[test]
    fn summary_scope_parses_safe_defaults() {
        assert_eq!(SummaryScope::from_value("diff"), SummaryScope::Diff);
        assert_eq!(SummaryScope::from_value("all"), SummaryScope::All);
        assert_eq!(SummaryScope::from_value(" all "), SummaryScope::All);
        assert_eq!(SummaryScope::from_value(""), SummaryScope::All);
        assert_eq!(SummaryScope::from_value("typo"), SummaryScope::All);
    }

    #[test]
    fn summary_scope_all_keeps_project_level_findings_when_diff_misses_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diff_path = dir.path().join("pr.diff");
        std::fs::write(
            &diff_path,
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -0,0 +1,1 @@\n\
             +new line\n",
        )
        .expect("write");

        let project_level = CiFinding {
            rule_id: "fallow/unused-dependency-override".into(),
            description: "Override stale".into(),
            severity: "minor".into(),
            path: "package.json".into(),
            line: 42,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "override".into(),
            audit: None,
        };
        let source_level_in_diff = CiFinding {
            rule_id: "fallow/unused-export".into(),
            description: "Export unused".into(),
            severity: "minor".into(),
            path: "src/a.ts".into(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "in-diff".into(),
            audit: None,
        };
        let source_level_outside_diff = CiFinding {
            rule_id: "fallow/unused-export".into(),
            description: "Export unused".into(),
            severity: "minor".into(),
            path: "src/b.ts".into(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "out-diff".into(),
            audit: None,
        };
        let kept = summary_filter_with_scope(
            vec![
                project_level,
                source_level_in_diff,
                source_level_outside_diff,
            ],
            SummaryScope::All,
            |src| {
                filter_findings_from_path(
                    src,
                    &diff_path,
                    DiffFilterMode::Added,
                    3,
                    Granularity::Summary,
                )
            },
        );
        let fingerprints: Vec<&str> = kept.iter().map(|i| i.fingerprint.as_str()).collect();
        assert!(
            fingerprints.contains(&"override"),
            "project-level finding must survive missing-diff: {fingerprints:?}"
        );
        assert!(
            fingerprints.contains(&"in-diff"),
            "source-level finding inside diff must be kept: {fingerprints:?}"
        );
        assert!(
            !fingerprints.contains(&"out-diff"),
            "source-level finding outside diff must be dropped: {fingerprints:?}"
        );
    }

    #[test]
    fn summary_scope_diff_filters_project_level_findings_when_diff_misses_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diff_path = dir.path().join("pr.diff");
        std::fs::write(
            &diff_path,
            "diff --git a/src/a.ts b/src/a.ts\n\
             --- a/src/a.ts\n\
             +++ b/src/a.ts\n\
             @@ -0,0 +1,1 @@\n\
             +new line\n",
        )
        .expect("write");

        let project_level = CiFinding {
            rule_id: "fallow/unused-dependency".into(),
            description: "Dependency unused".into(),
            severity: "minor".into(),
            path: "package.json".into(),
            line: 12,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "dep".into(),
            audit: None,
        };
        let kept = summary_filter_with_scope(vec![project_level], SummaryScope::Diff, |src| {
            filter_findings_from_path(
                src,
                &diff_path,
                DiffFilterMode::Added,
                3,
                Granularity::Summary,
            )
        });
        assert!(
            kept.is_empty(),
            "diff scope must hide project-level findings outside the diff: {kept:?}"
        );
    }

    #[test]
    fn summary_scope_diff_keeps_project_level_findings_when_anchor_line_is_added() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diff_path = dir.path().join("pr.diff");
        std::fs::write(
            &diff_path,
            "diff --git a/package.json b/package.json\n\
             --- a/package.json\n\
             +++ b/package.json\n\
             @@ -11,1 +11,2 @@\n\
              \x20\"dependencies\": {\n\
             +  \"lodash\": \"^4.17.21\"\n",
        )
        .expect("write");

        let project_level = CiFinding {
            rule_id: "fallow/unused-dependency".into(),
            description: "Dependency unused".into(),
            severity: "minor".into(),
            path: "package.json".into(),
            line: 12,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "dep".into(),
            audit: None,
        };
        let kept = summary_filter_with_scope(vec![project_level], SummaryScope::Diff, |src| {
            filter_findings_from_path(
                src,
                &diff_path,
                DiffFilterMode::Added,
                3,
                Granularity::Summary,
            )
        });
        assert_eq!(kept.len(), 1, "changed package.json finding must remain");
        assert_eq!(kept[0].fingerprint, "dep");
    }

    #[test]
    fn summary_filter_preserves_path_line_fingerprint_sort_order() {
        let a = CiFinding {
            rule_id: "fallow/unused-export".into(),
            description: "a".into(),
            severity: "minor".into(),
            path: "src/a.ts".into(),
            line: 1,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "a".into(),
            audit: None,
        };
        let b = CiFinding {
            rule_id: "fallow/unused-dependency".into(),
            description: "b".into(),
            severity: "minor".into(),
            path: "package.json".into(),
            line: 5,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "b".into(),
            audit: None,
        };
        let kept = summary_filter_with_scope(vec![a, b], SummaryScope::All, |findings| findings);
        assert_eq!(kept[0].fingerprint, "b");
        assert_eq!(kept[1].fingerprint, "a");
    }

    /// A cycle whose anchored file is outside the diff, while the diff touches
    /// another member file away from its import (fallow-rs/fallow#4779).
    fn cycle_and_export_outside_the_added_lines() -> (DiffIndex, Vec<CiFinding>) {
        let diff = "\
diff --git a/src/utils.ts b/src/utils.ts
--- a/src/utils.ts
+++ b/src/utils.ts
@@ -40,0 +41,1 @@
+export const added = 1;
";
        let cycle = CiFinding {
            rule_id: "fallow/circular-dependency".into(),
            description: "Circular dependency: src/parse.ts -> src/utils.ts".into(),
            severity: "major".into(),
            path: "src/parse.ts".into(),
            line: 2,
            end_line: None,
            other_locations: vec![CiLocation {
                path: "src/utils.ts".into(),
                line: 1,
                end_line: 1,
            }],
            fingerprint: "cycle".into(),
            audit: None,
        };
        let export = CiFinding {
            rule_id: "fallow/unused-export".into(),
            description: "Export unused".into(),
            severity: "major".into(),
            path: "src/utils.ts".into(),
            line: 7,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "export".into(),
            audit: None,
        };
        (DiffIndex::from_unified_diff(diff), vec![cycle, export])
    }

    #[test]
    fn summary_keeps_a_cycle_when_the_diff_touches_a_member_file() {
        let (index, findings) = cycle_and_export_outside_the_added_lines();
        let kept = filter_findings_with_index(
            findings,
            &index,
            DiffFilterMode::Added,
            3,
            Granularity::Summary,
        );
        let fingerprints: Vec<&str> = kept.iter().map(|i| i.fingerprint.as_str()).collect();
        assert_eq!(fingerprints, ["cycle"], "the old export stays filtered");
        assert_eq!(kept[0].line, 2, "the anchored line does not move");
    }

    #[test]
    fn review_comments_keep_a_cycle_only_on_its_anchored_line() {
        let (index, findings) = cycle_and_export_outside_the_added_lines();
        let kept = filter_findings_with_index(
            findings,
            &index,
            DiffFilterMode::Added,
            3,
            Granularity::Line,
        );
        assert!(kept.is_empty(), "{kept:?}");
    }

    #[test]
    fn summary_without_a_diff_filter_keeps_every_finding() {
        let (index, findings) = cycle_and_export_outside_the_added_lines();
        let kept = filter_findings_with_index(
            findings,
            &index,
            DiffFilterMode::NoFilter,
            3,
            Granularity::Summary,
        );
        assert_eq!(kept.len(), 2, "{kept:?}");
    }

    #[test]
    fn summary_drops_a_cycle_when_the_diff_touches_no_member_file() {
        let (_, findings) = cycle_and_export_outside_the_added_lines();
        let index = DiffIndex::from_unified_diff(
            "diff --git a/src/index.ts b/src/index.ts\n--- a/src/index.ts\n+++ b/src/index.ts\n@@ -1,0 +2,1 @@\n+export {};\n",
        );
        let kept = filter_findings_with_index(
            findings,
            &index,
            DiffFilterMode::Added,
            3,
            Granularity::Summary,
        );
        assert!(kept.is_empty(), "{kept:?}");
    }

    #[test]
    fn range_overlaps_added_handles_single_line_range_at_added_line() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,1 +1,2 @@
 ctx
+new
";
        let index = DiffIndex::from_unified_diff(diff);
        assert!(index.range_overlaps_added("src/a.ts", 2, 2));
    }

    #[test]
    fn range_overlaps_added_range_starting_at_zero_collapses_to_one() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,1 +1,2 @@
 ctx
+new
";
        let index = DiffIndex::from_unified_diff(diff);
        assert!(!index.range_overlaps_added("src/a.ts", 0, 0));
        assert!(index.range_overlaps_added("src/a.ts", 0, 5));
    }

    #[test]
    fn rename_with_content_hunk_indexes_under_new_path() {
        let diff = "\
diff --git a/src/old.ts b/src/new.ts
similarity index 90%
rename from src/old.ts
rename to src/new.ts
--- a/src/old.ts
+++ b/src/new.ts
@@ -1,2 +1,3 @@
 keep
+added on rename
 still
";
        let index = DiffIndex::from_unified_diff(diff);
        assert!(index.touches_file("src/new.ts"));
        assert!(!index.touches_file("src/old.ts"));
        assert!(index.range_overlaps_added("src/new.ts", 1, 5));
        assert!(!index.range_overlaps_added("src/old.ts", 1, 5));
        assert_eq!(index.old_path_for("src/new.ts"), Some("src/old.ts"));
        assert_eq!(index.old_path_for("src/other.ts"), None);
    }

    #[test]
    fn unpaired_rename_from_does_not_bleed_into_next_file() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
rename from src/dropped-from.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,1 +1,1 @@
-old
+new
diff --git a/src/b.ts b/src/c.ts
rename from src/b.ts
rename to src/c.ts
";
        let index = DiffIndex::from_unified_diff(diff);
        assert_eq!(index.old_path_for("src/c.ts"), Some("src/b.ts"));
        assert_eq!(index.old_path_for("src/dropped-from.ts"), None);
        assert_eq!(index.old_path_for("src/a.ts"), None);
    }

    #[test]
    fn added_mode_keeps_only_added_lines() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,2 +1,3 @@
 old
+new
 ctx
";
        let index = DiffIndex::from_unified_diff(diff);
        let keep = CiFinding {
            rule_id: "r".into(),
            description: "d".into(),
            severity: "minor".into(),
            path: "src/a.ts".into(),
            line: 2,
            end_line: None,
            other_locations: Vec::new(),
            fingerprint: "a".into(),
            audit: None,
        };
        let drop = CiFinding {
            line: 3,
            ..keep.clone()
        };
        assert!(diff_index_keeps_finding(
            &index,
            &keep,
            DiffFilterMode::Added,
            3
        ));
        assert!(!diff_index_keeps_finding(
            &index,
            &drop,
            DiffFilterMode::Added,
            3
        ));
        assert!(diff_index_keeps_finding(
            &index,
            &drop,
            DiffFilterMode::DiffContext,
            3
        ));
        assert!(diff_index_keeps_finding(
            &index,
            &drop,
            DiffFilterMode::File,
            3
        ));
    }

    #[test]
    fn added_mode_anchors_range_finding_to_lowest_added_line_inside_range() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
--- a/src/a.ts
+++ b/src/a.ts
@@ -3,3 +3,5 @@
 context at three
+first added
 context at five
+second added
 context at seven
";
        let index = DiffIndex::from_unified_diff(diff);
        let ranged = CiFinding {
            rule_id: "fallow/code-duplication".into(),
            description: "clone".into(),
            severity: "minor".into(),
            path: "src/a.ts".into(),
            line: 3,
            end_line: Some(7),
            other_locations: Vec::new(),
            fingerprint: "range".into(),
            audit: None,
        };
        let outside = CiFinding {
            line: 8,
            end_line: Some(10),
            fingerprint: "outside".into(),
            ..ranged.clone()
        };

        let kept = filter_findings_with_index(
            vec![outside, ranged],
            &index,
            DiffFilterMode::Added,
            3,
            Granularity::Line,
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].fingerprint, "range");
        assert_eq!(kept[0].line, 4);
        assert_eq!(kept[0].end_line, Some(7));

        let comment = fallow_output::render_review_comment_for_group(
            &fallow_output::ReviewCommentRenderInput {
                provider: fallow_output::CiProvider::Gitlab,
                group: &[&kept[0]],
                gitlab_diff_refs: None,
                diff_index: Some(&index),
                path_prefix: "",
                include_guidance: false,
                suggestion_block: &|_, _| None,
                guidance_block: &|_| None,
                docs_url_for_rule: &|_| None,
            },
        );
        let fallow_output::ReviewComment::GitLab(comment) = comment else {
            panic!("expected GitLab comment");
        };
        assert_eq!(comment.position.new_line, 4);
    }
}
