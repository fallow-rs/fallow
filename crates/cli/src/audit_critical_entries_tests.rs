use std::path::Path;

use fallow_engine::critical_entries::{
    CriticalEntryMatch, CriticalEntrySide, EagerLink, FoundEntry,
};
use fallow_output::{CriticalEntryNotMeasuredReason, CriticalEntryStatus};
use rustc_hash::FxHashSet;

use super::{CompareInput, compare, human_lines};

fn found(path: &str, eager: &[&str]) -> CriticalEntryMatch {
    CriticalEntryMatch::Found(FoundEntry {
        path: path.to_string(),
        reachable: true,
        eager: eager.iter().map(|p| (*p).to_string()).collect(),
        reached_by: Vec::new(),
    })
}

fn side(entries: Vec<CriticalEntryMatch>) -> CriticalEntrySide {
    CriticalEntrySide { entries }
}

fn run(
    head: Option<&CriticalEntrySide>,
    base: Option<(&CriticalEntrySide, &[Option<CriticalEntrySide>])>,
    changed: &[&str],
) -> fallow_output::CriticalEntriesReport {
    let changed: FxHashSet<String> = changed.iter().map(|p| (*p).to_string()).collect();
    let selectors = vec!["src/main.ts".to_string()];
    compare(&CompareInput {
        selectors: &selectors,
        head,
        base,
        changed: &changed,
        root: Path::new("/nonexistent"),
    })
}

#[test]
fn an_equal_size_swap_reports_the_added_and_the_removed_module() {
    let base = side(vec![found("src/main.ts", &["src/a.ts", "src/main.ts"])]);
    let head = side(vec![found("src/main.ts", &["src/b.ts", "src/main.ts"])]);
    let report = run(Some(&head), Some((&base, &[])), &["src/main.ts"]);
    let entry = &report.entries[0];
    assert_eq!(entry.status, CriticalEntryStatus::Measured);
    assert_eq!(entry.base_eager_modules, Some(2));
    assert_eq!(entry.head_eager_modules, Some(2));
    assert_eq!(entry.added_eager_count, Some(1));
    assert_eq!(entry.added_eager.as_ref().unwrap()[0].path, "src/b.ts");
    assert_eq!(entry.removed_eager_count, Some(1));
    assert_eq!(entry.removed_eager.as_ref().unwrap()[0].path, "src/a.ts");
    assert_eq!(entry.changed_eager_count, Some(1));
    assert_eq!(entry.changed_eager.as_ref().unwrap()[0].path, "src/main.ts");
}

#[test]
fn the_witness_names_the_import_that_brought_the_module_in() {
    // main -> app (eager on base) -> new -> deep (both new on head).
    let base = side(vec![found("src/main.ts", &["src/app.ts", "src/main.ts"])]);
    let link = |importer| {
        Some(EagerLink {
            importer,
            span_start: None,
        })
    };
    let head = side(vec![CriticalEntryMatch::Found(FoundEntry {
        path: "src/main.ts".to_string(),
        reachable: true,
        eager: vec![
            "src/app.ts".into(),
            "src/deep.ts".into(),
            "src/main.ts".into(),
            "src/new.ts".into(),
        ],
        reached_by: vec![link(2), link(3), None, link(0)],
    })]);
    let report = run(Some(&head), Some((&base, &[])), &[]);
    let added = report.entries[0].added_eager.as_ref().unwrap();
    let deep = added.iter().find(|m| m.path == "src/deep.ts").unwrap();
    assert_eq!(
        deep.witness,
        ["src/main.ts", "src/app.ts", "src/new.ts", "src/deep.ts"]
    );
    let edge = deep.new_edge.as_ref().unwrap();
    assert_eq!(
        (edge.importer.as_str(), edge.target.as_str()),
        ("src/app.ts", "src/new.ts")
    );
}

#[test]
fn a_module_that_an_inherited_base_loads_is_not_new_and_not_removed() {
    let primary = side(vec![found("src/main.ts", &["src/main.ts", "src/old.ts"])]);
    let inherited = vec![Some(side(vec![found(
        "src/main.ts",
        &["src/main.ts", "src/upstream.ts"],
    )]))];
    let head = side(vec![found(
        "src/main.ts",
        &["src/main.ts", "src/upstream.ts"],
    )]);
    let report = run(Some(&head), Some((&primary, &inherited)), &[]);
    let entry = &report.entries[0];
    assert_eq!(entry.added_eager_count, Some(0));
    assert_eq!(entry.removed_eager_count, Some(0));
}

#[test]
fn each_selector_outcome_has_its_own_status() {
    let cases = [
        (
            found("src/main.ts", &["src/main.ts"]),
            CriticalEntryMatch::Missing,
            CriticalEntryStatus::AddedEntry,
        ),
        (
            CriticalEntryMatch::Missing,
            found("src/main.ts", &["src/main.ts"]),
            CriticalEntryStatus::RemovedEntry,
        ),
        (
            CriticalEntryMatch::Missing,
            CriticalEntryMatch::Missing,
            CriticalEntryStatus::Unresolved,
        ),
        (
            CriticalEntryMatch::Ambiguous(vec!["src/main.js".into(), "src/main.ts".into()]),
            CriticalEntryMatch::Missing,
            CriticalEntryStatus::Ambiguous,
        ),
        (
            CriticalEntryMatch::Found(FoundEntry {
                path: "src/main.ts".into(),
                reachable: false,
                eager: vec!["src/main.ts".into()],
                reached_by: Vec::new(),
            }),
            found("src/main.ts", &["src/main.ts"]),
            CriticalEntryStatus::Unreachable,
        ),
    ];
    for (head, base, status) in cases {
        let head = side(vec![head]);
        let base = side(vec![base]);
        let report = run(Some(&head), Some((&base, &[])), &[]);
        let entry = &report.entries[0];
        assert_eq!(entry.status, status);
        assert!(entry.added_eager.is_none(), "{status:?} lists no module");
        if status == CriticalEntryStatus::Ambiguous {
            assert_eq!(entry.candidates, ["src/main.js", "src/main.ts"]);
        }
    }
}

