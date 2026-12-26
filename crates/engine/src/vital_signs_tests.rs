use super::*;

fn make_module(id: u32, cyclomatic: u16) -> crate::source::ModuleInfo {
    crate::source::ModuleInfo {
        complexity: vec![fallow_types::extract::FunctionComplexity {
            name: format!("fn_{id}"),
            is_private_member: false,
            context_named: None,
            line: id + 1,
            col: 0,
            cyclomatic,
            cognitive: 0,
            line_count: 10,
            param_count: 0,
            react_hook_count: 0,
            react_jsx_max_depth: 0,
            react_prop_count: 0,
            source_hash: None,
            contributions: Vec::new(),
            split_facts: None,
        }],
        ..crate::source::ModuleInfo::empty(crate::discover::FileId(id))
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "test values are trivially small"
)]
fn make_modules() -> Vec<crate::source::ModuleInfo> {
    (0..10)
        .map(|i| make_module(i, (i as u16 + 1) * 2))
        .collect()
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < f64::EPSILON,
        "expected {expected}, got {actual}"
    );
}

fn assert_some_close(actual: Option<f64>, expected: f64) {
    assert_close(actual.expect("expected metric to be present"), expected);
}

#[test]
fn compute_cyclomatic_stats() {
    let modules = make_modules();
    let input = VitalSignsInput {
        modules: &modules,
        module_filter: None,
        file_scores: None,
        hotspots: None,
        total_files: 10,
        analysis_counts: None,
    };
    let vs = compute_vital_signs(&input);
    assert!((vs.avg_cyclomatic - 11.0).abs() < f64::EPSILON);
    assert_eq!(vs.p90_cyclomatic, 18);
}

#[test]
fn cyclomatic_population_partitions_units_and_respects_module_filter() {
    let mut mixed = make_module(0, 1);
    let mut module_unit = mixed.complexity[0].clone();
    module_unit.name = "<module>".into();
    module_unit.cyclomatic = 31;
    let mut template_unit = module_unit.clone();
    template_unit.name = "<template>".into();
    template_unit.cyclomatic = 4;
    mixed.complexity.extend([module_unit, template_unit]);
    let modules = [mixed, make_module(1, 100)];
    let filter = rustc_hash::FxHashSet::from_iter([crate::discover::FileId(0)]);
    let input = VitalSignsInput {
        modules: &modules,
        module_filter: Some(&filter),
        file_scores: None,
        hotspots: None,
        total_files: 1,
        analysis_counts: None,
    };
    let vs = compute_vital_signs(&input);
    let population = vs.cyclomatic_population.unwrap();
    assert_eq!(population.functions.count, 1);
    assert_eq!(population.modules.count, 1);
    assert_eq!(population.templates.count, 1);
    assert_eq!(population.functions.sum, 1);
    assert_eq!(population.modules.sum, 31);
    assert_eq!(population.templates.sum, 4);
    assert_close(vs.avg_cyclomatic, 12.0);
    assert_eq!(vs.p90_cyclomatic, 31);
}

#[test]
fn compute_with_analysis_counts() {
    let modules = make_modules();
    let input = VitalSignsInput {
        modules: &modules,
        module_filter: None,
        file_scores: None,
        hotspots: None,
        total_files: 100,
        analysis_counts: Some(AnalysisCounts {
            total_exports: 500,
            dead_files: 5,
            dead_exports: 50,
            unused_deps: 3,
            circular_deps: 2,
            total_deps: 40,
        }),
    };
    let vs = compute_vital_signs(&input);
    assert_eq!(vs.dead_file_pct, Some(5.0)); // 5/100 * 100
    assert_eq!(vs.dead_export_pct, Some(10.0)); // 50/500 * 100
    assert_eq!(vs.unused_dep_count, Some(3));
    assert_eq!(vs.circular_dep_count, Some(2));
}

#[test]
fn compute_hotspot_count_with_threshold() {
    let hotspots = vec![
        HotspotEntry {
            path: PathBuf::from("a.ts"),
            score: 80.0,
            commits: 10,
            weighted_commits: 8.0,
            lines_added: 100,
            lines_deleted: 50,
            complexity_density: 0.5,
            fan_in: 5,
            trend: crate::churn::ChurnTrend::Stable,
            median_files_per_commit: None,
            median_lines_per_commit: None,
            ownership: None,
            is_test_path: false,
        },
        HotspotEntry {
            path: PathBuf::from("b.ts"),
            score: 30.0, // Below threshold
            commits: 5,
            weighted_commits: 3.0,
            lines_added: 40,
            lines_deleted: 20,
            complexity_density: 0.2,
            fan_in: 2,
            trend: crate::churn::ChurnTrend::Cooling,
            median_files_per_commit: None,
            median_lines_per_commit: None,
            ownership: None,
            is_test_path: false,
        },
        HotspotEntry {
            path: PathBuf::from("c.ts"),
            score: 50.0, // At threshold
            commits: 8,
            weighted_commits: 6.0,
            lines_added: 80,
            lines_deleted: 30,
            complexity_density: 0.4,
            fan_in: 3,
            trend: crate::churn::ChurnTrend::Accelerating,
            median_files_per_commit: None,
            median_lines_per_commit: None,
            ownership: None,
            is_test_path: false,
        },
    ];
    let modules = Vec::new();
    let input = VitalSignsInput {
        modules: &modules,
        module_filter: None,
        file_scores: None,
        hotspots: Some(&hotspots),
        total_files: 10,
        analysis_counts: None,
    };
    let vs = compute_vital_signs(&input);
    assert_eq!(vs.hotspot_count, Some(2)); // 80.0 and 50.0 meet threshold
    assert_eq!(vs.hotspot_top_pct_count, Some(1)); // top 1% bucket rounds up to one file
}

