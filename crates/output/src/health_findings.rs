//! Health-finding wrappers, action context, and typed action builders.
//!
//! This module keeps the wire envelopes typed while preserving the existing
//! flattened JSON shape.

use fallow_types::output_health::{
    HealthFindingAction, HealthFindingActionType, HotspotAction, HotspotActionHeuristic,
    HotspotActionType, RefactoringTargetAction, RefactoringTargetActionType,
};
use std::ops::Deref;
use std::path::Path;

use crate::{
    ComplexityViolation, CoverageTier, ExceededThreshold, HotspotEntry, OwnershipMetrics,
    OwnershipState, RecommendationCategory, RefactoringTarget,
};

/// Options controlling how the action builder populates `actions`.
#[derive(Debug, Clone, Copy, Default)]
pub struct HealthActionOptions {
    /// Skip `suppress-line` action entries.
    pub omit_suppress_line: bool,
    /// Reason surfaced in `actions_meta` when `omit_suppress_line` is true.
    pub omit_reason: Option<&'static str>,
}

/// Construction-time context for [`HealthFinding::with_actions`].
#[derive(Debug, Clone, Copy)]
pub struct HealthActionContext {
    /// Action-emission options.
    pub opts: HealthActionOptions,
    /// Cyclomatic-complexity ceiling.
    pub max_cyclomatic_threshold: u16,
    /// Cognitive-complexity ceiling.
    pub max_cognitive_threshold: u16,
    /// CRAP ceiling.
    pub max_crap_threshold: f64,
    /// Band below `max_cyclomatic_threshold` where a CRAP-only finding also
    /// gets a secondary `refactor-function` action.
    pub crap_refactor_band: u16,
}

/// Wire envelope for a single complexity finding.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HealthFinding {
    /// Inner complexity-violation payload.
    #[serde(flatten)]
    pub violation: ComplexityViolation,
    /// Machine-actionable fix and suppress hints.
    pub actions: Vec<HealthFindingAction>,
    /// Audit-mode flag indicating whether the finding is new versus the base
    /// snapshot. A complexity finding is new when no base finding has the same
    /// path and function name, when a grown metric exceeds a threshold that
    /// the base finding did not exceed, or when the growth of an exceeded
    /// metric moves it to a higher severity tier. A CRAP score from estimated
    /// coverage, or a CRAP score that the base finding does not have, is not
    /// growth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<bool>,
    /// Audit-mode class of the finding against the base snapshot:
    /// `introduced`, `worsened` or `inherited`. A worsened finding matches a
    /// base finding, is not introduced, and has a higher value in at least one
    /// measured metric. Absent outside an audit with a base snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<crate::AuditFindingAttribution>,
    /// Audit-mode list of the measured metrics that are higher than in the
    /// matched base finding, with the base value and the head value. Present
    /// on a worsened finding, and on an introduced finding that matches a base
    /// finding. Absent when no metric grew.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worsened_metrics: Vec<crate::WorsenedMetric>,
    /// Audit-mode reason why the finding does not gate the verdict. With
    /// `test-file`, the finding is in a test file and `effective_severity` is
    /// `warn`. Absent outside `audit`, and on a finding that gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_exemption: Option<crate::AuditGateExemption>,
    /// Audit-mode metric values of the matched base finding, set on an
    /// inherited finding. Only the review comment text reads them. The JSON
    /// output does not carry them.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub audit_base: Option<crate::AuditBaseMetrics>,
}

impl Deref for HealthFinding {
    type Target = ComplexityViolation;

    fn deref(&self) -> &Self::Target {
        &self.violation
    }
}

impl From<ComplexityViolation> for HealthFinding {
    /// Wrap a violation with empty actions and no `introduced` flag.
    fn from(violation: ComplexityViolation) -> Self {
        Self {
            violation,
            actions: Vec::new(),
            introduced: None,
            attribution: None,
            worsened_metrics: Vec::new(),
            gate_exemption: None,
            audit_base: None,
        }
    }
}

impl HealthFinding {
    /// Construct a wrapper around a pre-computed action list.
    #[must_use]
    pub fn new(
        violation: ComplexityViolation,
        actions: Vec<HealthFindingAction>,
        introduced: Option<bool>,
    ) -> Self {
        Self {
            violation,
            actions,
            introduced,
            attribution: None,
            worsened_metrics: Vec::new(),
            gate_exemption: None,
            audit_base: None,
        }
    }

    /// Construct a wrapper with `actions` computed from the finding and
    /// report-wide context.
    #[must_use]
    pub fn with_actions(violation: ComplexityViolation, ctx: &HealthActionContext) -> Self {
        let actions = build_health_finding_actions(&violation, ctx);
        Self {
            violation,
            actions,
            introduced: None,
            attribution: None,
            worsened_metrics: Vec::new(),
            gate_exemption: None,
            audit_base: None,
        }
    }
}

