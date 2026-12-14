use std::path::{Path, PathBuf};

use fallow_output::{ExceededThreshold, FindingSeverity};
use fallow_types::semantic::SemanticAnalysisIdentity;

use super::super::tests::{
    make_clone_group, make_duplication_report, make_health_finding_with, make_results,
};
use super::*;
use crate::baseline::{
    DeadCodeBaselineOutcome, apply_dead_code_baseline, filter_new_clone_groups,
    filter_new_health_findings, filter_new_issues,
};

const ROOT: &str = "/project";

fn dead_code_content(results: &crate::results::AnalysisResults) -> String {
    serde_json::to_string_pretty(&BaselineData::from_results(results, Path::new(ROOT))).unwrap()
}

fn prune_dead_code(
    content: &str,
    results: &crate::results::AnalysisResults,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    prune_dead_code_baseline(
        content,
        results,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        fallow_output::BaselineMode::default(),
    )
}

const PRODUCTION: fallow_output::BaselineMode = fallow_output::BaselineMode {
    production: true,
    include_entry_exports: false,
};

fn content_saved_in_production(results: &crate::results::AnalysisResults) -> String {
    serde_json::to_string_pretty(
        &BaselineData::from_results(results, Path::new(ROOT)).with_scope_reasons(
            fallow_output::BaselineScopeReasons::empty()
                .with(fallow_output::ScopeReason::Production),
        ),
    )
    .unwrap()
}

#[test]
fn dead_code_prune_refuses_a_file_saved_in_another_mode() {
    let results = make_results();
    let saved = content_saved_in_production(&results);
    let refusal = prune_dead_code(&saved, &results).unwrap_err();
    assert_eq!(refusal.code(), "scope-mismatch");
    assert_eq!(
        refusal.reason(),
        "the file was saved with --production and this run does not use it, so a prune would \
         remove valid entries. Pass `--only <kind>` to prune only matching baseline kinds"
    );

    let plain = dead_code_content(&results);
    let refusal = prune_dead_code_baseline(
        &plain,
        &results,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        PRODUCTION,
    )
    .unwrap_err();
    assert_eq!(
        refusal.reason(),
        "the file does not record production mode and this run uses it, so a prune would remove \
         valid entries. Pass `--only <kind>` to prune only matching baseline kinds"
    );
}

#[test]
fn dead_code_prune_accepts_a_file_saved_in_the_same_mode() {
    let results = make_results();
    let saved = content_saved_in_production(&results);
    let pruned = prune_dead_code_baseline(
        &saved,
        &results,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        PRODUCTION,
    )
    .unwrap();
    assert!(pruned.removed.is_empty());
}

#[test]
fn dead_code_prune_does_not_refuse_a_file_with_no_entries() {
    let results = crate::results::AnalysisResults::default();
    let saved = content_saved_in_production(&results);
    assert!(prune_dead_code(&saved, &results).is_ok());
}

#[test]
fn dead_code_prune_keeps_the_saved_scope_in_the_rewritten_file() {
    let results = make_results();
    let saved = content_saved_in_production(&results);
    let fixed = crate::results::AnalysisResults::default();
    let pruned = prune_dead_code_baseline(
        &saved,
        &fixed,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        PRODUCTION,
    )
    .unwrap();
    assert_eq!(
        super::super::saved_scope_reasons(&pruned.content.unwrap()),
        vec!["production".to_owned()]
    );
}

#[test]
fn dead_code_prune_leaves_a_fresh_save_unchanged() {
    let results = make_results();
    let pruned = prune_dead_code(&dead_code_content(&results), &results).unwrap();
    assert!(pruned.removed.is_empty());
    assert_eq!(pruned.content, None);
    assert_eq!(pruned.entries_before, pruned.entries_after);
}

