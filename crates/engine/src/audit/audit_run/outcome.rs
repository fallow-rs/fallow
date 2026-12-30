//! Comparison of the head run with the base snapshot, and the verdict.

use std::path::{Path, PathBuf};

use fallow_config::{AuditGate, AuditWorsened, ResolvedConfig, Severity};

use crate::changed_files::RenamedFile;
use crate::module_graph::relative_key_path;
use fallow_types::duplication::CloneGroup;
use fallow_types::output_dead_code::EffectiveSeverity;
use rustc_hash::FxHashSet;

use super::clone_regions::{
    CloneRegionBase, CloneRegionHead, grade_clone_regions, has_unmatched_group,
};
use super::{AuditAnalysesView, AuditKeySnapshot};
use crate::audit::audit_keys::{
    AuditComparison, AuditDomainLedger, ChangedPaths, DeadCodeAuditLedger,
    classify_complexity_attribution_against_all_with_moves, complexity_ledger_keys,
    dead_code_audit_ledger, dupe_group_key, styling_finding_is_introduced, styling_ledger_keys,
    styling_ledger_keys_with_diff,
};
use crate::audit::audit_moved::{MovedDeadCode, moved_dead_code_keys};
use crate::diff_risk::clones::{AcceptedCloneGroup, BaseCloneGroup};
use fallow_output::audit_output::{AuditAttribution, AuditSummary, AuditVerdict};

/// Which diff decided the new-only duplication demotion, so output can name
/// where a demotion came from (issue #2220).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DupeDemotionDiffSource {
    /// The opt-in shared diff index decided. Carries the user-facing source
    /// label (`--diff-file <path>`, `--diff-stdin`, or
    /// `$FALLOW_DIFF_FILE <path>`).
    Shared(String),
    /// The merge-base worktree diff against the resolved base ref decided.
    Worktree,
    /// No diff was available. The demotion check did not run, and every
    /// introduced clone group kept its gate.
    Skipped,
}

impl DupeDemotionDiffSource {
    /// User-facing label for the diff that decided the demotion.
    #[must_use]
    pub fn label(&self, base_ref: &str) -> String {
        match self {
            Self::Shared(label) => label.clone(),
            Self::Worktree => format!("merge-base worktree diff vs {base_ref}"),
            Self::Skipped => "skipped: no diff available".to_string(),
        }
    }
}

/// An opt-in shared diff that the run already applied, with its source label.
#[derive(Clone, Copy)]
pub struct SharedDiff<'a> {
    /// The parsed diff.
    pub index: &'a fallow_output::DiffIndex,
    /// The user-facing source label, for example `--diff-file <path>`.
    pub label: &'a str,
}

/// The change of one audit run: its files, and the inputs of its diff.
pub struct RunChange<'a> {
    /// Head analysis root.
    pub root: &'a Path,
    /// Resolved base ref, for the merge-base worktree diff.
    pub base_ref: &'a str,
    /// The opt-in shared diff of the run.
    pub shared: Option<SharedDiff<'a>>,
    /// The files that the change touched or deleted.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// The changed files before a path scope narrowed them. A dead-code
    /// finding can move from a file outside the scope into it.
    unscoped_files: Option<&'a FxHashSet<PathBuf>>,
    /// Keys of the introduced head findings that are not in the report.
    pub(super) hidden_introduced: FxHashSet<String>,
    /// The merge-base worktree diff, read by the first phase that needs it.
    /// The inner `None` records that git gave no diff.
    worktree: std::cell::OnceCell<Option<fallow_output::DiffIndex>>,
}

impl<'a> RunChange<'a> {
    /// The change of one run.
    #[must_use]
    pub const fn new(
        root: &'a Path,
        base_ref: &'a str,
        shared: Option<SharedDiff<'a>>,
        changed_files: &'a FxHashSet<PathBuf>,
    ) -> Self {
        Self {
            root,
            base_ref,
            shared,
            changed_files,
            unscoped_files: None,
            hidden_introduced: FxHashSet::with_hasher(rustc_hash::FxBuildHasher),
            worktree: std::cell::OnceCell::new(),
        }
    }

