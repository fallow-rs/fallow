//! Worktree-scoped gate and resolution history in the shared Impact store.

use super::{
    ActiveSuppression, AttributionInput, AuditVerdict, BLANKET_SUPPRESSION, ContainmentEvent,
    Deserialize, FileFrontier, FlatCloneFrontier, FlatFrontier, FxHashMap, FxHashSet, ID_SEP,
    ImpactCounts, ImpactStore, MAX_CONTAINMENT, PendingContainment, ResolutionEvent, Serialize,
    format_display_path,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct StoredResolution {
    #[serde(flatten)]
    pub(super) event: ResolutionEvent,
    /// `None` in a shared store before version 8, and after the worktree left
    /// the branch of the resolution. A later move cannot take back such a credit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree: Option<String>,
}

impl ImpactStore {
    /// Record the `branch` of `worktree`. After a switch, drop the state that
    /// describes the other branch. A finding or a failed gate that is absent on
    /// this branch is not resolved, and a finding of this branch is not the move
    /// of an earlier resolution.
    pub(super) fn reconcile_branch(&mut self, worktree: &str, branch: Option<String>) {
        let Some(branch) = branch else {
            return;
        };
        let prior = self.last_branch_by_worktree.get(worktree);
        let switched = prior.is_some_and(|prior| *prior != branch);
        self.last_branch_by_worktree
            .insert(worktree.to_owned(), branch);
        if switched {
            self.frontier.remove(worktree);
            self.clone_frontier.remove(worktree);
            self.pending_by_worktree.remove(worktree);
            for resolution in &mut self.recent_resolved {
                if resolution.worktree.as_deref() == Some(worktree) {
                    resolution.worktree = None;
                }
            }
        }
        self.forget_branches_without_state(worktree);
    }

    /// Keep the branch of `active` and of each worktree that a switch can
    /// still reset. A removed worktree does not stay in the store forever.
    fn forget_branches_without_state(&mut self, active: &str) {
        let mut branches = std::mem::take(&mut self.last_branch_by_worktree);
        branches.retain(|key, _| {
            key == active
                || self.frontier.contains_key(key)
                || self.clone_frontier.contains_key(key)
                || self.pending_by_worktree.contains_key(key)
                || self
                    .recent_resolved
                    .iter()
                    .any(|resolution| resolution.worktree.as_deref() == Some(key))
        });
        self.last_branch_by_worktree = branches;
    }

    pub(super) fn containment_count(&self) -> usize {
        self.archived_containment_count
            .saturating_add(self.containment.len())
    }

    pub(super) fn record_gate(
        &mut self,
        worktree: &str,
        verdict: AuditVerdict,
        git_sha: Option<&str>,
        timestamp: &str,
        counts: &ImpactCounts,
    ) {
        if verdict == AuditVerdict::Fail {
            self.pending_by_worktree
                .entry(worktree.to_owned())
                .or_insert_with(|| PendingContainment {
                    blocked_at: timestamp.to_owned(),
                    git_sha: git_sha.map(ToOwned::to_owned),
                    blocked_counts: counts.clone(),
                });
            self.bound_pending_gates(worktree);
            return;
        }
        let Some(pending) = self.pending_by_worktree.remove(worktree) else {
            return;
        };
        self.containment.push(ContainmentEvent {
            blocked_at: pending.blocked_at,
            cleared_at: timestamp.to_owned(),
            git_sha: pending.git_sha,
            blocked_counts: pending.blocked_counts,
        });
        let overflow = self.containment.len().saturating_sub(MAX_CONTAINMENT);
        self.containment.drain(..overflow);
        self.archived_containment_count = self.archived_containment_count.saturating_add(overflow);
    }
    fn bound_pending_gates(&mut self, active: &str) {
        let overflow = self
            .pending_by_worktree
            .len()
            .saturating_sub(MAX_CONTAINMENT);
        if overflow == 0 {
            return;
        }
        // A removed worktree never sends a passing gate. Keep the active
        // failure and the newest other failures, breaking timestamp ties by key.
        let mut by_age: Vec<_> = self
            .pending_by_worktree
            .iter()
            .filter(|(key, _)| key.as_str() != active)
            .map(|(key, pending)| (&pending.blocked_at, key))
            .collect();
        by_age.sort_unstable();
        let expired: Vec<_> = by_age
            .into_iter()
            .take(overflow)
            .map(|(_, key)| key.clone())
            .collect();
        for key in expired {
            self.pending_by_worktree.remove(&key);
        }
    }
}

/// The kind that a valid suppression covers, or [`BLANKET_SUPPRESSION`].
pub(super) fn suppression_key(suppression: &ActiveSuppression) -> Option<String> {
    if suppression.range_problem.is_some() || !suppression.kind_known {
        return None;
    }
    let kind = suppression.kind.as_deref();
    Some(kind.unwrap_or(BLANKET_SUPPRESSION).to_owned())
}

/// Store the suppressions of each tracked clone file that the frontier does
/// not hold. A clone group can name a file outside the changed files. Without
/// this entry, an old suppression in that file looks new in a later run.
pub(super) fn remember_partner_suppressions(
    frontier: &mut FlatFrontier,
    clone_frontier: &FlatCloneFrontier,
    input: &AttributionInput<'_>,
) {
    let partners: FxHashSet<&str> = clone_frontier
        .values()
        .flatten()
        .map(String::as_str)
        .filter(|path| !frontier.contains_key(*path))
        .collect();
    if partners.is_empty() {
        return;
    }
    let mut found: FxHashMap<String, FileFrontier> = FxHashMap::default();
    for suppression in input.suppressions {
        let path = format_display_path(&suppression.path, input.root);
        if partners.contains(path.as_str())
            && let Some(key) = suppression_key(suppression)
        {
            found.entry(path).or_default().suppressions.push(key);
        }
    }
    for file in found.values_mut() {
        file.suppressions.sort_unstable();
        file.suppressions.dedup();
    }
    frontier.extend(found);
}

/// The suppression kinds in `rel` that the prior run did not see.
pub(super) fn new_suppression_kinds(
    frontier: &FlatFrontier,
    current_supps: &FxHashMap<String, FxHashSet<String>>,
    rel: &str,
) -> FxHashSet<String> {
    let mut kinds = current_supps.get(rel).cloned().unwrap_or_default();
    for prior in frontier.get(rel).iter().flat_map(|f| &f.suppressions) {
        kinds.remove(prior);
    }
    kinds
}

pub(super) fn consume_appearance(counts: &mut FxHashMap<String, usize>, key: &str) -> bool {
    let Some(count) = counts.get_mut(key) else {
        return false;
    };
    *count -= 1;
    if *count == 0 {
        counts.remove(key);
    }
    true
}

pub(super) fn uncredit_cross_run_moves(
    store: &mut ImpactStore,
    worktree: &str,
    appearances: &mut FxHashMap<String, usize>,
    prior_history_len: usize,
) {
    // Same-run moves get first claim. Match the remaining appearances to the
    // most recent earlier resolutions in this tree.
    for index in (0..prior_history_len).rev() {
        if appearances.is_empty() {
            break;
        }
        let stored = &store.recent_resolved[index];
        if stored.worktree.as_deref() == Some(worktree)
            && let Some(symbol) = &stored.event.symbol
            && consume_appearance(
                appearances,
                &format!("{}{ID_SEP}{symbol}", stored.event.kind),
            )
        {
            store.recent_resolved.remove(index);
            store.resolved_total = store.resolved_total.saturating_sub(1);
        }
    }
}