#[test]
fn hotspot_penalty_ignores_subthreshold_ranked_entries() {
    let hotspots: Vec<HotspotEntry> = [49.9, 0.1]
        .into_iter()
        .enumerate()
        .map(|(index, score)| HotspotEntry {
            path: PathBuf::from(format!("src/active-{index}.ts")),
            score,
            commits: 3,
            weighted_commits: 3.0,
            lines_added: 10,
            lines_deleted: 5,
            complexity_density: 0.1,
            fan_in: 0,
            trend: crate::churn::ChurnTrend::Stable,
            median_files_per_commit: None,
            median_lines_per_commit: None,
            ownership: None,
            is_test_path: false,
        })
        .collect();
    let input = VitalSignsInput {
        modules: &[],
        module_filter: None,
        file_scores: None,
        hotspots: Some(&hotspots),
        total_files: 200,
        analysis_counts: None,
    };

    let vitals = compute_vital_signs(&input);
    let health = compute_health_score(&vitals, input.total_files);

    assert_eq!(vitals.hotspot_count, Some(0));
    assert_eq!(vitals.hotspot_top_pct_count, Some(2));
    assert_some_close(health.penalties.hotspots, 0.0);
}

#[test]
fn empty_cyclomatic_population_is_measured_not_unknown() {
    let vs = compute_vital_signs(&VitalSignsInput {
        modules: &[],
        module_filter: None,
        file_scores: None,
        hotspots: None,
        total_files: 0,
        analysis_counts: None,
    });
    let population = vs.cyclomatic_population.unwrap();
    for group in [
        population.functions,
        population.modules,
        population.templates,
    ] {
        assert_eq!(group.count, 0);
        assert_eq!(group.sum, 0);
        assert_eq!(group.max, None);
    }
    assert_close(vs.avg_cyclomatic, 0.0);
    assert_eq!(vs.p90_cyclomatic, 0);
    assert_eq!(vs.critical_complexity_pct, None);
}

#[test]
fn compute_without_hotspots_gives_none() {
    let modules = Vec::new();
    let input = VitalSignsInput {
        modules: &modules,
        module_filter: None,
        file_scores: None,
        hotspots: None,
        total_files: 0,
        analysis_counts: None,
    };
    let vs = compute_vital_signs(&input);
    assert!(vs.hotspot_count.is_none());
}

#[test]
fn snapshot_save_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let vs = VitalSigns {
        dead_file_pct: Some(3.2),
        dead_export_pct: Some(8.1),
        avg_cyclomatic: 4.7,
        p90_cyclomatic: 12,
        hotspot_count: Some(5),
        maintainability_avg: Some(72.4),
        unused_dep_count: Some(4),
        circular_dep_count: Some(2),
        ..Default::default()
    };
    let counts = VitalSignsCounts {
        total_files: 1200,
        total_exports: 5400,
        dead_files: 38,
        dead_exports: 437,
        files_scored: Some(1150),
        total_deps: 42,
        ..Default::default()
    };
    let health_score = compute_health_score(&vs, 1200);
    let snapshot = build_snapshot(
        vs,
        counts,
        root,
        false,
        Some(&health_score),
        None,
        fallow_types::semantic::SemanticAnalysisIdentity::default(),
    );
    let saved_path = save_snapshot(&snapshot, root, None).unwrap();

    assert!(saved_path.exists());
    assert!(saved_path.starts_with(root.join(".fallow/snapshots")));

    let content = std::fs::read_to_string(&saved_path).unwrap();
    let loaded: VitalSignsSnapshot = serde_json::from_str(&content).unwrap();
    assert_eq!(loaded.snapshot_schema_version, SNAPSHOT_SCHEMA_VERSION);
    assert!((loaded.vital_signs.avg_cyclomatic - 4.7).abs() < f64::EPSILON);
    assert_eq!(loaded.counts.total_files, 1200);
    assert!(loaded.score.is_some());
    assert!(loaded.grade.is_some());
}

#[test]
fn snapshot_save_creates_nested_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let nested = root.join("a/b/c/snapshot.json");
    let vs = VitalSigns {
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        ..Default::default()
    };
    let counts = VitalSignsCounts::default();
    let snapshot = build_snapshot(
        vs,
        counts,
        root,
        false,
        None,
        None,
        fallow_types::semantic::SemanticAnalysisIdentity::default(),
    );
    let saved = save_snapshot(&snapshot, root, Some(&nested)).unwrap();
    assert_eq!(saved, nested);
    assert!(nested.exists());
}

#[test]
fn days_to_ymd_epoch() {
    assert_eq!(days_to_ymd(0), (1970, 1, 1));
}

#[test]
fn days_to_ymd_known_date() {
    assert_eq!(days_to_ymd(20_537), (2026, 3, 25));
}