#[test]
fn dead_code_prune_removes_a_fixed_finding_and_hides_the_same_findings() {
    let saved = make_results();
    let content = dead_code_content(&saved);
    let mut current = make_results();
    current.unused_files.pop();

    let pruned = prune_dead_code(&content, &current).unwrap();
    assert_eq!(pruned.removed.len(), 1);
    assert_eq!(pruned.removed[0].category, "unused_files");
    assert_eq!(pruned.entries_after, pruned.entries_before - 1);
    let new_content = pruned.content.expect("a pruned file has new content");

    let original: BaselineData = serde_json::from_str(&content).unwrap();
    let rewritten: BaselineData = serde_json::from_str(&new_content).unwrap();
    let root = Path::new(ROOT);
    assert_eq!(
        filter_new_issues(current.clone(), &original, root).total_issues(),
        filter_new_issues(current.clone(), &rewritten, root).total_issues(),
    );

    let mut applied = current;
    let outcome = apply_dead_code_baseline(
        &mut applied,
        &new_content,
        root,
        &SemanticAnalysisIdentity::syntactic(),
        false,
    )
    .unwrap();
    let DeadCodeBaselineOutcome::Applied { staleness, .. } = outcome else {
        panic!("a pruned dead-code baseline stays a dead-code baseline");
    };
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
}

#[test]
fn dead_code_prune_keeps_the_saved_install_state() {
    let saved = make_results();
    let content = serde_json::to_string_pretty(
        &BaselineData::from_results(&saved, Path::new(ROOT))
            .with_node_modules(fallow_types::workspace::NodeModulesState::Missing),
    )
    .unwrap();
    let mut current = make_results();
    current.unused_files.pop();

    let pruned = prune_dead_code(&content, &current).unwrap();
    let new_content = pruned.content.expect("a pruned file has new content");
    assert_eq!(
        crate::baseline::saved_node_modules_state(&new_content),
        Some(fallow_types::workspace::NodeModulesState::Missing)
    );
}

/// The saved results, with every export and member finding moved to the
/// cascade state, as the rule pass does for the findings of an unused file.
fn results_with_cascade_hidden() -> crate::results::AnalysisResults {
    let mut current = make_results();
    current.hide_cascade_findings(&|_| true);
    assert!(current.cascade_hidden > 0, "the fixture must hide findings");
    current
}

#[test]
fn dead_code_prune_keeps_entries_of_cascade_hidden_findings() {
    let content = dead_code_content(&make_results());

    let pruned = prune_dead_code(&content, &results_with_cascade_hidden()).unwrap();

    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert_eq!(pruned.content, None);
}

#[test]
fn cascade_hidden_findings_keep_their_baseline_entries_fresh() {
    let content = dead_code_content(&make_results());
    let mut current = results_with_cascade_hidden();

    let outcome = apply_dead_code_baseline(
        &mut current,
        &content,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        false,
    )
    .unwrap();

    let DeadCodeBaselineOutcome::Applied { staleness, .. } = outcome else {
        panic!("a saved dead-code baseline stays a dead-code baseline");
    };
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
    assert!(!staleness.trips_gate(), "{staleness:?}");
    assert_eq!(current.total_issues(), 0);
}

#[test]
fn cascade_hidden_namespace_escapes_stay_fresh_in_baseline_and_prune() {
    let mut saved = crate::results::AnalysisResults::default();
    saved.unused_files.push(
        fallow_types::output_dead_code::UnusedFileFinding::with_actions(
            fallow_types::results::UnusedFile {
                path: PathBuf::from("/project/src/deadCatalog.ts"),
            },
        ),
    );
    saved.namespace_escapes.push(
        fallow_types::output_dead_code::NamespaceEscapeFinding::with_actions(
            fallow_types::results::NamespaceEscape {
                path: PathBuf::from("/project/src/deadCatalog.ts"),
                line: 1,
                col: 7,
                local_name: "lib".to_string(),
                module: PathBuf::from("/project/src/lib.ts"),
                hidden_exports: 1,
                reason: fallow_types::results::NamespaceEscapeReason::WholeObjectUse,
            },
        ),
    );
    let content = dead_code_content(&saved);

    let mut current = saved;
    current.hide_cascade_findings(&|path| path == Path::new("/project/src/deadCatalog.ts"));
    assert!(current.namespace_escapes.is_empty());
    assert_eq!(current.cascade_hidden, 1);

    let pruned = prune_dead_code(&content, &current).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert_eq!(pruned.content, None);

    let outcome = apply_dead_code_baseline(
        &mut current,
        &content,
        Path::new(ROOT),
        &SemanticAnalysisIdentity::syntactic(),
        false,
    )
    .unwrap();
    let DeadCodeBaselineOutcome::Applied { staleness, .. } = outcome else {
        panic!("a saved dead-code baseline stays a dead-code baseline");
    };
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
    assert!(!staleness.trips_gate(), "{staleness:?}");
    assert_eq!(current.total_issues(), 0);
}