/// Compute the typed `actions` list for a complexity finding.
#[must_use]
pub fn build_health_finding_actions(
    violation: &ComplexityViolation,
    ctx: &HealthActionContext,
) -> Vec<HealthFindingAction> {
    if violation.exceeded.is_file_lines() {
        return build_file_lines_actions(violation, ctx);
    }
    let name = violation.name.as_str();
    let exceeded = violation.exceeded;
    let includes_crap = exceeded.includes_crap();
    let crap_only = matches!(exceeded, ExceededThreshold::Crap);
    let cyclomatic = violation.cyclomatic;
    let cognitive = violation.cognitive;
    let max_cyclomatic_threshold = violation
        .effective_thresholds
        .map_or(ctx.max_cyclomatic_threshold, |thresholds| {
            thresholds.max_cyclomatic
        });
    let max_cognitive_threshold = violation
        .effective_thresholds
        .map_or(ctx.max_cognitive_threshold, |thresholds| {
            thresholds.max_cognitive
        });
    let max_crap_threshold = violation
        .effective_thresholds
        .map_or(ctx.max_crap_threshold, |thresholds| thresholds.max_crap);
    let full_coverage_can_clear_crap = !includes_crap || f64::from(cyclomatic) < max_crap_threshold;

    let mut actions: Vec<HealthFindingAction> = Vec::new();

    let inherited_from = violation.inherited_from.as_deref();
    if includes_crap
        && let Some(action) = build_crap_coverage_action(
            name,
            violation.coverage_tier,
            full_coverage_can_clear_crap,
            inherited_from,
        )
    {
        actions.push(with_estimated_coverage_note(action, violation));
    }

    let is_template = fallow_types::extract::is_synthetic_template_unit(name);
    let is_component = name == "<component>";
    if should_add_refactor_action(RefactorActionDecision {
        crap_only,
        full_coverage_can_clear_crap,
        cyclomatic,
        cognitive,
        max_cyclomatic_threshold,
        max_cognitive_threshold,
        ctx,
    }) {
        actions.push(build_refactor_action(
            violation,
            name,
            is_template,
            is_component,
        ));
    }

    if !ctx.opts.omit_suppress_line {
        actions.push(build_suppress_action(violation, is_template, is_component));
    }

    actions
}

/// The actions of a file-length finding: split the file, and the file-level
/// suppression. A next-line comment cannot suppress a whole file.
fn build_file_lines_actions(
    violation: &ComplexityViolation,
    ctx: &HealthActionContext,
) -> Vec<HealthFindingAction> {
    let mut actions = vec![HealthFindingAction {
        kind: HealthFindingActionType::SplitFile,
        auto_fixable: false,
        description: format!(
            "Split the file into smaller modules ({} lines, threshold: {})",
            violation.line_count,
            violation.max_file_lines.unwrap_or_default()
        ),
        note: Some(
            "Move cohesive groups of exports into their own modules. Removing unused code also shortens the file"
                .to_string(),
        ),
        comment: None,
        placement: None,
        target_path: None,
    }];
    if !ctx.opts.omit_suppress_line {
        actions.push(suppress_file_action(
            "Suppress with a file-level comment at the top of the file (the comment also hides the function complexity findings of the file)",
            "// fallow-ignore-file complexity",
            "top-of-file",
        ));
    }
    actions
}

#[derive(Clone, Copy)]
struct RefactorActionDecision<'a> {
    crap_only: bool,
    full_coverage_can_clear_crap: bool,
    cyclomatic: u16,
    cognitive: u16,
    max_cyclomatic_threshold: u16,
    max_cognitive_threshold: u16,
    ctx: &'a HealthActionContext,
}

fn should_add_refactor_action(input: RefactorActionDecision<'_>) -> bool {
    let crap_only_needs_complexity_reduction =
        input.crap_only && !input.full_coverage_can_clear_crap;
    let cognitive_floor = input.max_cognitive_threshold / 2;
    let near_cyclomatic_threshold = input.crap_only
        && input.cyclomatic > 0
        && input.cyclomatic
            >= input
                .max_cyclomatic_threshold
                .saturating_sub(input.ctx.crap_refactor_band)
        && input.cognitive >= cognitive_floor;
    !input.crap_only || crap_only_needs_complexity_reduction || near_cyclomatic_threshold
}

fn build_refactor_action(
    violation: &ComplexityViolation,
    name: &str,
    is_template: bool,
    is_component: bool,
) -> HealthFindingAction {
    let is_svelte = violation
        .path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svelte"));
    let (description, note): (String, &str) = if is_component {
        component_refactor_copy(violation)
    } else if is_template && is_svelte {
        // Svelte has an in-file decomposition primitive that fallow scores as
        // its own unit, so the cheap lever is named before the file split.
        (
            format!(
                "Refactor `{name}` to reduce template complexity (move a repeated or deeply nested block into a {{#snippet}}; fallow scores a top-level snippet as its own unit)"
            ),
            "A top-level {#snippet name(...)} becomes its own `<snippet:name>` complexity unit, so in-file extraction moves the score; splitting into a child component also works",
        )
    } else if is_template {
        (
            format!(
                "Refactor `{name}` to reduce template complexity (simplify control flow and bindings)"
            ),
            "Consider splitting complex template branches into smaller components or simpler bindings",
        )
    } else {
        (
            format!(
                "Refactor `{name}` to make it easier to read (use guard clauses, a named predicate, a lookup table, or one branch for cases that repeat)"
            ),
            FUNCTION_REFACTOR_NOTE,
        )
    };
    HealthFindingAction {
        kind: HealthFindingActionType::RefactorFunction,
        auto_fixable: false,
        description,
        note: Some(note.to_string()),
        comment: None,
        placement: None,
        target_path: None,
    }
}

/// The note of the refactor action of a function. A reader that gets only
/// "extract helper functions" splits the function into single-use helpers
/// until each part is under the threshold, which moves the branching and does
/// not remove it (issue #5246). The note names no existing helper to remove:
/// such advice damaged good refactors in the measurement behind this text.
const FUNCTION_REFACTOR_NOTE: &str = "The goal is a function that a new reader can follow; a lower score is welcome, but it is not the goal. Add or confirm tests that pin the current behavior before the refactor. Do not extract a helper only to pass the threshold: a helper with one call site that takes many locals of the caller, or that writes to the state of the caller, is worse than the original. When a part is complex because the problem is complex, that part can stay";

/// Appended to the note of the `add-tests` action. No test reaches the
/// function, so the static reachability report lists its file or export.
const UNTESTED_COMMANDS_NOTE: &str = "`fallow health --coverage-gaps` lists the files and exports that no test reaches; `fallow mutation` shows the code changes that no test detects";

/// Appended to the note of the `increase-coverage` action of a function.
/// Tests reach the function, so `--coverage-gaps` has nothing to list.
const COVERED_COMMANDS_NOTE: &str = "`fallow mutation` shows the code changes that no test detects";

