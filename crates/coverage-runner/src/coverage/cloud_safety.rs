//! Limits on the `safe_to_delete` verdict of `coverage analyze --cloud`. The
//! verdict needs a runtime zero that describes this local function, and no
//! cloud row near it that reports a call or an unknown state.

use fallow_output::{RuntimeCoverageConfidence, RuntimeCoverageMessage, RuntimeCoverageVerdict};
use rustc_hash::{FxHashMap, FxHashSet};

use super::analyze::{StaticFunctionInfo, StaticIndex, cloud_is_actionable, local_path_candidates};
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
            "{capped_findings} finding(s) are review_required instead of safe_to_delete. The cloud evidence is not actionable, reports a call or an unknown state near the function, or does not prove that it describes the local function. Run the analysis on the deployed commit, or check the path prefix of the runtime paths."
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
    /// Names and lines of the rows that report a call or an unknown state but
    /// joined no local function.
    omitted_names: FxHashSet<NameInFile<'a>>,
    omitted_lines: FxHashSet<(&'a str, u32)>,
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
            omitted_names: FxHashSet::default(),
            omitted_lines: FxHashSet::default(),
            cloud_spans: FxHashMap::default(),
            local_spans: FxHashMap::default(),
        };
        for &row in omitted.iter().filter(|row| reports_call_or_unknown(row)) {
            // A tied path can be any of its candidates.
            for path in local_path_candidates(row, index).paths {
                evidence
                    .omitted_names
                    .insert((path, name_key(&row.function_name)));
                if let Some(line) = row.start_line.or(row.line_number) {
                    evidence.omitted_lines.insert((path, line));
                }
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

    /// The limit on the verdict of `local`, which the cloud `rows` joined.
    pub(super) fn cap(
        &self,
        local: &StaticFunctionInfo,
        rows: &[&CloudRuntimeFunction],
    ) -> DeleteCap {
        let path = local.path.to_string_lossy();
        let key = (&*path, name_key(&local.name));
        let contradicted = self.omitted_names.contains(&key)
            || self.omitted_lines.contains(&(&*path, local.start_line))
            || rows.iter().any(|row| {
                has_unknown_state(row)
                    || row
                        .start_line
                        .or(row.line_number)
                        .is_some_and(|line| self.omitted_lines.contains(&(&*path, line)))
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

/// The limit that the header of a cloud answer sets on each verdict.
fn answer_cap(snapshot: &CloudRuntimeContext) -> DeleteCap {
    if cloud_is_actionable(snapshot) && !snapshot.confidence_cap_blocks_delete() {
        DeleteCap::Open
    } else {
        DeleteCap::Unproven
    }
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