#[test]
fn dead_code_prune_never_adds_a_new_finding() {
    let saved = make_results();
    let content = dead_code_content(&saved);
    let mut current = make_results();
    current.unused_files.push(current.unused_files[0].clone());
    current.unused_files[2].file.path = PathBuf::from("src/new.ts");

    let pruned = prune_dead_code(&content, &current).unwrap();
    assert!(pruned.removed.is_empty());
    assert_eq!(pruned.content, None);
}

#[test]
fn dead_code_prune_refuses_a_run_less_complete_than_the_file() {
    use fallow_types::semantic::{SemanticAnalysisMode, SemanticCompleteness};

    let identity = |completeness| SemanticAnalysisIdentity {
        mode: SemanticAnalysisMode::TypeAware,
        completeness,
        ..SemanticAnalysisIdentity::syntactic()
    };
    let saved = make_results();
    let content = serde_json::to_string_pretty(&BaselineData::from_results_with_identity(
        &saved,
        Path::new(ROOT),
        identity(SemanticCompleteness::Complete),
    ))
    .unwrap();
    let mut current = make_results();
    current.unused_files.clear();
    let prune = |completeness| {
        prune_dead_code_baseline(
            &content,
            &current,
            Path::new(ROOT),
            &identity(completeness),
            fallow_output::BaselineMode::default(),
        )
    };

    // An incomplete run can miss findings, so a prune would remove valid
    // entries (#6344).
    assert_eq!(
        prune(SemanticCompleteness::Unavailable),
        Err(BaselinePruneRefusal::IncompatibleIdentity(vec![
            "completeness"
        ]))
    );
    assert!(
        !prune(SemanticCompleteness::Complete)
            .unwrap()
            .removed
            .is_empty()
    );
}

#[test]
fn dead_code_prune_refuses_legacy_keys() {
    let results = make_results();
    let legacy = BaselineData::legacy_from_results(&results, Path::new(ROOT));
    let content = serde_json::to_string(&legacy).unwrap();
    assert_eq!(
        prune_dead_code(&content, &results),
        Err(BaselinePruneRefusal::LegacyKeys)
    );
}

#[test]
fn dead_code_prune_refuses_another_kind() {
    let report = make_duplication_report(vec![make_clone_group(vec![
        ("/project/src/a.ts", 1, 10),
        ("/project/src/b.ts", 1, 10),
    ])]);
    let content = serde_json::to_string(&DuplicationBaselineData::from_report(
        &report,
        &fallow_config::DuplicatesConfig::default(),
    ))
    .unwrap();
    assert_eq!(
        prune_dead_code(&content, &make_results()),
        Err(BaselinePruneRefusal::NotThisKind {
            saved_by: Some(BaselineKind::Dupes)
        })
    );
}

fn three_clone_groups() -> Vec<crate::duplicates::CloneGroup> {
    vec![
        make_clone_group(vec![
            ("/project/src/a.ts", 1, 10),
            ("/project/src/b.ts", 1, 10),
        ]),
        make_clone_group(vec![
            ("/project/src/c.ts", 1, 10),
            ("/project/src/d.ts", 1, 10),
        ]),
        make_clone_group(vec![
            ("/project/src/e.ts", 1, 10),
            ("/project/src/f.ts", 1, 10),
        ]),
    ]
}