    /// Set the changed files before a path scope narrowed them.
    pub(super) const fn with_unscoped_files(
        mut self,
        files: Option<&'a FxHashSet<PathBuf>>,
    ) -> Self {
        self.unscoped_files = files;
        self
    }

    /// The changed files before a path scope narrowed them.
    pub(super) fn all_changed_files(&self) -> &'a FxHashSet<PathBuf> {
        self.unscoped_files.unwrap_or(self.changed_files)
    }

    /// The diff of the run: the shared diff when one is active, else the
    /// merge-base worktree diff. One run reads the worktree diff at most one
    /// time, and it does not read again after a failed read. `None` when git
    /// gives no diff.
    pub(super) fn diff_index(&self) -> Option<&fallow_output::DiffIndex> {
        self.shared
            .map(|shared| shared.index)
            .or_else(|| self.worktree_diff())
    }

    /// The diff that has all added lines of the change: the worktree diff, or
    /// the shared diff when git gives none, for example in a shallow clone. A
    /// shared diff can cover only a part of the change, so it can show a
    /// renamed file as a new file.
    pub(super) fn full_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.worktree_diff()
            .or_else(|| self.shared.map(|shared| shared.index))
    }

    /// The introduced findings that the surface hides, with their severity.
    fn hidden_introductions(
        &self,
        dead_code: &super::DeadCodeView<'_>,
    ) -> Vec<(fallow_config::Severity, String)> {
        let Some(hidden) = dead_code
            .hidden
            .filter(|_| !self.hidden_introduced.is_empty())
        else {
            return Vec::new();
        };
        dead_code_audit_ledger(hidden, dead_code.root, dead_code.config, None)
            .records()
            .iter()
            .filter(|record| self.hidden_introduced.contains(&record.stable_key))
            .map(|record| (record.effective_severity, record.stable_key.clone()))
            .collect()
    }

    fn worktree_diff(&self) -> Option<&fallow_output::DiffIndex> {
        self.worktree
            .get_or_init(|| {
                crate::changed_files::try_get_changed_diff(self.root, self.base_ref)
                    .ok()
                    .map(|diff| fallow_output::DiffIndex::from_unified_diff(&diff))
            })
            .as_ref()
    }
}

/// Whether the change added a line with `symbol` to the head file `path`, a
/// key path relative to `root`.
fn added_line_names(change: &RunChange<'_>, root: &Path, path: &str, symbol: &str) -> bool {
    let file = root.join(path);
    let Some(added) = change.full_diff().and_then(|diff| {
        diff.key_for(&file, root)
            .and_then(|key| diff.added_lines_in(&key))
    }) else {
        return false;
    };
    let Ok(source) = fallow_io::read_guard::read_to_string_bounded(&file, u64::MAX) else {
        return false;
    };
    source
        .lines()
        .zip(1_u64..)
        .any(|(line, number)| added.contains(&number) && line.contains(symbol))
}

