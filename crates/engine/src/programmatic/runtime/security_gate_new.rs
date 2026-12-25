//! The diff of `fallow security --gate new` (issue #886).
//!
//! The gate keeps only the candidates on the changed lines and drives a
//! dedicated exit code.

use fallow_output::{DiffIndex, ProgrammaticError, RequestName};
use std::path::Path;

use fallow_types::results::AnalysisResults;

use super::input_error;
use super::{PreparedSecurity, SecurityGateMode};

const NEEDS_DIFF_SOURCE: &str = "fallow security --gate requires a diff source: \
     --changed-since <ref>, --diff-file <path>, or --diff-stdin.";

/// The diff that `--gate new` keeps findings against.
pub(super) enum GateNewDiff<'a> {
    /// The process-wide diff of `--diff-file` or `--diff-stdin`.
    Shared(&'a DiffIndex),
    /// The diff of `--changed-since`, computed for this run. Boxed, because
    /// the index is much larger than the reference of `Shared`.
    Owned(Box<DiffIndex>),
}

impl GateNewDiff<'_> {
    fn index(&self) -> &DiffIndex {
        match self {
            Self::Shared(index) => index,
            Self::Owned(index) => index,
        }
    }
}

/// Get the diff of `--gate new` before the analysis and the scope filter run.
///
/// The gate requires a diff source. A diff it cannot compute is an input error
/// (exit 2), never a green gate, because a silent miss defeats a security gate.
/// The diff resolves first, so a ref that git cannot resolve stops the run
/// before `--changed-since` falls back to the whole project. That fallback
/// warns that the report covers the whole project, and a gate run produces no
/// report (issue #4431).
pub(super) fn resolve<'a>(
    opts: &PreparedSecurity<'a>,
) -> Result<Option<GateNewDiff<'a>>, ProgrammaticError> {
    if !matches!(opts.options.gate, Some(SecurityGateMode::New)) {
        return Ok(None);
    }
    if let Some(shared) = opts.diff {
        return Ok(Some(GateNewDiff::Shared(shared)));
    }
    let Some(git_ref) = opts.changed_since else {
        return Err(missing_diff_error(opts));
    };
    match crate::changed_files::try_get_changed_diff(opts.root(), git_ref) {
        Ok(text) => Ok(Some(GateNewDiff::Owned(Box::new(
            DiffIndex::from_unified_diff(&text),
        )))),
        Err(err) => Err(input_error(format!(
            "fallow security --gate could not compute the diff for '{git_ref}': {}",
            err.describe()
        ))),
    }
}

/// Why the gate has no diff: the call gave none, or the given one did not
/// apply. The failed run has no report with `request_outcomes`, so the error
/// carries the source and the reason. The message of that outcome does not fit
/// here, because it says that the run reports all findings.
fn missing_diff_error(opts: &PreparedSecurity<'_>) -> ProgrammaticError {
    let requests = opts.host.request_outcomes();
    let diff = requests
        .as_ref()
        .and_then(|requests| requests.get(RequestName::DiffFilter));
    match diff.and_then(|diff| Some((&diff.requested, diff.reason.as_deref()?))) {
        Some((source, reason)) => input_error(format!(
            "fallow security --gate new cannot use the diff of {source} ({reason}). Check that \
             the file exists and is the complete output of plain `git diff`, run from the \
             repository root."
        )),
        None => input_error(NEEDS_DIFF_SOURCE),
    }
}

