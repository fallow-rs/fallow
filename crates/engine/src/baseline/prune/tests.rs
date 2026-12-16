use std::path::{Path, PathBuf};

use fallow_output::{ExceededThreshold, FindingSeverity};
use fallow_types::semantic::SemanticAnalysisIdentity;

use super::super::tests::{
    dead_file, make_clone_group, make_duplication_report, make_health_finding_with, make_results,
};
use super::*;
use crate::baseline::{
    BaselineData, DuplicationBaselineData, HealthBaselineData, apply_dead_code_baseline,
    filter_new_clone_groups, filter_new_findings, filter_new_health_findings,
};

fn duplication_file(data: &DuplicationBaselineData) -> serde_json::Result<String> {
    serde_json::to_string(&serde_json::json!({"version":4,"duplication":data}))
}
fn health_settings() -> BaselineSettings {
    BaselineSettings::health(
        &fallow_config::HealthConfig::default(),
        crate::health::HealthThresholdOverrides::default(),
        false,
        &fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
    )
}
const ROOT: &str = "/project";

fn dead_code_content(results: &crate::results::AnalysisResults) -> String {
    dead_file(&BaselineData::from_results(results, Path::new(ROOT))).unwrap()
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
    dead_file(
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
         remove valid entries. Pass `--only-analyses <kind>` to prune only matching baseline kinds"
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
         valid entries. Pass `--only-analyses <kind>` to prune only matching baseline kinds"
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

    let original: BaselineData = BaselineFile::parse(&content).unwrap().dead_code.unwrap();
    let rewritten: BaselineData = BaselineFile::parse(&new_content)
        .unwrap()
        .dead_code
        .unwrap();
    let root = Path::new(ROOT);
    assert_eq!(
        filter_new_findings(current.clone(), &original, root).total_findings(),
        filter_new_findings(current.clone(), &rewritten, root).total_findings(),
    );

    let mut applied = current;
    let outcome = apply_dead_code_baseline(
        &mut applied,
        &new_content,
        root,
        &SemanticAnalysisIdentity::syntactic(),
        fallow_output::BaselineMode::default(),
        false,
    )
    .unwrap();
    let staleness = outcome;
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
}

#[test]
fn dead_code_prune_keeps_the_saved_install_state() {
    let saved = make_results();
    let content = dead_file(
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
        fallow_output::BaselineMode::default(),
        false,
    )
    .unwrap();

    let staleness = outcome;
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
    assert!(!staleness.trips_gate(), "{staleness:?}");
    assert_eq!(current.total_findings(), 0);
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
        fallow_output::BaselineMode::default(),
        false,
    )
    .unwrap();
    let staleness = outcome;
    assert_eq!(staleness.stale_entries(), 0, "{staleness:?}");
    assert!(!staleness.trips_gate(), "{staleness:?}");
    assert_eq!(current.total_findings(), 0);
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
    let content = dead_file(&BaselineData::from_results_with_identity(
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

fn three_clone_groups() -> Vec<crate::duplication::CloneGroup> {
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
fn duplication_prune_removes_whole_rows() {
    let root = Path::new(ROOT);
    let saved = make_duplication_report(three_clone_groups());
    let content = duplication_file(&DuplicationBaselineData::from_report(&saved, root)).unwrap();
    let mut groups = three_clone_groups();
    groups.remove(1);
    let current = make_duplication_report(groups);

    let pruned = prune_duplication_baseline(
        &content,
        &current,
        &BaselineSettings::duplication(&fallow_config::DuplicationConfig::default(), false),
    )
    .unwrap();
    assert_eq!(pruned.removed.len(), 1);
    assert_eq!((pruned.entries_before, pruned.entries_after), (3, 2));
    let rewritten: DuplicationBaselineData =
        BaselineFile::parse(&pruned.content.expect("rows were removed"))
            .unwrap()
            .duplication
            .unwrap();
    assert_eq!(rewritten.normalized_clone_fingerprints.len(), 2);
    assert!(
        filter_new_clone_groups(current, &rewritten, root)
            .clone_groups
            .is_empty()
    );
}

#[test]
fn duplication_prune_leaves_a_fresh_save_unchanged() {
    let report = make_duplication_report(three_clone_groups());
    let content = duplication_file(&DuplicationBaselineData::from_report(
        &report,
        Path::new(ROOT),
    ))
    .unwrap();
    let pruned = prune_duplication_baseline(
        &content,
        &report,
        &BaselineSettings::duplication(&fallow_config::DuplicationConfig::default(), false),
    )
    .unwrap();
    assert!(pruned.removed.is_empty());
    assert_eq!(pruned.content, None);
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
    serde_json::to_string_pretty(&serde_json::json!({"version":4,"health":baseline})).unwrap()
}

#[test]
fn same_named_methods_share_the_highest_crap_and_lowest_measured_coverage() {
    let root = Path::new(ROOT);
    let first = finding("work", FindingSeverity::High).with_measured_crap(Some((42.0, 100.0)));
    let mut second = first.with_measured_crap(Some((21.2, 25.0)));
    second.line = 50;
    let mut unmeasured = finding("work", FindingSeverity::High);
    unmeasured.line = 60;
    let mut rows = [first, second, unmeasured];
    let saved = HealthBaselineData::from_findings(&rows, &[], &[], root);
    assert_eq!(saved.anchors.len(), 1);
    let anchor = saved.anchors.values().next().unwrap();
    assert_eq!((anchor.crap, anchor.coverage), (Some(42.0), Some(25.0)));

    // A small increase in the less covered method does not change
    // either limit, even if the methods change order.
    rows[1].crap = Some(27.7);
    rows.reverse();
    let pruned =
        prune_health_baseline(&health_content(&saved), &rows, root, &health_settings()).unwrap();
    assert!(pruned.content.is_none());
}

#[test]
fn health_prune_tightens_only_saved_measurements_and_preserves_fractional_coverage() {
    let root = Path::new(ROOT);
    let row = finding("work", FindingSeverity::High);
    let saved = |row| health_content(&HealthBaselineData::from_findings(&[row], &[], &[], root));
    let prune = |file: &str, score, coverage| {
        let current = row.with_measured_crap(Some((score, coverage)));
        prune_health_baseline(file, &[current], root, &health_settings())
            .unwrap()
            .content
    };
    let unmeasured = saved(row.clone());
    assert!(prune(&unmeasured, 30.0, 70.0).is_none());
    let measured = saved(row.with_measured_crap(Some((40.0, 50.0))));
    let floor = 200.0 / 3.0;
    let tighter = prune(&measured, 30.0, floor).unwrap();
    let data = BaselineFile::parse(&tighter).unwrap().health.unwrap();
    let anchor = data.anchors.values().next().unwrap();
    assert_eq!((anchor.crap, anchor.coverage), (Some(30.0), Some(floor)));
    assert!(prune(&tighter, 30.0, floor).is_none());
    assert!(prune(&tighter, 40.0, 50.0).is_none());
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

    let pruned = prune_health_baseline(&content, &current, root, &health_settings()).unwrap();
    assert_eq!((pruned.entries_before, pruned.entries_after), (2, 1));
    assert_eq!(pruned.removed.len(), 1);
    assert_eq!(
        pruned.removed[0].category,
        "identity_finding_counts.complexity_moderate"
    );
    let original: HealthBaselineData = BaselineFile::parse(&content).unwrap().health.unwrap();
    let rewritten: HealthBaselineData =
        BaselineFile::parse(&pruned.content.expect("a slot was removed"))
            .unwrap()
            .health
            .unwrap();
    let names = |baseline: &HealthBaselineData| -> Vec<String> {
        filter_new_health_findings(
            current.clone(),
            baseline,
            root,
            HealthBaselineMode::Identity,
        )
        .into_iter()
        .map(|finding| finding.name)
        .collect()
    };
    assert_eq!(names(&original), names(&rewritten));
    let overlap = rewritten.overlap_entries(&current, root, HealthBaselineMode::Identity);
    assert_eq!(overlap.matched, rewritten.finding_entry_count());
}

#[test]
fn health_prune_tightens_a_higher_slot_that_covers_a_lower_finding() {
    let root = Path::new(ROOT);
    let saved = [finding("a", FindingSeverity::Critical)];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));
    let current = vec![finding("a", FindingSeverity::Moderate)];

    let pruned = prune_health_baseline(&content, &current, root, &health_settings()).unwrap();
    assert!(pruned.removed.is_empty(), "{:?}", pruned.removed);
    assert_eq!((pruned.entries_before, pruned.entries_after), (1, 1));
    assert_eq!(
        pruned.tightened,
        vec![TightenedEntry {
            key: "src/utils.ts\0a".to_owned(),
            from: "complexity_critical".to_owned(),
            to: "complexity_moderate".to_owned(),
            count: 1,
        }]
    );
    let rewritten_text = pruned.content.expect("tightening rewrites the baseline");
    let rewritten: HealthBaselineData = BaselineFile::parse(&rewritten_text)
        .unwrap()
        .health
        .unwrap();
    assert_eq!(
        rewritten.identity_finding_counts["src/utils.ts\0a"]
            .get("complexity_moderate")
            .map(|entry| entry.count),
        Some(1)
    );
    assert!(
        !rewritten.identity_finding_counts["src/utils.ts\0a"].contains_key("complexity_critical"),
        "{:?}",
        rewritten.identity_finding_counts
    );
    let again = prune_health_baseline(&rewritten_text, &current, root, &health_settings()).unwrap();
    assert!(again.removed.is_empty() && again.tightened.is_empty() && again.content.is_none());
    let overlap = rewritten.overlap_entries(&current, root, HealthBaselineMode::Identity);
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
fn health_prune_counts_removals_and_tightenings_once() {
    let root = Path::new(ROOT);
    let saved = [
        finding("fixed", FindingSeverity::High),
        finding("downgraded", FindingSeverity::High),
    ];
    let baseline = HealthBaselineData::from_findings(&saved, &[], &[], root);
    let content = health_content(&baseline);
    let current = vec![finding("downgraded", FindingSeverity::Moderate)];

    let pruned = prune_health_baseline(&content, &current, root, &health_settings()).unwrap();
    let removed_total: usize = pruned.removed.iter().map(|entry| entry.count).sum();
    let tightened_total: usize = pruned.tightened.iter().map(|entry| entry.count).sum();
    assert_eq!(pruned.entries_before, 2);
    assert_eq!(pruned.entries_after, 1);
    assert_eq!(pruned.entries_before - pruned.entries_after, removed_total);
    assert_eq!(tightened_total, 1);
    assert!(tightened_total <= pruned.entries_after);
}

#[test]
fn health_prune_removes_a_bucket_whose_findings_are_gone() {
    let root = Path::new(ROOT);
    let saved = [finding("a", FindingSeverity::High)];
    let content = health_content(&HealthBaselineData::from_findings(&saved, &[], &[], root));

    let pruned = prune_health_baseline(&content, &[], root, &health_settings()).unwrap();
    assert_eq!(pruned.entries_after, 0);
    let rewritten: HealthBaselineData =
        BaselineFile::parse(&pruned.content.expect("the bucket was removed"))
            .unwrap()
            .health
            .unwrap();
    assert!(rewritten.identity_finding_counts.is_empty());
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
    let baseline = HealthBaselineData::from_findings(std::slice::from_ref(&saved), &[], &[], root);
    let content = health_content(&baseline);
    let mut moved = saved;
    moved.path = root.join("src/new.ts");
    moved.severity = FindingSeverity::Moderate;

    let pruned = prune_health_baseline(&content, &[moved], root, &health_settings()).unwrap();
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
fn health_prune_removes_a_placeholder_slot_that_no_function_uses() {
    let root = Path::new(ROOT);
    let saved = [
        finding("<anonymous>", FindingSeverity::High),
        finding("<arrow>", FindingSeverity::High),
    ];
    let baseline = HealthBaselineData::from_findings(&saved, &[], &[], root);
    let content = health_content(&baseline);
    let current = vec![finding("fetchFinding", FindingSeverity::High)];

    let pruned = prune_health_baseline(&content, &current, root, &health_settings()).unwrap();
    let identity_removed: usize = pruned
        .removed
        .iter()
        .filter(|entry| entry.category.starts_with("identity_finding_counts"))
        .map(|entry| entry.count)
        .sum();
    assert_eq!(identity_removed, 2, "{:?}", pruned.removed);

    let rewritten = pruned.content.expect("a slot was removed");
    let reloaded: HealthBaselineData = BaselineFile::parse(&rewritten).unwrap().health.unwrap();
    assert!(
        !filter_new_health_findings(
            current.clone(),
            &reloaded,
            root,
            HealthBaselineMode::Identity
        )
        .is_empty()
    );
    let again = prune_health_baseline(&rewritten, &current, root, &health_settings()).unwrap();
    assert!(again.content.is_none(), "a second prune changes nothing");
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
    let baseline = HealthBaselineData::from_findings(&saved, &[], &[], root);
    let content = health_content(&baseline);
    let current = vec![
        located(root, "src/x.ts", ExceededThreshold::Cyclomatic),
        located(root, "src/a.ts", ExceededThreshold::Cyclomatic),
    ];

    let pruned = prune_health_baseline(&content, &current, root, &health_settings()).unwrap();
    let rewritten: HealthBaselineData =
        BaselineFile::parse(&pruned.content.expect("the crap slot was removed"))
            .unwrap()
            .health
            .unwrap();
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
    assert!(prune_dead_code(&value.to_string(), &results).is_err());
}