fn component_refactor_copy(violation: &ComplexityViolation) -> (String, &'static str) {
    let rollup = violation.component_rollup.as_ref();
    let class_name = rollup.map_or("the component", |r| r.component.as_str());
    let worst_method = rollup.map_or("the worst class method", |r| {
        r.class_worst_function.as_str()
    });
    let class_cyc = rollup.map_or(0_u16, |r| r.class_cyclomatic);
    let template_cyc = rollup.map_or(0_u16, |r| r.template_cyclomatic);
    (
        format!(
            "Refactor `{class_name}` to reduce component complexity (rolled-up cyclomatic {} = {class_cyc} on `{worst_method}` + {template_cyc} on the template)",
            violation.cyclomatic
        ),
        "Consider splitting the template into smaller components OR making the worst class method easier to read; do not extract a helper from that method only to pass the threshold. The rollup reflects the component as one complexity unit",
    )
}

/// Suppression comment recommended for single-file-component markup templates
/// (`.svelte`, `.vue`, `.astro`). The `//` form is not markup syntax there and
/// would render into the DOM as visible text.
pub const SFC_TEMPLATE_SUPPRESS_COMMENT: &str = "<!-- fallow-ignore-next-line complexity -->";

/// Description of the SFC template suppression action. Names the reported line
/// rather than the top of the template because the synthetic `<template>` unit
/// is anchored at its first contributing construct.
pub const SFC_TEMPLATE_SUPPRESS_DESCRIPTION: &str =
    "Suppress with an HTML comment on the line immediately preceding the reported line";

const DEFAULT_SUPPRESS_COMMENT: &str = "// fallow-ignore-next-line complexity";

fn build_suppress_action(
    violation: &ComplexityViolation,
    is_template: bool,
    is_component: bool,
) -> HealthFindingAction {
    let extension = violation.path.extension().and_then(|ext| ext.to_str());
    if is_template && extension.is_some_and(|ext| ext.eq_ignore_ascii_case("html")) {
        return suppress_file_action(
            "Suppress with an HTML comment at the top of the template",
            "<!-- fallow-ignore-file complexity -->",
            "top-of-template",
        );
    }
    if is_template
        && extension.is_some_and(|ext| {
            ext.eq_ignore_ascii_case("svelte")
                || ext.eq_ignore_ascii_case("vue")
                || ext.eq_ignore_ascii_case("astro")
        })
    {
        return suppress_line_action(
            SFC_TEMPLATE_SUPPRESS_DESCRIPTION,
            SFC_TEMPLATE_SUPPRESS_COMMENT,
            "above-template-anchor-line",
        );
    }
    if is_template {
        return suppress_line_action(
            "Suppress with an inline comment above the Angular decorator",
            DEFAULT_SUPPRESS_COMMENT,
            "above-angular-decorator",
        );
    }
    if is_component {
        return suppress_line_action(
            "Suppress with an inline comment above the worst class method (the rollup is anchored at that method's line, so a comment above it hides both the function finding and the rollup)",
            DEFAULT_SUPPRESS_COMMENT,
            "above-component-worst-method",
        );
    }
    suppress_line_action(
        "Suppress with an inline comment above the function declaration",
        DEFAULT_SUPPRESS_COMMENT,
        "above-function-declaration",
    )
}

fn suppress_file_action(description: &str, comment: &str, placement: &str) -> HealthFindingAction {
    HealthFindingAction {
        kind: HealthFindingActionType::SuppressFile,
        auto_fixable: false,
        description: description.to_string(),
        note: None,
        comment: Some(comment.to_string()),
        placement: Some(placement.to_string()),
        target_path: None,
    }
}

fn suppress_line_action(description: &str, comment: &str, placement: &str) -> HealthFindingAction {
    HealthFindingAction {
        kind: HealthFindingActionType::SuppressLine,
        auto_fixable: false,
        description: description.to_string(),
        note: None,
        comment: Some(comment.to_string()),
        placement: Some(placement.to_string()),
        target_path: None,
    }
}

/// Appended to the note of the coverage action when the CRAP score uses
/// estimated coverage. A reader that cannot see the estimate treats the score
/// as a measurement and refactors a function that only needs tests.
const ESTIMATED_COVERAGE_ACTION_NOTE: &str = "This CRAP score uses estimated coverage from static test reachability (`coverage_source`), not a measurement; pass `--coverage <coverage-final.json>` for a measured score";

fn with_estimated_coverage_note(
    mut action: HealthFindingAction,
    violation: &ComplexityViolation,
) -> HealthFindingAction {
    if violation.crap_is_estimated() {
        let note = match action.note.take() {
            Some(note) => format!("{note}. {ESTIMATED_COVERAGE_ACTION_NOTE}"),
            None => ESTIMATED_COVERAGE_ACTION_NOTE.to_string(),
        };
        action.note = Some(note);
    }
    action
}