/// Classify every head finding once against the base snapshot.
///
/// With `syntactic_fallback` set (the degraded type-aware path), dead code
/// compares against the syntactic keys of the base, and a head finding that
/// only semantic evidence produced stays advisory: it has no syntactic base
/// counterpart to compare with.
///
/// `change` holds the files that the change touched or deleted, and its
/// diff. A complexity finding of a function that the change moved between
/// two of those files compares with its base finding (see
/// [`classify_complexity_attribution_against_all_with_moves`]). An unused
/// symbol that the change moved is inherited (see `audit_moved.rs`). The
/// clone groups compare by key here, and [`attribute_clone_regions`] grades
/// them as regions.
#[must_use]
pub fn compare(
    view: &AuditAnalysesView<'_>,
    base: Option<&AuditKeySnapshot>,
    syntactic_fallback: bool,
    change: &RunChange<'_>,
) -> AuditComparison {
    let dead_code =
        view.dead_code
            .as_ref()
            .map_or_else(DeadCodeAuditLedger::default, |dead_code| {
                // A base that ran without type-aware analysis is already
                // syntactic, so its refined set is also its fallback set.
                let base_keys = base.map(|snapshot| {
                    if syntactic_fallback {
                        snapshot
                            .syntactic_dead_code
                            .as_ref()
                            .unwrap_or(&snapshot.dead_code)
                    } else {
                        &snapshot.dead_code
                    }
                });
                let mut ledger = dead_code_audit_ledger(
                    dead_code.results,
                    dead_code.root,
                    dead_code.config,
                    base_keys,
                );
                if syntactic_fallback && let Some(head_syntactic) = dead_code.syntactic_keys {
                    ledger.demote_unattributable_introductions(head_syntactic);
                }
                if let Some(base_keys) = base_keys {
                    let moved = moved_dead_code_keys(
                        &ledger,
                        &MovedDeadCode {
                            base: base_keys,
                            changed: &changed_paths_of(change.all_changed_files(), dead_code.root),
                            outside_moves: dead_code.other_workspace_moves,
                            also_reported: dead_code.syntactic_keys.filter(|_| syntactic_fallback),
                            hidden: &change.hidden_introductions(dead_code),
                            added_line_names: &|path, symbol| {
                                added_line_names(change, dead_code.root, path, symbol)
                            },
                        },
                    );
                    ledger.inherit_introductions(&moved);
                }
                ledger
            });
    let health_classes =
        view.health
            .as_ref()
            .zip(base)
            .map_or_else(Vec::new, |(health, snapshot)| {
                let changed_paths = changed_paths_of(change.changed_files, health.root);
                classify_complexity_attribution_against_all_with_moves(
                    &health.report.findings,
                    health.root,
                    std::iter::once(&snapshot.health).chain(&snapshot.inherited_health),
                    &changed_paths,
                )
            });
    let health = view
        .health
        .as_ref()
        .map_or_else(AuditDomainLedger::default, |health| {
            let findings = &health.report.findings;
            let keys = complexity_ledger_keys(findings, health.root);
            let introduced = (0..findings.len()).map(|index| {
                health_classes
                    .get(index)
                    .is_some_and(|class| class.introduced)
            });
            AuditDomainLedger::from_classified(keys.into_iter().zip(introduced), base.is_some())
        });
    // The key compare is the attribution until `attribute_clone_regions`
    // grades the regions with the diff.
    let duplication = AuditDomainLedger::compare(
        view.duplication.iter().flat_map(|duplication| {
            duplication
                .clone_groups
                .iter()
                .map(|group| dupe_group_key(group, duplication.root))
        }),
        base.map(|snapshot| &snapshot.duplication),
    );
    let styling = compare_styling_ledger(
        view.health.as_ref(),
        base.map(|snapshot| &snapshot.styling),
        None,
    );
    AuditComparison {
        dead_code,
        health,
        health_classes,
        invalid_thresholds: AuditDomainLedger::compare(
            super::comments::invalid_thresholds(view),
            base.map(|snapshot| &snapshot.invalid_thresholds),
        ),
        invalid_markers: AuditDomainLedger::compare(
            super::comments::invalid_markers(view),
            base.map(|snapshot| &snapshot.invalid_markers),
        ),
        duplication,
        dupe_regions: super::clone_regions::CloneRegions::default(),
        styling,
    }
}

/// The changed files as key paths, with the files that the head does not have.
fn changed_paths_of(changed_files: &FxHashSet<PathBuf>, root: &Path) -> ChangedPaths {
    let mut paths = ChangedPaths::default();
    for path in changed_files {
        let key = relative_key_path(path, root);
        if !path.exists() {
            paths.deleted.insert(key.clone());
        }
        paths.changed.insert(key);
    }
    paths
}

/// The base data that the clone regions compare with.
#[derive(Clone, Copy)]
pub struct DupeBase<'a> {
    /// Attribution keys of the base clone groups, at head paths.
    pub keys: &'a FxHashSet<String>,
    /// Instance locations of the base clone groups, at base paths.
    pub groups: &'a [BaseCloneGroup],
    /// Base clone groups that `duplication.ignoredClones` hid, at base paths.
    pub accepted: &'a [AcceptedCloneGroup],
    /// The renamed files of the change.
    pub renames: &'a [RenamedFile],
}

