//! Tests of the cloud join gate and the local structure fill of
//! `coverage analyze --cloud` (fallow-rs/fallow-cloud#328).

use fallow_output::{RuntimeCoverageConfidence, RuntimeCoverageRiskBand, RuntimeCoverageVerdict};
use sha2::Digest as _;

use crate::coverage::analyze::tests::{
    cloud_context, cloud_function, static_index_with, static_info,
};
use crate::coverage::analyze::{
    StaticFunctionInfo, StaticIndex, index_static_function, merge_cloud_snapshot,
};
use crate::coverage::cloud_client::{
    CloudNeverCalledSource, CloudRuntimeContext, CloudTrackingState,
};

/// A never-called function in a local graph that misses half of what runs
/// in production. The local "statically unused" answer is then not
/// trusted on its own, so the join caps the verdict (fallow-cloud#328).
#[test]
fn cloud_join_below_match_ratio_caps_safe_to_delete() {
    let mut static_index = StaticIndex::default();
    index_static_function(
        &mut static_index,
        "src/a.ts",
        static_info("src/a.ts", "oldFlow", 10, 20),
    );
    let mut snapshot = cloud_context(2, 0);
    snapshot.summary.trace_count = 100;
    let mut matched = cloud_function("src/a.ts", "oldFlow", Some(10), Some(10), Some(20));
    matched.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    let unmatched = cloud_function("src/missing.ts", "missingInAst", Some(1), Some(1), Some(3));
    snapshot.functions = vec![matched, unmatched];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.findings.len(), 1);
    assert_eq!(
        report.findings[0].verdict,
        RuntimeCoverageVerdict::ReviewRequired
    );
    assert_eq!(
        report.findings[0].confidence,
        RuntimeCoverageConfidence::Medium
    );
    assert_eq!(
        report.findings[0].actions.first().map(|a| a.kind.as_str()),
        Some("review-runtime")
    );
    let codes: Vec<&str> = report
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect();
    assert!(codes.contains(&"cloud_functions_unmatched"));
    assert!(codes.contains(&"cloud_local_join_incomplete"));
}

/// The cloud sends its own blast-radius and importance rows, with null
/// structure fields when it has no caller graph, complexity or owners.
/// The join fills them from the local AST (fallow-cloud#328) and keeps
/// the cloud score and reason (F4: context only).
#[test]
fn cloud_rows_take_local_structure_when_the_cloud_has_none() {
    let info = StaticFunctionInfo {
        caller_count: 8,
        cyclomatic: 12,
        owner_count: Some(2),
        ..static_info("src/api.ts", "handler", 10, 22)
    };
    let stable_id = info.stable_id.clone();
    let (static_index, mut snapshot) = with_importer_traffic(info, 700);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(20_000);
    function.stable_id = Some(stable_id.clone());
    snapshot.functions.push(function);
    snapshot.blast_radius = vec![
        crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
            id: "fallow:blast:cloud0001".to_owned(),
            legacy_id: None,
            stable_id: Some(stable_id.clone()),
            file: "src/api.ts".to_owned(),
            function: "handler".to_owned(),
            line: 10,
            caller_count: None,
            caller_count_weighted_by_traffic: None,
            deploys_touched: Some(3),
            risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Unknown,
            extra: serde_json::Map::new(),
        },
    ];
    snapshot.importance = vec![crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
        id: "fallow:importance:cloud0001".to_owned(),
        legacy_id: None,
        stable_id: Some(stable_id),
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        invocations: 20_000,
        cyclomatic: None,
        owner_count: None,
        importance_score: 42.0,
        reason: "Moderate traffic; scored from invocations only".to_owned(),
    }];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    let blast = &report.blast_radius[0];
    assert_eq!(blast.id, "fallow:blast:cloud0001");
    assert_eq!(blast.caller_count, 8);
    // The traffic in the importer file, as the cloud measures it, not the
    // own invocations times the callers (fallow-cloud#1642).
    assert_eq!(blast.caller_count_weighted_by_traffic, Some(700));
    assert_eq!(blast.risk_band, RuntimeCoverageRiskBand::Medium);
    let importance = &report.importance[0];
    assert_eq!(importance.cyclomatic, 12);
    assert_eq!(importance.owner_count, 2);
    assert!((importance.importance_score - 42.0).abs() < f64::EPSILON);
    assert_eq!(
        importance.reason,
        "Moderate traffic; scored from invocations only"
    );
}

/// Four of five cloud functions match: exactly the limit, so the join is
/// complete and the verdict stays.
#[test]
fn cloud_join_at_the_match_limit_keeps_safe_to_delete() {
    let mut static_index = StaticIndex::default();
    let mut functions = Vec::new();
    for (index, name) in ["oldFlow", "b", "c", "d"].into_iter().enumerate() {
        let line = 10 * (u32::try_from(index).expect("small") + 1);
        index_static_function(
            &mut static_index,
            "src/a.ts",
            static_info("src/a.ts", name, line, line + 5),
        );
        let mut function = cloud_function("src/a.ts", name, Some(line), Some(line), Some(line + 5));
        if name == "oldFlow" {
            function.never_called_source = CloudNeverCalledSource::RuntimeObserved;
        } else {
            function.tracking_state = CloudTrackingState::Called;
            function.hit_count = Some(1);
        }
        functions.push(function);
    }
    functions.push(cloud_function(
        "src/missing.ts",
        "gone",
        Some(1),
        Some(1),
        Some(3),
    ));
    let mut snapshot = cloud_context(5, 0);
    snapshot.functions = functions;

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(
        report.findings[0].verdict,
        RuntimeCoverageVerdict::SafeToDelete
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.code == "cloud_local_join_incomplete")
    );
}

/// A join below the limit that caps nothing (only called functions) adds
/// no warning, because no verdict changed.
#[test]
fn cloud_join_below_limit_without_a_capped_finding_adds_no_warning() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "hot", 10, 20)]);
    let mut hot = cloud_function("src/a.ts", "hot", Some(10), Some(10), Some(20));
    hot.tracking_state = CloudTrackingState::Called;
    hot.hit_count = Some(5);
    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![
        hot,
        cloud_function("src/missing.ts", "gone", Some(1), Some(1), Some(3)),
    ];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.code == "cloud_local_join_incomplete")
    );
}