#[test]
fn health_score_perfect() {
    let vs = VitalSigns {
        dead_file_pct: Some(0.0),
        dead_export_pct: Some(0.0),
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        hotspot_count: Some(0),
        maintainability_avg: Some(90.0),
        unused_dep_count: Some(0),
        circular_dep_count: Some(0),
        ..Default::default()
    };
    let score = compute_health_score(&vs, 100);
    assert!((score.score - 100.0).abs() < f64::EPSILON);
    assert_eq!(score.grade, "A");
}

#[test]
fn health_score_no_optional_metrics() {
    let vs = VitalSigns {
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        ..Default::default()
    };
    let score = compute_health_score(&vs, 0);
    assert!((score.score - 100.0).abs() < f64::EPSILON);
    assert_eq!(score.grade, "A");
    assert!(score.penalties.dead_files.is_none());
    assert!(score.penalties.unused_deps.is_none());
    assert!(score.penalties.duplication.is_none());
}

#[test]
fn health_score_dead_code_penalty() {
    let vs = VitalSigns {
        dead_file_pct: Some(50.0),
        dead_export_pct: Some(30.0),
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        ..Default::default()
    };
    let score = compute_health_score(&vs, 100);
    assert!((score.score - 84.0).abs() < 0.1);
    assert_eq!(score.grade, "B");
}

#[test]
fn health_score_complexity_penalty() {
    let vs = VitalSigns {
        avg_cyclomatic: 5.5,
        p90_cyclomatic: 15,
        ..Default::default()
    };
    let score = compute_health_score(&vs, 100);
    assert!((score.score - 75.0).abs() < 0.1);
    assert_eq!(score.grade, "B");
}

#[test]
fn health_score_prop_drilling_penalty_opt_in() {
    let base = || VitalSigns {
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        ..Default::default()
    };
    let base_score = compute_health_score(&base(), 100).score;

    // Each located chain costs 1pt (depth is descriptive, not a multiplier).
    let three = VitalSigns {
        prop_drilling_chain_count: Some(3),
        prop_drilling_max_depth: Some(5),
        ..base()
    };
    assert!((base_score - compute_health_score(&three, 100).score - 3.0).abs() < 0.1);

    // Capped at 5pt regardless of chain count.
    let many = VitalSigns {
        prop_drilling_chain_count: Some(20),
        ..base()
    };
    assert!((base_score - compute_health_score(&many, 100).score - 5.0).abs() < 0.1);

    // Dormant by default: the opt-in rule is off, so the count is `None` and
    // the score is unchanged.
    let off = VitalSigns {
        prop_drilling_chain_count: None,
        ..base()
    };
    assert!((base_score - compute_health_score(&off, 100).score).abs() < f64::EPSILON);
}

#[test]
fn health_score_clamped_at_zero() {
    let vs = VitalSigns {
        dead_file_pct: Some(100.0),
        dead_export_pct: Some(100.0),
        avg_cyclomatic: 10.0,
        p90_cyclomatic: 30,
        hotspot_count: Some(50),
        maintainability_avg: Some(20.0),
        unused_dep_count: Some(100),
        circular_dep_count: Some(50),
        ..Default::default()
    };
    let score = compute_health_score(&vs, 100);
    assert!((score.score).abs() < f64::EPSILON);
    assert_eq!(score.grade, "F");
}

#[test]
fn health_score_hotspot_normalized_by_files() {
    let vs = VitalSigns {
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        hotspot_count: Some(5),
        ..Default::default()
    };
    let score_100 = compute_health_score(&vs, 100);
    let score_1000 = compute_health_score(&vs, 1000);
    assert!(score_1000.score > score_100.score);
}

#[test]
fn health_score_thresholded_hotspots_can_use_full_budget() {
    let vs = VitalSigns {
        avg_cyclomatic: 1.0,
        p90_cyclomatic: 2,
        hotspot_count: Some(250),
        hotspot_top_pct_count: Some(250),
        ..Default::default()
    };

    let score = compute_health_score(&vs, 25_000);

    assert_some_close(score.penalties.hotspots, 10.0);
    assert_close(score.score, 90.0);
}

#[test]
fn health_score_duplication_penalty() {
    let vs = VitalSigns {
        cyclomatic_population: None,
        dead_file_pct: None,
        dead_export_pct: None,
        avg_cyclomatic: 1.0,
        critical_complexity_pct: None,
        p90_cyclomatic: 2,
        duplication_pct: Some(10.0), // 10% - 5% = 5 points
        hotspot_count: None,
        hotspot_top_pct_count: None,
        maintainability_avg: None,
        maintainability_low_pct: None,
        unused_dep_count: None,
        unused_deps_per_k_files: None,
        circular_dep_count: None,
        circular_deps_per_k_files: None,
        counts: None,
        unit_size_profile: None,
        functions_over_60_loc_per_k: None,
        unit_interfacing_profile: None,
        p95_fan_in: None,
        coupling_high_pct: None,
        prop_drilling_chain_count: None,
        prop_drilling_max_depth: None,
        p95_render_fan_in: None,
        render_fan_in_high_pct: None,
        max_render_fan_in: None,
        top_render_fan_in: Vec::new(),
        total_loc: 0,
    };
    let score = compute_health_score(&vs, 100);
    assert_eq!(score.penalties.duplication, Some(5.0));

    let vs_low = VitalSigns {
        duplication_pct: Some(4.0),
        ..vs.clone()
    };
    let score_low = compute_health_score(&vs_low, 100);
    assert_eq!(score_low.penalties.duplication, Some(0.0));

    let vs_high = VitalSigns {
        duplication_pct: Some(20.0),
        ..vs
    };
    let score_high = compute_health_score(&vs_high, 100);
    assert_eq!(score_high.penalties.duplication, Some(10.0));
}