#[test]
fn dupes_prune_removes_whole_rows() {
    let root = Path::new(ROOT);
    let saved = make_duplication_report(three_clone_groups());
    let content = serde_json::to_string_pretty(&DuplicationBaselineData::from_report(
        &saved,
        &fallow_config::DuplicatesConfig::default(),
    ))
    .unwrap();
    let mut groups = three_clone_groups();
    groups.remove(1);
    let current = make_duplication_report(groups);

    let pruned = prune_dupes_baseline(
        &content,
        &current,
        &fallow_config::DuplicatesConfig::default(),
        false,
    )
    .unwrap();
    assert_eq!(pruned.removed.len(), 1);
    assert_eq!((pruned.entries_before, pruned.entries_after), (3, 2));
    let rewritten: DuplicationBaselineData =
        serde_json::from_str(&pruned.content.expect("rows were removed")).unwrap();
    assert_eq!(rewritten.normalized_clone_fingerprints.len(), 2);
    assert!(
        filter_new_clone_groups(current, &rewritten, root)
            .clone_groups
            .is_empty()
    );
}

#[test]
fn dupes_prune_leaves_a_fresh_save_unchanged() {
    let report = make_duplication_report(three_clone_groups());
    let content = serde_json::to_string(&DuplicationBaselineData::from_report(
        &report,
        &fallow_config::DuplicatesConfig::default(),
    ))
    .unwrap();
    let pruned = prune_dupes_baseline(
        &content,
        &report,
        &fallow_config::DuplicatesConfig::default(),
        false,
    )
    .unwrap();
    assert!(pruned.removed.is_empty());
    assert_eq!(pruned.content, None);
}

#[test]
fn dupes_prune_refuses_shared_clone_keys() {
    let content =
        r#"{"kind":"dupes","normalized_clone_fingerprints":["dup:c77b3abb6f87acd9-r1:2"]}"#;
    assert_eq!(
        prune_dupes_baseline(
            content,
            &make_duplication_report(Vec::new()),
            &fallow_config::DuplicatesConfig::default(),
            false
        ),
        Err(BaselinePruneRefusal::SharedCloneKeys)
    );
}

fn finding(name: &str, severity: FindingSeverity) -> fallow_output::ComplexityViolation {
    make_health_finding_with(
        Path::new(ROOT),
        name,
        1,
        ExceededThreshold::Cyclomatic,
        severity,
    )
}

fn health_content(baseline: &HealthBaselineData) -> String {
    serde_json::to_string_pretty(baseline).unwrap()
}

#[test]
fn health_prune_keeps_the_slots_that_cover_current_findings() {
    let root = Path::new(ROOT);
    let saved = [
        finding("a", FindingSeverity::Moderate),
        finding("b", FindingSeverity::High),
    ];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));
    let current = vec![finding("b", FindingSeverity::High)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    assert_eq!((pruned.entries_before, pruned.entries_after), (2, 1));
    assert_eq!(pruned.removed.len(), 1);
    assert_eq!(
        pruned.removed[0].category,
        "finding_counts.complexity_moderate"
    );
    let original: HealthBaselineData = serde_json::from_str(&content).unwrap();
    let rewritten: HealthBaselineData =
        serde_json::from_str(&pruned.content.expect("a slot was removed")).unwrap();
    let names = |baseline: &HealthBaselineData| -> Vec<String> {
        filter_new_health_findings(current.clone(), baseline, root, HealthBaselineMode::Count)
            .into_iter()
            .map(|finding| finding.name)
            .collect()
    };
    assert_eq!(names(&original), names(&rewritten));
    let overlap = rewritten.overlap_entries(&current, root, HealthBaselineMode::Count);
    assert_eq!(overlap.matched, rewritten.finding_entry_count());
}