fn cloud_blast_row(
    stable_id: Option<String>,
    caller_count: Option<u32>,
    risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand,
) -> crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
    crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
        id: "fallow:blast:cloud0001".to_owned(),
        legacy_id: None,
        stable_id,
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        caller_count,
        caller_count_weighted_by_traffic: None,
        deploys_touched: None,
        risk_band,
        extra: serde_json::Map::new(),
    }
}

fn called_handler_snapshot(
    row: crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry,
) -> (StaticIndex, CloudRuntimeContext) {
    let info = StaticFunctionInfo {
        caller_count: 8,
        ..static_info("src/api.ts", "handler", 10, 22)
    };
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(20_000);
    function.stable_id = Some(stable_id);
    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];
    snapshot.blast_radius = vec![row];
    (static_index, snapshot)
}

/// The cloud has a caller graph (a caller count) and saw no importer run
/// (null weighted traffic). Its counts stay: local callers never mix in.
#[test]
fn cloud_rows_keep_a_cloud_caller_graph() {
    let (static_index, snapshot) = called_handler_snapshot(cloud_blast_row(
        None,
        Some(3),
        crate::coverage::cloud_client::CloudRuntimeRiskBand::Low,
    ));

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.blast_radius[0].caller_count, 3);
    // The cloud sent null: no importer file ran. Null stays null.
    assert_eq!(
        report.blast_radius[0].caller_count_weighted_by_traffic,
        None
    );
    assert_eq!(
        report.blast_radius[0].risk_band,
        RuntimeCoverageRiskBand::Low
    );
}

/// An older cloud sends no `stable_id` on the row. The fill then joins on
/// file, name and line.
#[test]
fn cloud_rows_without_stable_id_take_local_structure_by_position() {
    let (static_index, snapshot) = called_handler_snapshot(cloud_blast_row(
        None,
        None,
        crate::coverage::cloud_client::CloudRuntimeRiskBand::Unknown,
    ));

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.blast_radius[0].caller_count, 8);
    assert_eq!(
        report.blast_radius[0].risk_band,
        RuntimeCoverageRiskBand::Medium
    );
}

/// The ids of one called function, as `coverage analyze --cloud` builds them
/// without cloud blast-radius and importance rows.
fn built_ids(start_line: u32) -> (String, Option<String>, String, String) {
    let info = static_info("src/api.ts", "handler", start_line, start_line + 12);
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);
    let mut function = cloud_function(
        "src/api.ts",
        "handler",
        Some(start_line),
        Some(start_line),
        Some(start_line + 12),
    );
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(500);
    function.stable_id = Some(stable_id);
    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 1).report;

    (
        report.hot_paths[0].id.clone(),
        report.hot_paths[0].legacy_id.clone(),
        report.blast_radius[0].id.clone(),
        report.importance[0].id.clone(),
    )
}

/// An edit above a function moves it to another line. Its hot-path,
/// blast-radius and importance ids stay, and `legacy_id` keeps the
/// file+line id of the protocol for the transition window
/// (fallow-cloud#1597).
#[test]
fn cloud_join_ids_survive_a_line_move() {
    let (hot_before, legacy_before, blast_before, importance_before) = built_ids(10);
    let (hot_after, legacy_after, blast_after, importance_after) = built_ids(14);

    assert_eq!(hot_after, hot_before);
    assert_eq!(blast_after, blast_before);
    assert_eq!(importance_after, importance_before);
    assert_eq!(
        legacy_before.as_deref(),
        Some(fallow_cov_protocol::hot_path_id("src/api.ts", "handler", 10).as_str())
    );
    assert_ne!(legacy_after, legacy_before);
}

/// The cloud sends `legacy_id` on its rows (fallow-cloud#322). The report
/// keeps it, so a reference on the old file+line id still resolves.
#[test]
fn cloud_rows_keep_the_cloud_legacy_id() {
    let row: crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry = serde_json::from_str(
        r#"{"id":"fallow:blast:new00001","legacy_id":"fallow:blast:old00001","file":"src/api.ts","function":"handler","line":10,"risk_band":"low"}"#,
    )
    .expect("cloud row should parse");
    let (static_index, snapshot) = called_handler_snapshot(row);

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.blast_radius[0].id, "fallow:blast:new00001");
    assert_eq!(
        report.blast_radius[0].legacy_id.as_deref(),
        Some("fallow:blast:old00001")
    );
}

/// The file has two `map` functions and only one of them ran. The id still
/// comes from the `stable_id`, because the local AST has both, so the other
/// `map` cannot take over the id in a later period.
#[test]
fn cloud_join_ids_count_same_name_functions_that_did_not_run() {
    let ran = static_info("src/list.ts", "map", 3, 5);
    let stable_id = ran.stable_id.clone();
    let static_index = static_index_with(vec![ran, static_info("src/list.ts", "map", 9, 11)]);
    let mut function = cloud_function("src/list.ts", "map", Some(3), Some(3), Some(5));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(500);
    function.stable_id = Some(stable_id.clone());
    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 1).report;

    let digest = sha2::Sha256::digest(format!("hot\0stable\0{stable_id}").as_bytes());
    let expected: String = digest.iter().take(4).fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    assert_eq!(report.hot_paths[0].id, format!("fallow:hot:{expected}"));
}

/// A local index where `src/routes.ts` imports `src/api.ts`, and a snapshot
/// whose `src/routes.ts` function ran `routes_hits` times.
fn with_importer_traffic(
    info: StaticFunctionInfo,
    routes_hits: u64,
) -> (StaticIndex, CloudRuntimeContext) {
    let mut static_index =
        static_index_with(vec![info, static_info("src/routes.ts", "route", 1, 9)]);
    static_index
        .importers
        .insert("src/api.ts".to_owned(), vec!["src/routes.ts".to_owned()]);
    let mut route = cloud_function("src/routes.ts", "route", Some(1), Some(1), Some(9));
    route.tracking_state = CloudTrackingState::Called;
    route.hit_count = Some(routes_hits);
    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![route];
    (static_index, snapshot)
}