#[test]
fn health_score_uses_scale_invariant_monorepo_signals() {
    let vs = VitalSigns {
        dead_file_pct: Some(4.0),
        dead_export_pct: Some(9.0),
        avg_cyclomatic: 2.3,
        critical_complexity_pct: Some(2.3),
        p90_cyclomatic: 4,
        duplication_pct: Some(6.0),
        hotspot_count: Some(250),
        hotspot_top_pct_count: Some(250),
        maintainability_avg: Some(91.0),
        maintainability_low_pct: Some(8.0),
        unused_dep_count: Some(180),
        unused_deps_per_k_files: Some(7.2),
        circular_dep_count: Some(450),
        circular_deps_per_k_files: Some(18.0),
        unit_size_profile: Some(RiskProfile {
            low_risk: 80.0,
            medium_risk: 12.7,
            high_risk: 5.0,
            very_high_risk: 2.3,
        }),
        functions_over_60_loc_per_k: Some(23.0),
        p95_fan_in: Some(7),
        coupling_high_pct: Some(4.0),
        ..Default::default()
    };
    let score = compute_health_score(&vs, 25_000);
    let penalties = &score.penalties;

    assert_some_close(penalties.dead_files, 0.8);
    assert_some_close(penalties.dead_exports, 1.8);
    assert_close(penalties.complexity, 9.2);
    assert!((penalties.p90_complexity).abs() < f64::EPSILON);
    assert_some_close(penalties.maintainability, 12.0);
    assert_some_close(penalties.hotspots, 10.0);
    assert_some_close(penalties.unused_deps, 3.6);
    assert_some_close(penalties.circular_deps, 9.0);
    assert_some_close(penalties.unit_size, 10.0);
    assert_some_close(penalties.coupling, 2.0);
    assert_some_close(penalties.duplication, 1.0);
    assert_close(score.score, 40.6);
    assert_eq!(score.grade, "D");
}

#[test]
fn load_snapshots_empty_dir() {
    let dir = tempfile::tempdir().unwrap();
    let snaps = load_snapshots(dir.path());
    assert!(snaps.is_empty());
}

#[test]
fn load_snapshots_returns_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let snap_dir = root.join(".fallow/snapshots");
    std::fs::create_dir_all(&snap_dir).unwrap();

    let older = make_test_snapshot("2026-01-01T00:00:00Z", Some(72.0));
    let newer = make_test_snapshot("2026-03-01T00:00:00Z", Some(78.0));

    std::fs::write(
        snap_dir.join("2026-03-01T00-00-00Z.json"),
        serde_json::to_string(&newer).unwrap(),
    )
    .unwrap();
    std::fs::write(
        snap_dir.join("2026-01-01T00-00-00Z.json"),
        serde_json::to_string(&older).unwrap(),
    )
    .unwrap();

    let loaded = load_snapshots(root);
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].timestamp, "2026-01-01T00:00:00Z");
    assert_eq!(loaded[1].timestamp, "2026-03-01T00:00:00Z");
}

#[test]
fn load_snapshots_skips_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let snap_dir = root.join(".fallow/snapshots");
    std::fs::create_dir_all(&snap_dir).unwrap();

    std::fs::write(snap_dir.join("corrupt.json"), "not valid json").unwrap();
    let good = make_test_snapshot("2026-02-01T00:00:00Z", Some(80.0));
    std::fs::write(
        snap_dir.join("good.json"),
        serde_json::to_string(&good).unwrap(),
    )
    .unwrap();

    let loaded = load_snapshots(root);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].timestamp, "2026-02-01T00:00:00Z");
}

#[test]
fn load_snapshots_ignores_non_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let snap_dir = root.join(".fallow/snapshots");
    std::fs::create_dir_all(&snap_dir).unwrap();

    std::fs::write(snap_dir.join("readme.txt"), "not a snapshot").unwrap();

    let loaded = load_snapshots(root);
    assert!(loaded.is_empty());
}