/// Grade the head clone groups as regions, and set the introduced flag of
/// each group from the grade of its region (see the `clone_regions` module
/// of `audit_run`).
///
/// The opt-in shared diff decides when it is present; the merge-base worktree
/// diff decides in the other cases. The diff is read only when a head group
/// has a key that the base does not hold. `base` is `None` when the run has
/// no base snapshot.
pub fn attribute_clone_regions(
    comparison: &mut AuditComparison,
    view: &AuditAnalysesView<'_>,
    change: &RunChange<'_>,
    base: Option<DupeBase<'_>>,
) -> Option<DupeDemotionDiffSource> {
    let (Some(duplication), Some(base)) = (view.duplication.as_ref(), base) else {
        return None;
    };
    let head = CloneRegionHead {
        groups: &duplication.clone_groups,
        ignored: duplication.ignored_groups,
        root: duplication.root,
        min_lines: duplication.config.duplication.min_lines,
    };
    let changed = changed_paths_of(change.changed_files, duplication.root);
    let region_base = CloneRegionBase {
        keys: base.keys,
        groups: base.groups,
        accepted: base.accepted,
        renames: base.renames,
        changed: &changed,
    };
    let (diff, source) = if has_unmatched_group(&head, base.keys) {
        match change.diff_index() {
            Some(index) => (
                Some(index),
                Some(
                    change
                        .shared
                        .map_or(DupeDemotionDiffSource::Worktree, |shared| {
                            DupeDemotionDiffSource::Shared(shared.label.to_owned())
                        }),
                ),
            ),
            None => (None, Some(DupeDemotionDiffSource::Skipped)),
        }
    } else {
        (None, None)
    };
    let regions = grade_clone_regions(&head, &region_base, diff);
    let keys: Vec<String> = duplication
        .clone_groups
        .iter()
        .map(|group| dupe_group_key(group, duplication.root))
        .collect();
    let demoted: FxHashSet<String> = keys
        .iter()
        .enumerate()
        .filter(|(index, _)| regions.group_demoted(*index))
        .map(|(_, key)| key.clone())
        .collect();
    let mut ledger = AuditDomainLedger::from_classified(
        keys.into_iter().enumerate().map(|(index, key)| {
            let flagged = regions.group_introduced(index) || regions.group_demoted(index);
            (key, flagged)
        }),
        true,
    );
    ledger.demote_introductions(&demoted);
    comparison.duplication = ledger;
    comparison.dupe_regions = regions;
    source
}

/// Compare the styling findings again with the run's diff, so the finding
/// that the change wrote is the introduced one.
///
/// Equal styling findings share one identity key, and their occurrence
/// suffix follows source order. A new equal finding above an unchanged one
/// would take the occurrence of the unchanged finding. With the diff, the
/// findings on added lines get the last occurrences (issue #3956). The step
/// runs only when a styling finding is introduced, and it changes no count.
pub fn realign_styling_introductions(
    comparison: &mut AuditComparison,
    view: &AuditAnalysesView<'_>,
    base: Option<&AuditKeySnapshot>,
    change: &RunChange<'_>,
) {
    let (Some(base), Some(health)) = (base, view.health.as_ref()) else {
        return;
    };
    if comparison.styling.introduced_count() == 0 {
        return;
    }
    let Some(index) = change.diff_index() else {
        return;
    };
    comparison.styling = compare_styling_ledger(Some(health), Some(&base.styling), Some(index));
}