/// A function with few importers stays `low`, also when the importer files
/// run five million times. Traffic does not move the band (fallow-cloud#1642).
#[test]
fn cloud_join_band_ignores_traffic() {
    let info = StaticFunctionInfo {
        caller_count: 2,
        ..static_info("src/api.ts", "handler", 10, 22)
    };
    let (static_index, mut snapshot) = with_importer_traffic(info, 5_000_000);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(900_000);
    snapshot.functions.push(function);

    let report = merge_cloud_snapshot(&snapshot, &static_index, 1).report;

    let blast = report
        .blast_radius
        .iter()
        .find(|row| row.function == "handler")
        .expect("handler row");
    assert_eq!(blast.caller_count_weighted_by_traffic, Some(5_000_000));
    assert_eq!(blast.risk_band, RuntimeCoverageRiskBand::Low);
}

/// No importer file of the function has runtime data, so the weighted
/// value is not measured and stays null, not 0.
#[test]
fn cloud_join_weighted_is_null_without_observed_importers() {
    let info = StaticFunctionInfo {
        caller_count: 1,
        ..static_info("src/api.ts", "handler", 10, 22)
    };
    let static_index = static_index_with(vec![info]);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(50);
    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 1).report;

    assert_eq!(
        report.blast_radius[0].caller_count_weighted_by_traffic,
        None
    );
    let json = serde_json::to_value(&report.blast_radius[0]).expect("serialize");
    assert!(json["caller_count_weighted_by_traffic"].is_null());
}

/// The cloud row is `unknown` and the local AST has no match for it, so the
/// band stays `unknown` instead of a guessed `low`.
#[test]
fn cloud_rows_keep_unknown_without_local_structure() {
    let (static_index, snapshot) = called_handler_snapshot(cloud_blast_row(
        None,
        None,
        crate::coverage::cloud_client::CloudRuntimeRiskBand::Unknown,
    ));
    let mut snapshot = snapshot;
    snapshot.blast_radius[0].file = "src/elsewhere.ts".to_owned();
    snapshot.blast_radius[0].function = "other".to_owned();

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(
        report.blast_radius[0].risk_band,
        RuntimeCoverageRiskBand::Unknown
    );
    assert_eq!(
        report.blast_radius[0].caller_count_weighted_by_traffic,
        None
    );
    // Not known, documented as 0 next to the `unknown` band.
    assert_eq!(report.blast_radius[0].caller_count, 0);
}

/// The only function of the importer file has no local match (an anonymous
/// callback that the AST names otherwise). Its hits still count for that
/// file, as in the cloud sum, instead of a null traffic value.
#[test]
fn cloud_join_counts_unmatched_hits_in_a_resolved_importer_file() {
    let info = StaticFunctionInfo {
        caller_count: 1,
        ..static_info("src/api.ts", "handler", 10, 22)
    };
    let mut static_index =
        static_index_with(vec![info, static_info("src/routes.ts", "route", 1, 9)]);
    static_index
        .importers
        .insert("src/api.ts".to_owned(), vec!["src/routes.ts".to_owned()]);
    let mut callback = cloud_function(
        "/app/src/routes.ts",
        "(anonymous_3)",
        Some(40),
        Some(40),
        Some(44),
    );
    callback.tracking_state = CloudTrackingState::Called;
    callback.hit_count = Some(10_000);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(50);
    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![callback, function];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 1).report;

    let blast = report
        .blast_radius
        .iter()
        .find(|row| row.function == "handler")
        .expect("handler row");
    assert_eq!(blast.caller_count_weighted_by_traffic, Some(10_000));
}

#[test]
fn cloud_join_deduplicates_never_called_and_untracked_column_variants() {
    let mut info = static_info("apps/web/src/blog/posts.ts", "isOptionalDate", 52, 60);
    info.static_used = true;
    let static_index = static_index_with(vec![info]);

    let mut col38 = cloud_function(
        "apps/web/src/blog/posts.ts",
        "isOptionalDate",
        Some(52),
        Some(52),
        Some(60),
    );
    col38.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    col38.deployments_observed = 1;
    col38
        .extra
        .insert("column_number".to_owned(), serde_json::json!(38));
    col38
        .extra
        .insert("covered_by_test".to_owned(), serde_json::json!(false));
    col38
        .extra
        .insert("test_hit_count".to_owned(), serde_json::json!(0));

    let mut col79 = cloud_function(
        "apps/web/src/blog/posts.ts",
        "isOptionalDate",
        Some(52),
        Some(52),
        Some(60),
    );
    col79.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    col79.deployments_observed = 3;
    col79
        .extra
        .insert("column_number".to_owned(), serde_json::json!(79));
    col79
        .extra
        .insert("covered_by_test".to_owned(), serde_json::json!(true));
    col79
        .extra
        .insert("test_hit_count".to_owned(), serde_json::json!(5));

    let mut untracked = cloud_function(
        "apps/web/src/blog/posts.ts",
        "isOptionalDate",
        Some(52),
        Some(52),
        Some(60),
    );
    untracked.tracking_state = CloudTrackingState::Untracked;
    untracked.hit_count = None;
    untracked.deployments_observed = 0;
    untracked.untracked_reason = Some("v8_lazy_parse".to_owned());
    untracked
        .extra
        .insert("column_number".to_owned(), serde_json::Value::Null);
    untracked
        .extra
        .insert("test_hit_count".to_owned(), serde_json::json!(2));

    let mut snapshot = cloud_context(3, 1);
    snapshot.functions = vec![col38, col79, untracked];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert_eq!(finding.verdict, RuntimeCoverageVerdict::ReviewRequired);
    assert_eq!(finding.confidence, RuntimeCoverageConfidence::High);
    assert_eq!(finding.invocations, Some(0));
    assert_eq!(finding.evidence.v8_tracking, "tracked");
    assert_eq!(finding.evidence.untracked_reason, None);
    assert_eq!(finding.evidence.deployments_observed, 3);
    assert_eq!(finding.evidence.test_coverage, "covered");
    let ctx = finding
        .cloud_context
        .as_ref()
        .expect("merged cloud_context");
    assert_eq!(ctx.get("covered_by_test"), Some(&serde_json::json!(true)));
    assert_eq!(ctx.get("test_hit_count"), Some(&serde_json::json!(7)));
    assert_eq!(ctx.get("column_number"), None);
}