/// Build the coverage-leaning action for a CRAP-contributing finding.
///
/// Synthetic template-family units never reach this builder: they are
/// excluded from the CRAP dimension at the scoring choke point, so their
/// findings never carry `exceeded: crap` (issue #2235).
fn build_crap_coverage_action(
    name: &str,
    tier: Option<CoverageTier>,
    full_coverage_can_clear_crap: bool,
    inherited_from: Option<&Path>,
) -> Option<HealthFindingAction> {
    if !full_coverage_can_clear_crap {
        return None;
    }

    if let Some(owner) = inherited_from {
        let owner_str = owner.to_string_lossy().into_owned();
        return Some(HealthFindingAction {
            kind: HealthFindingActionType::IncreaseCoverage,
            auto_fixable: false,
            description: format!(
                "Increase test coverage on `{owner_str}` (the CRAP score on `{name}` is inherited from this Angular component; add component tests there rather than against the template)"
            ),
            note: Some(
                "CRAP = CC^2 * (1 - cov/100)^3 + CC; .html templates are exercised through their @Component class, so the test target is the .ts file referenced by `inherited_from`".to_string(),
            ),
            comment: None,
            placement: None,
            target_path: Some(owner_str),
        });
    }

    match tier {
        Some(CoverageTier::Partial | CoverageTier::High) => Some(HealthFindingAction {
            kind: HealthFindingActionType::IncreaseCoverage,
            auto_fixable: false,
            description: format!(
                "Increase test coverage for `{name}` (file is reachable from existing tests; add targeted assertions for uncovered branches)"
            ),
            note: Some(format!(
                "CRAP = CC^2 * (1 - cov/100)^3 + CC; targeted branch coverage is more efficient than scaffolding new test files when the file already has coverage. {COVERED_COMMANDS_NOTE}"
            )),
            comment: None,
            placement: None,
            target_path: None,
        }),
        _ => Some(HealthFindingAction {
            kind: HealthFindingActionType::AddTests,
            auto_fixable: false,
            description: format!(
                "Add test coverage for `{name}` to lower its CRAP score (coverage reduces risk even without refactoring)"
            ),
            note: Some(format!(
                "CRAP = CC^2 * (1 - cov/100)^3 + CC; higher coverage is the fastest way to bring CRAP under threshold. {UNTESTED_COMMANDS_NOTE}"
            )),
            comment: None,
            placement: None,
            target_path: None,
        }),
    }
}

/// Wire envelope for a single hotspot entry.
///
/// Flattens [`HotspotEntry`] for wire continuity and adds the typed
/// `actions` list. The `#[serde(flatten)]` keeps each `hotspots[]` item
/// byte-identical to the pre-wrapper shape: inner fields (`path`,
/// `score`, `commits`, `weighted_commits`, ...) sit at the top level
/// alongside `actions`. Optional inner fields (`ownership`,
/// `is_test_path`) keep their original `skip_serializing_if` behaviour
/// because serde applies the flatten before the parent serializer runs.
///
/// Construct via [`HotspotFinding::with_actions`] in the typical health
/// pipeline (the typed action builder operates on the inner
/// [`HotspotEntry`]) or via [`HotspotFinding::from`] for fixture and
/// test code.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HotspotFinding {
    /// Inner hotspot payload. Flattened on the wire.
    #[serde(flatten)]
    pub entry: HotspotEntry,
    /// Machine-actionable refactor and review hints. Always populated;
    /// the list never empties because the action selector unconditionally
    /// emits `refactor-file` plus `add-tests`. Ownership-derived variants
    /// (`low-bus-factor`, `unowned-hotspot`, `ownership-drift`) are
    /// appended when `--ownership` is active and the corresponding signal
    /// fires.
    pub actions: Vec<HotspotAction>,
}

impl Deref for HotspotFinding {
    type Target = HotspotEntry;

    fn deref(&self) -> &Self::Target {
        &self.entry
    }
}

impl From<HotspotEntry> for HotspotFinding {
    /// Convenience conversion: wrap a hotspot entry with an empty
    /// `actions` list. Used by tests and fixture builders. Production
    /// code should call [`HotspotFinding::with_actions`] so the wire
    /// shape carries the typed actions.
    fn from(entry: HotspotEntry) -> Self {
        Self {
            entry,
            actions: Vec::new(),
        }
    }
}

impl HotspotFinding {
    /// Construct a wrapper with the `actions` list computed from the
    /// hotspot's measured signals plus its ownership block (when
    /// present).
    ///
    /// `root` is the project root used to strip the absolute
    /// [`HotspotEntry::path`] when composing action descriptions like
    /// `"Refactor `{path}`, ..."`.
    /// The JSON post-pass that this wrapper retires ran AFTER
    /// `strip_root_prefix`, so the typed builder must apply the same
    /// stripping here for byte-identical wire output.
    #[must_use]
    pub fn with_actions(entry: HotspotEntry, root: &Path) -> Self {
        let actions = build_hotspot_actions(&entry, root);
        Self { entry, actions }
    }
}

/// Compute the typed `actions` list for a hotspot entry.
///
/// The list always begins with `refactor-file` plus `add-tests`. The
/// ownership-derived variants (`low-bus-factor`, `unowned-hotspot`,
/// `ownership-drift`) are appended when [`HotspotEntry::ownership`] is
/// present and the corresponding signal fires.
fn build_hotspot_actions(entry: &HotspotEntry, root: &Path) -> Vec<HotspotAction> {
    let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
    let path = relative.to_string_lossy().replace('\\', "/");
    let mut actions = base_hotspot_actions(&path);
    if let Some(ownership) = entry.ownership.as_ref() {
        append_ownership_hotspot_actions(&mut actions, ownership, &path);
    }
    actions
}

fn base_hotspot_actions(path: &str) -> Vec<HotspotAction> {
    vec![
        HotspotAction {
            kind: HotspotActionType::RefactorFile,
            auto_fixable: false,
            description: format!(
                "Refactor `{path}`, high complexity combined with frequent changes makes this a maintenance risk"
            ),
            note: Some(
                "Prioritize extracting complex functions, adding tests, or splitting the module"
                    .to_string(),
            ),
            suggested_pattern: None,
            heuristic: None,
        },
        HotspotAction {
            kind: HotspotActionType::AddTests,
            auto_fixable: false,
            description: format!("Add test coverage for `{path}` to reduce change risk"),
            note: Some(
                "Frequently changed complex files benefit most from comprehensive test coverage"
                    .to_string(),
            ),
            suggested_pattern: None,
            heuristic: None,
        },
    ]
}

