//! Limits on the `safe_to_delete` verdict of `coverage analyze --cloud`. The
//! verdict needs a runtime zero that describes this local function, and no
//! cloud row near it that reports a call or an unknown state.

use std::path::Path;

use fallow_output::{RuntimeCoverageConfidence, RuntimeCoverageMessage, RuntimeCoverageVerdict};
use rustc_hash::{FxHashMap, FxHashSet};

use super::analyze::{
    StaticFunctionInfo, StaticIndex, local_path_candidates, normalize_runtime_path, path_file_name,
};
use super::cloud_client::{CloudRuntimeContext, CloudRuntimeFunction, CloudTrackingState};
use super::cloud_join::{history_u64, name_key};

pub(super) type CloudDecision = (
    RuntimeCoverageVerdict,
    RuntimeCoverageConfidence,
    Option<u64>,
);

/// How far the cloud evidence limits a cold-code verdict, weakest limit first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DeleteCap {
    Open,
    /// Nothing proves that the zero describes this function, or that the
    /// evidence is complete enough to act on.
    Unproven,
    /// A row for this function, or near it, reports a call or an unknown state.
    Contradicted,
}

impl DeleteCap {
    pub(super) fn apply(self, decision: CloudDecision) -> CloudDecision {
        use RuntimeCoverageVerdict::{ReviewRequired, SafeToDelete};
        let (verdict, confidence, invocations) = decision;
        match (self, verdict) {
            (Self::Unproven, SafeToDelete) => (
                ReviewRequired,
                RuntimeCoverageConfidence::Medium,
                invocations,
            ),
            (Self::Contradicted, SafeToDelete | ReviewRequired) => (
                ReviewRequired,
                confidence.cap_at(RuntimeCoverageConfidence::Low),
                invocations,
            ),
            _ => decision,
        }
    }
}

/// The warning for findings that the evidence limits, and not an incomplete
/// join, keep from `safe_to_delete`.
pub(super) fn capped_warning(capped_findings: usize) -> Option<RuntimeCoverageMessage> {
    (capped_findings > 0).then(|| RuntimeCoverageMessage {
        code: "cloud_delete_verdict_capped".to_owned(),
        message: format!(
            "{capped_findings} finding(s) are review_required instead of safe_to_delete. The cloud evidence is not sufficient to delete these functions. It can be non-actionable, or it can report a call near the function. The match with the local function can also be uncertain. Run the analysis on the deployed commit, or check the path prefix of the runtime paths."
        ),
    })
}

/// A function name of one repo-relative file, as [`name_key`] gives it.
type NameInFile<'a> = (&'a str, &'a str);