#[test]
fn cloud_join_deduplicates_called_column_variants_into_single_hot_path_and_rows() {
    let info = static_info(
        "packages/ui/src/hooks/copy-to-clipboard.ts",
        "clipboardWriter",
        77,
        90,
    );
    let static_index = static_index_with(vec![info]);

    let mut col38 = cloud_function(
        "packages/ui/src/hooks/copy-to-clipboard.ts",
        "clipboardWriter",
        Some(77),
        Some(77),
        Some(90),
    );
    col38.tracking_state = CloudTrackingState::Called;
    col38.hit_count = Some(120);
    col38.deployments_observed = 2;
    col38
        .extra
        .insert("column_number".to_owned(), serde_json::json!(38));
    col38.extra.insert(
        "branches".to_owned(),
        serde_json::json!({ "total": 4, "covered": 2 }),
    );

    let mut col28 = cloud_function(
        "packages/ui/src/hooks/copy-to-clipboard.ts",
        "clipboardWriter",
        Some(77),
        Some(77),
        Some(90),
    );
    col28.tracking_state = CloudTrackingState::Called;
    col28.hit_count = Some(300);
    col28.deployments_observed = 1;
    col28
        .extra
        .insert("column_number".to_owned(), serde_json::json!(28));
    col28.extra.insert(
        "branches".to_owned(),
        serde_json::json!({ "total": 6, "covered": 5 }),
    );

    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![col38, col28];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert!(report.findings.is_empty());
    assert_eq!(report.hot_paths.len(), 1);
    assert_eq!(report.hot_paths[0].invocations, 420);
    let ctx = report.hot_paths[0]
        .cloud_context
        .as_ref()
        .expect("hot path cloud_context");
    assert_eq!(ctx["branches"]["total"], 6);
    assert_eq!(ctx.get("column_number"), None);
    assert_eq!(report.blast_radius.len(), 1);
    assert_eq!(report.blast_radius[0].deploys_touched, Some(2));
    assert_eq!(report.importance.len(), 1);
    assert_eq!(report.importance[0].invocations, 420);
}

#[test]
fn cloud_join_mixed_called_and_cold_variants_emit_no_finding() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "mixedFn", 10, 20)]);

    let mut cold = cloud_function("src/a.ts", "mixedFn", Some(10), Some(10), Some(20));
    cold.never_called_source = CloudNeverCalledSource::RuntimeObserved;

    let mut untracked = cloud_function("src/a.ts", "mixedFn", Some(10), Some(10), Some(20));
    untracked.tracking_state = CloudTrackingState::Untracked;
    untracked.hit_count = None;

    let mut called = cloud_function("src/a.ts", "mixedFn", Some(10), Some(10), Some(20));
    called.tracking_state = CloudTrackingState::Called;
    called.hit_count = Some(150);

    let mut snapshot = cloud_context(3, 1);
    snapshot.functions = vec![cold, untracked, called];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert!(report.findings.is_empty());
    assert_eq!(
        report.verdict,
        fallow_output::RuntimeCoverageReportVerdict::Clean
    );
    assert_eq!(report.hot_paths.len(), 1);
    assert_eq!(report.hot_paths[0].invocations, 150);
    assert_eq!(report.blast_radius.len(), 1);
    assert_eq!(report.importance.len(), 1);
}

#[test]
fn cloud_join_preserves_earlier_deployment_call_evidence_across_variants() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "coldFn", 10, 20)]);

    // Case 1: period_tracking_state is called on a secondary variant.
    let mut primary = cloud_function("src/a.ts", "coldFn", Some(10), Some(10), Some(20));
    primary.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    primary.deployments_observed = 5;
    primary.period_tracking_state = Some(CloudTrackingState::NeverCalled);

    let mut secondary = cloud_function("src/a.ts", "coldFn", Some(10), Some(10), Some(20));
    secondary.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    secondary.deployments_observed = 1;
    secondary.period_tracking_state = Some(CloudTrackingState::Called);

    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![primary.clone(), secondary];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
    assert_eq!(report.findings.len(), 1);
    assert_eq!(
        report.findings[0].verdict,
        RuntimeCoverageVerdict::ReviewRequired
    );
    assert_eq!(
        report.findings[0].confidence,
        RuntimeCoverageConfidence::Low
    );

    // Case 2: unbounded previous_deployment_history call on a secondary variant
    // while primary has period_tracking_state = never_called and no history.
    let mut with_history = cloud_function("src/a.ts", "coldFn", Some(10), Some(10), Some(20));
    with_history.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    with_history.deployments_observed = 1;
    with_history.period_tracking_state = None;
    with_history.extra.insert(
        "previous_deployment_history".to_owned(),
        serde_json::json!({ "deployments_observed": 10, "deployments_called": 2 }),
    );

    let mut history_snapshot = cloud_context(2, 0);
    history_snapshot.functions = vec![primary, with_history];

    let history_report = merge_cloud_snapshot(&history_snapshot, &static_index, 100).report;
    assert_eq!(history_report.findings.len(), 1);
    assert_eq!(
        history_report.findings[0].verdict,
        RuntimeCoverageVerdict::ReviewRequired
    );
    assert_eq!(
        history_report.findings[0].confidence,
        RuntimeCoverageConfidence::Low
    );
}