#[test]
fn health_prune_tightens_a_higher_slot_that_covers_a_lower_finding() {
    let root = Path::new(ROOT);
    let saved = [finding("a", FindingSeverity::Critical)];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));
    let current = vec![finding("a", FindingSeverity::Moderate)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert_eq!((pruned.entries_before, pruned.entries_after), (1, 1));
    assert_eq!(
        pruned.tightened,
        vec![TightenedEntry {
            key: "src/utils.ts".to_owned(),
            from: "complexity_critical".to_owned(),
            to: "complexity_moderate".to_owned(),
            count: 1,
        }]
    );
    let rewritten_text = pruned.content.expect("tightening rewrites the baseline");
    let rewritten: HealthBaselineData = serde_json::from_str(&rewritten_text).unwrap();
    assert_eq!(
        rewritten.finding_counts["src/utils.ts"]
            .get("complexity_moderate")
            .map(|entry| entry.count),
        Some(1)
    );
    assert!(
        !rewritten.finding_counts["src/utils.ts"].contains_key("complexity_critical"),
        "{:?}",
        rewritten.finding_counts
    );
    let again = prune_health_baseline(&rewritten_text, &current, root, false).unwrap();
    assert!(again.removed.is_empty() && again.tightened.is_empty() && again.content.is_none());
    let overlap = rewritten.overlap_entries(&current, root, HealthBaselineMode::Count);
    assert_eq!(overlap.matched, 1);
    assert_eq!(overlap.tightenable, 0);

    let base_val: serde_json::Value = serde_json::from_str(&content).unwrap();
    let head_val: serde_json::Value = serde_json::from_str(&rewritten_text).unwrap();
    assert!(
        crate::baseline_growth::baseline_growth(BaselineKind::Health, &base_val, &head_val)
            .is_empty()
    );
}

#[test]
fn health_prune_separates_removals_from_tightenings_in_one_bucket() {
    let root = Path::new(ROOT);
    let saved = [
        finding("a", FindingSeverity::Critical),
        finding("b", FindingSeverity::Critical),
        finding("c", FindingSeverity::High),
    ];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));
    let current = vec![finding("c", FindingSeverity::Moderate)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    assert_eq!((pruned.entries_before, pruned.entries_after), (3, 1));
    assert_eq!(
        pruned.removed,
        vec![PrunedEntry {
            category: "finding_counts.complexity_critical".to_owned(),
            key: "src/utils.ts".to_owned(),
            count: 2,
        }]
    );
    assert_eq!(
        pruned.tightened,
        vec![TightenedEntry {
            key: "src/utils.ts".to_owned(),
            from: "complexity_high".to_owned(),
            to: "complexity_moderate".to_owned(),
            count: 1,
        }]
    );
    let rewritten_text = pruned.content.expect("bucket updated");
    let again = prune_health_baseline(&rewritten_text, &current, root, false).unwrap();
    assert!(again.content.is_none());
}

#[test]
fn health_prune_tightens_in_count_mode_when_higher_severity_overflows() {
    let root = Path::new(ROOT);
    let saved = [finding("a", FindingSeverity::High)];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));
    let current = vec![
        finding("a", FindingSeverity::Moderate),
        finding("b", FindingSeverity::Critical),
    ];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert_eq!(
        pruned.tightened,
        vec![TightenedEntry {
            key: "src/utils.ts".to_owned(),
            from: "complexity_high".to_owned(),
            to: "complexity_moderate".to_owned(),
            count: 1,
        }]
    );
    let original: HealthBaselineData = serde_json::from_str(&content).unwrap();
    let rewritten: HealthBaselineData =
        serde_json::from_str(&pruned.content.expect("slot tightened")).unwrap();
    let overflow_names = |baseline: &HealthBaselineData| -> Vec<String> {
        filter_new_health_findings(current.clone(), baseline, root, HealthBaselineMode::Count)
            .into_iter()
            .map(|f| f.name)
            .collect()
    };
    assert_eq!(overflow_names(&original), vec!["b"]);
    assert_eq!(overflow_names(&rewritten), vec!["b"]);
    let overlap = rewritten.overlap_entries(&current, root, HealthBaselineMode::Count);
    assert_eq!(overlap.matched, 1);
    assert_eq!(overlap.tightenable, 0);
}