fn append_ownership_hotspot_actions(
    actions: &mut Vec<HotspotAction>,
    ownership: &OwnershipMetrics,
    path: &str,
) {
    if ownership.bus_factor == 1 {
        actions.push(low_bus_factor_action(ownership, path));
    }

    if ownership.unowned == Some(true) {
        actions.push(unowned_hotspot_action(path));
    }

    if ownership.ownership_state == OwnershipState::Drifting && ownership.drift {
        actions.push(ownership_drift_action(ownership, path));
    }
}

fn low_bus_factor_action(ownership: &OwnershipMetrics, path: &str) -> HotspotAction {
    let top = &ownership.top_contributor;
    let owner = top.identifier.as_str();
    HotspotAction {
        kind: HotspotActionType::LowBusFactor,
        auto_fixable: false,
        description: format!(
            "{owner} is the sole recent contributor to `{path}`; adding a second reviewer reduces knowledge-loss risk"
        ),
        note: low_bus_factor_note(ownership),
        suggested_pattern: None,
        heuristic: None,
    }
}

fn low_bus_factor_note(ownership: &OwnershipMetrics) -> Option<String> {
    let suggested: Vec<&str> = ownership
        .suggested_reviewers
        .iter()
        .map(|r| r.identifier.as_str())
        .collect();
    if suggested.is_empty() {
        return (ownership.top_contributor.commits < 5).then(|| {
            "Single recent contributor on a low-commit file. Consider a pair review for major changes."
                .to_string()
        });
    }

    let list = suggested
        .iter()
        .map(|s| format!("@{s}"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("Candidate reviewers: {list}"))
}

fn unowned_hotspot_action(path: &str) -> HotspotAction {
    HotspotAction {
        kind: HotspotActionType::UnownedHotspot,
        auto_fixable: false,
        description: format!("Add a CODEOWNERS entry for `{path}`"),
        note: Some(
            "Frequently-changed files without declared owners create review bottlenecks"
                .to_string(),
        ),
        suggested_pattern: Some(suggest_codeowners_pattern(path)),
        heuristic: Some(HotspotActionHeuristic::DirectoryDeepest),
    }
}

fn ownership_drift_action(ownership: &OwnershipMetrics, path: &str) -> HotspotAction {
    let reason = ownership
        .drift_reason
        .as_deref()
        .unwrap_or("ownership has shifted from the original author");
    HotspotAction {
        kind: HotspotActionType::OwnershipDrift,
        auto_fixable: false,
        description: format!("Update CODEOWNERS for `{path}`: {reason}"),
        note: Some(
            "Drift suggests the declared or original owner is no longer the right reviewer"
                .to_string(),
        ),
        suggested_pattern: None,
        heuristic: None,
    }
}

/// Suggest a CODEOWNERS pattern for an unowned hotspot.
///
/// Picks the deepest directory containing the file
/// (e.g. `src/api/users/handlers.ts` -> `/src/api/users/`) so agents can
/// paste a tightly-scoped default. Earlier versions used the first two
/// directory levels but that catches too many siblings in monorepos
/// (`/src/api/` could span 200 files across 8 sub-domains). The deepest
/// directory keeps the suggestion reviewable while still being a directory
/// pattern rather than a per-file rule.
///
/// The action emits this alongside
/// [`HotspotActionHeuristic::DirectoryDeepest`] so consumers can branch
/// on the strategy if it evolves.
fn suggest_codeowners_pattern(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    let mut components: Vec<&str> = trimmed.split('/').collect();
    components.pop(); // drop the file itself
    if components.is_empty() {
        return format!("/{trimmed}");
    }
    format!("/{}/", components.join("/"))
}

/// Wire envelope for a single refactoring target.
///
/// Flattens [`RefactoringTarget`] for wire continuity and adds the typed
/// `actions` list. The `#[serde(flatten)]` keeps each `targets[]` item
/// byte-identical to the pre-wrapper shape: inner fields (`path`,
/// `priority`, `efficiency`, `recommendation`, `category`, ...) sit at
/// the top level alongside `actions`. Optional inner fields (`factors`,
/// `evidence`) keep their original `skip_serializing_if` behaviour.
///
/// Construct via [`RefactoringTargetFinding::with_actions`] in the
/// typical health pipeline or via [`RefactoringTargetFinding::from`] for
/// fixture and test code.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RefactoringTargetFinding {
    /// Inner refactoring target payload. Flattened on the wire.
    #[serde(flatten)]
    pub target: RefactoringTarget,
    /// Machine-actionable refactoring and suppression hints. Always
    /// populated; the list never empties because the action selector
    /// unconditionally emits `apply-refactoring`. A trailing
    /// `suppress-line` is appended only when the target carries
    /// [`RefactoringTarget::evidence`] linking to specific functions.
    pub actions: Vec<RefactoringTargetAction>,
}

impl Deref for RefactoringTargetFinding {
    type Target = RefactoringTarget;

    fn deref(&self) -> &Self::Target {
        &self.target
    }
}

impl From<RefactoringTarget> for RefactoringTargetFinding {
    /// Convenience conversion: wrap a refactoring target with an empty
    /// `actions` list. Used by tests and fixture builders. Production
    /// code should call [`RefactoringTargetFinding::with_actions`] so
    /// the wire shape carries the typed actions.
    fn from(target: RefactoringTarget) -> Self {
        Self {
            target,
            actions: Vec::new(),
        }
    }
}

impl RefactoringTargetFinding {
    /// Construct a wrapper with the `actions` list computed from the
    /// target's `recommendation`, `category`, and optional `evidence`.
    ///
    /// Asymmetry with [`HotspotFinding::with_actions`]: this constructor
    /// does NOT take a `root: &Path` because refactoring-target action
    /// descriptions never interpolate the file path; they pass
    /// [`RefactoringTarget::recommendation`] verbatim into the
    /// `apply-refactoring` action. The [`RefactoringTarget::category`]
    /// field flows into the action's `category` field as the serde
    /// snake-case form.
    #[must_use]
    pub fn with_actions(target: RefactoringTarget) -> Self {
        let actions = build_refactoring_target_actions(&target);
        Self { target, actions }
    }
}