#[test]
fn hotspot_penalty_respects_score_threshold_and_scoped_population() {
    for (scores, total_files, expected) in [
        (vec![49.9, 0.1], 563, 0.0),
        (vec![50.0, 49.9, 0.1], 563, 1.7),
        (vec![50.0; 6], 563, 10.0),
        (vec![50.0; 7], 563, 10.0),
        (vec![50.0], 1, 10.0),
        (vec![50.0], 101, 5.0),
        (vec![50.0], 0, 0.0),
        (vec![], 563, 0.0),
    ] {
        let hotspots: Vec<HotspotEntry> = scores
            .into_iter()
            .enumerate()
            .map(|(index, score)| HotspotEntry {
                path: PathBuf::from(format!("src/scoped-{index}.ts")),
                score,
                commits: 3,
                weighted_commits: 3.0,
                lines_added: 10,
                lines_deleted: 5,
                complexity_density: 0.1,
                fan_in: 0,
                trend: crate::churn::ChurnTrend::Stable,
                median_files_per_commit: None,
                median_lines_per_commit: None,
                ownership: None,
                is_test_path: false,
            })
            .collect();
        let input = VitalSignsInput {
            modules: &[],
            module_filter: None,
            file_scores: None,
            hotspots: Some(&hotspots),
            total_files,
            analysis_counts: None,
        };
        let vitals = compute_vital_signs(&input);
        let score = compute_health_score(&vitals, total_files);
        assert_some_close(score.penalties.hotspots, expected);
        assert_eq!(score.formula_version, HEALTH_SCORE_FORMULA_VERSION);
    }
}

#[test]
fn hotspot_penalty_requires_thresholded_measurement_and_ignores_rank_diagnostic() {
    let mut vitals = VitalSigns {
        hotspot_top_pct_count: Some(6),
        ..Default::default()
    };
    assert!(
        compute_health_score(&vitals, 563)
            .penalties
            .hotspots
            .is_none()
    );

    vitals.hotspot_count = Some(1);
    for diagnostic in [None, Some(0), Some(6)] {
        vitals.hotspot_top_pct_count = diagnostic;
        assert_some_close(compute_health_score(&vitals, 563).penalties.hotspots, 1.7);
    }
}

#[test]
fn snapshot_persists_the_computed_score_formula() {
    let dir = tempfile::tempdir().unwrap();
    let vitals = make_test_vital_signs();
    let counts = make_test_counts();
    let mut health = compute_health_score(&vitals, counts.total_files);
    health.formula_version = HEALTH_SCORE_FORMULA_VERSION + 1;
    let snapshot = build_snapshot(
        vitals,
        counts,
        dir.path(),
        false,
        Some(&health),
        None,
        fallow_types::semantic::SemanticAnalysisIdentity::default(),
    );
    assert_eq!(snapshot.score_formula_version, Some(health.formula_version));
    assert_eq!(snapshot.score, Some(health.score));
    assert_eq!(snapshot.grade.as_deref(), Some(health.grade));

    let unscored = build_snapshot(
        snapshot.vital_signs,
        snapshot.counts,
        dir.path(),
        false,
        None,
        None,
        fallow_types::semantic::SemanticAnalysisIdentity::default(),
    );
    assert!(unscored.score_formula_version.is_none());
}

#[test]
fn trend_requires_both_scores_even_with_matching_formula_identity() {
    let current_vs = make_test_vital_signs();
    let counts = make_test_counts();
    let health = compute_health_score(&current_vs, counts.total_files);
    for (previous_score, current_score) in [(None, Some(&health)), (Some(72.0), None)] {
        let mut previous = make_test_snapshot("2026-01-01T00:00:00Z", previous_score);
        previous.score_formula_version = Some(health.formula_version);
        let trend = compute_trend_against(&previous, 1, &current_vs, &counts, current_score);
        assert!(!trend.metrics.iter().any(|metric| metric.name == "score"));
        assert!(
            trend
                .metrics
                .iter()
                .any(|metric| metric.name == "avg_cyclomatic")
        );
        assert!(
            fallow_output::health_score_comparison_note(
                previous.score_formula_version,
                Some(health.formula_version),
            )
            .is_none()
        );
    }
}

#[test]
fn trend_compares_only_known_matching_score_formulas() {
    let current_vs = make_test_vital_signs();
    let counts = make_test_counts();
    let current_score = compute_health_score(&current_vs, counts.total_files);
    for previous_formula in [
        None,
        Some(HEALTH_SCORE_FORMULA_VERSION - 1),
        Some(HEALTH_SCORE_FORMULA_VERSION),
        Some(HEALTH_SCORE_FORMULA_VERSION + 1),
    ] {
        let mut previous = make_test_snapshot("2026-01-01T00:00:00Z", Some(72.0));
        previous.score_formula_version = previous_formula;
        let trend = compute_trend_against(&previous, 1, &current_vs, &counts, Some(&current_score));
        assert_eq!(
            trend.metrics.iter().any(|metric| metric.name == "score"),
            previous_formula == Some(current_score.formula_version),
            "previous formula: {previous_formula:?}"
        );
        assert!(
            trend
                .metrics
                .iter()
                .any(|metric| metric.name == "avg_cyclomatic")
        );
        assert_eq!(trend.compared_to.score, previous.score);
        assert_eq!(trend.compared_to.grade, previous.grade);
        assert_eq!(trend.compared_to.score_formula_version, previous_formula);
    }
}

