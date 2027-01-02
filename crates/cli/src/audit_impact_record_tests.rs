use std::path::PathBuf;

use super::*;
use crate::audit::{AuditFlags, AuditVerdict, audit_review_benchmark_options};
use crate::impact::{
    AttributionInput, FindingInput, ImpactCounts, ImpactStore, Scope, TEST_CONFIG_DIR, load,
};

/// Record an audit of `changed` that reports no finding.
fn record(opts: &AuditOptions<'_>, host: &Path, verdict: AuditVerdict, changed: &Path) {
    let mut result =
        crate::audit::test_fixture::audit_result(verdict, fallow_config::OutputFormat::Json);
    result.changed_files = vec![changed.to_path_buf()];
    record_audit_impact(opts, host, Some("pre-commit"), &result).unwrap();
}

/// A checkout whose Impact store tracks one finding in `src/a.ts` and one in
/// the untracked `src/wip.ts`. Keep the folders for the whole test.
fn seeded_checkout() -> (tempfile::TempDir, tempfile::TempDir) {
    let config = tempfile::tempdir().unwrap();
    TEST_CONFIG_DIR.with(|dir| *dir.borrow_mut() = Some(config.path().to_path_buf()));
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    std::fs::create_dir(root.join("src")).unwrap();
    let findings = ["src/a.ts", "src/wip.ts"].map(|rel| {
        std::fs::write(root.join(rel), "x").unwrap();
        FindingInput {
            path: root.join(rel),
            kind: "unused-export",
            symbol: Some(rel.to_owned()),
        }
    });
    crate::impact::enable(root).unwrap();
    crate::impact::record_combined_run(
        root,
        ImpactCounts::from_combined(2, 0, 0),
        None,
        "4.1.0",
        "t0",
        Some(&AttributionInput {
            root,
            scope: Scope::WholeProject,
            findings: findings.to_vec(),
            clones: None,
            suppressions: &[],
        }),
        &fallow_types::semantic::SemanticAnalysisIdentity::default(),
    )
    .unwrap();
    (config, checkout)
}

fn tracked_files(store: &ImpactStore) -> usize {
    store.frontier.values().map(|files| files.len()).sum()
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_staged_audit_records_containment_and_keeps_the_frontier_of_the_checkout() {
    let (_config, checkout) = seeded_checkout();
    let host = checkout.path();
    let staged = tempfile::tempdir().unwrap();
    std::fs::create_dir(staged.path().join("src")).unwrap();
    let changed = staged.path().join("src/a.ts");
    std::fs::write(&changed, "x").unwrap();
    let opts = audit_review_benchmark_options(staged.path(), &None, staged.path(), 1);

    record(&opts, host, AuditVerdict::Fail, &changed);
    record(&opts, host, AuditVerdict::Pass, &changed);

    let store = load(host);
    assert_eq!(store.records.len(), 2);
    assert!(
        store
            .records
            .iter()
            .all(|record| record.gate_source == Some(crate::impact::GateSource::PreCommit))
    );
    assert_eq!(store.containment.len(), 1);
    assert_eq!((store.resolved_total, tracked_files(&store)), (0, 2));
}

#[test]
#[cfg_attr(miri, ignore)]
fn only_an_audit_with_every_finding_credits_a_resolution() {
    type Narrow = fn(&mut AuditOptions<'_>);
    let narrowed: [(&str, Narrow); 10] = [
        ("production", |opts| {
            opts.flags.insert(AuditFlags::PRODUCTION);
        }),
        ("production dead code", |opts| {
            opts.production_dead_code = Some(true);
        }),
        ("production health", |opts| {
            opts.production_health = Some(true);
        }),
        ("production duplication", |opts| {
            opts.production_duplication = Some(true);
        }),
        ("workspace", |opts| opts.workspace = Some(&[])),
        ("changed workspaces", |opts| {
            opts.changed_workspaces = Some("HEAD");
        }),
        ("path scope", |opts| opts.scope = Some(PathBuf::from("src"))),
        ("dead-code baseline", |opts| {
            opts.dead_code_baseline = Some(Path::new("baseline.json"));
        }),
        ("health baseline", |opts| {
            opts.health_baseline = Some(Path::new("baseline.json"));
        }),
        ("duplication baseline", |opts| {
            opts.duplication_baseline = Some(Path::new("baseline.json"));
        }),
    ];
    let (_config, checkout) = seeded_checkout();
    let root = checkout.path();
    let changed = root.join("src/a.ts");
    for (name, narrow) in &narrowed {
        let mut opts = audit_review_benchmark_options(root, &None, root, 1);
        narrow(&mut opts);
        record(&opts, root, AuditVerdict::Pass, &changed);
        let store = load(root);
        assert_eq!(
            (store.resolved_total, tracked_files(&store)),
            (0, 2),
            "{name}"
        );
    }
    let opts = audit_review_benchmark_options(root, &None, root, 1);
    record(&opts, root, AuditVerdict::Pass, &changed);
    let store = load(root);
    assert_eq!((store.resolved_total, tracked_files(&store)), (1, 1));
    assert_eq!(store.records.len(), narrowed.len() + 1);
}