#[test]
fn cloud_rows_deduplicate_server_blast_radius_rows() {
    let info = static_info("src/api.ts", "handler", 10, 22);
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);

    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(900);
    function.stable_id = Some(stable_id.clone());

    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];
    snapshot.blast_radius = vec![
        crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
            id: "fallow:blast:same0001".to_owned(),
            legacy_id: None,
            stable_id: Some(stable_id.clone()),
            file: "src/api.ts".to_owned(),
            function: "handler".to_owned(),
            line: 10,
            caller_count: Some(2),
            caller_count_weighted_by_traffic: Some(100),
            deploys_touched: Some(1),
            risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Low,
            extra: serde_json::Map::new(),
        },
        crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
            id: "fallow:blast:same0002".to_owned(),
            legacy_id: None,
            stable_id: Some(stable_id),
            file: "src/api.ts".to_owned(),
            function: "handler".to_owned(),
            line: 10,
            caller_count: Some(25),
            caller_count_weighted_by_traffic: Some(5000),
            deploys_touched: Some(4),
            risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::High,
            extra: serde_json::Map::new(),
        },
        crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
            id: "fallow:blast:legacy01".to_owned(),
            legacy_id: None,
            stable_id: None,
            file: "src/other.ts".to_owned(),
            function: "other".to_owned(),
            line: 5,
            caller_count: Some(0),
            caller_count_weighted_by_traffic: None,
            deploys_touched: Some(1),
            risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Unknown,
            extra: serde_json::Map::new(),
        },
        crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
            id: "fallow:blast:legacy01".to_owned(),
            legacy_id: None,
            stable_id: None,
            file: "src/other.ts".to_owned(),
            function: "other".to_owned(),
            line: 5,
            caller_count: Some(7),
            caller_count_weighted_by_traffic: Some(400),
            deploys_touched: Some(2),
            risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Medium,
            extra: serde_json::Map::new(),
        },
    ];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.blast_radius.len(), 2);
    assert_eq!(
        report.blast_radius[0].risk_band,
        RuntimeCoverageRiskBand::High
    );
    assert_eq!(report.blast_radius[0].caller_count, 25);
    assert_eq!(
        report.blast_radius[1].risk_band,
        RuntimeCoverageRiskBand::Medium
    );
    assert_eq!(report.blast_radius[1].caller_count, 7);
}

#[test]
fn cloud_rows_deduplicate_server_importance_rows() {
    let info = static_info("src/api.ts", "handler", 10, 22);
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);

    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(900);
    function.stable_id = Some(stable_id.clone());

    let mut snapshot = cloud_context(1, 0);
    snapshot.functions = vec![function];
    snapshot.importance = vec![
        crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
            id: "fallow:importance:same0001".to_owned(),
            legacy_id: None,
            stable_id: Some(stable_id.clone()),
            file: "src/api.ts".to_owned(),
            function: "handler".to_owned(),
            line: 10,
            invocations: 100,
            cyclomatic: Some(3),
            owner_count: Some(1),
            importance_score: 15.0,
            reason: "Low traffic".to_owned(),
        },
        crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
            id: "fallow:importance:same0002".to_owned(),
            legacy_id: None,
            stable_id: Some(stable_id),
            file: "src/api.ts".to_owned(),
            function: "handler".to_owned(),
            line: 10,
            invocations: 900,
            cyclomatic: Some(8),
            owner_count: Some(2),
            importance_score: 75.0,
            reason: "High traffic".to_owned(),
        },
        crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
            id: "fallow:importance:legacy01".to_owned(),
            legacy_id: None,
            stable_id: None,
            file: "src/other.ts".to_owned(),
            function: "other".to_owned(),
            line: 5,
            invocations: 50,
            cyclomatic: None,
            owner_count: None,
            importance_score: 10.0,
            reason: "Low traffic".to_owned(),
        },
        crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
            id: "fallow:importance:legacy01".to_owned(),
            legacy_id: None,
            stable_id: None,
            file: "src/other.ts".to_owned(),
            function: "other".to_owned(),
            line: 5,
            invocations: 500,
            cyclomatic: Some(4),
            owner_count: Some(1),
            importance_score: 55.0,
            reason: "Moderate traffic".to_owned(),
        },
    ];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.importance.len(), 2);
    assert_eq!(report.importance[0].invocations, 900);
    assert!((report.importance[0].importance_score - 75.0).abs() < f64::EPSILON);
    assert_eq!(report.importance[1].invocations, 500);
    assert!((report.importance[1].importance_score - 55.0).abs() < f64::EPSILON);
}

#[test]
fn cloud_join_completeness_does_not_count_duplicate_variants_as_extra_matches() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "oldFlow", 10, 20)]);
    let mut functions = Vec::new();
    for col in [10, 20, 30, 40] {
        let mut variant = cloud_function("src/a.ts", "oldFlow", Some(10), Some(10), Some(20));
        variant.never_called_source = CloudNeverCalledSource::RuntimeObserved;
        variant
            .extra
            .insert("column_number".to_owned(), serde_json::json!(col));
        functions.push(variant);
    }
    functions.push(cloud_function(
        "src/missing.ts",
        "gone",
        Some(1),
        Some(1),
        Some(3),
    ));

    let mut snapshot = cloud_context(5, 0);
    snapshot.functions = functions;

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.findings.len(), 1);
    assert_eq!(
        report.findings[0].verdict,
        RuntimeCoverageVerdict::ReviewRequired
    );
    assert_eq!(
        report.findings[0].confidence,
        RuntimeCoverageConfidence::Medium
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.code == "cloud_local_join_incomplete")
    );
}

#[test]
fn cloud_join_positive_hits_on_unknown_variant_prevents_safe_to_delete() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "activeFn", 10, 20)]);

    let mut cold = cloud_function("src/a.ts", "activeFn", Some(10), Some(10), Some(20));
    cold.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    cold.hit_count = Some(0);

    let mut unknown_hits = cloud_function("src/a.ts", "activeFn", Some(10), Some(10), Some(20));
    unknown_hits.tracking_state = CloudTrackingState::Unknown;
    unknown_hits.hit_count = Some(65);

    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![cold, unknown_hits.clone()];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].verdict, RuntimeCoverageVerdict::Unknown);
    assert_eq!(report.findings[0].invocations, Some(65));

    let mut called = cloud_function("src/a.ts", "activeFn", Some(10), Some(10), Some(20));
    called.tracking_state = CloudTrackingState::Called;
    called.hit_count = Some(100);
    snapshot.functions = vec![called, unknown_hits];

    let called_report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
    assert!(called_report.findings.is_empty());
    assert_eq!(called_report.hot_paths.len(), 1);
    assert_eq!(called_report.hot_paths[0].invocations, 165);
}