fn compare_styling_ledger(
    health: Option<&super::HealthView<'_>>,
    base: Option<&FxHashSet<String>>,
    diff: Option<&fallow_output::DiffIndex>,
) -> AuditDomainLedger {
    let Some(health) = health else {
        return AuditDomainLedger::compare(std::iter::empty(), base);
    };
    let keys = match diff {
        Some(index) => {
            styling_ledger_keys_with_diff(&health.report.styling_findings, health.root, Some(index))
        }
        None => styling_ledger_keys(&health.report.styling_findings, health.root),
    };
    let introduced: Vec<bool> = health
        .report
        .styling_findings
        .iter()
        .zip(&keys)
        .map(|(finding, key)| {
            base.is_none_or(|snapshot| {
                styling_finding_is_introduced(finding, key, health.root, snapshot)
            })
        })
        .collect();
    AuditDomainLedger::from_classified(keys.into_iter().zip(introduced), base.is_some())
}

/// Whether a styling finding escalates to `error` and so gates the verdict.
/// The `effective_severity` of the finding includes `overrides[].rules` for
/// its path. Styling is verdict-neutral by default (rule `warn`).
#[must_use]
pub fn styling_finding_gates(finding: &fallow_output::StylingFinding) -> bool {
    finding.blocks()
}

/// The `introduced-clone-group` severity of one clone group.
///
/// With `overrides`, the rule resolves for the file of each instance, and
/// the most severe result applies. So an override that raises the rule for
/// one copy gates the group, and `off` applies only when it matches every
/// copy.
fn clone_group_severity(config: &ResolvedConfig, group: &CloneGroup) -> Severity {
    crate::effective_severity::clone_group_severity(config, group, |rules| {
        rules.introduced_clone_group
    })
}

/// The `introduced-clone-group` severity of one clone group as the wire value
/// of its `effective_severity` field. `None` when the rule is `off`.
#[must_use]
pub fn clone_group_effective_severity(
    config: &ResolvedConfig,
    group: &CloneGroup,
) -> Option<EffectiveSeverity> {
    match clone_group_severity(config, group) {
        Severity::Error => Some(EffectiveSeverity::Error),
        Severity::Warn => Some(EffectiveSeverity::Warn),
        Severity::Off => None,
    }
}

/// Attribution counts, verdict and summary of one comparison.
#[derive(Debug)]
pub struct ComparisonOutcome {
    /// Introduced and inherited counts, and the gate.
    pub attribution: AuditAttribution,
    /// The verdict.
    pub verdict: AuditVerdict,
    /// `true` when `fail_on_findings` turned a `warn` verdict into `fail`.
    pub failed_on_warnings: bool,
    /// Per-domain counts.
    pub summary: AuditSummary,
}

/// The policy of one audit verdict: the gate, the worsened mode, and
/// `--fail-on-findings` (`audit.failOnFindings`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerdictPolicy {
    /// Which findings count.
    pub gate: AuditGate,
    /// How a worsened complexity finding affects the verdict.
    pub worsened: AuditWorsened,
    /// Fail the verdict on a counted `warn` finding.
    pub fail_on_findings: bool,
}

/// Attribution counts, verdict and summary of one comparison.
#[must_use]
pub fn outcome(
    policy: VerdictPolicy,
    view: &AuditAnalysesView<'_>,
    comparison: &AuditComparison,
    has_base: bool,
) -> ComparisonOutcome {
    let summary = summary(view, comparison);
    let flags = verdict_flags(policy.gate, policy.worsened, view, comparison, &summary);
    let failed_on_warnings = policy.fail_on_findings && !flags.errors && flags.counted_warnings;
    let verdict = if flags.errors || failed_on_warnings {
        AuditVerdict::Fail
    } else if flags.warnings {
        AuditVerdict::Warn
    } else {
        AuditVerdict::Pass
    };
    ComparisonOutcome {
        attribution: attribution(policy.gate, policy.worsened, comparison, has_base),
        verdict,
        failed_on_warnings,
        summary,
    }
}

/// How the findings of one domain take part in the verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct VerdictFlags {
    /// A counted finding blocks: the verdict fails.
    errors: bool,
    /// A counted finding is `warn`. `--fail-on-findings` fails the verdict
    /// on it.
    counted_warnings: bool,
    /// A finding gives at least `warn`: a counted `warn` finding, a worsened
    /// complexity finding that the gate does not count, or an advisory
    /// component-health warning.
    warnings: bool,
}