/// Keep only the candidates that are new on the changed lines of `diff`.
///
/// `resolve` returns a diff for each `--gate new` run. The `None` arm is a
/// fail-closed guard: a gate without a diff exits 2 and never passes.
pub(super) fn retain(
    opts: &PreparedSecurity<'_>,
    results: &mut AnalysisResults,
    diff: Option<GateNewDiff<'_>>,
) -> Result<(), ProgrammaticError> {
    let Some(diff) = diff else {
        return Err(input_error(NEEDS_DIFF_SOURCE));
    };
    retain_gate_new(results, diff.index(), opts.root());
    Ok(())
}
/// Strict gate predicate for `fallow security --gate new` (issue #886): retain a
/// security finding ONLY when the change INTRODUCED it, not merely when it lives
/// in a changed file.
///
/// This is deliberately STRICTER than the advisory `filter_results_by_diff`: a
/// CI gate that fails on "a pre-existing sink in a file the PR happened to touch"
/// is a flapping gate, so this drops the two file-level / pass-through conditions
/// the advisory display keeps:
/// - the `SecretSource && touches_file` FILE-level exception (advisory keeps it so
///   you SEE a leak when you edit the secret-reading file; in a gate it fires on
///   an untouched sink the moment any env-config file is touched). The gate
///   keeps a `SecretSource` hop only when a secret read of the hop
///   (`secret_reads`, or the hop line) is on an added line, and
/// - the `Intermediate` / `ClientBoundary` pass-through hop lines of a taint
///   trace (editing an unrelated line in a transit module is not new exposure).
///
/// A `client-server-leak` trace is different: each non-terminal hop line is the
/// import of the next module. An added import on an `Intermediate` hop joins
/// the client cone to the secret reader or the server-only module, so the gate
/// keeps the candidate when that hop line is on an added line (issue #5024).
/// The gate has no base graph, so an edit of an import line that already
/// existed also keeps the candidate. The finding keeps its anchor on the
/// client boundary, so its `finding_id` and suppression position stay the same.
///
/// It KEEPS the sink anchor on an added line (a genuinely new sink) AND an
/// `UntrustedSource` / `ModuleSource` / `Sink` trace hop on an added line (a
/// change that wires a new untrusted source INTO an existing sink is real new
/// exposure that anchor-line-only would miss; `ModuleSource` covers the
/// module-level cross-module source node, the role the arg-vs-module split
/// (#1093) renamed it to, so wiring a source-module import on an added line
/// still trips the gate). A secret read on an added line is new exposure in the
/// same way: it fails the gate also when the module already existed (issue
/// #4881). Unfilterable paths (outside `root`) are RETAINED
/// (`line_in_diff` returns `true` for them): a candidate the gate cannot prove is
/// old fails conservatively, the safe direction for a security gate.
pub fn retain_gate_new(
    results: &mut fallow_types::results::AnalysisResults,
    diff_index: &DiffIndex,
    root: &Path,
) {
    use fallow_types::results::TraceHopRole;

    let line_in_diff = |path: &Path, line: u32| -> bool {
        match diff_index.key_for(path, root) {
            Some(p) => diff_index
                .added_lines_in(&p)
                .is_some_and(|set| set.contains(&u64::from(line))),
            None => true,
        }
    };
    let taint_hop_added = |path: &Path, line: u32, role: TraceHopRole| -> bool {
        matches!(
            role,
            TraceHopRole::UntrustedSource | TraceHopRole::ModuleSource | TraceHopRole::Sink
        ) && line_in_diff(path, line)
    };
    let secret_read_added = |hop: &fallow_types::results::TraceHop| -> bool {
        hop.role == TraceHopRole::SecretSource
            && (line_in_diff(&hop.path, hop.line)
                || hop
                    .secret_reads
                    .iter()
                    .any(|read| line_in_diff(&hop.path, read.line)))
    };

    let leak_edge_added = |f: &fallow_types::results::SecurityFinding| -> bool {
        f.kind == fallow_types::results::SecurityFindingKind::ClientServerLeak
            && f.trace.iter().any(|hop| {
                hop.role == TraceHopRole::Intermediate && line_in_diff(&hop.path, hop.line)
            })
    };

    results.security_findings.retain(|f| {
        line_in_diff(&f.path, f.line)
            || leak_edge_added(f)
            || f.trace
                .iter()
                .any(|hop| taint_hop_added(&hop.path, hop.line, hop.role) || secret_read_added(hop))
            || f.reachability.as_ref().is_some_and(|reachability| {
                reachability
                    .untrusted_source_trace
                    .iter()
                    .any(|hop| taint_hop_added(&hop.path, hop.line, hop.role))
            })
    });
    results
        .security_unresolved_callee_diagnostics
        .retain(|d| line_in_diff(&d.path, d.line));
}