#[test]
fn trend_uses_actual_current_formula_and_keeps_raw_direction_on_mismatch() {
    let current_vs = make_test_vital_signs();
    let counts = make_test_counts();
    let mut current_score = compute_health_score(&current_vs, counts.total_files);
    current_score.formula_version = HEALTH_SCORE_FORMULA_VERSION + 1;
    current_score.score = 90.0;
    let mut previous = make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0));
    previous.vital_signs = current_vs.clone();
    previous.counts = counts.clone();
    previous.vital_signs.avg_cyclomatic = current_vs.avg_cyclomatic - 2.0;

    let incompatible =
        compute_trend_against(&previous, 1, &current_vs, &counts, Some(&current_score));
    assert!(
        !incompatible
            .metrics
            .iter()
            .any(|metric| metric.name == "score")
    );
    assert_eq!(incompatible.overall_direction, TrendDirection::Declining);

    previous.score_formula_version = Some(current_score.formula_version);
    let compatible =
        compute_trend_against(&previous, 1, &current_vs, &counts, Some(&current_score));
    assert!(
        compatible
            .metrics
            .iter()
            .any(|metric| metric.name == "score")
    );
}

#[test]
fn legacy_snapshot_retains_unknown_formula_without_tool_version_inference() {
    let mut value =
        serde_json::to_value(make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0))).unwrap();
    value["snapshot_schema_version"] = serde_json::json!(11);
    value["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    value
        .as_object_mut()
        .unwrap()
        .remove("score_formula_version");
    let previous: VitalSignsSnapshot = serde_json::from_value(value).unwrap();
    assert!(previous.score_formula_version.is_none());
    let current_vs = make_test_vital_signs();
    let counts = make_test_counts();
    let health = compute_health_score(&current_vs, counts.total_files);
    let trend = compute_trend_against(&previous, 1, &current_vs, &counts, Some(&health));
    assert!(!trend.metrics.iter().any(|metric| metric.name == "score"));
    assert!(!trend.metrics.is_empty());
}

#[test]
fn group_trend_uses_snapshot_level_formula_identity() {
    let current_vs = make_test_vital_signs();
    let counts = make_test_counts();
    let health = compute_health_score(&current_vs, counts.total_files);
    let group = group_snapshot("@team/a", 70.0);
    for formula in [
        None,
        Some(HEALTH_SCORE_FORMULA_VERSION - 1),
        Some(health.formula_version),
    ] {
        let mut previous = make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0));
        previous.score_formula_version = formula;
        let trend = compute_group_trend(&previous, 1, &group, &current_vs, &counts, Some(&health));
        assert_eq!(
            trend.metrics.iter().any(|metric| metric.name == "score"),
            formula == Some(health.formula_version),
        );
        assert_eq!(trend.compared_to.score, group.score);
        assert_eq!(trend.compared_to.grade, group.grade);
        assert_eq!(trend.compared_to.score_formula_version, formula);
        assert!(!trend.metrics.is_empty());
    }
}

#[test]
fn compute_trend_no_snapshots() {
    let vs = make_test_vital_signs();
    let counts = make_test_counts();
    assert!(compute_trend(&vs, &counts, Some(78.0), &[]).is_none());
}

#[test]
fn compute_trend_improving() {
    let prev = make_test_snapshot("2026-01-01T00:00:00Z", Some(72.0));
    let vs = VitalSigns {
        dead_file_pct: Some(2.8),
        dead_export_pct: Some(7.5),
        avg_cyclomatic: 4.1,
        p90_cyclomatic: 12,
        hotspot_count: Some(3),
        maintainability_avg: Some(75.0),
        unused_dep_count: Some(3),
        circular_dep_count: Some(1),
        ..Default::default()
    };
    let counts = VitalSignsCounts {
        total_files: 100,
        total_exports: 500,
        dead_files: 3,
        dead_exports: 38,
        files_scored: Some(95),
        total_deps: 40,
        ..Default::default()
    };

    let trend = compute_trend(&vs, &counts, Some(78.0), &[prev]).unwrap();
    assert_eq!(trend.compared_to.timestamp, "2026-01-01T00:00:00Z");
    assert_eq!(trend.snapshots_loaded, 1);
    assert_eq!(trend.overall_direction, TrendDirection::Improving);

    let score_metric = trend.metrics.iter().find(|m| m.name == "score").unwrap();
    assert_eq!(score_metric.direction, TrendDirection::Improving);
    assert!((score_metric.delta - 6.0).abs() < f64::EPSILON);
}

#[test]
fn compute_trend_stable_within_tolerance() {
    let prev = make_test_snapshot("2026-01-01T00:00:00Z", Some(78.0));
    let vs = make_test_vital_signs();
    let counts = make_test_counts();

    let trend = compute_trend(&vs, &counts, Some(78.3), &[prev]).unwrap();
    let score_metric = trend.metrics.iter().find(|m| m.name == "score").unwrap();
    assert_eq!(score_metric.direction, TrendDirection::Stable);
}

#[test]
fn compute_trend_uses_most_recent_snapshot() {
    let older = make_test_snapshot("2026-01-01T00:00:00Z", Some(60.0));
    let vs = make_test_vital_signs();
    let counts = make_test_counts();

    for newest_formula in [
        None,
        Some(HEALTH_SCORE_FORMULA_VERSION - 1),
        Some(HEALTH_SCORE_FORMULA_VERSION),
    ] {
        let mut newer = make_test_snapshot("2026-03-01T00:00:00Z", Some(72.0));
        newer.score_formula_version = newest_formula;
        let trend = compute_trend(&vs, &counts, Some(78.0), &[older.clone(), newer]).unwrap();
        assert_eq!(trend.compared_to.score, Some(72.0));
        assert_eq!(trend.snapshots_loaded, 2);
        assert_eq!(
            trend.metrics.iter().any(|metric| metric.name == "score"),
            newest_formula == Some(HEALTH_SCORE_FORMULA_VERSION)
        );
    }
}