/// Compute the typed `actions` list for a refactoring target.
///
/// The list always begins with `apply-refactoring`. A trailing
/// `suppress-line` is appended only when the target carries
/// [`RefactoringTarget::evidence`] linking to specific functions.
fn build_refactoring_target_actions(target: &RefactoringTarget) -> Vec<RefactoringTargetAction> {
    let mut actions = vec![RefactoringTargetAction {
        kind: RefactoringTargetActionType::ApplyRefactoring,
        auto_fixable: false,
        description: target.recommendation.clone(),
        category: Some(category_snake_case(&target.category).to_string()),
        comment: None,
    }];

    // A hidden-coupling target has no complexity finding to suppress.
    if target.evidence.is_some()
        && !matches!(
            target.category,
            RecommendationCategory::ResolveHiddenCoupling
        )
    {
        actions.push(RefactoringTargetAction {
            kind: RefactoringTargetActionType::SuppressLine,
            auto_fixable: false,
            description: "Suppress the underlying complexity finding".to_string(),
            category: None,
            comment: Some("// fallow-ignore-next-line complexity".to_string()),
        });
    }

    actions
}

/// Serde-rename_all-snake_case form of a [`RecommendationCategory`]
/// variant.
///
/// `RefactoringTargetAction.category` is `Option<String>` carrying the
/// serde-encoded form of [`RecommendationCategory`]. The JSON post-pass
/// retired by issue #408 read this string from the serialized JSON
/// value; the typed action builder needs the same form without paying
/// for a serde round-trip per target. The
/// `recommendation_category_snake_case_round_trips` test in this module
/// asserts every variant matches `serde_json::to_value` byte-for-byte,
/// so silent drift between this function and the
/// `#[serde(rename_all = "snake_case")]` attribute is caught at test
/// time.
const fn category_snake_case(cat: &RecommendationCategory) -> &'static str {
    match cat {
        RecommendationCategory::UrgentChurnComplexity => "urgent_churn_complexity",
        RecommendationCategory::BreakCircularDependency => "break_circular_dependency",
        RecommendationCategory::SplitHighImpact => "split_high_impact",
        RecommendationCategory::RemoveDeadCode => "remove_dead_code",
        RecommendationCategory::ExtractComplexFunctions => "extract_complex_functions",
        RecommendationCategory::ExtractDependencies => "extract_dependencies",
        RecommendationCategory::AddTestCoverage => "add_test_coverage",
        RecommendationCategory::ResolveHiddenCoupling => "resolve_hidden_coupling",
    }
}

#[cfg(test)]
mod hotspot_target_tests {
    use super::*;
    use crate::{
        Confidence, ContributorEntry, ContributorIdentifierFormat, EffortEstimate,
        EvidenceFunction, OwnershipMetrics, OwnershipState, TargetEvidence,
    };
    use fallow_types::churn::ChurnTrend;
    use std::path::PathBuf;

    fn sample_entry(path: &str) -> HotspotEntry {
        HotspotEntry {
            path: PathBuf::from(path),
            score: 80.0,
            commits: 12,
            weighted_commits: 8.0,
            lines_added: 100,
            lines_deleted: 40,
            complexity_density: 1.5,
            fan_in: 3,
            trend: ChurnTrend::Stable,
            median_files_per_commit: None,
            median_lines_per_commit: None,
            ownership: None,
            is_test_path: false,
        }
    }

    fn contributor(identifier: &str, commits: u32) -> ContributorEntry {
        ContributorEntry {
            identifier: identifier.to_string(),
            format: ContributorIdentifierFormat::Handle,
            share: 1.0,
            stale_days: 1,
            commits,
        }
    }

    fn sample_target() -> RefactoringTarget {
        RefactoringTarget {
            path: PathBuf::from("/root/src/foo.ts"),
            priority: 75.0,
            efficiency: 75.0,
            recommendation: "Extract `handleRequest` into helpers".to_string(),
            category: RecommendationCategory::ExtractComplexFunctions,
            effort: EffortEstimate::Low,
            confidence: Confidence::High,
            factors: Vec::new(),
            evidence: None,
        }
    }

    #[test]
    fn hotspot_finding_flattens_inner_fields_at_top_level() {
        let entry = sample_entry("/root/src/api.ts");
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let json = serde_json::to_value(&finding).expect("hotspot finding should serialize");
        let obj = json
            .as_object()
            .expect("hotspot finding should serialize as object");
        assert!(obj.contains_key("score"));
        assert!(obj.contains_key("commits"));
        assert!(obj.contains_key("weighted_commits"));
        assert!(obj.contains_key("actions"));
        assert!(!obj.contains_key("ownership"));
        assert!(!obj.contains_key("is_test_path"));
    }

    #[test]
    fn hotspot_actions_default_pair_when_ownership_absent() {
        let entry = sample_entry("/root/src/api.ts");
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        assert_eq!(finding.actions.len(), 2);
        assert_eq!(finding.actions[0].kind, HotspotActionType::RefactorFile);
        assert_eq!(finding.actions[1].kind, HotspotActionType::AddTests);
        assert!(finding.actions[0].description.contains("src/api.ts"));
    }

    #[test]
    fn hotspot_low_bus_factor_with_suggested_reviewers_lists_them() {
        let mut entry = sample_entry("/root/src/api.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 1,
            contributor_count: 1,
            top_contributor: contributor("alice", 30),
            recent_contributors: Vec::new(),
            suggested_reviewers: vec![contributor("bob", 4), contributor("carol", 2)],
            declared_owner: None,
            unowned: None,
            ownership_state: OwnershipState::Active,
            drift: false,
            drift_reason: None,
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let low_bus = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::LowBusFactor)
            .expect("low-bus-factor action present");
        assert_eq!(
            low_bus.note.as_deref(),
            Some("Candidate reviewers: @bob, @carol"),
        );
    }