#[test]
fn a_run_without_a_side_reports_why() {
    let head = side(vec![found("src/main.ts", &["src/main.ts"])]);
    let no_analysis = run(None, None, &[]);
    assert_eq!(
        no_analysis.entries[0].status,
        CriticalEntryStatus::NotMeasured
    );
    assert_eq!(
        no_analysis.entries[0].reason,
        Some(CriticalEntryNotMeasuredReason::NoAnalysis)
    );
    let no_base = run(Some(&head), None, &[]);
    assert_eq!(
        no_base.entries[0].reason,
        Some(CriticalEntryNotMeasuredReason::NoBase)
    );
    assert_eq!(no_base.entries[0].head_eager_modules, Some(1));
}

#[test]
fn the_lists_keep_the_full_count_beyond_the_cap() {
    let base = side(vec![found("src/main.ts", &["src/main.ts"])]);
    let names: Vec<String> = (0..40).map(|i| format!("src/m{i:02}.ts")).collect();
    let mut eager: Vec<&str> = names.iter().map(String::as_str).collect();
    eager.push("src/main.ts");
    let head = side(vec![found("src/main.ts", &eager)]);
    let report = run(Some(&head), Some((&base, &[])), &[]);
    let entry = &report.entries[0];
    assert_eq!(entry.added_eager_count, Some(40));
    assert_eq!(
        entry.added_eager.as_ref().unwrap().len(),
        fallow_output::CRITICAL_ENTRY_LIST_CAP
    );
    let lines = human_lines(Some(&report));
    assert!(
        lines.iter().any(|line| line.contains("15 more not listed")),
        "{lines:?}"
    );
}

#[test]
fn the_new_edge_is_the_import_after_the_last_base_eager_module() {
    // Base: main -> a -> b -> shared. Head keeps that route and adds
    // main -> shortcut -> shared and shared -> heavy. The shortest witness
    // to heavy runs through shortcut, but shared -> heavy brings heavy in.
    let base = side(vec![found(
        "src/main.ts",
        &["src/a.ts", "src/b.ts", "src/main.ts", "src/shared.ts"],
    )]);
    let link = |importer| {
        Some(EagerLink {
            importer,
            span_start: None,
        })
    };
    // eager: a=0, b=1, heavy=2, main=3, shared=4, shortcut=5
    let head = side(vec![CriticalEntryMatch::Found(FoundEntry {
        path: "src/main.ts".to_string(),
        reachable: true,
        eager: vec![
            "src/a.ts".into(),
            "src/b.ts".into(),
            "src/heavy.ts".into(),
            "src/main.ts".into(),
            "src/shared.ts".into(),
            "src/shortcut.ts".into(),
        ],
        reached_by: vec![link(3), link(0), link(4), None, link(5), link(3)],
    })]);
    let report = run(Some(&head), Some((&base, &[])), &[]);
    let added = report.entries[0].added_eager.as_ref().unwrap();
    let heavy = added.iter().find(|m| m.path == "src/heavy.ts").unwrap();
    assert_eq!(
        heavy.witness,
        [
            "src/main.ts",
            "src/shortcut.ts",
            "src/shared.ts",
            "src/heavy.ts"
        ]
    );
    let edge = heavy.new_edge.as_ref().unwrap();
    assert_eq!(
        (edge.importer.as_str(), edge.target.as_str()),
        ("src/shared.ts", "src/heavy.ts")
    );
}

#[test]
fn an_entry_that_only_an_inherited_base_has_is_measured_against_it() {
    let primary = side(vec![CriticalEntryMatch::Missing]);
    let inherited = vec![Some(side(vec![found("src/main.ts", &["src/main.ts"])]))];
    let head = side(vec![found("src/main.ts", &["src/heavy.ts", "src/main.ts"])]);
    let report = run(Some(&head), Some((&primary, &inherited)), &[]);
    let entry = &report.entries[0];
    assert_eq!(entry.status, CriticalEntryStatus::Measured);
    assert_eq!(entry.base_path.as_deref(), Some("src/main.ts"));
    assert_eq!(entry.added_eager_count, Some(1));
}

#[test]
fn a_base_without_the_entry_hides_every_removal() {
    let primary = side(vec![found("src/main.ts", &["src/main.ts", "src/old.ts"])]);
    let inherited = vec![Some(side(vec![CriticalEntryMatch::Missing]))];
    let head = side(vec![found("src/main.ts", &["src/main.ts"])]);
    let report = run(Some(&head), Some((&primary, &inherited)), &[]);
    assert_eq!(report.entries[0].removed_eager_count, Some(0));
}