#[test]
fn cloud_rows_deduplicate_transitive_blast_radius_groups_order_independently() {
    let info = static_info("src/api.ts", "handler", 10, 22);
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(500);
    function.stable_id = Some(stable_id.clone());

    let row_a = crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
        id: "a".to_owned(),
        legacy_id: None,
        stable_id: Some(stable_id.clone()),
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        caller_count: Some(1),
        caller_count_weighted_by_traffic: Some(10),
        deploys_touched: Some(1),
        risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Low,
        extra: serde_json::Map::new(),
    };
    let row_b_no_stable = crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
        id: "b".to_owned(),
        legacy_id: None,
        stable_id: None,
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        caller_count: Some(6),
        caller_count_weighted_by_traffic: Some(20),
        deploys_touched: Some(2),
        risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::Medium,
        extra: serde_json::Map::new(),
    };
    let row_b_with_stable = crate::coverage::cloud_client::CloudRuntimeBlastRadiusEntry {
        id: "b".to_owned(),
        legacy_id: None,
        stable_id: Some(stable_id),
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        caller_count: Some(25),
        caller_count_weighted_by_traffic: Some(30),
        deploys_touched: Some(3),
        risk_band: crate::coverage::cloud_client::CloudRuntimeRiskBand::High,
        extra: serde_json::Map::new(),
    };

    for rows in [
        vec![
            row_a.clone(),
            row_b_no_stable.clone(),
            row_b_with_stable.clone(),
        ],
        vec![row_b_with_stable, row_b_no_stable, row_a],
    ] {
        let mut snapshot = cloud_context(1, 0);
        snapshot.functions = vec![function.clone()];
        snapshot.blast_radius = rows;
        let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
        assert_eq!(report.blast_radius.len(), 1);
        assert_eq!(report.blast_radius[0].id, "b");
        assert_eq!(
            report.blast_radius[0].risk_band,
            RuntimeCoverageRiskBand::High
        );
    }
}

#[test]
fn cloud_rows_deduplicate_transitive_importance_groups_order_independently() {
    let info = static_info("src/api.ts", "handler", 10, 22);
    let stable_id = info.stable_id.clone();
    let static_index = static_index_with(vec![info]);
    let mut function = cloud_function("src/api.ts", "handler", Some(10), Some(10), Some(22));
    function.tracking_state = CloudTrackingState::Called;
    function.hit_count = Some(500);
    function.stable_id = Some(stable_id.clone());

    let row_a = crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
        id: "a".to_owned(),
        legacy_id: None,
        stable_id: Some(stable_id.clone()),
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        invocations: 10,
        cyclomatic: Some(2),
        owner_count: Some(1),
        importance_score: 1.0,
        reason: "Low".to_owned(),
    };
    let row_b_no_stable = crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
        id: "b".to_owned(),
        legacy_id: None,
        stable_id: None,
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        invocations: 20,
        cyclomatic: Some(3),
        owner_count: Some(1),
        importance_score: 2.0,
        reason: "Medium".to_owned(),
    };
    let row_b_with_stable = crate::coverage::cloud_client::CloudRuntimeImportanceEntry {
        id: "b".to_owned(),
        legacy_id: None,
        stable_id: Some(stable_id),
        file: "src/api.ts".to_owned(),
        function: "handler".to_owned(),
        line: 10,
        invocations: 30,
        cyclomatic: Some(4),
        owner_count: Some(2),
        importance_score: 3.0,
        reason: "High".to_owned(),
    };

    for rows in [
        vec![
            row_a.clone(),
            row_b_no_stable.clone(),
            row_b_with_stable.clone(),
        ],
        vec![row_b_with_stable, row_b_no_stable, row_a],
    ] {
        let mut snapshot = cloud_context(1, 0);
        snapshot.functions = vec![function.clone()];
        snapshot.importance = rows;
        let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
        assert_eq!(report.importance.len(), 1);
        assert_eq!(report.importance[0].id, "b");
        assert!((report.importance[0].importance_score - 3.0).abs() < f64::EPSILON);
    }
}

#[test]
fn cloud_join_backfills_secondary_cloud_context_and_normalizes_column_number() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "hotFn", 10, 20)]);

    let mut secondary_rich = cloud_function("src/a.ts", "hotFn", Some(10), Some(10), Some(20));
    secondary_rich.tracking_state = CloudTrackingState::Called;
    secondary_rich.hit_count = Some(120);
    secondary_rich
        .extra
        .insert("column_number".to_owned(), serde_json::json!(38));
    secondary_rich
        .extra
        .insert("errors".to_owned(), serde_json::json!({ "count": 4 }));
    secondary_rich.extra.insert(
        "branches".to_owned(),
        serde_json::json!({ "total": 6, "covered": 4 }),
    );
    secondary_rich.extra.insert(
        "performance".to_owned(),
        serde_json::json!({ "p95_ms": 14.2 }),
    );

    let mut primary_sparse = cloud_function("src/a.ts", "hotFn", Some(10), Some(10), Some(20));
    primary_sparse.tracking_state = CloudTrackingState::Called;
    primary_sparse.hit_count = Some(300);
    primary_sparse
        .extra
        .insert("column_number".to_owned(), serde_json::json!(79));

    let mut snapshot = cloud_context(2, 0);
    snapshot.functions = vec![secondary_rich.clone(), primary_sparse];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
    assert_eq!(report.hot_paths.len(), 1);
    assert_eq!(report.hot_paths[0].invocations, 420);
    let ctx = report.hot_paths[0]
        .cloud_context
        .as_ref()
        .expect("backfilled cloud_context");
    assert_eq!(ctx["errors"]["count"], 4);
    assert_eq!(ctx["branches"]["total"], 6);
    assert_eq!(ctx["performance"]["p95_ms"], 14.2);
    assert_eq!(ctx.get("column_number"), None);

    // Primary row with null column_number still keeps the sole non-null column
    // from the secondary row.
    let mut primary_null_col = cloud_function("src/a.ts", "hotFn", Some(10), Some(10), Some(20));
    primary_null_col.tracking_state = CloudTrackingState::Called;
    primary_null_col.hit_count = Some(300);
    primary_null_col
        .extra
        .insert("column_number".to_owned(), serde_json::Value::Null);

    snapshot.functions = vec![primary_null_col, secondary_rich];
    let single_col_report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
    let single_col_ctx = single_col_report.hot_paths[0]
        .cloud_context
        .as_ref()
        .expect("single-column cloud_context");
    assert_eq!(
        single_col_ctx.get("column_number"),
        Some(&serde_json::json!(38))
    );
}