/// How each complexity finding takes part in the verdict.
///
/// Under `new-only`, an introduced finding gates. A worsened finding gates
/// under `audit.worsened: error`, and gives at least `warn` under `warn`.
/// A finding with a `gate_exemption` gives at least `warn` and never fails the
/// verdict.
fn complexity_verdict_flags(
    gate: AuditGate,
    worsened: AuditWorsened,
    view: &AuditAnalysesView<'_>,
    comparison: &AuditComparison,
) -> VerdictFlags {
    let new_only = matches!(gate, AuditGate::NewOnly);
    let mut flags = VerdictFlags::default();
    let Some(health) = view.health.as_ref() else {
        return flags;
    };
    for (index, (finding, introduced)) in health
        .report
        .findings
        .iter()
        .zip(comparison.health.introduced())
        .enumerate()
    {
        let is_worsened = comparison
            .health_classes
            .get(index)
            .is_some_and(crate::audit::audit_keys::ComplexityClass::is_worsened);
        let counts = !new_only || introduced || (is_worsened && worsened == AuditWorsened::Error);
        if counts && finding.gate_exemption.is_none() {
            if finding.blocks() {
                flags.errors = true;
            } else {
                flags.counted_warnings = true;
                flags.warnings = true;
            }
        } else if counts || is_worsened {
            // An exempt finding never fails the verdict, also not under
            // `--fail-on-findings`. It still gives at least `warn`.
            flags.warnings = true;
        }
    }
    flags
}

/// How the clone groups take part in the verdict: `(gates, warns)`.
///
/// Under `new-only`, only an introduced group counts. The attribution counts
/// regions, so the groups of one paste are one finding there. Under `all`, every
/// group counts. The `introduced-clone-group` rule gives the severity of a
/// group that counts.
fn duplication_verdict_flags(
    new_only: bool,
    view: &AuditAnalysesView<'_>,
    comparison: &AuditComparison,
) -> (bool, bool) {
    let Some(duplication) = view.duplication.as_ref() else {
        return (false, false);
    };
    let introduced: Vec<bool> = comparison.duplication.introduced().collect();
    let mut errors = false;
    let mut warnings = false;
    for (index, group) in duplication.clone_groups.iter().enumerate() {
        if new_only && !introduced.get(index).copied().unwrap_or(false) {
            continue;
        }
        match clone_group_severity(duplication.config, group) {
            Severity::Error => errors = true,
            Severity::Warn => warnings = true,
            Severity::Off => {}
        }
    }
    (errors, warnings)
}

/// The verdict flags of all domains together.
fn verdict_flags(
    gate: AuditGate,
    worsened: AuditWorsened,
    view: &AuditAnalysesView<'_>,
    comparison: &AuditComparison,
    summary: &AuditSummary,
) -> VerdictFlags {
    let new_only = matches!(gate, AuditGate::NewOnly);
    let dead_code_errors = if new_only {
        comparison.dead_code.has_introduced_errors()
    } else {
        dead_code_has_errors(view)
    };
    let dead_code_warnings = if new_only {
        comparison.dead_code.has_introduced_warnings()
    } else {
        comparison
            .dead_code
            .records()
            .iter()
            .any(|record| record.effective_severity == Severity::Warn)
    };
    let dead_code_counted_warnings = comparison.dead_code.has_counted_warnings(new_only);
    // The `complexity-*` rules decide if a finding blocks: `error` fails the
    // verdict and `warn` gives `warn`. The `new-only` gate reads only the
    // introduced findings.
    let complexity = complexity_verdict_flags(gate, worsened, view, comparison);
    let styling_errors = view.health.as_ref().is_some_and(|health| {
        health
            .report
            .styling_findings
            .iter()
            .zip(comparison.styling.introduced())
            .any(|(finding, introduced)| {
                (!new_only || introduced) && styling_finding_gates(finding)
            })
    });
    let (clone_errors, clone_warnings) = duplication_verdict_flags(new_only, view, comparison);
    // The threshold reads every counted group, also a group that the
    // `introduced-clone-group` rule turns off: the two gates are independent.
    let duplication_findings = if new_only {
        comparison.duplication_introduced_count()
    } else {
        summary.duplication_clone_groups
    };
    let duplication_errors = view.duplication.as_ref().is_some_and(|duplication| {
        duplication_findings > 0
            && duplication
                .threshold
                .is_some_and(|limit| duplication.duplication_percentage > limit)
    });
    let mut flags = VerdictFlags {
        errors: dead_code_errors
            || complexity.errors
            || styling_errors
            || duplication_errors
            || clone_errors,
        counted_warnings: dead_code_counted_warnings
            || complexity.counted_warnings
            || clone_warnings,
        warnings: dead_code_warnings || complexity.warnings || clone_warnings,
    };
    for severity in super::comments::counted_severities(view, comparison, new_only) {
        match severity {
            EffectiveSeverity::Error => flags.errors = true,
            EffectiveSeverity::Warn => {
                flags.counted_warnings = true;
                flags.warnings = true;
            }
        }
    }
    flags
}