    #[test]
    fn hotspot_low_bus_factor_softens_for_low_commit_files() {
        let mut entry = sample_entry("/root/src/api.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 1,
            contributor_count: 1,
            top_contributor: contributor("alice", 3),
            recent_contributors: Vec::new(),
            suggested_reviewers: Vec::new(),
            declared_owner: None,
            unowned: None,
            ownership_state: OwnershipState::Active,
            drift: false,
            drift_reason: None,
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let low_bus = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::LowBusFactor)
            .expect("low-bus-factor action present");
        assert_eq!(
            low_bus.note.as_deref(),
            Some(
                "Single recent contributor on a low-commit file. Consider a pair review for major changes.",
            ),
        );
    }

    #[test]
    fn hotspot_low_bus_factor_omits_note_for_high_commit_no_reviewers() {
        let mut entry = sample_entry("/root/src/api.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 1,
            contributor_count: 1,
            top_contributor: contributor("alice", 50),
            recent_contributors: Vec::new(),
            suggested_reviewers: Vec::new(),
            declared_owner: None,
            unowned: None,
            ownership_state: OwnershipState::Active,
            drift: false,
            drift_reason: None,
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let low_bus = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::LowBusFactor)
            .expect("low-bus-factor action present");
        assert!(low_bus.note.is_none());
    }

    #[test]
    fn hotspot_unowned_action_carries_deepest_directory_pattern() {
        let mut entry = sample_entry("/root/src/api/users/handlers.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 2,
            contributor_count: 3,
            top_contributor: contributor("alice", 10),
            recent_contributors: Vec::new(),
            suggested_reviewers: Vec::new(),
            declared_owner: None,
            unowned: Some(true),
            ownership_state: OwnershipState::Unowned,
            drift: false,
            drift_reason: None,
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let unowned = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::UnownedHotspot)
            .expect("unowned-hotspot action present");
        assert_eq!(
            unowned.suggested_pattern.as_deref(),
            Some("/src/api/users/")
        );
        assert_eq!(
            unowned.heuristic,
            Some(HotspotActionHeuristic::DirectoryDeepest)
        );
    }

    #[test]
    fn hotspot_action_descriptions_normalise_windows_separators() {
        let mut entry = sample_entry("src\\api\\users.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 2,
            contributor_count: 3,
            top_contributor: contributor("alice", 10),
            recent_contributors: Vec::new(),
            suggested_reviewers: Vec::new(),
            declared_owner: None,
            unowned: Some(true),
            ownership_state: OwnershipState::Unowned,
            drift: false,
            drift_reason: None,
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let refactor = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::RefactorFile)
            .expect("refactor-file action present");
        assert!(refactor.description.contains("src/api/users.ts"));
        assert!(!refactor.description.contains('\\'));
        let unowned = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::UnownedHotspot)
            .expect("unowned-hotspot action present");
        assert_eq!(unowned.suggested_pattern.as_deref(), Some("/src/api/"));
    }

    #[test]
    fn hotspot_drift_action_uses_provided_reason() {
        let mut entry = sample_entry("/root/src/api.ts");
        entry.ownership = Some(OwnershipMetrics {
            bus_factor: 2,
            contributor_count: 4,
            top_contributor: contributor("alice", 10),
            recent_contributors: Vec::new(),
            suggested_reviewers: Vec::new(),
            declared_owner: None,
            unowned: Some(false),
            ownership_state: OwnershipState::Drifting,
            drift: true,
            drift_reason: Some("top contributor changed in last 6 months".to_string()),
        });
        let finding = HotspotFinding::with_actions(entry, Path::new("/root"));
        let drift = finding
            .actions
            .iter()
            .find(|a| a.kind == HotspotActionType::OwnershipDrift)
            .expect("ownership-drift action present");
        assert!(
            drift
                .description
                .contains("top contributor changed in last 6 months"),
        );
    }

    #[test]
    fn refactoring_target_finding_flattens_inner_fields_at_top_level() {
        let target = sample_target();
        let finding = RefactoringTargetFinding::with_actions(target);
        let json =
            serde_json::to_value(&finding).expect("refactoring target finding should serialize");
        let obj = json
            .as_object()
            .expect("refactoring target finding should serialize as object");
        assert!(obj.contains_key("priority"));
        assert!(obj.contains_key("efficiency"));
        assert!(obj.contains_key("recommendation"));
        assert!(obj.contains_key("category"));
        assert!(obj.contains_key("actions"));
        assert!(!obj.contains_key("factors"));
        assert!(!obj.contains_key("evidence"));
    }

    #[test]
    fn refactoring_target_actions_default_to_apply_only_without_evidence() {
        let target = sample_target();
        let finding = RefactoringTargetFinding::with_actions(target);
        assert_eq!(finding.actions.len(), 1);
        assert_eq!(
            finding.actions[0].kind,
            RefactoringTargetActionType::ApplyRefactoring,
        );
        assert_eq!(
            finding.actions[0].category.as_deref(),
            Some("extract_complex_functions"),
        );
        assert_eq!(
            finding.actions[0].description,
            "Extract `handleRequest` into helpers",
        );
    }

    #[test]
    fn refactoring_target_actions_append_suppress_when_evidence_present() {
        let mut target = sample_target();
        target.evidence = Some(TargetEvidence {
            unused_exports: Vec::new(),
            complex_functions: vec![EvidenceFunction {
                name: "handleRequest".to_string(),
                line: 12,
                cognitive: 30,
            }],
            cycle_path: Vec::new(),
            ..Default::default()
        });
        let finding = RefactoringTargetFinding::with_actions(target);
        assert_eq!(finding.actions.len(), 2);
        assert_eq!(
            finding.actions[1].kind,
            RefactoringTargetActionType::SuppressLine,
        );
        assert_eq!(
            finding.actions[1].comment.as_deref(),
            Some("// fallow-ignore-next-line complexity"),
        );
    }

    #[test]
    fn codeowners_pattern_uses_deepest_directory() {
        assert_eq!(
            suggest_codeowners_pattern("src/api/users/handlers.ts"),
            "/src/api/users/",
        );
    }

    #[test]
    fn codeowners_pattern_for_root_file() {
        assert_eq!(suggest_codeowners_pattern("README.md"), "/README.md");
    }

    #[test]
    fn codeowners_pattern_normalizes_backslashes() {
        assert_eq!(
            suggest_codeowners_pattern("src\\api\\users.ts"),
            "/src/api/",
        );
    }

    #[test]
    fn codeowners_pattern_two_level_path() {
        assert_eq!(suggest_codeowners_pattern("src/foo.ts"), "/src/");
    }

    #[test]
    fn recommendation_category_snake_case_round_trips_through_serde() {
        let variants = [
            RecommendationCategory::UrgentChurnComplexity,
            RecommendationCategory::BreakCircularDependency,
            RecommendationCategory::SplitHighImpact,
            RecommendationCategory::RemoveDeadCode,
            RecommendationCategory::ExtractComplexFunctions,
            RecommendationCategory::ExtractDependencies,
            RecommendationCategory::AddTestCoverage,
            RecommendationCategory::ResolveHiddenCoupling,
        ];
        for cat in &variants {
            let via_serde = serde_json::to_value(cat).expect("category should serialize");
            let serde_str = via_serde
                .as_str()
                .expect("category should serialize as string");
            assert_eq!(
                serde_str,
                category_snake_case(cat),
                "category_snake_case for {cat:?} drifted from serde rename_all",
            );
        }
    }
}

