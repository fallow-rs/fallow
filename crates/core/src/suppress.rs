use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use fallow_config::{ResolvedConfig, RulesConfig, Severity};
use rustc_hash::{FxHashMap, FxHashSet};

pub use fallow_types::suppress::{
    PolicyRuleSuppression, Rule, Suppression, UnknownSuppressionKind, finding_kind_to_kebab,
    is_file_suppressed, is_suppressed,
};
use fallow_types::suppress::{RangeMarkerProblem, RangeMarkerProblemKind, SuppressionScope};

pub use fallow_extract::suppress::parse_suppressions_from_source;

use crate::discover::FileId;
use crate::extract::ModuleInfo;
use crate::graph::ModuleGraph;
use crate::results::{
    ActiveSuppression, StaleSuppression, SuppressedSemanticCandidate, SuppressedSemanticGroup,
    SuppressionOrigin,
};

/// Suppression context that tracks which suppressions are consumed by detectors.
///
/// Wraps the per-file suppression map and records, via `AtomicBool` flags,
/// which suppression entries actually matched an issue during detection.
/// After all detectors run, `find_stale()` returns unmatched suppressions.
///
/// Uses `AtomicBool` (not `Cell<bool>`) so the context can be shared
/// across threads if detectors ever use `rayon` internally.
pub struct SuppressionContext<'a> {
    by_file: FxHashMap<FileId, &'a [Suppression]>,
    used: FxHashMap<FileId, Vec<AtomicBool>>,
    /// Suppression entries consumed by at least one non-refinable detector (or
    /// by a refinable detector whose rule is disabled). Such entries are
    /// permanently needed and never re-evaluated by type-aware refinement.
    non_refinable_used: FxHashMap<FileId, Vec<AtomicBool>>,
    /// Refinable syntactic candidates suppressed by each `(file_id, index)`
    /// entry, grouped so type-aware refinement only marks a marker stale when
    /// every suppressed candidate under it is refuted.
    refinable_suppressed: Mutex<FxHashMap<(FileId, usize), Vec<SuppressedSemanticCandidate>>>,
    /// Whether `suppress_refinable_candidate` should capture suppressed
    /// candidates for a subsequent type-aware stale-suppression pass.
    collect_refinable: bool,
    /// Suppression tokens that did not parse to any known `Rule`.
    /// Emitted as `StaleSuppression` with `kind_known: false` in `find_stale`.
    /// See issue #449.
    unknown_kinds: FxHashMap<FileId, &'a [UnknownSuppressionKind]>,
    /// Range markers with a problem. Listed by the suppression inventory
    /// only: clone detection reports them.
    range_problems: FxHashMap<FileId, &'a [RangeMarkerProblem]>,
    /// The issue kinds that a detector asked about on the target line of a
    /// next-line marker that names another kind, by file and marker index.
    /// A stale marker names these kinds in its message (issue #5164).
    other_kinds_on_line: Mutex<FxHashMap<(FileId, usize), Vec<Rule>>>,
}

fn empty_flags(by_file: &FxHashMap<FileId, &[Suppression]>) -> FxHashMap<FileId, Vec<AtomicBool>> {
    by_file
        .iter()
        .map(|(&fid, supps)| {
            (
                fid,
                std::iter::repeat_with(|| AtomicBool::new(false))
                    .take(supps.len())
                    .collect(),
            )
        })
        .collect()
}

impl<'a> SuppressionContext<'a> {
    /// Build a suppression context from parsed modules.
    pub(crate) fn new(modules: &'a [ModuleInfo]) -> Self {
        let by_file: FxHashMap<FileId, &[Suppression]> = modules
            .iter()
            .filter(|m| !m.suppressions.is_empty())
            .map(|m| (m.file_id, m.suppressions.as_slice()))
            .collect();

        let used = empty_flags(&by_file);
        let non_refinable_used = empty_flags(&by_file);

        let unknown_kinds: FxHashMap<FileId, &[UnknownSuppressionKind]> = modules
            .iter()
            .filter(|m| !m.unknown_suppression_kinds().is_empty())
            .map(|m| (m.file_id, m.unknown_suppression_kinds()))
            .collect();

        let range_problems: FxHashMap<FileId, &[RangeMarkerProblem]> = modules
            .iter()
            .filter(|m| !m.range_marker_problems().is_empty())
            .map(|m| (m.file_id, m.range_marker_problems()))
            .collect();

        Self {
            by_file,
            used,
            non_refinable_used,
            refinable_suppressed: Mutex::default(),
            collect_refinable: false,
            unknown_kinds,
            range_problems,
            other_kinds_on_line: Mutex::default(),
        }
    }

    /// Enable or disable capture of suppressed refinable candidates.
    #[must_use]
    pub(crate) const fn with_refinable_capture(mut self, enabled: bool) -> Self {
        self.collect_refinable = enabled;
        self
    }

    /// Build a suppression context from a pre-built map (for testing).
    #[cfg(test)]
    pub(crate) fn from_map(by_file: FxHashMap<FileId, &'a [Suppression]>) -> Self {
        let used = empty_flags(&by_file);
        let non_refinable_used = empty_flags(&by_file);
        Self {
            by_file,
            used,
            non_refinable_used,
            refinable_suppressed: Mutex::default(),
            collect_refinable: true,
            unknown_kinds: FxHashMap::default(),
            range_problems: FxHashMap::default(),
            other_kinds_on_line: Mutex::default(),
        }
    }

    /// Build an empty suppression context, which suppresses nothing.
    pub(crate) fn empty() -> Self {
        Self {
            by_file: FxHashMap::default(),
            used: FxHashMap::default(),
            non_refinable_used: FxHashMap::default(),
            refinable_suppressed: Mutex::default(),
            collect_refinable: false,
            unknown_kinds: FxHashMap::default(),
            range_problems: FxHashMap::default(),
            other_kinds_on_line: Mutex::default(),
        }
    }