#[test]
fn cloud_join_untracked_variant_does_not_inflate_deployments_observed() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "coldFn", 10, 20)]);

    let mut observed = cloud_function("src/a.ts", "coldFn", Some(10), Some(10), Some(20));
    observed.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    observed.deployments_observed = 1;

    let mut untracked = cloud_function("src/a.ts", "coldFn", Some(10), Some(10), Some(20));
    untracked.tracking_state = CloudTrackingState::Untracked;
    untracked.hit_count = None;
    untracked.deployments_observed = 12;

    let mut snapshot = cloud_context(2, 1);
    snapshot.functions = vec![observed, untracked];

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;

    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].evidence.deployments_observed, 1);
}

#[test]
fn cloud_join_drops_positional_row_when_local_function_has_exact_match() {
    let static_index = static_index_with(vec![static_info("src/a.ts", "clipboardWriter", 10, 20)]);

    let mut exact = cloud_function("src/a.ts", "clipboardWriter", Some(10), Some(10), Some(20));
    exact.tracking_state = CloudTrackingState::NeverCalled;
    exact.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    exact.hit_count = Some(0);
    exact.deployments_observed = 3;

    let mut shifted_positional =
        cloud_function("src/a.ts", "(anonymous)", Some(10), Some(10), Some(20));
    shifted_positional.tracking_state = CloudTrackingState::Called;
    shifted_positional.hit_count = Some(9_999);
    shifted_positional.deployments_observed = 12;

    for functions in [
        vec![exact.clone(), shifted_positional.clone()],
        vec![shifted_positional, exact],
    ] {
        let mut snapshot = cloud_context(2, 0);
        snapshot.functions = functions;

        let output = merge_cloud_snapshot(&snapshot, &static_index, 100);
        assert!(
            output.report.hot_paths.is_empty(),
            "positional row must not turn an exact never_called match into a called hot path"
        );
        assert_eq!(output.report.findings.len(), 1);
        assert_eq!(output.report.findings[0].function, "clipboardWriter");
        assert_eq!(output.report.findings[0].invocations, Some(0));
        assert_eq!(output.report.findings[0].evidence.deployments_observed, 3);
        let entries = super::collect_cloud_merge_entries(&snapshot, &static_index, 100);
        assert_eq!(entries.unmatched_cloud_functions.len(), 1);
        assert_eq!(entries.unmatched_cloud_functions[0].name, "(anonymous)");
    }
}

#[test]
fn positional_match_rejects_distinct_explicit_function_names() {
    let static_index = static_index_with(vec![
        static_info("src/clipboard.ts", "clipboardWriter", 10, 20),
        static_info("src/date.ts", "isOptionalDate", 15, 25),
    ]);
    let shifted_copy = cloud_function(
        "src/clipboard.ts",
        "copyTextFrom",
        Some(10),
        Some(10),
        Some(20),
    );
    let shifted_filter = cloud_function("src/date.ts", "filter", Some(15), Some(15), Some(25));

    assert!(
        crate::coverage::analyze::match_cloud_function(&shifted_copy, &static_index).is_none(),
        "shifted named row copyTextFrom must not match clipboardWriter by line"
    );
    assert!(
        crate::coverage::analyze::match_cloud_function(&shifted_filter, &static_index).is_none(),
        "shifted named row filter must not match isOptionalDate by line"
    );
}

#[test]
fn positional_match_allows_anonymous_callback_and_equivalent_names() {
    let mut callback_info = static_info("src/list.ts", "map", 20, 24);
    callback_info.is_callback = true;
    let static_index = static_index_with(vec![
        static_info("src/ui.ts", "renderCard", 10, 18),
        callback_info,
        static_info("src/store.ts", "closed", 30, 34),
        static_info("src/store.ts", "save", 40, 48),
        static_info("src/util.ts", "formatValue", 50, 56),
    ]);

    let anon_cloud = cloud_function("src/ui.ts", "(anonymous)", Some(10), Some(10), Some(18));
    assert!(crate::coverage::analyze::match_cloud_function(&anon_cloud, &static_index).is_some());

    let default_cloud = cloud_function("src/ui.ts", "default", Some(10), Some(10), Some(18));
    assert!(
        crate::coverage::analyze::match_cloud_function(&default_cloud, &static_index).is_some()
    );

    let callback_cloud = cloud_function("src/list.ts", "filter", Some(20), Some(20), Some(24));
    assert!(
        crate::coverage::analyze::match_cloud_function(&callback_cloud, &static_index).is_some()
    );

    let getter_cloud = cloud_function("src/store.ts", "get closed", Some(30), Some(30), Some(34));
    assert!(crate::coverage::analyze::match_cloud_function(&getter_cloud, &static_index).is_some());

    let class_method_cloud =
        cloud_function("src/store.ts", "Store.save", Some(40), Some(40), Some(48));
    assert!(
        crate::coverage::analyze::match_cloud_function(&class_method_cloud, &static_index)
            .is_some()
    );

    let exports_cloud = cloud_function(
        "src/util.ts",
        "exports.formatValue",
        Some(50),
        Some(50),
        Some(56),
    );
    assert!(
        crate::coverage::analyze::match_cloud_function(&exports_cloud, &static_index).is_some()
    );
}

