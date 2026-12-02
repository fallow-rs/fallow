use std::path::PathBuf;

use fallow_types::output_health::{HealthFindingAction, HealthFindingActionType};

use super::{HealthActionContext, HealthActionOptions, build_health_finding_actions};
use crate::{ComplexityViolation, CoverageTier, ExceededThreshold, FindingSeverity};

const CTX: HealthActionContext = HealthActionContext {
    opts: HealthActionOptions {
        omit_suppress_line: false,
        omit_reason: None,
    },
    max_cyclomatic_threshold: 20,
    max_cognitive_threshold: 15,
    max_crap_threshold: 30.0,
    crap_refactor_band: 5,
};

fn violation(exceeded: ExceededThreshold, cyclomatic: u16, cognitive: u16) -> ComplexityViolation {
    ComplexityViolation {
        path: PathBuf::from("src/parse.ts"),
        name: "parseRow".to_string(),
        line: 12,
        col: 0,
        cyclomatic,
        standard_cyclomatic: None,
        cognitive,
        line_count: 80,
        param_count: 2,
        react_hook_count: 0,
        react_jsx_max_depth: 0,
        react_prop_count: 0,
        react_hook_profile: None,
        exceeded,
        severity: FindingSeverity::Moderate,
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
    }
}

fn action_of(
    actions: &[HealthFindingAction],
    kind: HealthFindingActionType,
) -> &HealthFindingAction {
    actions
        .iter()
        .find(|action| action.kind == kind)
        .unwrap_or_else(|| panic!("no {kind:?} action in {actions:?}"))
}

fn text_of(action: &HealthFindingAction) -> String {
    format!(
        "{} {}",
        action.description,
        action.note.as_deref().unwrap_or_default()
    )
}

#[test]
fn function_refactor_action_names_readability_as_the_goal() {
    let actions =
        build_health_finding_actions(&violation(ExceededThreshold::Cognitive, 9, 24), &CTX);
    let refactor = action_of(&actions, HealthFindingActionType::RefactorFunction);
    let text = text_of(refactor);

    assert!(refactor.description.contains("`parseRow`"));
    assert!(
        text.contains("easier to read"),
        "the text must name readability as the goal: {text}"
    );
    assert!(
        text.contains("not the goal"),
        "the text must say that the score is not the goal: {text}"
    );
    for technique in ["guard clauses", "named predicate", "lookup table"] {
        assert!(text.contains(technique), "missing `{technique}`: {text}");
    }
}

#[test]
fn function_refactor_action_warns_against_a_helper_that_only_moves_code() {
    let actions = build_health_finding_actions(&violation(ExceededThreshold::Both, 26, 31), &CTX);
    let text = text_of(action_of(
        &actions,
        HealthFindingActionType::RefactorFunction,
    ));

    assert!(
        text.contains("only to pass the threshold"),
        "the text must refuse a helper that exists only for the threshold: {text}"
    );
    assert!(
        text.contains("one call site"),
        "the text must describe the helper that is worse than the original: {text}"
    );
    assert!(
        text.contains("can stay"),
        "the text must allow a part that is complex because the problem is complex: {text}"
    );
    assert!(
        !text.contains("extract helper functions") && !text.contains("Split into smaller"),
        "the text must not tell the reader to split the function: {text}"
    );
}

#[test]
fn function_refactor_action_puts_tests_before_the_refactor() {
    let actions =
        build_health_finding_actions(&violation(ExceededThreshold::Cyclomatic, 24, 10), &CTX);
    let text = text_of(action_of(
        &actions,
        HealthFindingActionType::RefactorFunction,
    ));

    assert!(
        text.contains("tests") && text.contains("before"),
        "the text must put tests of the current behavior first: {text}"
    );
}

#[test]
fn function_refactor_action_does_not_tell_the_reader_to_undo_a_split() {
    let actions =
        build_health_finding_actions(&violation(ExceededThreshold::Cognitive, 9, 24), &CTX);
    let text = text_of(action_of(
        &actions,
        HealthFindingActionType::RefactorFunction,
    ))
    .to_lowercase();

    for phrase in ["inline", "undo", "revert", "merge the helper"] {
        assert!(
            !text.contains(phrase),
            "the text must not ask for the removal of an existing helper (`{phrase}`): {text}"
        );
    }
}

#[test]
fn crap_only_finding_advises_tests_and_no_refactor() {
    let mut untested = violation(ExceededThreshold::Crap, 8, 4);
    untested.crap = Some(72.0);
    untested.coverage_tier = Some(CoverageTier::None);
    let actions = build_health_finding_actions(&untested, &CTX);

    assert_eq!(actions[0].kind, HealthFindingActionType::AddTests);
    assert!(
        actions
            .iter()
            .all(|action| action.kind != HealthFindingActionType::RefactorFunction),
        "a CRAP finding that coverage can clear gets no refactor advice: {actions:?}"
    );
    let text = text_of(&actions[0]);
    assert!(text.contains("`fallow health --coverage-gaps`"), "{text}");
    assert!(text.contains("`fallow mutation`"), "{text}");
}

#[test]
fn partly_covered_crap_finding_points_to_the_test_commands() {
    let mut partial = violation(ExceededThreshold::Crap, 8, 4);
    partial.crap = Some(41.0);
    partial.coverage_tier = Some(CoverageTier::Partial);
    let actions = build_health_finding_actions(&partial, &CTX);

    assert_eq!(actions[0].kind, HealthFindingActionType::IncreaseCoverage);
    let text = text_of(&actions[0]);
    assert!(text.contains("`fallow mutation`"), "{text}");
    assert!(
        !text.contains("--coverage-gaps"),
        "tests reach the function, so the reachability report has nothing to list: {text}"
    );
}

#[test]
fn component_rollup_action_does_not_ask_for_helpers() {
    let mut component = violation(ExceededThreshold::Cyclomatic, 26, 10);
    component.name = "<component>".to_string();
    let actions = build_health_finding_actions(&component, &CTX);
    let text = text_of(action_of(
        &actions,
        HealthFindingActionType::RefactorFunction,
    ));

    assert!(!text.contains("extracting helpers"), "{text}");
    assert!(text.contains("only to pass the threshold"), "{text}");
}

#[test]
fn crap_and_complexity_finding_lists_the_test_action_first() {
    let mut both = violation(ExceededThreshold::CognitiveCrap, 12, 24);
    both.crap = Some(90.0);
    both.coverage_tier = Some(CoverageTier::None);
    let actions = build_health_finding_actions(&both, &CTX);

    assert_eq!(actions[0].kind, HealthFindingActionType::AddTests);
    assert_eq!(actions[1].kind, HealthFindingActionType::RefactorFunction);
}