    /// Check if a specific issue at a given line should be suppressed,
    /// and mark the matching suppression as consumed.
    #[must_use]
    pub(crate) fn is_suppressed(&self, file_id: FileId, line: u32, kind: Rule) -> bool {
        self.check_line(file_id, line, kind, true)
    }

    /// Like [`Self::is_suppressed`], for a second kind that a detector also
    /// accepts for compatibility. The stale-marker message does not name this
    /// kind, because the detector reports the finding under its first kind.
    #[must_use]
    pub(crate) fn is_suppressed_by_compat_kind(
        &self,
        file_id: FileId,
        line: u32,
        kind: Rule,
    ) -> bool {
        self.check_line(file_id, line, kind, false)
    }

    /// Check whether a type-aware refinable finding at `line` is suppressed by
    /// `kind` (or optional `compat_kind`), marking the matching entry consumed
    /// and recording `make_candidate()` for post-refinement stale detection.
    #[must_use]
    pub(crate) fn suppress_refinable_candidate(
        &self,
        file_id: FileId,
        line: u32,
        kind: Rule,
        compat_kind: Option<Rule>,
        make_candidate: impl FnOnce() -> SuppressedSemanticCandidate,
    ) -> bool {
        let Some(supps) = self.by_file.get(&file_id) else {
            return false;
        };
        let Some(used) = self.used.get(&file_id) else {
            return false;
        };
        let mut other_kind_markers: Vec<usize> = Vec::new();
        for (i, s) in supps.iter().enumerate() {
            if s.matches_finding_kind(line, kind) {
                used[i].store(true, Ordering::Relaxed);
                // Blanket markers (without an explicit issue kind) may also
                // suppress health, duplication, or other non-core findings that
                // check `&module.suppressions` outside this context, so only
                // kind-scoped markers enter type-aware stale refinement.
                if self.collect_refinable && s.finding_kind_target().is_some() {
                    self.record_refinable_candidate(file_id, i, make_candidate());
                }
                return true;
            }
            if s.scope == SuppressionScope::Line
                && s.finding_kind_target().is_some()
                && s.applies_to_line(line)
            {
                other_kind_markers.push(i);
            }
        }
        if let Some(compat) = compat_kind {
            for (i, s) in supps.iter().enumerate() {
                if s.matches_finding_kind(line, compat) {
                    used[i].store(true, Ordering::Relaxed);
                    if self.collect_refinable && s.finding_kind_target().is_some() {
                        self.record_refinable_candidate(file_id, i, make_candidate());
                    }
                    return true;
                }
            }
        }
        if !other_kind_markers.is_empty() {
            self.record_other_kind(file_id, &other_kind_markers, kind);
        }
        false
    }

    fn record_refinable_candidate(
        &self,
        file_id: FileId,
        marker_index: usize,
        candidate: SuppressedSemanticCandidate,
    ) {
        let mut map = self
            .refinable_suppressed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.entry((file_id, marker_index))
            .or_default()
            .push(candidate);
        drop(map);
    }

    fn check_line(&self, file_id: FileId, line: u32, kind: Rule, record: bool) -> bool {
        let Some(supps) = self.by_file.get(&file_id) else {
            return false;
        };
        let Some(used) = self.used.get(&file_id) else {
            return false;
        };
        let non_refinable = &self.non_refinable_used[&file_id];
        let mut other_kind_markers: Vec<usize> = Vec::new();
        for (i, s) in supps.iter().enumerate() {
            if s.matches_finding_kind(line, kind) {
                used[i].store(true, Ordering::Relaxed);
                non_refinable[i].store(true, Ordering::Relaxed);
                return true;
            }
            if record
                && s.scope == SuppressionScope::Line
                && s.finding_kind_target().is_some()
                && s.applies_to_line(line)
            {
                other_kind_markers.push(i);
            }
        }
        if !other_kind_markers.is_empty() {
            self.record_other_kind(file_id, &other_kind_markers, kind);
        }
        false
    }