#[cfg(test)]
mod crap_action_tests {
    use super::*;

    #[test]
    fn inherited_coverage_redirects_to_the_owning_component() {
        let owner = Path::new("src/host.component.ts");
        let action = build_crap_coverage_action("<template>", None, true, Some(owner))
            .expect("an inherited-coverage finding gets an action");
        assert!(matches!(
            action.kind,
            HealthFindingActionType::IncreaseCoverage
        ));
        assert_eq!(action.target_path.as_deref(), Some("src/host.component.ts"));
    }

    #[test]
    fn a_real_function_with_no_coverage_still_gets_add_tests() {
        let action = build_crap_coverage_action("parseExpression", None, true, None)
            .expect("an untested function gets an action");
        assert!(matches!(action.kind, HealthFindingActionType::AddTests));
    }

    fn crap_only_violation(source: Option<crate::CoverageSource>) -> crate::ComplexityViolation {
        crate::ComplexityViolation {
            path: std::path::PathBuf::from("src/reducer.ts"),
            name: "reduce".to_string(),
            line: 1,
            cyclomatic: 8,
            cognitive: 1,
            exceeded: ExceededThreshold::Crap,
            crap: Some(72.0),
            coverage_tier: Some(CoverageTier::None),
            coverage_source: source,
            ..Default::default()
        }
    }

    fn crap_action_context() -> HealthActionContext {
        HealthActionContext {
            opts: HealthActionOptions::default(),
            max_cyclomatic_threshold: 20,
            max_cognitive_threshold: 15,
            max_crap_threshold: 30.0,
            crap_refactor_band: 5,
        }
    }

    #[test]
    fn estimated_crap_coverage_action_says_the_score_is_an_estimate() {
        let actions = build_health_finding_actions(
            &crap_only_violation(Some(crate::CoverageSource::Estimated)),
            &crap_action_context(),
        );
        let note = actions[0].note.as_deref().unwrap_or_default();
        assert!(matches!(actions[0].kind, HealthFindingActionType::AddTests));
        assert!(note.contains("estimated coverage"), "{note}");
        assert!(note.contains("--coverage <coverage-final.json>"), "{note}");
    }

    #[test]
    fn measured_crap_coverage_action_has_no_estimate_note() {
        let actions = build_health_finding_actions(
            &crap_only_violation(Some(crate::CoverageSource::Istanbul)),
            &crap_action_context(),
        );
        let note = actions[0].note.as_deref().unwrap_or_default();
        assert!(!note.contains("estimated coverage"), "{note}");
    }

    #[test]
    fn snippet_units_on_svelte_route_to_the_sfc_suppress_comment() {
        let mut violation = crate::ComplexityViolation {
            path: std::path::PathBuf::from("src/Widget.svelte"),
            name: "<snippet:rowBody>".to_string(),
            line: 12,
            col: 2,
            cyclomatic: 16,
            standard_cyclomatic: None,
            cognitive: 13,
            line_count: 20,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            react_hook_profile: None,
            exceeded: ExceededThreshold::Cognitive,
            severity: crate::FindingSeverity::Moderate,
            effective_severity: None,
            crap: None,
            mutation: None,
            coverage_pct: None,
            coverage_tier: None,
            coverage_source: None,
            inherited_from: None,
            component_rollup: None,
            contributions: Vec::new(),
            effective_thresholds: None,
            threshold_source: None,
            override_comment_line: None,
            max_file_lines: None,
        };
        let action = build_suppress_action(&violation, true, false);
        assert_eq!(
            action.comment.as_deref(),
            Some(SFC_TEMPLATE_SUPPRESS_COMMENT),
            "a // comment is rendered text in Svelte markup and suppresses nothing"
        );
        assert_eq!(
            action.placement.as_deref(),
            Some("above-template-anchor-line")
        );

        violation.name = "<template>".to_string();
        let template_action = build_suppress_action(&violation, true, false);
        assert_eq!(
            template_action.placement.as_deref(),
            Some("above-template-anchor-line")
        );
    }
}

#[cfg(test)]
#[path = "health_findings_advice_tests.rs"]
mod advice_tests;