#[test]
fn health_prune_identity_counts_both_maps_consistently_for_removals_and_tightenings() {
    let root = Path::new(ROOT);
    let saved = [
        finding("fixed", FindingSeverity::High),
        finding("downgraded", FindingSeverity::High),
    ];
    let baseline =
        HealthBaselineData::from_findings(&saved, &[], &[], root).with_identity(&saved, root);
    let content = health_content(&baseline);
    let current = vec![finding("downgraded", FindingSeverity::Moderate)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    let removed_total: usize = pruned.removed.iter().map(|entry| entry.count).sum();
    let tightened_total: usize = pruned.tightened.iter().map(|entry| entry.count).sum();
    assert_eq!(pruned.entries_before, 4);
    assert_eq!(pruned.entries_after, 2);
    assert_eq!(pruned.entries_before - pruned.entries_after, removed_total);
    assert_eq!(tightened_total, 2);
    assert!(tightened_total <= pruned.entries_after);
}

#[test]
fn health_prune_removes_a_bucket_whose_findings_are_gone() {
    let root = Path::new(ROOT);
    let saved = [finding("a", FindingSeverity::High)];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));

    let pruned = prune_health_baseline(&content, &[], root, false).unwrap();
    assert_eq!(pruned.entries_after, 0);
    let rewritten: HealthBaselineData =
        serde_json::from_str(&pruned.content.expect("the bucket was removed")).unwrap();
    assert!(rewritten.finding_counts.is_empty());
}

#[test]
fn health_prune_keeps_the_long_file_slot_of_a_baseline_without_file_lines_categories() {
    let root = Path::new(ROOT);
    let content = r#"{"kind":"health","finding_counts":{"src/utils.ts":{"complexity_moderate":{"count":2}}}}"#;
    let current = [
        finding("parse", FindingSeverity::Moderate),
        make_health_finding_with(
            root,
            fallow_output::FILE_LINES_FINDING_NAME,
            1,
            ExceededThreshold::FileLines,
            FindingSeverity::Moderate,
        ),
    ];

    let pruned = prune_health_baseline(content, &current, root, false).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert!(pruned.content.is_none());
}

#[test]
fn health_prune_keeps_the_saved_key_of_a_moved_identity_bucket() {
    let root = Path::new("/nonexistent-fallow-prune-root");
    let mut saved = make_health_finding_with(
        root,
        "parseConfig",
        1,
        ExceededThreshold::Cyclomatic,
        FindingSeverity::High,
    );
    saved.path = root.join("src/old.ts");
    let baseline = HealthBaselineData::from_findings(std::slice::from_ref(&saved), &[], &[], root)
        .with_identity(std::slice::from_ref(&saved), root);
    let content = health_content(&baseline);
    let mut moved = saved;
    moved.path = root.join("src/new.ts");
    moved.severity = FindingSeverity::Moderate;

    let pruned = prune_health_baseline(&content, &[moved], root, false).unwrap();
    let identity_removed: Vec<_> = pruned
        .removed
        .iter()
        .filter(|entry| entry.category.starts_with("identity_finding_counts"))
        .collect();
    assert!(identity_removed.is_empty(), "{identity_removed:?}");
    assert!(
        pruned.tightened.iter().any(|entry| {
            entry.key == "src/old.ts\0parseConfig"
                && entry.from == "complexity_high"
                && entry.to == "complexity_moderate"
                && entry.count == 1
        }),
        "{:?}",
        pruned.tightened
    );
}