#[test]
fn compute_trend_includes_raw_counts() {
    let prev = make_test_snapshot("2026-01-01T00:00:00Z", Some(72.0));
    let vs = make_test_vital_signs();
    let counts = make_test_counts();

    let trend = compute_trend(&vs, &counts, Some(78.0), &[prev]).unwrap();
    let dead_files = trend
        .metrics
        .iter()
        .find(|m| m.name == "dead_file_pct")
        .unwrap();
    assert!(dead_files.previous_count.is_some());
    assert!(dead_files.current_count.is_some());
}

fn make_test_vital_signs() -> VitalSigns {
    VitalSigns {
        dead_file_pct: Some(3.2),
        dead_export_pct: Some(8.1),
        avg_cyclomatic: 4.2,
        p90_cyclomatic: 12,
        hotspot_count: Some(5),
        maintainability_avg: Some(72.4),
        unused_dep_count: Some(4),
        circular_dep_count: Some(2),
        ..Default::default()
    }
}

fn make_test_counts() -> VitalSignsCounts {
    VitalSignsCounts {
        total_files: 100,
        total_exports: 500,
        dead_files: 3,
        dead_exports: 40,
        files_scored: Some(95),
        total_deps: 42,
        ..Default::default()
    }
}

pub(super) fn make_test_snapshot(timestamp: &str, score: Option<f64>) -> VitalSignsSnapshot {
    VitalSignsSnapshot {
        groups: None,
        snapshot_schema_version: SNAPSHOT_SCHEMA_VERSION,
        version: "2.5.5".into(),
        timestamp: timestamp.into(),
        git_sha: Some("abc1234".into()),
        git_branch: Some("main".into()),
        shallow_clone: false,
        vital_signs: VitalSigns {
            dead_file_pct: Some(3.2),
            dead_export_pct: Some(8.1),
            avg_cyclomatic: 4.7,
            p90_cyclomatic: 12,
            hotspot_count: Some(5),
            maintainability_avg: Some(72.4),
            unused_dep_count: Some(4),
            circular_dep_count: Some(2),
            ..Default::default()
        },
        counts: VitalSignsCounts {
            total_files: 100,
            total_exports: 500,
            dead_files: 3,
            dead_exports: 40,
            files_scored: Some(95),
            total_deps: 42,
            ..Default::default()
        },
        score,
        grade: score.map(|s| letter_grade(s).to_string()),
        score_formula_version: score.map(|_| HEALTH_SCORE_FORMULA_VERSION),
        coverage_model: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
    }
}

fn group_snapshot(key: &str, score: f64) -> fallow_output::GroupSnapshot {
    fallow_output::GroupSnapshot {
        key: key.to_owned(),
        files_analyzed: 10,
        vital_signs: VitalSigns {
            avg_cyclomatic: 3.0,
            p90_cyclomatic: 8,
            ..Default::default()
        },
        counts: VitalSignsCounts {
            total_files: 10,
            ..Default::default()
        },
        score: Some(score),
        grade: Some(letter_grade(score).to_string()),
        severity_critical_count: 2,
        hotspot_count: 1,
    }
}

#[test]
fn v10_snapshot_without_groups_still_deserializes() {
    let mut value =
        serde_json::to_value(make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0))).unwrap();
    value["snapshot_schema_version"] = serde_json::json!(10);
    value.as_object_mut().unwrap().remove("groups");
    let snapshot: VitalSignsSnapshot = serde_json::from_value(value).unwrap();
    assert_eq!(snapshot.snapshot_schema_version, 10);
    assert!(snapshot.groups.is_none());
}

#[test]
fn v11_snapshot_round_trips_group_data() {
    let mut snapshot = make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0));
    snapshot.groups = Some(fallow_output::SnapshotGrouping {
        grouped_by: "owner".to_owned(),
        group_filter: Some(vec!["@team/*".to_owned()]),
        groups: vec![group_snapshot("@team/a", 81.5)],
    });
    let json = serde_json::to_string(&snapshot).unwrap();
    let loaded: VitalSignsSnapshot = serde_json::from_str(&json).unwrap();
    let groups = loaded.groups.expect("groups survive the round trip");
    assert_eq!(groups.grouped_by, "owner");
    assert_eq!(groups.group_filter, Some(vec!["@team/*".to_owned()]));
    assert_eq!(groups.groups[0].key, "@team/a");
    assert_eq!(groups.groups[0].score, Some(81.5));
    assert_eq!(groups.groups[0].severity_critical_count, 2);
    let ungrouped = serde_json::to_value(make_test_snapshot("2026-01-01T00:00:00Z", None)).unwrap();
    assert!(
        ungrouped.get("groups").is_none(),
        "ungrouped snapshot omits groups"
    );
}