/// Whether the head dead-code findings hold an error-severity finding, by the
/// same rule that decides the exit code of `fallow dead-code`.
fn dead_code_has_errors(view: &AuditAnalysesView<'_>) -> bool {
    view.dead_code.as_ref().is_some_and(|dead_code| {
        crate::error_severity::has_error_severity_findings(
            dead_code.results,
            &dead_code.config.rules,
            Some(dead_code.config),
            false,
        )
    })
}

fn attribution(
    gate: AuditGate,
    worsened: AuditWorsened,
    comparison: &AuditComparison,
    has_base: bool,
) -> AuditAttribution {
    if !has_base {
        return AuditAttribution {
            gate,
            worsened,
            ..AuditAttribution::default()
        };
    }
    let uses_base = worsened == AuditWorsened::Error
        && comparison.health_classes.iter().any(|class| {
            class.budget.is_some_and(|budget| {
                budget.anchor_source == fallow_output::AuditAnchorSource::Base
            })
        });
    AuditAttribution {
        gate,
        worsened,
        complexity_worsened: comparison.complexity_worsened_count(),
        worsened_diagnostic: uses_base.then_some(
            "Some findings have no saved anchor. Audit compares them with the change base. Run `fallow health --save-baseline <file>` to save anchors.",
        ),
        dead_code_introduced: comparison.dead_code.introduced_count(),
        dead_code_inherited: comparison.dead_code.inherited_count(),
        complexity_introduced: comparison.health.introduced_count(),
        complexity_inherited: comparison.health.inherited_count(),
        duplication_introduced: comparison.duplication_introduced_count(),
        duplication_inherited: comparison.duplication_inherited_count(),
        invalid_suppression_marker_introduced: comparison.invalid_markers.introduced_count(),
        invalid_suppression_marker_inherited: comparison.invalid_markers.inherited_count(),
        invalid_threshold_override_introduced: comparison.invalid_thresholds.introduced_count(),
        invalid_threshold_override_inherited: comparison.invalid_thresholds.inherited_count(),
    }
}

fn summary(view: &AuditAnalysesView<'_>, comparison: &AuditComparison) -> AuditSummary {
    AuditSummary {
        invalid_suppression_marker_findings: comparison.invalid_markers.keys().len(),
        invalid_threshold_override_findings: comparison.invalid_thresholds.keys().len(),
        dead_code_findings: comparison.dead_code.visible_count(),
        dead_code_has_errors: dead_code_has_errors(view),
        dead_code_skipped: view.dead_code.is_none(),
        complexity_skipped: view.health.is_none(),
        duplication_skipped: view.duplication.is_none(),
        complexity_findings: view
            .health
            .as_ref()
            .map_or(0, |health| health.report.findings.len()),
        max_cyclomatic: view.health.as_ref().and_then(|health| {
            health
                .report
                .findings
                .iter()
                .map(|finding| finding.cyclomatic)
                .max()
        }),
        duplication_clone_groups: view
            .duplication
            .as_ref()
            .map_or(0, |duplication| duplication.clone_groups.len()),
    }
}