/// The cloud rows of one answer, indexed for the limits on `safe_to_delete`.
pub(super) struct CloudEvidence<'a> {
    index: &'a StaticIndex,
    /// The limit that the answer sets on each of its functions.
    answer: DeleteCap,
    /// Names and lines of the rows that report a call or an unknown state, and
    /// that joined no local function or have an unproven path. The first field
    /// is a repo-relative path.
    reported_names: FxHashSet<NameInFile<'a>>,
    reported_lines: FxHashSet<(&'a str, u32)>,
    /// The same for a row that can come from each file with its file name. The
    /// first field is that file name.
    reported_names_by_file_name: FxHashSet<NameInFile<'a>>,
    reported_lines_by_file_name: FxHashSet<(&'a str, u32)>,
    /// First and last line of each cloud row and of each local function.
    cloud_spans: FxHashMap<NameInFile<'a>, FxHashSet<(u32, Option<u32>)>>,
    local_spans: FxHashMap<NameInFile<'a>, FxHashSet<(u32, Option<u32>)>>,
}

impl<'a> CloudEvidence<'a> {
    /// `omitted` holds the rows that joined no local function.
    pub(super) fn new(
        snapshot: &'a CloudRuntimeContext,
        index: &'a StaticIndex,
        omitted: &[&'a CloudRuntimeFunction],
    ) -> Self {
        let mut evidence = Self {
            index,
            answer: answer_cap(snapshot),
            reported_names: FxHashSet::default(),
            reported_lines: FxHashSet::default(),
            reported_names_by_file_name: FxHashSet::default(),
            reported_lines_by_file_name: FxHashSet::default(),
            cloud_spans: FxHashMap::default(),
            local_spans: FxHashMap::default(),
        };
        for &row in omitted.iter().filter(|row| reports_call_or_unknown(row)) {
            evidence.record_report(row);
        }
        // A row with an unproven path can belong to another file than the one
        // that it joined.
        for row in &snapshot.functions {
            if reports_call_or_unknown(row) && !local_path_candidates(row, index).proven {
                evidence.record_report(row);
            }
        }
        for row in &snapshot.functions {
            if let [path] = local_path_candidates(row, index).paths[..]
                && let Some(line) = row.start_line.or(row.line_number)
            {
                evidence
                    .cloud_spans
                    .entry((path, name_key(&row.function_name)))
                    .or_default()
                    .insert((line, row.end_line));
            }
        }
        for ((path, name, line), info) in &index.by_key {
            let key = (path.as_str(), name_key(name));
            if evidence.cloud_spans.contains_key(&key) {
                evidence
                    .local_spans
                    .entry(key)
                    .or_default()
                    .insert((*line, Some(last_line(info))));
            }
        }
        evidence
    }

    /// Record a row that reports a call or an unknown state for each local file
    /// that can have sent it.
    ///
    /// The prefix of a runtime path can stand for any folder of the repository:
    /// `/app/src/index.ts` can be `packages/shared/src/index.ts`. Without a
    /// `repo_path`, only the file name is certain. A `repo_path` has no runtime
    /// prefix, so it differs from the local path only by leading folders.
    fn record_report(&mut self, row: &'a CloudRuntimeFunction) {
        let name = name_key(&row.function_name);
        let line = row.start_line.or(row.line_number);
        let candidates = local_path_candidates(row, self.index);
        let mut paths = candidates.paths;
        if !candidates.proven {
            let repo_path = row.repo_path.as_deref().unwrap_or_default();
            let repo_path = normalize_runtime_path(Path::new(repo_path));
            if repo_path.is_empty() {
                let runtime_path = normalize_runtime_path(Path::new(&row.file_path));
                if let Some((file_name, _)) = files_with_name_of(self.index, &runtime_path) {
                    self.reported_names_by_file_name.insert((file_name, name));
                    self.reported_lines_by_file_name
                        .extend(line.map(|line| (file_name, line)));
                }
                return;
            }
            let (_, same_file_name) =
                files_with_name_of(self.index, &repo_path).unwrap_or_default();
            paths.extend(same_file_name.iter().map(String::as_str).filter(|path| {
                ends_with_path(path, &repo_path) || ends_with_path(&repo_path, path)
            }));
        }
        for path in paths {
            self.reported_names.insert((path, name));
            self.reported_lines.extend(line.map(|line| (path, line)));
        }
    }

    fn name_is_reported(&self, (path, name): NameInFile<'_>) -> bool {
        self.reported_names.contains(&(path, name))
            || self
                .reported_names_by_file_name
                .contains(&(path_file_name(path), name))
    }

    fn line_is_reported(&self, path: &str, line: u32) -> bool {
        self.reported_lines.contains(&(path, line))
            || self
                .reported_lines_by_file_name
                .contains(&(path_file_name(path), line))
    }

    /// The limit on the verdict of `local`, which the cloud `rows` joined.
    pub(super) fn cap(
        &self,
        local: &StaticFunctionInfo,
        rows: &[&CloudRuntimeFunction],
    ) -> DeleteCap {
        let path = local.path.to_string_lossy();
        let key = (&*path, name_key(&local.name));
        let contradicted = self.name_is_reported(key)
            || self.line_is_reported(&path, local.start_line)
            || rows.iter().any(|row| {
                has_unknown_state(row)
                    || row
                        .start_line
                        .or(row.line_number)
                        .is_some_and(|line| self.line_is_reported(&path, line))
            });
        if contradicted {
            return DeleteCap::Contradicted;
        }
        let path_is_proven = rows.iter().all(|row| {
            let candidates = local_path_candidates(row, self.index);
            candidates.proven && candidates.paths == [&*path]
        });
        if path_is_proven && self.name_is_proven(key, rows) {
            self.answer
        } else {
            DeleteCap::Unproven
        }
    }

    /// Whether the name and the lines of `rows` can mean only one function.
    ///
    /// When the checkout and the deployment differ by a few lines, the row of
    /// one `render` can sit exactly on another `render` of the same file. The
    /// same number of functions at the same lines excludes such a shift.
    fn name_is_proven(&self, key: NameInFile<'_>, rows: &[&CloudRuntimeFunction]) -> bool {
        let local = self.local_spans.get(&key);
        let same_name = rows.iter().all(|row| name_key(&row.function_name) == key.1);
        (same_name && local.is_none_or(|spans| spans.len() <= 1))
            || (local.is_some() && local == self.cloud_spans.get(&key))
    }
}

/// Whether the cloud evidence is enough to act on. The cloud sends a `verdict`
/// only for evidence that is not enough, so each value blocks an action. An
/// older cloud sends neither field, and then one tracked function is enough.
pub(super) fn cloud_is_actionable(snapshot: &CloudRuntimeContext) -> bool {
    snapshot.verdict.is_none()
        && snapshot
            .actionable
            .unwrap_or(snapshot.summary.functions_tracked > 0)
}

/// The limit that the header of a cloud answer sets on each verdict.
fn answer_cap(snapshot: &CloudRuntimeContext) -> DeleteCap {
    if cloud_is_actionable(snapshot) && !snapshot.confidence_cap_blocks_delete() {
        DeleteCap::Open
    } else {
        DeleteCap::Unproven
    }
}

/// The file name of a normalized `path`, with each local file that has it.
fn files_with_name_of<'a>(index: &'a StaticIndex, path: &str) -> Option<(&'a str, &'a [String])> {
    let (file_name, paths) = index
        .paths_by_file_name
        .get_key_value(path_file_name(path))?;
    Some((file_name, paths))
}

/// Whether `path` is `end`, or ends with it on a folder boundary.
fn ends_with_path(path: &str, end: &str) -> bool {
    path.strip_suffix(end)
        .is_some_and(|folder| folder.is_empty() || folder.ends_with('/'))
}

fn has_unknown_state(row: &CloudRuntimeFunction) -> bool {
    row.tracking_state == CloudTrackingState::Unknown
        || row.period_tracking_state == Some(CloudTrackingState::Unknown)
}

fn reports_call_or_unknown(row: &CloudRuntimeFunction) -> bool {
    has_unknown_state(row)
        || row.tracking_state == CloudTrackingState::Called
        || row.period_tracking_state == Some(CloudTrackingState::Called)
        || row.hit_count.is_some_and(|hits| hits > 0)
        || history_u64(row, "deployments_called").is_some_and(|count| count > 0)
}

/// The last source line of a local function, as the cloud counts it. An entry
/// of the complexity pass has an `end_line` one past it.
fn last_line(info: &StaticFunctionInfo) -> u32 {
    info.cost.map_or(info.end_line, |cost| {
        info.start_line + cost.line_count.saturating_sub(1)
    })
}