    /// Record that a detector asked about `kind` on the target line of each
    /// next-line marker in `markers`.
    fn record_other_kind(&self, file_id: FileId, markers: &[usize], kind: Rule) {
        let mut other_kinds = self
            .other_kinds_on_line
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &i in markers {
            let kinds = other_kinds.entry((file_id, i)).or_default();
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        drop(other_kinds);
    }

    /// Check if the entire file is suppressed for the given kind,
    /// and mark the matching suppression as consumed.
    #[must_use]
    pub(crate) fn is_file_suppressed(&self, file_id: FileId, kind: Rule) -> bool {
        let Some(supps) = self.by_file.get(&file_id) else {
            return false;
        };
        let Some(used) = self.used.get(&file_id) else {
            return false;
        };
        let non_refinable = &self.non_refinable_used[&file_id];
        for (i, s) in supps.iter().enumerate() {
            if s.scope == SuppressionScope::File && s.matches_finding_kind(0, kind) {
                used[i].store(true, Ordering::Relaxed);
                non_refinable[i].store(true, Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    /// Whether the entire file is suppressed for the given kind. Unlike
    /// [`Self::is_file_suppressed`], this check does not mark the
    /// suppression as consumed.
    #[must_use]
    pub(crate) fn has_file_suppression(&self, file_id: FileId, kind: Rule) -> bool {
        self.by_file.get(&file_id).is_some_and(|supps| {
            supps
                .iter()
                .any(|s| s.scope == SuppressionScope::File && s.matches_finding_kind(0, kind))
        })
    }

    /// Check if a policy finding at a given line should be suppressed.
    #[must_use]
    pub(crate) fn is_policy_suppressed(
        &self,
        file_id: FileId,
        line: u32,
        pack: &str,
        rule_id: &str,
    ) -> bool {
        let Some(supps) = self.by_file.get(&file_id) else {
            return false;
        };
        let Some(used) = self.used.get(&file_id) else {
            return false;
        };
        let non_refinable = &self.non_refinable_used[&file_id];
        for (i, s) in supps.iter().enumerate() {
            if s.matches_policy_rule(line, pack, rule_id) {
                used[i].store(true, Ordering::Relaxed);
                non_refinable[i].store(true, Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    /// Get the raw suppressions for a file (for detectors that need direct access).
    pub fn get(&self, file_id: FileId) -> Option<&[Suppression]> {
        self.by_file.get(&file_id).copied()
    }

    /// Count suppression entries that matched at least one issue.
    #[must_use]
    pub(crate) fn used_count(&self) -> usize {
        self.used
            .values()
            .flat_map(|used| used.iter())
            .filter(|used| used.load(Ordering::Relaxed))
            .count()
    }

    /// [`Self::find_stale_except`] with no suppression kept out.
    #[cfg(test)]
    pub(crate) fn find_stale(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
    ) -> Vec<StaleSuppression> {
        self.find_stale_except(graph, config, |_, _| false)
    }

    /// Collect all suppressions that were never consumed by any detector.
    ///
    /// Skips suppression kinds that are checked in the CLI layer
    /// (complexity, coverage gaps, feature flags, code duplication)
    /// to avoid false positives. Also skips suppressions whose target kind
    /// is disabled (`Severity::Off`) under the resolved rules for the
    /// suppression's file, including per-file `overrides.rules`: the
    /// detector never ran, so the suppression appears unconsumed, but is
    /// not actually stale (it documents intentional dormancy and becomes
    /// valid again the moment the rule is re-enabled). See issue #482.
    ///
    /// Also skips an unconsumed suppression when
    /// `is_needed(file_id, suppression)` returns `true`. The caller uses this
    /// for a suppression that another analysis mode needs (issue #3825).
    pub(crate) fn find_stale_except(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
        is_needed: impl Fn(FileId, &Suppression) -> bool,
    ) -> Vec<StaleSuppression> {
        let mut stale = Vec::new();
        let mut warned_unknown_policy_targets: FxHashSet<(String, String)> = FxHashSet::default();
        let other_kinds = self
            .other_kinds_on_line
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();

        for (&file_id, supps) in &self.by_file {
            let used = &self.used[&file_id];
            let path = &graph.modules()[file_id.0 as usize].path;
            let file_rules = config.resolve_rules_for_path(path);
            let source: std::cell::OnceCell<Option<String>> = std::cell::OnceCell::new();

            for (i, s) in supps.iter().enumerate() {
                if used[i].load(Ordering::Relaxed) || is_needed(file_id, s) {
                    continue;
                }
                if let Some(mut entry) = stale_entry_for_suppression(
                    config,
                    &file_rules,
                    path,
                    s,
                    &mut warned_unknown_policy_targets,
                ) {
                    if s.scope == SuppressionScope::Line {
                        let kinds: Vec<Rule> = other_kinds
                            .get(&(file_id, i))
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|&kind| file_rules.severity_for_kind(kind) != Severity::Off)
                            .collect();
                        add_next_line_hint(&mut entry, s, &kinds, &config.root, &source);
                    }
                    stale.push(entry);
                }
            }
        }

        for (&file_id, unknowns) in &self.unknown_kinds {
            let path = &graph.modules()[file_id.0 as usize].path;
            for u in *unknowns {
                stale.push(unknown_kind_stale_entry(path, u));
            }
        }

        stale
    }

    /// Remove each stale finding that a `stale-suppression` comment in its
    /// file hides, and mark that comment as used (issue #5580).
    ///
    /// A missing-reason finding stays: the `missing-suppression-reason` rule
    /// reports it, and its fix is a reason, not a comment.
    pub(crate) fn hide_stale_findings(
        &self,
        graph: &ModuleGraph,
        stale: &mut Vec<StaleSuppression>,
    ) {
        let hiders: FxHashMap<&std::path::Path, FileId> = self
            .by_file
            .iter()
            .filter(|(_, supps)| {
                supps
                    .iter()
                    .any(|s| s.finding_kind_target() == Some(Rule::StaleSuppression))
            })
            .map(|(&file_id, _)| (graph.modules()[file_id.0 as usize].path.as_path(), file_id))
            .collect();
        if hiders.is_empty() {
            return;
        }
        stale.retain(|entry| {
            if entry.missing_reason {
                return true;
            }
            let Some(&file_id) = hiders.get(entry.path.as_path()) else {
                return true;
            };
            let supps = self.by_file[&file_id];
            let used = &self.used[&file_id];
            let non_refinable = &self.non_refinable_used[&file_id];
            let mut hidden = false;
            for (i, s) in supps.iter().enumerate() {
                if s.hides_stale_finding_on(entry.line) {
                    used[i].store(true, Ordering::Relaxed);
                    non_refinable[i].store(true, Ordering::Relaxed);
                    hidden = true;
                }
            }
            !hidden
        });
    }

    /// [`Self::collect_refinable_stale_candidates_except`] with no external
    /// exemption predicate (for testing).
    #[cfg(test)]
    #[must_use]
    fn collect_refinable_stale_candidates(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
    ) -> Vec<SuppressedSemanticGroup> {
        self.collect_refinable_stale_candidates_except(graph, config, |_, _, _| false)
    }

    /// Collect suppression markers consumed only by type-aware refinable
    /// syntactic findings, paired with the candidates that consumed each one.
    ///
    /// Skips blanket markers (which may also suppress health, duplication, or
    /// other non-core findings outside dead-code detection), markers consumed
    /// by any non-refinable detector, markers exempt under the file's resolved
    /// rules (for either the marker's target kind or each candidate's actual
    /// kind), markers kept out by `is_needed` (such as production-only sibling
    /// usage), and markers hidden by a `stale-suppression` comment (issue #5580).
    #[must_use]
    pub(crate) fn collect_refinable_stale_candidates_except(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
        is_needed: impl Fn(FileId, &Suppression, &[SuppressedSemanticCandidate]) -> bool,
    ) -> Vec<SuppressedSemanticGroup> {
        let refinable = self
            .refinable_suppressed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if refinable.is_empty() {
            return Vec::new();
        }
        let mut warned: FxHashSet<(String, String)> = FxHashSet::default();
        let mut groups = Vec::new();
        for ((file_id, marker_index), mut candidates) in refinable {
            if candidates.is_empty()
                || self.non_refinable_used[&file_id][marker_index].load(Ordering::Relaxed)
            {
                continue;
            }
            let supps = self.by_file[&file_id];
            let s = &supps[marker_index];
            // Blanket markers may protect findings from other surfaces (health
            // complexity, duplication, feature flags) that do not record usage
            // on dead-code's `SuppressionContext`.
            if s.finding_kind_target().is_none() {
                continue;
            }
            let path = &graph.modules()[file_id.0 as usize].path;
            let file_rules = config.resolve_rules_for_path(path);
            let Some(stale_entry) =
                stale_entry_for_suppression(config, &file_rules, path, s, &mut warned)
            else {
                continue;
            };
            // Drop candidates whose actual rule kind is disabled for this file
            // (for example, per-file overrides or compatibility aliases).
            candidates.retain(|candidate| {
                file_rules.severity_for_kind(candidate_finding_kind(candidate)) != Severity::Off
            });
            if candidates.is_empty() || is_needed(file_id, s, &candidates) {
                continue;
            }
            if supps
                .iter()
                .any(|hider| hider.hides_stale_finding_on(stale_entry.line))
            {
                continue;
            }
            candidates.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            groups.push(SuppressedSemanticGroup {
                stale_entry,
                candidates,
            });
        }
        groups.sort_by(|a, b| {
            a.stale_entry
                .path
                .cmp(&b.stale_entry.path)
                .then(a.stale_entry.line.cmp(&b.stale_entry.line))
                .then(a.stale_entry.col.cmp(&b.stale_entry.col))
                .then_with(|| {
                    a.stale_entry
                        .description()
                        .cmp(&b.stale_entry.description())
                })
        });
        groups
    }

    /// Collect valid suppression comments that are missing `-- <reason>`.
    /// An unknown target already has a finding with its correction.
    #[must_use]
    pub(crate) fn find_missing_reasons(&self, graph: &ModuleGraph) -> Vec<StaleSuppression> {
        let mut findings = Vec::new();
        let mut seen: FxHashSet<(FileId, u32)> = FxHashSet::default();

        for (&file_id, supps) in &self.by_file {
            let path = &graph.modules()[file_id.0 as usize].path;
            for s in *supps {
                if s.reason.is_some() || !seen.insert((file_id, s.comment_line)) {
                    continue;
                }

                findings.push(StaleSuppression {
                    finding_id: None,
                    path: path.clone(),
                    line: s.comment_line,
                    col: 0,
                    origin: SuppressionOrigin::Comment {
                        finding_kind: s.target_token(),
                        reason: None,
                        is_file_level: s.scope == SuppressionScope::File,
                        is_range: s.range_end_line().is_some(),
                        kind_known: true,
                    },
                    missing_reason: true,
                    next_line_kinds: Vec::new(),
                    next_line_blank: false,
                    evidence: None,
                    actions: StaleSuppression::actions_for(true),
                    effective_severity: None,
                });
            }
        }

        findings
    }

    /// Collect every suppression comment present in the analyzed files this run,
    /// keyed by file path and kind.
    ///
    /// This is the "active-suppression state" the Fallow Impact value report
    /// needs (issue: v1.5 attribution): to tell a genuinely resolved finding
    /// (code removed) from one merely silenced by a newly-added `fallow-ignore`,
    /// impact records which suppressions are in play each run and looks for ones
    /// that newly appeared covering a disappeared finding's kind.
    ///
    /// Unlike [`Self::find_stale_except`], this returns ALL present suppressions
    /// regardless of whether a core detector consumed them, and across every
    /// kind (dead-code, complexity, code-duplication, ...). Impact only needs to
    /// know a suppression for `(file, kind)` exists; a present-but-stale entry is
    /// harmless because impact's discriminator keys on a suppression that newly
    /// appeared between two recorded runs, and a finding silenced by a present
    /// suppression was never reported (so it never enters the resolved tally).
    /// Complexity and code-duplication suppressions are consumed in the CLI
    /// layer rather than through this context, so capturing presence here is the
    /// single uniform mechanism that covers all three impact categories.
    #[must_use]
    pub(crate) fn all_suppressions(
        &self,
        graph: &ModuleGraph,
        config: &ResolvedConfig,
    ) -> Vec<ActiveSuppression> {
        let mut active = Vec::new();
        for (&file_id, supps) in &self.by_file {
            let path = &graph.modules()[file_id.0 as usize].path;
            let file_rules = config.resolve_rules_for_path(path);
            for s in *supps {
                active.push(ActiveSuppression {
                    path: path.clone(),
                    kind: s.target_token(),
                    is_file_level: s.scope == SuppressionScope::File,
                    reason: s.reason.clone(),
                    comment_line: s.comment_line,
                    range_end_line: s.range_end_line(),
                    range_problem: None,
                    kind_known: true,
                    stale_unchecked: is_skipped_security_suppression(&file_rules, s),
                });
            }
        }
        for (&file_id, unknowns) in &self.unknown_kinds {
            let path = &graph.modules()[file_id.0 as usize].path;
            active.extend(unknowns.iter().map(|u| ActiveSuppression {
                path: path.clone(),
                kind: Some(u.token.clone()),
                is_file_level: u.is_file_level,
                reason: u.reason.clone(),
                comment_line: u.comment_line,
                range_end_line: None,
                range_problem: None,
                kind_known: false,
                stale_unchecked: false,
            }));
        }
        for (&file_id, problems) in &self.range_problems {
            let path = &graph.modules()[file_id.0 as usize].path;
            active.extend(problems.iter().map(|problem| ActiveSuppression {
                path: path.clone(),
                kind: range_problem_kind_token(problem),
                is_file_level: false,
                reason: None,
                comment_line: problem.line,
                range_end_line: None,
                range_problem: Some(problem.kind),
                kind_known: range_problem_kind_known(problem),
                stale_unchecked: false,
            }));
        }
        active
    }
}

/// Whether the token on a malformed range marker parses to a known suppression target.
fn range_problem_kind_known(problem: &RangeMarkerProblem) -> bool {
    match problem.kind {
        RangeMarkerProblemKind::UnsupportedKind => problem
            .token
            .as_deref()
            .is_some_and(|token| fallow_types::suppress::parse_suppression_target(token).is_some()),
        _ => true,
    }
}

/// Whether dead-code stale detection skips this suppression because its target
/// is a security rule or security-only rule group that is `off` for the file.
fn is_skipped_security_suppression(file_rules: &RulesConfig, s: &Suppression) -> bool {
    use fallow_types::rules::RuleSurface;
    use fallow_types::suppress::SuppressionTarget;

    match &s.target {
        Some(SuppressionTarget::Finding(rule)) => {
            matches!(rule.descriptor().surface(), Some(RuleSurface::Security))
                && file_rules.severity_for_kind(*rule) == Severity::Off
        }
        Some(SuppressionTarget::Group(group)) => {
            let members = group.members();
            !members.is_empty()
                && members
                    .iter()
                    .all(|rule| matches!(rule.descriptor().surface(), Some(RuleSurface::Security)))
                && !members.iter().any(|rule| {
                    !rule.is_non_core_stale_kind()
                        && rule.descriptor().suppress.is_some()
                        && (s.scope == SuppressionScope::File
                            || !rule.descriptor().suppress_file_level())
                        && file_rules.severity_for_kind(rule) != Severity::Off
                })
        }
        _ => false,
    }
}

/// Add to a stale next-line marker what its target line shows: the kinds that
/// fallow found there, or else that the line is blank.
///
/// `source` caches the text of the file across the markers of one file. The
/// read runs only for a stale next-line marker with no other kind on its
/// line, so most runs read no file here.
fn add_next_line_hint(
    entry: &mut StaleSuppression,
    s: &Suppression,
    kinds: &[Rule],
    root: &std::path::Path,
    source: &std::cell::OnceCell<Option<String>>,
) {
    if !kinds.is_empty() {
        let mut tokens: Vec<String> = kinds
            .iter()
            .map(|&kind| finding_kind_to_kebab(kind).to_string())
            .collect();
        tokens.sort_unstable();
        entry.next_line_kinds = tokens;
        return;
    }
    let text =
        source.get_or_init(|| crate::discover::project_read::read_project_file(root, &entry.path));
    entry.next_line_blank = text
        .as_deref()
        .is_some_and(|text| line_is_blank(text, s.line));
}

/// Whether the 1-based `line` of `source` holds only whitespace.
fn line_is_blank(source: &str, line: u32) -> bool {
    source
        .lines()
        .nth(line.saturating_sub(1) as usize)
        .is_some_and(|text| text.trim().is_empty())
}

/// The kind token that the inventory lists for a range marker with a
/// problem: the unsupported token, nothing for a marker without a kind, and
/// `code-duplication` for a pairing problem.
fn range_problem_kind_token(problem: &RangeMarkerProblem) -> Option<String> {
    match problem.kind {
        RangeMarkerProblemKind::UnsupportedKind => problem.token.clone(),
        RangeMarkerProblemKind::MissingKind => None,
        RangeMarkerProblemKind::UnclosedStart
        | RangeMarkerProblemKind::UnmatchedEnd
        | RangeMarkerProblemKind::NestedStart
        | RangeMarkerProblemKind::NotOwnLine => {
            Some(finding_kind_to_kebab(Rule::CodeDuplication).to_string())
        }
    }
}

/// Map a suppressed semantic candidate to the rule kind that produced it.
const fn candidate_finding_kind(candidate: &SuppressedSemanticCandidate) -> Rule {
    match candidate {
        SuppressedSemanticCandidate::ClassMember(_) => Rule::UnusedClassMember,
        SuppressedSemanticCandidate::UnusedExport(_) => Rule::UnusedExport,
        SuppressedSemanticCandidate::UnusedType(_) => Rule::UnusedType,
        SuppressedSemanticCandidate::TestOnlyExport { .. } => Rule::TestOnlyExport,
    }
}

/// Whether `rule` is `low-signal-test` in a project that neither sets nor
/// selects it. Only a part of its categories runs then, so an unconsumed
/// marker can still be valid for `--only-rules low-signal-test`.
fn runs_only_default_categories(
    config: &ResolvedConfig,
    file_rules: &RulesConfig,
    rule: Rule,
) -> bool {
    rule == Rule::LowSignalTest
        && !file_rules.low_signal_tests_configured
        && config.low_signal_tests.categories.is_none()
}

/// Build the [`StaleSuppression`] entry for an unconsumed suppression, or `None`
/// if the suppression is exempt (non-core kind, disabled rule, disabled policy).
///
/// Records unknown policy-rule targets in `warned` and emits a one-time warning.
fn stale_entry_for_suppression(
    config: &ResolvedConfig,
    file_rules: &RulesConfig,
    path: &std::path::Path,
    s: &Suppression,
    warned: &mut FxHashSet<(String, String)>,
) -> Option<StaleSuppression> {
    if let Some(fallow_types::suppress::SuppressionTarget::Group(group)) = &s.target
        && !group.members().iter().any(|rule| {
            !rule.is_non_core_stale_kind()
                && rule.descriptor().suppress.is_some()
                && (s.scope == SuppressionScope::File || !rule.descriptor().suppress_file_level())
                && file_rules.severity_for_kind(rule) != Severity::Off
                && !runs_only_default_categories(config, file_rules, rule)
        })
    {
        return None;
    }
    if let Some(kind) = s.finding_kind_target()
        && kind.is_non_core_stale_kind()
    {
        return None;
    }

    if let Some(kind) = s.finding_kind_target()
        && (file_rules.severity_for_kind(kind) == Severity::Off
            || runs_only_default_categories(config, file_rules, kind))
    {
        return None;
    }

    // A production run does not run the rule, so no pass can consume the
    // marker. The marker stays valid for the default-scope run.
    if config.production()
        && matches!(
            s.finding_kind_target(),
            Some(Rule::TestOnlyExport | Rule::TestOnlyFile | Rule::LowSignalTest)
        )
    {
        return None;
    }

    if let Some(target) = s.policy_rule_target() {
        if file_rules.policy_violation == Severity::Off || policy_rule_is_disabled(config, target) {
            return None;
        }

        if !policy_rule_exists(config, target) {
            let token = target.token();
            let key = (path.to_string_lossy().to_string(), token.clone());
            if warned.insert(key) {
                tracing::warn!(
                    "{}:{}: suppression '{}' names no configured policy rule",
                    path.display(),
                    s.comment_line,
                    token
                );
            }
        }
    }

    Some(StaleSuppression {
        finding_id: None,
        path: path.to_path_buf(),
        line: s.comment_line,
        col: 0,
        origin: SuppressionOrigin::Comment {
            finding_kind: s.target_token(),
            reason: s.reason.clone(),
            is_file_level: s.scope == SuppressionScope::File,
            is_range: s.range_end_line().is_some(),
            kind_known: true,
        },
        missing_reason: false,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(false),
        effective_severity: None,
    })
}

/// Keep the spelling and location of each unknown target for the diagnostic.
pub(crate) fn unknown_kind_stale_entry(
    path: &std::path::Path,
    u: &UnknownSuppressionKind,
) -> StaleSuppression {
    StaleSuppression {
        finding_id: None,
        path: path.to_path_buf(),
        line: u.comment_line,
        col: 0,
        origin: SuppressionOrigin::Comment {
            finding_kind: Some(u.token.clone()),
            reason: u.reason.clone(),
            is_file_level: u.is_file_level,
            is_range: false,
            kind_known: false,
        },
        missing_reason: false,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for_unknown(&u.token),
        effective_severity: None,
    }
}

fn policy_rule_exists(config: &ResolvedConfig, target: &PolicyRuleSuppression) -> bool {
    if target.pack == fallow_types::suppress::BANNED_DEPENDENCIES_PACK
        && config.banned_dependencies.contains(&target.rule_id)
    {
        return true;
    }
    if config.code.as_ref().is_some_and(|code| {
        code.manifest
            .rules
            .iter()
            .any(|rule| rule.namespace == target.pack && rule.id == target.rule_id)
    }) {
        return true;
    }
    config.rule_packs.iter().any(|pack| {
        pack.name == target.pack && pack.rules.iter().any(|rule| rule.id == target.rule_id)
    })
}

fn policy_rule_is_disabled(config: &ResolvedConfig, target: &PolicyRuleSuppression) -> bool {
    if target.pack == fallow_types::suppress::BANNED_DEPENDENCIES_PACK
        && config.banned_dependencies.is_disabled(&target.rule_id)
    {
        return true;
    }
    if config.code.as_ref().is_some_and(|code| {
        code.manifest.rules.iter().any(|rule| {
            rule.namespace == target.pack
                && rule.id == target.rule_id
                && rule.severity == Some(Severity::Off)
        })
    }) {
        return true;
    }
    config.rule_packs.iter().any(|pack| {
        pack.name == target.pack
            && pack
                .rules
                .iter()
                .any(|rule| rule.id == target.rule_id && rule.severity == Some(Severity::Off))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run one check against a context that holds `supps` for one file, and
    /// return whether it matched plus how many entries it marked as consumed.
    fn run_check(supps: &[Suppression], line: Option<u32>, kind: Rule) -> (bool, usize) {
        let file = FileId(0);
        let mut by_file = FxHashMap::default();
        by_file.insert(file, supps);
        let ctx = SuppressionContext::from_map(by_file);
        let matched = match line {
            Some(line) => ctx.is_suppressed(file, line, kind),
            None => ctx.is_file_suppressed(file, kind),
        };
        (matched, ctx.used_count())
    }

    /// A line check matches on line and kind, and marks only a matching entry
    /// as consumed.
    #[test]
    fn context_line_check_matches_line_and_kind() {
        let export = Rule::UnusedExport;
        let cases = [
            (
                "blanket file-wide, any line",
                vec![Suppression::all(0, 1)],
                10,
                Rule::UnusedFile,
                true,
            ),
            (
                "file-wide kind, same kind",
                vec![Suppression::finding(0, 1, export)],
                5,
                export,
                true,
            ),
            (
                "file-wide kind, other kind",
                vec![Suppression::finding(0, 1, export)],
                5,
                Rule::UnusedType,
                false,
            ),
            (
                "blanket next-line, target line",
                vec![Suppression::all(5, 4)],
                5,
                export,
                true,
            ),
            (
                "blanket next-line, other line",
                vec![Suppression::all(5, 4)],
                6,
                export,
                false,
            ),
            (
                "kind next-line, other kind",
                vec![Suppression::finding(5, 4, export)],
                5,
                Rule::UnusedType,
                false,
            ),
            (
                "kind next-line, other line",
                vec![Suppression::finding(5, 4, export)],
                6,
                export,
                false,
            ),
            (
                "two kinds on one line, second kind",
                vec![
                    Suppression::finding(5, 4, export),
                    Suppression::finding(5, 4, Rule::UnusedType),
                ],
                5,
                Rule::UnusedType,
                true,
            ),
            (
                "two kinds on one line, third kind",
                vec![
                    Suppression::finding(5, 4, export),
                    Suppression::finding(5, 4, Rule::UnusedType),
                ],
                5,
                Rule::UnusedFile,
                false,
            ),
            (
                "scoped policy rule, generic policy kind",
                vec![Suppression::policy_rule(5, 4, "team-policy", "no-fs")],
                5,
                Rule::PolicyViolation,
                false,
            ),
        ];
        for (name, supps, line, kind, expected) in cases {
            let (matched, consumed) = run_check(&supps, Some(line), kind);
            assert_eq!(matched, expected, "{name}");
            assert_eq!(consumed, usize::from(expected), "{name}: consumed count");
        }
    }

    /// A file check matches only file-wide entries.
    #[test]
    fn context_file_check_matches_file_wide_entries_only() {
        let cases = [
            (
                "blanket file-wide",
                vec![Suppression::all(0, 1)],
                Rule::CodeDuplication,
                true,
            ),
            (
                "file-wide kind, other kind",
                vec![Suppression::finding(0, 1, Rule::UnusedFile)],
                Rule::UnusedExport,
                false,
            ),
            (
                "blanket next-line is not file-wide",
                vec![Suppression::all(5, 4)],
                Rule::UnusedFile,
                false,
            ),
        ];
        for (name, supps, kind, expected) in cases {
            let (matched, consumed) = run_check(&supps, None, kind);
            assert_eq!(matched, expected, "{name}");
            assert_eq!(consumed, usize::from(expected), "{name}: consumed count");
        }
    }

    /// Every `Rule` must be in exactly one of two sets. `core_kinds` holds
    /// the kinds whose suppressions a core detector consumes through
    /// `SuppressionContext`. `NON_CORE_KINDS` holds the kinds that are checked
    /// outside `find_dead_code_full` or that have no file-scoped suppression.
    /// An unclassified kind makes `find_stale` report every suppression of
    /// that kind as stale.
    #[test]
    fn all_finding_kinds_classified_for_stale_detection() {
        let core_kinds = [
            Rule::UnusedFile,
            Rule::UnusedExport,
            Rule::UnusedType,
            Rule::PrivateTypeLeak,
            Rule::DeprecatedExportInUse,
            Rule::UnusedEnumMember,
            Rule::UnusedClassMember,
            Rule::UnusedStoreMember,
            Rule::UnusedNamespaceMember,
            Rule::UnusedProtectedClassMember,
            Rule::UnusedFrozenObjectMember,
            Rule::NamespaceEscape,
            Rule::TestOnlyExport,
            Rule::TestOnlyFile,
            Rule::LowSignalTest,
            Rule::MissingUniqueConstraint,
            Rule::UnprovidedInject,
            Rule::WriteOutsideTransaction,
            Rule::UnresolvedImport,
            Rule::DuplicateExport,
            Rule::DuplicateExportAlias,
            Rule::CircularDependency,
            Rule::ReExportCycle,
            Rule::PackageCycle,
            Rule::BoundaryViolation,
            Rule::BoundaryCoverage,
            Rule::BoundaryCallViolation,
            Rule::PolicyViolation,
            Rule::InvalidClientExport,
            Rule::MixedClientServerBarrel,
            Rule::MisplacedDirective,
            Rule::RouteCollision,
            Rule::DynamicSegmentNameConflict,
            Rule::UnrenderedComponent,
            Rule::UnusedComponentProp,
            Rule::AbsentComponentProp,
            Rule::ConstantParameter,
            Rule::UnusedReturnKey,
            Rule::UnusedArgumentKey,
            Rule::AbsentComponentSlot,
            Rule::AbsentComponentListener,
            Rule::UnusedComponentEmit,
            Rule::UnusedComponentInput,
            Rule::UnusedComponentOutput,
            Rule::UnusedSvelteEvent,
            Rule::UnusedEffectLayer,
            Rule::UnusedTaggedError,
            Rule::UnproducedCatchTag,
            Rule::UnusedServerAction,
            Rule::UnusedLoadDataKey,
            Rule::PropDrilling,
            Rule::ThinWrapper,
            Rule::DuplicatePropShape,
        ];

        for &kind in Rule::ALL {
            let in_core = core_kinds.contains(&kind)
                || fallow_types::rules::RuleSurface::Security
                    .rules()
                    .contains(kind);
            let in_non_core = kind.is_non_core_stale_kind();
            assert!(
                in_core != in_non_core,
                "Rule::{kind:?} must be in exactly one of core_kinds and NON_CORE_KINDS \
                 (core: {in_core}, non-core: {in_non_core}). Use NON_CORE_KINDS when no core \
                 detector consumes its suppressions through SuppressionContext."
            );
        }
    }

    #[test]
    fn refinable_suppression_grouping_excludes_non_refinable_and_hidden_markers() {
        use fallow_types::discover::DiscoveredFile;
        use fallow_types::extract::MemberKind;
        use fallow_types::results::UnusedMember;
        use std::path::PathBuf;

        let root = PathBuf::from("/project");
        let path = root.join("src/box.ts");
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: path.clone(),
            size_bytes: 0,
        }];
        let graph = ModuleGraph::build(&[], &[], &files);
        let config = fallow_config::FallowConfig::default().resolve(
            root,
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let supps = [
            // 0: single refinable class-member marker (kept)
            Suppression::finding(4, 3, Rule::UnusedClassMember),
            // 1: blanket marker consumed by both refinable and non-refinable (excluded)
            Suppression::all(8, 7),
            // 2: marker hidden by stale-suppression comment on line 11 (excluded)
            Suppression::finding(13, 12, Rule::UnusedClassMember),
            // 3: hider for marker 2
            Suppression::finding(12, 11, Rule::StaleSuppression),
        ];
        let mut by_file = FxHashMap::default();
        by_file.insert(FileId(0), supps.as_slice());
        let ctx = SuppressionContext::from_map(by_file);

        let member = |name: &str, line: u32| {
            SuppressedSemanticCandidate::ClassMember(UnusedMember {
                path: path.clone(),
                parent_name: "Box".to_string(),
                member_name: name.to_string(),
                kind: MemberKind::ClassMethod,
                line,
                col: 0,
            })
        };

        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            4,
            Rule::UnusedClassMember,
            None,
            || member("live", 4),
        ));
        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            8,
            Rule::UnusedClassMember,
            None,
            || member("mixed", 8),
        ));
        assert!(ctx.is_suppressed(FileId(0), 8, Rule::UnusedEnumMember));
        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            13,
            Rule::UnusedClassMember,
            None,
            || member("hidden", 13),
        ));

        let groups = ctx.collect_refinable_stale_candidates(&graph, &config);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].stale_entry.line, 3);
        assert_eq!(groups[0].candidates.len(), 1);
    }

    #[test]
    fn refinable_suppression_excludes_blanket_override_disabled_and_disabled_capture() {
        use fallow_config::{ConfigOverride, PartialRulesConfig};
        use fallow_types::discover::DiscoveredFile;
        use fallow_types::extract::MemberKind;
        use fallow_types::results::{UnusedExport, UnusedMember};
        use std::path::PathBuf;

        let root = PathBuf::from("/project");
        let path = root.join("src/box.ts");
        let files = vec![DiscoveredFile {
            id: FileId(0),
            path: path.clone(),
            size_bytes: 0,
        }];
        let graph = ModuleGraph::build(&[], &[], &files);
        let mut raw_config = fallow_config::FallowConfig::default();
        raw_config.overrides.push(ConfigOverride {
            files: vec!["src/box.ts".to_string()],
            rules: PartialRulesConfig {
                unused_types: Some(Severity::Off),
                ..PartialRulesConfig::default()
            },
        });
        let config =
            raw_config.resolve(root, fallow_config::OutputFormat::Json, 1, true, true, None);
        let supps = [
            // 0: blanket marker consumed only by a refinable class member (must stay excluded)
            Suppression::all(4, 3),
            // 1: compat-alias unused-export marker covering an UnusedType disabled by per-file override
            Suppression::finding(9, 8, Rule::UnusedExport),
            // 2: explicit unused-class-member marker on an active rule (kept)
            Suppression::finding(14, 13, Rule::UnusedClassMember),
        ];
        let mut by_file = FxHashMap::default();
        by_file.insert(FileId(0), supps.as_slice());
        let ctx = SuppressionContext::from_map(by_file);

        let member = |name: &str, line: u32| {
            SuppressedSemanticCandidate::ClassMember(UnusedMember {
                path: path.clone(),
                parent_name: "Box".to_string(),
                member_name: name.to_string(),
                kind: MemberKind::ClassMethod,
                line,
                col: 0,
            })
        };

        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            4,
            Rule::UnusedClassMember,
            None,
            || member("blanketComplex", 4),
        ));
        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            9,
            Rule::UnusedType,
            Some(Rule::UnusedExport),
            || SuppressedSemanticCandidate::UnusedType(UnusedExport {
                path: path.clone(),
                export_name: "Schema".to_string(),
                is_type_only: true,
                line: 9,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }),
        ));
        assert!(ctx.suppress_refinable_candidate(
            FileId(0),
            14,
            Rule::UnusedClassMember,
            None,
            || member("active", 14),
        ));

        let groups = ctx.collect_refinable_stale_candidates(&graph, &config);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].stale_entry.line, 13);

        // When refinable capture is disabled, closure is not invoked and nothing is captured.
        let mut by_file_off = FxHashMap::default();
        by_file_off.insert(FileId(0), supps.as_slice());
        let ctx_off = SuppressionContext::from_map(by_file_off).with_refinable_capture(false);
        let mut called = false;
        assert!(ctx_off.suppress_refinable_candidate(
            FileId(0),
            14,
            Rule::UnusedClassMember,
            None,
            || {
                called = true;
                member("active", 14)
            },
        ));
        assert!(!called);
        assert!(
            ctx_off
                .collect_refinable_stale_candidates(&graph, &config)
                .is_empty()
        );
    }
}