#[test]
fn cloud_join_keeps_normalized_alias_hits_alongside_exact_zero_hit_row() {
    let mut static_index = StaticIndex::default();
    index_static_function(
        &mut static_index,
        "src/a.ts",
        static_info("src/a.ts", "indirectlyCovered", 10, 20),
    );
    let mut peers = Vec::new();
    for (index, name) in ["b", "c", "d", "e"].into_iter().enumerate() {
        let line = 30 + 10 * u32::try_from(index).expect("small");
        index_static_function(
            &mut static_index,
            "src/a.ts",
            static_info("src/a.ts", name, line, line + 5),
        );
        let mut peer = cloud_function("src/a.ts", name, Some(line), Some(line), Some(line + 5));
        peer.tracking_state = CloudTrackingState::Called;
        peer.hit_count = Some(50);
        peers.push(peer);
    }

    let mut exact = cloud_function(
        "src/a.ts",
        "indirectlyCovered",
        Some(10),
        Some(10),
        Some(20),
    );
    exact.tracking_state = CloudTrackingState::NeverCalled;
    exact.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    exact.hit_count = Some(0);
    exact.deployments_observed = 3;

    let mut alias_called = cloud_function(
        "src/a.ts",
        "exports.indirectlyCovered",
        Some(10),
        Some(10),
        Some(20),
    );
    alias_called.tracking_state = CloudTrackingState::Called;
    alias_called.hit_count = Some(200);
    alias_called.deployments_observed = 3;

    for pair in [
        vec![exact.clone(), alias_called.clone()],
        vec![alias_called, exact.clone()],
    ] {
        let mut functions = pair;
        functions.extend(peers.iter().cloned());
        let mut snapshot = cloud_context(functions.len(), 0);
        snapshot.functions = functions;

        let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
        assert!(
            report.findings.is_empty(),
            "normalized alias with 200 hits must prevent safe_to_delete, got {:?}",
            report.findings
        );
        assert_eq!(report.hot_paths.len(), 1);
        assert_eq!(report.hot_paths[0].function, "indirectlyCovered");
        assert_eq!(report.hot_paths[0].invocations, 200);
        let entries = super::collect_cloud_merge_entries(&snapshot, &static_index, 100);
        assert!(entries.unmatched_cloud_functions.is_empty());
    }

    let mut alias_earlier_deploy = cloud_function(
        "src/a.ts",
        "exports.indirectlyCovered",
        Some(10),
        Some(10),
        Some(20),
    );
    alias_earlier_deploy.tracking_state = CloudTrackingState::NeverCalled;
    alias_earlier_deploy.never_called_source = CloudNeverCalledSource::RuntimeObserved;
    alias_earlier_deploy.hit_count = Some(0);
    alias_earlier_deploy.deployments_observed = 4;
    alias_earlier_deploy.extra.insert(
        "previous_deployment_history".to_owned(),
        serde_json::json!({
            "deployments_called": 2,
            "deployments_observed": 4
        }),
    );

    let mut functions = vec![exact, alias_earlier_deploy];
    functions.extend(peers);
    let mut snapshot = cloud_context(functions.len(), 0);
    snapshot.functions = functions;

    let report = merge_cloud_snapshot(&snapshot, &static_index, 100).report;
    assert_eq!(report.findings.len(), 1);
    assert_ne!(
        report.findings[0].verdict,
        RuntimeCoverageVerdict::SafeToDelete,
        "earlier-deployment call evidence on normalized alias must prevent safe_to_delete"
    );
    let entries = super::collect_cloud_merge_entries(&snapshot, &static_index, 100);
    assert!(entries.unmatched_cloud_functions.is_empty());
}

#[test]
fn positional_match_rejects_opposite_accessor_kinds_and_allows_bare_accessor() {
    let static_index = static_index_with(vec![
        static_info("src/buf.ts", "get binary", 10, 15),
        static_info("src/buf.ts", "set binary", 20, 25),
    ]);

    let setter_on_getter = cloud_function("src/buf.ts", "set binary", Some(10), Some(10), Some(15));
    assert!(
        crate::coverage::analyze::match_cloud_function(&setter_on_getter, &static_index).is_none(),
        "set binary must not match local get binary"
    );

    let bare_on_getter = cloud_function("src/buf.ts", "binary", Some(10), Some(10), Some(15));
    assert!(
        crate::coverage::analyze::match_cloud_function(&bare_on_getter, &static_index).is_some(),
        "bare binary should still match local get binary"
    );

    let getter_on_setter = cloud_function("src/buf.ts", "get binary", Some(20), Some(20), Some(25));
    assert!(
        crate::coverage::analyze::match_cloud_function(&getter_on_setter, &static_index).is_none(),
        "get binary must not match local set binary"
    );

    let bare_on_setter = cloud_function("src/buf.ts", "binary", Some(20), Some(20), Some(25));
    assert!(
        crate::coverage::analyze::match_cloud_function(&bare_on_setter, &static_index).is_some(),
        "bare binary should still match local set binary"
    );
}

#[test]
fn positional_match_rejects_user_identifiers_starting_with_anonymous() {
    let static_index = static_index_with(vec![static_info("src/auth.ts", "handleRequest", 10, 20)]);

    let anon_admin = cloud_function(
        "src/auth.ts",
        "anonymous_admin",
        Some(10),
        Some(10),
        Some(20),
    );
    assert!(
        crate::coverage::analyze::match_cloud_function(&anon_admin, &static_index).is_none(),
        "explicit identifier anonymous_admin must not be treated as synthetic"
    );

    let anon_user = cloud_function("src/auth.ts", "anonymousUser", Some(10), Some(10), Some(20));
    assert!(
        crate::coverage::analyze::match_cloud_function(&anon_user, &static_index).is_none(),
        "explicit identifier anonymousUser must not be treated as synthetic"
    );
}

#[test]
fn positional_match_handles_hash_member_separator_and_private_names() {
    let static_index = static_index_with(vec![
        static_info("src/store.ts", "save", 10, 18),
        static_info("src/store.ts", "#secret", 20, 28),
    ]);

    let hash_member = cloud_function("src/store.ts", "Store#save", Some(10), Some(10), Some(18));
    assert!(
        crate::coverage::analyze::match_cloud_function(&hash_member, &static_index).is_some(),
        "Store#save should normalize to save"
    );

    let private_on_public = cloud_function("src/store.ts", "#save", Some(10), Some(10), Some(18));
    assert!(
        crate::coverage::analyze::match_cloud_function(&private_on_public, &static_index).is_none(),
        "private #save must not match public save"
    );

    let qualified_private = cloud_function(
        "src/store.ts",
        "Store.#secret",
        Some(20),
        Some(20),
        Some(28),
    );
    assert!(
        crate::coverage::analyze::match_cloud_function(&qualified_private, &static_index).is_some(),
        "Store.#secret should match private #secret"
    );

    let public_on_private = cloud_function("src/store.ts", "secret", Some(20), Some(20), Some(28));
    assert!(
        crate::coverage::analyze::match_cloud_function(&public_on_private, &static_index).is_none(),
        "public secret must not match private #secret"
    );
}