#[test]
fn health_prune_keeps_a_placeholder_slot_that_covers_a_named_function() {
    let root = Path::new(ROOT);
    let saved = [finding("<anonymous>", FindingSeverity::High)];
    let baseline =
        HealthBaselineData::from_findings(&saved, &[], &[], root).with_identity(&saved, root);
    let content = health_content(&baseline);
    let current = vec![finding("fetchIssue", FindingSeverity::High)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert!(pruned.content.is_none());
    assert!(
        filter_new_health_findings(current, &baseline, root, HealthBaselineMode::Identity)
            .is_empty()
    );
}

#[test]
fn health_prune_removes_a_placeholder_slot_that_no_function_uses() {
    let root = Path::new(ROOT);
    let saved = [
        finding("<anonymous>", FindingSeverity::High),
        finding("<arrow>", FindingSeverity::High),
    ];
    let baseline =
        HealthBaselineData::from_findings(&saved, &[], &[], root).with_identity(&saved, root);
    let content = health_content(&baseline);
    let current = vec![finding("fetchIssue", FindingSeverity::High)];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    let identity_removed: usize = pruned
        .removed
        .iter()
        .filter(|entry| entry.category.starts_with("identity_finding_counts"))
        .map(|entry| entry.count)
        .sum();
    assert_eq!(identity_removed, 1, "{:?}", pruned.removed);

    let rewritten = pruned.content.expect("a slot was removed");
    let reloaded: HealthBaselineData = serde_json::from_str(&rewritten).unwrap();
    assert!(
        filter_new_health_findings(
            current.clone(),
            &reloaded,
            root,
            HealthBaselineMode::Identity
        )
        .is_empty()
    );
    let again = prune_health_baseline(&rewritten, &current, root, false).unwrap();
    assert!(again.content.is_none(), "a second prune changes nothing");
}

#[test]
fn health_prune_refuses_legacy_keys() {
    let content = r#"{"findings":["src/a.ts:f:1"]}"#;
    assert_eq!(
        prune_health_baseline(content, &[], Path::new(ROOT), false),
        Err(BaselinePruneRefusal::LegacyKeys)
    );
}

fn located(
    root: &Path,
    path: &str,
    exceeded: ExceededThreshold,
) -> fallow_output::ComplexityViolation {
    let mut finding = make_health_finding_with(root, "f", 1, exceeded, FindingSeverity::High);
    finding.path = root.join(path);
    finding
}

#[test]
fn health_prune_keeps_an_emptied_identity_key_that_blocks_a_second_move_candidate() {
    let root = Path::new("/nonexistent-fallow-prune-root");
    let saved = [
        located(root, "src/old.ts", ExceededThreshold::Cyclomatic),
        located(root, "src/a.ts", ExceededThreshold::Crap),
    ];
    let baseline =
        HealthBaselineData::from_findings(&saved, &[], &[], root).with_identity(&saved, root);
    let content = health_content(&baseline);
    let current = vec![
        located(root, "src/x.ts", ExceededThreshold::Cyclomatic),
        located(root, "src/a.ts", ExceededThreshold::Cyclomatic),
    ];

    let pruned = prune_health_baseline(&content, &current, root, false).unwrap();
    let rewritten: HealthBaselineData =
        serde_json::from_str(&pruned.content.expect("the crap slot was removed")).unwrap();
    let hidden = |baseline: &HealthBaselineData| -> Vec<String> {
        filter_new_health_findings(
            current.clone(),
            baseline,
            root,
            HealthBaselineMode::Identity,
        )
        .into_iter()
        .map(|finding| finding.path.display().to_string())
        .collect()
    };
    assert_eq!(hidden(&baseline), hidden(&rewritten));
}

#[test]
fn prune_refuses_a_file_with_unknown_fields() {
    let results = make_results();
    let mut value: serde_json::Value = serde_json::from_str(&dead_code_content(&results)).unwrap();
    value["future_findings"] = serde_json::json!(["x"]);
    assert_eq!(
        prune_dead_code(&value.to_string(), &results),
        Err(BaselinePruneRefusal::UnknownFields(vec![
            "future_findings".to_owned()
        ]))
    );
}
