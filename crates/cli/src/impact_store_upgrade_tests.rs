use super::*;

#[test]
fn v3_store_preserves_the_opt_in_and_history_on_the_first_v4_write() {
    for version in [8, 9, 3999] {
        let (_config, dir) = test_env();
        let root = dir.path();
        let old = serde_json::json!({
            "schema_version": version, "enabled": true, "explicit_decision": true,
            "first_recorded": "2026-05-01T00:00:00Z", "unknown": true,
            "records": [{"timestamp":"2026-05-01T00:00:00Z","version":"3.59.0","verdict":"warn",
                "counts":{"total_issues":1,"dead_code":1,"complexity":0,"duplication":0}}]
        });
        seed_store_raw(root, old.to_string().as_bytes());
        record_v1(
            root,
            &summary(0, 0, 0),
            AuditVerdict::Pass,
            false,
            None,
            "4.0.0",
            "2026-06-01T00:00:00Z",
        );
        let store = load(root);
        assert!(store.enabled && store.explicit_decision);
        assert_eq!(store.schema_version, STORE_SCHEMA_VERSION);
        assert_eq!(
            store.first_recorded.as_deref(),
            Some("2026-05-01T00:00:00Z")
        );
        assert_eq!(store.records.len(), 2);
        assert_eq!(store.records[0].counts.total_findings, 1);
        assert_eq!(store.records[0].version, "3.59.0");
    }
}

#[test]
fn v1_store_upgrades_on_write() {
    let (_config, dir) = test_env();
    let root = dir.path();
    let v1 = r#"{"schema_version":1,"enabled":true,"first_recorded":"t0","records":[{"timestamp":"t0","version":"2.0.0","verdict":"warn","gate":false,"counts":{"total_issues":1,"dead_code":1,"complexity":0,"duplication":0}}],"containment":[]}"#;
    seed_store_raw(root, v1.as_bytes());
    let store = load(root);
    assert_eq!(store.schema_version, 1);
    assert!(store.frontier.is_empty());
    assert_eq!(store.resolved_total, 0);
    let a = touch(root, "src/a.ts");
    run(
        root,
        &[&a],
        vec![fi(&a, "unused-export", "foo")],
        vec![],
        &[],
        "t1",
    );
    let store = load(root);
    assert_eq!(store.schema_version, STORE_SCHEMA_VERSION);
    assert!(frontier_paths(&store).contains("src/a.ts"));
}

/// A 4000 store has no branch for its frontier. The first run keeps that
/// frontier, so the resolution below still earns its credit.
#[test]
#[cfg_attr(miri, ignore)]
fn v4000_store_keeps_its_history_and_frontier_on_the_first_write() {
    use fallow_engine::git_fixture::fixture_git;
    let (_config, dir) = test_env();
    let root = dir.path();
    fixture_git(root, &["init", "-q"]);
    let a = touch(root, "src/a.ts");
    let worktree = project_identity(root).1;
    let counts =
        serde_json::json!({"total_findings": 1, "dead_code": 1, "complexity": 0, "duplication": 0});
    let old = serde_json::json!({
        "schema_version": 4000, "enabled": true, "explicit_decision": true, "first_recorded": "t0",
        "records": [{"timestamp": "t0", "version": "4.0.0", "verdict": "fail", "counts": counts}],
        "containment": [{"blocked_at": "t0", "cleared_at": "t1", "blocked_counts": counts}],
        "frontier": {worktree: {"src/a.ts": {"findings": [{
            "id": finding_id("unused-export", "src/a.ts", Some("foo")),
            "kind": "unused-export", "symbol": "foo"
        }]}}}
    });
    seed_store_raw(root, old.to_string().as_bytes());
    run(root, &[&a], vec![], vec![], &[], "t2");
    let store = load(root);
    assert_eq!(store.schema_version, 4001);
    assert_eq!(store.records.len(), 2);
    assert_eq!(store.containment.len(), 1);
    assert_eq!(store.resolved_total, 1);
}