#[test]
fn explicit_trend_baseline_reads_that_file_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let snap_dir = root.join(".fallow/snapshots");
    std::fs::create_dir_all(&snap_dir).unwrap();
    std::fs::write(
        snap_dir.join("newer.json"),
        serde_json::to_string(&make_test_snapshot("2026-09-01T00:00:00Z", Some(90.0))).unwrap(),
    )
    .unwrap();
    let explicit = root.join("restored.json");
    std::fs::write(
        &explicit,
        serde_json::to_string(&make_test_snapshot("2026-01-01T00:00:00Z", Some(60.0))).unwrap(),
    )
    .unwrap();

    let baseline = load_trend_baseline(root, Some(&explicit), &|_, _| {})
        .unwrap()
        .expect("explicit baseline");
    assert_eq!(baseline.snapshot.timestamp, "2026-01-01T00:00:00Z");
    assert_eq!(baseline.snapshots_loaded, 1);
    assert_eq!(baseline.path, explicit);

    let directory = load_trend_baseline(root, None, &|_, _| {})
        .unwrap()
        .expect("newest");
    assert_eq!(directory.snapshot.timestamp, "2026-09-01T00:00:00Z");
    assert_eq!(directory.snapshots_loaded, 1);
}

#[test]
fn explicit_trend_baseline_fails_on_missing_or_invalid_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let missing =
        load_trend_baseline(root, Some(&root.join("absent.json")), &|_, _| {}).unwrap_err();
    assert!(
        missing.contains("failed to read --trend-from snapshot"),
        "{missing}"
    );
    let invalid_path = root.join("invalid.json");
    std::fs::write(&invalid_path, "{\"not\": \"a snapshot\"}").unwrap();
    let invalid = load_trend_baseline(root, Some(&invalid_path), &|_, _| {}).unwrap_err();
    assert!(
        invalid.contains("is not a fallow health snapshot"),
        "{invalid}"
    );
    assert!(
        load_trend_baseline(root, None, &|_, _| {})
            .unwrap()
            .is_none()
    );
}

#[test]
fn explicit_trend_baseline_error_does_not_echo_file_content() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (index, content) in [r#"{"timestamp": "private-value"}"#, r#"["private-value"]"#]
        .into_iter()
        .enumerate()
    {
        let path = root.join(format!("leak-{index}.json"));
        std::fs::write(&path, content).unwrap();
        let error = load_trend_baseline(root, Some(&path), &|_, _| {}).unwrap_err();
        assert!(error.contains("is not a fallow health snapshot"), "{error}");
        assert!(error.contains("line 1, column"), "{error}");
        assert!(!error.contains("private-value"), "{error}");
    }
}

#[test]
fn group_trend_compares_against_the_stored_group() {
    let baseline = TrendBaseline {
        snapshot: make_test_snapshot("2026-01-01T00:00:00Z", Some(70.0)),
        path: PathBuf::from("baseline.json"),
        snapshots_loaded: 1,
    };
    let current = VitalSigns {
        avg_cyclomatic: 3.0,
        p90_cyclomatic: 8,
        ..Default::default()
    };
    let counts = VitalSignsCounts {
        total_files: 10,
        ..Default::default()
    };
    let current_score = HealthScore {
        score: 84.0,
        ..compute_health_score(&current, counts.total_files)
    };
    let trend = compute_group_trend(
        &baseline.without_groups(),
        baseline.snapshots_loaded,
        &group_snapshot("@team/a", 80.0),
        &current,
        &counts,
        Some(&current_score),
    );
    let score = trend
        .metrics
        .iter()
        .find(|metric| metric.name == "score")
        .expect("score metric");
    assert!((score.previous - 80.0).abs() < f64::EPSILON);
    assert!((score.delta - 4.0).abs() < 1e-9);
    assert_eq!(score.direction, TrendDirection::Improving);
    assert_eq!(trend.compared_to.timestamp, "2026-01-01T00:00:00Z");
    assert_eq!(trend.compared_to.score, Some(80.0));
}

#[test]
fn unmeasured_hotspot_points_follow_the_history() {
    let summary = |shallow_clone| fallow_output::HotspotSummary {
        since: "6 months ago".to_owned(),
        min_commits: 3,
        files_analyzed: 1,
        files_excluded: 0,
        shallow_clone,
        clock: None,
    };
    let score_with_hotspot_penalty = |penalty: Option<f64>| HealthScore {
        formula_version: HEALTH_SCORE_FORMULA_VERSION,
        score: 100.0 - penalty.unwrap_or(0.0),
        grade: "A",
        penalties: HealthScorePenalties {
            dead_files: None,
            dead_exports: None,
            complexity: 0.0,
            p90_complexity: 0.0,
            maintainability: None,
            hotspots: penalty,
            unused_deps: None,
            circular_deps: None,
            unit_size: None,
            coupling: None,
            duplication: None,
            prop_drilling: None,
        },
    };

    let full = summary(false);
    let shallow = summary(true);
    let measured_4 = score_with_hotspot_penalty(Some(4.0));

    assert_eq!(unmeasured_hotspot_points(false, None, None), 0.0);
    assert_eq!(unmeasured_hotspot_points(true, Some(&full), None), 0.0);
    assert_eq!(unmeasured_hotspot_points(true, None, None), 10.0);
    assert_eq!(
        unmeasured_hotspot_points(true, Some(&shallow), Some(&measured_4)),
        6.0
    );
    assert_eq!(lowest_score(100.0, 10.0), 90.0);
    assert_eq!(lowest_score(5.0, 10.0), 0.0);
}
