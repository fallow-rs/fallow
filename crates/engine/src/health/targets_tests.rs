use super::*;

fn make_score(overrides: impl FnOnce(&mut FileHealthScore)) -> FileHealthScore {
    let mut s = FileHealthScore {
        path: std::path::PathBuf::from("/src/foo.ts"),
        fan_in: 0,
        fan_out: 0,
        dead_code_ratio: 0.0,
        complexity_density: 0.0,
        maintainability_index: 100.0,
        total_cyclomatic: 0,
        total_cognitive: 0,
        function_count: 1,
        lines: 100,
        crap_max: 0.0,
        crap_above_threshold: 0,
        crap_exempted: 0,
        crap_suppressed: 0,
        crap_unsuppressed_max: None,
        crap_unsuppressed_effective_threshold: None,
        crap_effective_threshold: None,
    };
    overrides(&mut s);
    s
}

/// Default thresholds matching the old hardcoded values for test compatibility.
fn default_thresholds() -> DistributionThresholds {
    DistributionThresholds {
        fan_in_p95: 20.0,
        fan_in_p75: 10.0,
        fan_in_p25: 5,
        fan_out_p95: 30.0,
        fan_out_p90: 15,
    }
}

#[test]
fn thresholds_empty_scores_use_floors() {
    let t = compute_thresholds(&[]);
    assert!((t.fan_in_p95 - 5.0).abs() < f64::EPSILON);
    assert!((t.fan_in_p75 - 3.0).abs() < f64::EPSILON);
    assert_eq!(t.fan_in_p25, 2);
    assert!((t.fan_out_p95 - 8.0).abs() < f64::EPSILON);
    assert_eq!(t.fan_out_p90, 5);
}

#[test]
fn thresholds_floors_prevent_degenerate_values() {
    let scores: Vec<FileHealthScore> = (0..10)
        .map(|i| {
            make_score(|s| {
                s.path = std::path::PathBuf::from(format!("/src/{i}.ts"));
                s.fan_in = 1;
                s.fan_out = 1;
            })
        })
        .collect();
    let t = compute_thresholds(&scores);
    assert!(t.fan_in_p95 >= 5.0, "floor should apply: {}", t.fan_in_p95);
    assert!(t.fan_in_p75 >= 3.0, "floor should apply: {}", t.fan_in_p75);
    assert!(
        t.fan_out_p95 >= 8.0,
        "floor should apply: {}",
        t.fan_out_p95
    );
    assert!(t.fan_out_p90 >= 5, "floor should apply: {}", t.fan_out_p90);
}

#[test]
fn thresholds_adapt_to_large_project() {
    let mut scores: Vec<FileHealthScore> = (0..80)
        .map(|i| {
            make_score(|s| {
                s.path = std::path::PathBuf::from(format!("/src/{i}.ts"));
                s.fan_in = i % 5;
                s.fan_out = i % 8;
            })
        })
        .collect();
    for i in 80..100 {
        scores.push(make_score(|s| {
            s.path = std::path::PathBuf::from(format!("/src/{i}.ts"));
            s.fan_in = 15 + (i - 80);
            s.fan_out = 10 + (i - 80);
        }));
    }
    let t = compute_thresholds(&scores);
    assert!(
        t.fan_in_p95 > 5.0,
        "p95 should exceed floor: {}",
        t.fan_in_p95
    );
    assert!(
        t.fan_out_p95 > 8.0,
        "p95 should exceed floor: {}",
        t.fan_out_p95
    );
}

#[test]
fn target_priority_all_zero() {
    let score = make_score(|_| {});
    let t = default_thresholds();
    let priority = compute_target_priority(&score, None, &t);
    assert!((priority).abs() < f64::EPSILON);
}

#[test]
fn target_priority_max_all_inputs() {
    let score = make_score(|s| {
        s.complexity_density = 2.0; // clamped to 1.0
        s.fan_in = 40; // clamped to 1.0
        s.fan_out = 60; // clamped to 1.0
        s.dead_code_ratio = 1.0;
    });
    let t = default_thresholds();
    let priority = compute_target_priority(&score, Some(100.0), &t);
    assert!((priority - 100.0).abs() < f64::EPSILON);
}

#[test]
fn target_priority_adapts_to_thresholds() {
    let score = make_score(|s| s.fan_in = 10);
    let t_default = default_thresholds();
    let p1 = compute_target_priority(&score, None, &t_default);
    let t_small = DistributionThresholds {
        fan_in_p95: 10.0,
        ..default_thresholds()
    };
    let p2 = compute_target_priority(&score, None, &t_small);
    assert!(
        p2 > p1,
        "smaller project threshold should yield higher priority"
    );
}

#[test]
fn confidence_mapping() {
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::RemoveDeadCode),
        Confidence::High
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::BreakCircularDependency),
        Confidence::High
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::ExtractComplexFunctions),
        Confidence::High
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::SplitHighImpact),
        Confidence::Medium
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::ExtractDependencies),
        Confidence::Medium
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::UrgentChurnComplexity),
        Confidence::Low
    ));
    assert!(matches!(
        confidence_for_category(&RecommendationCategory::AddTestCoverage),
        Confidence::High
    ));
}

#[test]
fn efficiency_surfaces_quick_wins() {
    let low_effort_priority = 60.0_f64;
    let high_effort_priority = 90.0_f64;
    let low_eff = low_effort_priority / EffortEstimate::Low.numeric();
    let high_eff = high_effort_priority / EffortEstimate::High.numeric();
    assert!(
        low_eff > high_eff,
        "low effort (eff={low_eff}) should rank above high effort (eff={high_eff})"
    );
}

#[test]
fn targets_sorted_by_efficiency_descending() {
    let scores = vec![
        make_score(|s| {
            s.path = std::path::PathBuf::from("/src/big.ts");
            s.complexity_density = 0.8;
            s.fan_in = 25;
            s.lines = 600;
            s.function_count = 20;
            s.dead_code_ratio = 0.6;
        }),
        make_score(|s| {
            s.path = std::path::PathBuf::from("/src/small.ts");
            s.dead_code_ratio = 0.7;
            s.lines = 50;
            s.function_count = 2;
            s.fan_in = 1;
        }),
    ];
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &[
            (std::path::PathBuf::from("/src/big.ts"), 10_usize),
            (std::path::PathBuf::from("/src/small.ts"), 5_usize),
        ]
        .into_iter()
        .collect(),
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _thresholds) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(targets.len() >= 2, "expected at least 2 targets");
    assert!(
        targets[0].efficiency >= targets[1].efficiency,
        "targets should be sorted by efficiency desc: {} >= {}",
        targets[0].efficiency,
        targets[1].efficiency
    );
}

#[test]
fn target_evidence_includes_direct_callers_and_clone_siblings() {
    let path = std::path::PathBuf::from("/src/foo.ts");
    let caller_path = std::path::PathBuf::from("/src/consumer.ts");
    let clone_path = std::path::PathBuf::from("/src/peer.ts");
    let mut direct_callers = rustc_hash::FxHashMap::default();
    direct_callers.insert(
        path.clone(),
        vec![DirectCallerEvidence {
            path: caller_path.clone(),
            symbols: vec![fallow_output::DirectCallerSymbolEvidence {
                imported: "foo".into(),
                local: "fooAlias".into(),
                type_only: false,
            }],
        }],
    );
    let mut clone_siblings = rustc_hash::FxHashMap::default();
    clone_siblings.insert(
        path.clone(),
        vec![CloneSiblingEvidence {
            path: clone_path.clone(),
            start_line: 10,
            end_line: 18,
            fingerprint: "dup:12345678".into(),
        }],
    );

    let evidence = build_evidence(
        &RecommendationCategory::ExtractDependencies,
        &path,
        None,
        EvidenceSources {
            unused_export_names: &rustc_hash::FxHashMap::default(),
            cycle_members: &rustc_hash::FxHashMap::default(),
            direct_callers: &direct_callers,
            clone_siblings: &clone_siblings,
            co_change: None,
        },
    )
    .expect("generic evidence should keep target evidence present");

    assert_eq!(evidence.direct_callers[0].path, caller_path);
    assert_eq!(evidence.direct_callers[0].symbols[0].local, "fooAlias");
    assert_eq!(evidence.clone_siblings[0].path, clone_path);
    assert_eq!(evidence.clone_siblings[0].fingerprint, "dup:12345678");
}

#[test]
fn clone_sibling_evidence_maps_each_instance_to_peers() {
    let report = duplication::DuplicationReport {
        clone_groups: vec![duplication::CloneGroup {
            instances: vec![
                duplication::CloneInstance {
                    file: "/src/a.ts".into(),
                    start_line: 1,
                    end_line: 5,
                    end_col: 1,
                    fragment: "const value = call();".into(),
                    ..Default::default()
                },
                duplication::CloneInstance {
                    file: "/src/b.ts".into(),
                    start_line: 20,
                    end_line: 24,
                    end_col: 1,
                    fragment: "const value = call();".into(),
                    ..Default::default()
                },
            ],
            token_count: 8,
            line_count: 5,
            ..Default::default()
        }],
        ..Default::default()
    };

    let evidence = build_clone_sibling_evidence(&report);
    let a_siblings = evidence
        .get(&std::path::PathBuf::from("/src/a.ts"))
        .expect("a.ts should have sibling evidence");
    let b_siblings = evidence
        .get(&std::path::PathBuf::from("/src/b.ts"))
        .expect("b.ts should have sibling evidence");

    assert_eq!(a_siblings[0].path, std::path::PathBuf::from("/src/b.ts"));
    assert_eq!(a_siblings[0].start_line, 20);
    assert_eq!(b_siblings[0].path, std::path::PathBuf::from("/src/a.ts"));
    assert!(a_siblings[0].fingerprint.starts_with("dup:"));
}

#[test]
fn rule_no_match_clean_file() {
    let score = make_score(|_| {});
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_none());
}

#[test]
fn rule_circular_dep_high_fan_in() {
    let score = make_score(|s| s.fan_in = 5);
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: true,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(matches!(
        cat,
        RecommendationCategory::BreakCircularDependency
    ));
}

#[test]
fn rule_circular_dep_low_fan_in_fallback() {
    let score = make_score(|s| s.fan_in = 1);
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: true,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(matches!(
        cat,
        RecommendationCategory::BreakCircularDependency
    ));
}

#[test]
fn rule_add_test_coverage() {
    let score = make_score(|s| {
        s.crap_above_threshold = 2;
        s.crap_max = 72.0;
        s.complexity_density = 0.5;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, rec) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::AddTestCoverage));
    assert!(rec.contains("2 complex functions"));
}

#[test]
fn rule_add_test_coverage_below_density_threshold() {
    let score = make_score(|s| {
        s.crap_above_threshold = 3;
        s.crap_max = 72.0;
        s.complexity_density = 0.2;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_none());
}

#[test]
fn rule_split_high_impact() {
    let score = make_score(|s| {
        s.complexity_density = 0.5;
        s.fan_in = 20;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, rec) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::SplitHighImpact));
    assert!(
        rec.contains("100 LOC"),
        "recommendation should include LOC: {rec}"
    );
}

#[test]
fn rule_unused_file_wins_over_split_high_impact() {
    // The dependents of an unused file are unreachable, so a split is the
    // wrong fix.
    let score = make_score(|s| {
        s.complexity_density = 0.5;
        s.fan_in = 20;
    });
    let (cat, rec) = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: true,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &default_thresholds(),
    )
    .unwrap();
    assert!(matches!(cat, RecommendationCategory::RemoveDeadCode));
    assert_eq!(rec, "Delete this unused file, no entry point reaches it");
}

#[test]
fn rule_remove_dead_code() {
    let score = make_score(|s| s.dead_code_ratio = 0.6);
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 5,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::RemoveDeadCode));
}

#[test]
fn rule_dead_code_gate_too_few_exports() {
    let score = make_score(|s| s.dead_code_ratio = 0.8);
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 2,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_none());
}

#[test]
fn rule_extract_complex_functions() {
    let score = make_score(|_| {});
    let fns = vec![("handleSubmit".to_string(), 10u32, 35u16)];
    let t = default_thresholds();
    let (cat, rec) = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: Some(&fns),
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    )
    .unwrap();
    assert!(matches!(
        cat,
        RecommendationCategory::ExtractComplexFunctions
    ));
    assert_eq!(
        rec,
        "Refactor handleSubmit (cognitive: 35) in 100-LOC file to make it easier to read"
    );
}

fn strong_pair_fixture() -> crate::change_coupling::CoChangePair {
    crate::change_coupling::CoChangePair {
        path_a: std::path::PathBuf::from("/project/src/file.ts"),
        path_b: std::path::PathBuf::from("/project/src/partner.ts"),
        revisions_a: 10,
        revisions_b: 10,
        shared_revisions: 8,
        degree: 0.8,
    }
}

#[test]
fn rule_existing_category_wins_over_hidden_coupling() {
    let score = make_score(|_| {});
    let fns = vec![("handleSubmit".to_string(), 10u32, 35u16)];
    let pair = strong_pair_fixture();
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: Some(&fns),
            value_exports: 0,
            strong_pair: Some((pair.path_b.as_path(), &pair)),
        },
        &t,
    );
    let (cat, _) = result.expect("a rule matches");
    assert!(matches!(
        cat,
        RecommendationCategory::ExtractComplexFunctions
    ));
}

#[test]
fn rule_hidden_coupling_when_no_other_rule_matches() {
    let score = make_score(|_| {});
    let pair = strong_pair_fixture();
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: Some((pair.path_b.as_path(), &pair)),
        },
        &t,
    );
    let (cat, rec) = result.expect("a rule matches");
    assert!(matches!(cat, RecommendationCategory::ResolveHiddenCoupling));
    assert!(rec.contains("partner.ts"), "{rec}");
}

#[test]
fn rule_extract_dependencies_not_entry() {
    let score = make_score(|s| {
        s.fan_out = 20;
        s.maintainability_index = 50.0;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, rec) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::ExtractDependencies));
    assert!(
        rec.contains("100-LOC"),
        "recommendation should include LOC: {rec}"
    );
}

#[test]
fn rule_extract_dependencies_skipped_for_entry() {
    let score = make_score(|s| {
        s.fan_out = 20;
        s.maintainability_index = 50.0;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: true,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_none());
}

#[test]
fn rule_urgent_churn_complexity() {
    let score = make_score(|s| s.complexity_density = 0.8);
    let hotspot = HotspotEntry {
        path: std::path::PathBuf::from("/src/foo.ts"),
        score: 60.0,
        commits: 20,
        weighted_commits: 15.0,
        lines_added: 500,
        lines_deleted: 100,
        complexity_density: 0.8,
        fan_in: 5,
        trend: crate::churn::ChurnTrend::Accelerating,
        median_files_per_commit: None,
        median_lines_per_commit: None,
        ownership: None,
        is_test_path: false,
    };
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: Some(&hotspot),
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::UrgentChurnComplexity));
}

#[test]
fn effort_high_for_large_file() {
    let score = make_score(|s| s.lines = 600);
    let t = default_thresholds();
    assert!(matches!(
        compute_effort_estimate(&score, &t),
        EffortEstimate::High
    ));
}

#[test]
fn effort_high_for_high_fan_in() {
    let score = make_score(|s| s.fan_in = 25);
    let t = default_thresholds();
    assert!(matches!(
        compute_effort_estimate(&score, &t),
        EffortEstimate::High
    ));
}

#[test]
fn effort_high_for_many_complex_functions() {
    let score = make_score(|s| {
        s.function_count = 20;
        s.complexity_density = 0.6;
    });
    let t = default_thresholds();
    assert!(matches!(
        compute_effort_estimate(&score, &t),
        EffortEstimate::High
    ));
}

#[test]
fn effort_low_for_small_simple_file() {
    let score = make_score(|s| {
        s.lines = 50;
        s.function_count = 2;
        s.fan_in = 1;
    });
    let t = default_thresholds();
    assert!(matches!(
        compute_effort_estimate(&score, &t),
        EffortEstimate::Low
    ));
}

#[test]
fn effort_medium_for_moderate_file() {
    let score = make_score(|s| {
        s.lines = 200;
        s.function_count = 8;
        s.fan_in = 3;
    });
    let t = default_thresholds();
    assert!(matches!(
        compute_effort_estimate(&score, &t),
        EffortEstimate::Medium
    ));
}

#[test]
fn evidence_dead_code_includes_unused_exports() {
    let mut unused = rustc_hash::FxHashMap::default();
    unused.insert(
        std::path::PathBuf::from("/src/foo.ts"),
        vec!["bar".to_string(), "baz".to_string()],
    );
    let cycle_members = rustc_hash::FxHashMap::default();
    let ev = build_evidence(
        &RecommendationCategory::RemoveDeadCode,
        std::path::Path::new("/src/foo.ts"),
        None,
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_some());
    let ev = ev.unwrap();
    assert_eq!(ev.unused_exports, vec!["bar", "baz"]);
    assert!(ev.complex_functions.is_empty());
    assert!(ev.cycle_path.is_empty());
}

#[test]
fn evidence_dead_code_none_when_no_exports() {
    let unused = rustc_hash::FxHashMap::default();
    let cycle_members = rustc_hash::FxHashMap::default();
    let ev = build_evidence(
        &RecommendationCategory::RemoveDeadCode,
        std::path::Path::new("/src/foo.ts"),
        None,
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_none());
}

#[test]
fn evidence_extract_complex_functions() {
    let unused = rustc_hash::FxHashMap::default();
    let cycle_members = rustc_hash::FxHashMap::default();
    let fns = vec![
        ("processData".to_string(), 10u32, 40u16),
        ("handleEvent".to_string(), 25u32, 35u16),
        ("simpleHelper".to_string(), 50u32, 5u16),
    ];
    let ev = build_evidence(
        &RecommendationCategory::ExtractComplexFunctions,
        std::path::Path::new("/src/foo.ts"),
        Some(&fns),
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_some());
    let ev = ev.unwrap();
    assert!(ev.unused_exports.is_empty());
    assert_eq!(ev.complex_functions.len(), 2);
    assert_eq!(ev.complex_functions[0].name, "processData");
    assert_eq!(ev.complex_functions[1].name, "handleEvent");
}

#[test]
fn evidence_break_circular_dep() {
    let unused = rustc_hash::FxHashMap::default();
    let mut cycle_members = rustc_hash::FxHashMap::default();
    cycle_members.insert(
        std::path::PathBuf::from("/src/a.ts"),
        vec![
            std::path::PathBuf::from("/src/b.ts"),
            std::path::PathBuf::from("/src/c.ts"),
        ],
    );
    let ev = build_evidence(
        &RecommendationCategory::BreakCircularDependency,
        std::path::Path::new("/src/a.ts"),
        None,
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_some());
    let ev = ev.unwrap();
    assert_eq!(ev.cycle_path.len(), 2);
    assert!(ev.unused_exports.is_empty());
}

#[test]
fn evidence_add_test_coverage_includes_all_fns() {
    let unused = rustc_hash::FxHashMap::default();
    let cycle_members = rustc_hash::FxHashMap::default();
    let fns = vec![("render".to_string(), 5u32, 12u16)];
    let ev = build_evidence(
        &RecommendationCategory::AddTestCoverage,
        std::path::Path::new("/src/foo.ts"),
        Some(&fns),
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_some());
    let ev = ev.unwrap();
    assert_eq!(ev.complex_functions.len(), 1);
    assert_eq!(ev.complex_functions[0].name, "render");
}

#[test]
fn evidence_split_high_impact_returns_none() {
    let unused = rustc_hash::FxHashMap::default();
    let cycle_members = rustc_hash::FxHashMap::default();
    let ev = build_evidence(
        &RecommendationCategory::SplitHighImpact,
        std::path::Path::new("/src/foo.ts"),
        None,
        EvidenceSources {
            unused_export_names: &unused,
            cycle_members: &cycle_members,
            direct_callers: &rustc_hash::FxHashMap::default(),
            clone_siblings: &rustc_hash::FxHashMap::default(),
            co_change: None,
        },
    );
    assert!(ev.is_none());
}

#[test]
fn percentile_empty_returns_zero() {
    assert!((percentile_usize(&[], 0.5)).abs() < f64::EPSILON);
}

#[test]
fn percentile_p50_median() {
    let data = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let p50 = percentile_usize(&data, 0.50);
    assert!((p50 - 5.0).abs() < f64::EPSILON);
}

#[test]
fn rule_urgent_churn_overrides_circular_dep() {
    let score = make_score(|s| {
        s.complexity_density = 0.8;
        s.fan_in = 10;
    });
    let hotspot = HotspotEntry {
        path: std::path::PathBuf::from("/src/foo.ts"),
        score: 60.0,
        commits: 20,
        weighted_commits: 15.0,
        lines_added: 500,
        lines_deleted: 100,
        complexity_density: 0.8,
        fan_in: 10,
        trend: crate::churn::ChurnTrend::Accelerating,
        median_files_per_commit: None,
        median_lines_per_commit: None,
        ownership: None,
        is_test_path: false,
    };
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: Some(&hotspot),
            is_circular: true,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(
        matches!(cat, RecommendationCategory::UrgentChurnComplexity),
        "Rule 1 should win over Rule 2"
    );
}

#[test]
fn rule_extract_two_complex_functions() {
    let score = make_score(|_| {});
    let fns = vec![
        ("processData".to_string(), 10u32, 40u16),
        ("handleEvent".to_string(), 25u32, 35u16),
    ];
    let t = default_thresholds();
    let (cat, rec) = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: Some(&fns),
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    )
    .unwrap();
    assert!(matches!(
        cat,
        RecommendationCategory::ExtractComplexFunctions
    ));
    assert_eq!(
        rec,
        "Refactor processData (cognitive: 40) and handleEvent (cognitive: 35) in 100-LOC file to make them easier to read"
    );
}

#[test]
fn contributing_factor_hotspot() {
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.5;
        s.fan_in = 15;
    })];
    let hotspots = vec![HotspotEntry {
        path: std::path::PathBuf::from("/src/foo.ts"),
        score: 45.0,
        commits: 10,
        weighted_commits: 8.0,
        lines_added: 200,
        lines_deleted: 50,
        complexity_density: 0.5,
        fan_in: 15,
        trend: crate::churn::ChurnTrend::Stable,
        median_files_per_commit: None,
        median_lines_per_commit: None,
        ownership: None,
        is_test_path: false,
    }];
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &hotspots, 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(target.factors.iter().any(|f| f.metric == "hotspot_score"));
}

#[test]
fn contributing_factor_crap() {
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.5;
        s.crap_above_threshold = 3;
        s.crap_max = 72.0;
    })];
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(target.factors.iter().any(|f| f.metric == "crap_max"));
}

/// Owned empty auxiliary collections for tests that need no evidence data.
#[derive(Default)]
struct EmptyAuxData {
    circular_files: rustc_hash::FxHashSet<std::path::PathBuf>,
    top_complex_fns: rustc_hash::FxHashMap<std::path::PathBuf, Vec<(String, u32, u16)>>,
    crap_target_fns: rustc_hash::FxHashMap<std::path::PathBuf, Vec<(String, u32, u16)>>,
    entry_points: rustc_hash::FxHashSet<std::path::PathBuf>,
    value_export_counts: rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    unused_export_names: rustc_hash::FxHashMap<std::path::PathBuf, Vec<String>>,
    unused_files: rustc_hash::FxHashSet<std::path::PathBuf>,
    cycle_members: rustc_hash::FxHashMap<std::path::PathBuf, Vec<std::path::PathBuf>>,
    direct_callers: rustc_hash::FxHashMap<std::path::PathBuf, Vec<DirectCallerEvidence>>,
    clone_siblings: rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>>,
}

impl EmptyAuxData {
    fn aux(&self) -> TargetAuxData<'_> {
        TargetAuxData {
            circular_files: &self.circular_files,
            top_complex_fns: &self.top_complex_fns,
            crap_target_fns: &self.crap_target_fns,
            entry_points: &self.entry_points,
            value_export_counts: &self.value_export_counts,
            unused_export_names: &self.unused_export_names,
            unused_files: self
                .unused_files
                .iter()
                .map(std::path::PathBuf::as_path)
                .collect(),
            cycle_members: &self.cycle_members,
            direct_callers: &self.direct_callers,
            clone_siblings: &self.clone_siblings,
            co_change: None,
        }
    }
}

#[test]
fn coverage_gap_rule_skips_fully_exempted_file() {
    // The issue's repro: both breaching functions exempted by an override,
    // so the effective-aware count is 0 and no `add_test_coverage` target
    // (or crap factor) may surface (issue #2228).
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.77;
        s.crap_max = 110.0;
        s.crap_above_threshold = 0;
        s.crap_exempted = 2;
        s.crap_effective_threshold = Some(500.0);
    })];
    let empty = EmptyAuxData::default();
    let aux = empty.aux();
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(
        targets
            .iter()
            .all(|t| !matches!(t.category, RecommendationCategory::AddTestCoverage))
    );
    assert!(
        targets
            .iter()
            .all(|t| t.factors.iter().all(|f| f.metric != "crap_max"))
    );
}

#[test]
fn dead_code_target_for_unused_file_recommends_delete() {
    // An unreachable importer uses every export, so "remove N unused
    // exports" contradicts the importer list (issue #6477).
    let path = std::path::PathBuf::from("/src/lib.js");
    let scores = vec![make_score(|s| {
        s.path = path.clone();
        s.dead_code_ratio = 1.0;
    })];
    let mut data = EmptyAuxData::default();
    data.value_export_counts.insert(path.clone(), 3);
    data.unused_files.insert(path);
    let (targets, _) = compute_refactoring_targets(&scores, &data.aux(), &[], 30.0);
    assert_eq!(targets.len(), 1);
    assert!(matches!(
        targets[0].category,
        RecommendationCategory::RemoveDeadCode
    ));
    assert_eq!(
        targets[0].recommendation,
        "Delete this unused file, no entry point reaches it"
    );
}

#[test]
fn contributing_factor_crap_uses_effective_ceiling() {
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.5;
        s.crap_max = 110.0;
        s.crap_above_threshold = 2;
        s.crap_effective_threshold = Some(50.0);
    })];
    let empty = EmptyAuxData::default();
    let aux = empty.aux();
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    let factor = targets
        .iter()
        .flat_map(|t| t.factors.iter())
        .find(|f| f.metric == "crap_max")
        .expect("crap factor expected for a still-breaching file");
    assert!((factor.threshold - 50.0).abs() < f64::EPSILON);
    assert!(factor.value >= factor.threshold);
}

#[test]
fn contributing_factor_crap_stricter_ceiling_emits_factor() {
    // Two functions breach an override ceiling of 10 while staying below
    // the canonical 30: the old `crap_max >= 30` conjunct would silently
    // drop the factor for exactly the configuration that created the
    // findings (issue #2228).
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.5;
        s.crap_max = 20.0;
        s.crap_above_threshold = 2;
        s.crap_effective_threshold = Some(10.0);
    })];
    let empty = EmptyAuxData::default();
    let aux = empty.aux();
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    let factor = targets
        .iter()
        .flat_map(|t| t.factors.iter())
        .find(|f| f.metric == "crap_max")
        .expect("crap factor expected below canonical 30 under stricter ceiling");
    assert!((factor.threshold - 10.0).abs() < f64::EPSILON);
    assert!(factor.value >= factor.threshold);
}

#[test]
fn contributing_factor_crap_mixed_ceiling_falls_back_to_global() {
    // One function exempted at a raised ceiling, two still breaching at
    // the global: the lowest effective ceiling IS the global, so the row
    // carries no threshold of its own and the factor uses the run global.
    let scores = vec![make_score(|s| {
        s.complexity_density = 0.5;
        s.crap_max = 110.0;
        s.crap_above_threshold = 2;
        s.crap_exempted = 1;
        s.crap_effective_threshold = None;
    })];
    let empty = EmptyAuxData::default();
    let aux = empty.aux();
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    let factor = targets
        .iter()
        .flat_map(|t| t.factors.iter())
        .find(|f| f.metric == "crap_max")
        .expect("crap factor expected for a still-breaching mixed file");
    assert!((factor.threshold - 30.0).abs() < f64::EPSILON);
    assert!(factor.value >= factor.threshold);
}

#[test]
fn contributing_factor_circular_dependency() {
    let mut circular = rustc_hash::FxHashSet::default();
    circular.insert(std::path::PathBuf::from("/src/foo.ts"));
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let scores = vec![make_score(|s| s.complexity_density = 0.1)];
    let aux = TargetAuxData {
        circular_files: &circular,
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(
        target
            .factors
            .iter()
            .any(|f| f.metric == "circular_dependency")
    );
}

#[test]
fn contributing_factor_dead_code_with_value_exports() {
    let mut value_exports = rustc_hash::FxHashMap::default();
    value_exports.insert(std::path::PathBuf::from("/src/foo.ts"), 6_usize);
    let scores = vec![make_score(|s| s.dead_code_ratio = 0.7)];
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(target.factors.iter().any(|f| f.metric == "dead_code_ratio"));
}

#[test]
fn contributing_factor_fan_out() {
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let scores = vec![make_score(|s| {
        s.fan_out = 20;
        s.maintainability_index = 50.0;
    })];
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(target.factors.iter().any(|f| f.metric == "fan_out"));
}

#[test]
fn contributing_factor_cognitive_complexity() {
    let mut top_fns = rustc_hash::FxHashMap::default();
    top_fns.insert(
        std::path::PathBuf::from("/src/foo.ts"),
        vec![("complexFn".to_string(), 10u32, 30u16)],
    );
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let scores = vec![make_score(|_| {})];
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &top_fns,
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(!targets.is_empty());
    let target = &targets[0];
    assert!(
        target
            .factors
            .iter()
            .any(|f| f.metric == "cognitive_complexity")
    );
}

#[test]
fn no_targets_for_clean_files() {
    let scores = vec![make_score(|s| {
        s.path = std::path::PathBuf::from("/src/clean.ts");
        s.complexity_density = 0.1;
        s.fan_in = 2;
        s.fan_out = 3;
        s.dead_code_ratio = 0.0;
    })];
    let value_exports: rustc_hash::FxHashMap<std::path::PathBuf, usize> =
        rustc_hash::FxHashMap::default();
    let aux = TargetAuxData {
        circular_files: &rustc_hash::FxHashSet::default(),
        top_complex_fns: &rustc_hash::FxHashMap::default(),
        crap_target_fns: &rustc_hash::FxHashMap::default(),
        entry_points: &rustc_hash::FxHashSet::default(),
        value_export_counts: &value_exports,
        unused_export_names: &rustc_hash::FxHashMap::default(),
        unused_files: rustc_hash::FxHashSet::default(),
        cycle_members: &rustc_hash::FxHashMap::default(),
        direct_callers: &rustc_hash::FxHashMap::default(),
        clone_siblings: &rustc_hash::FxHashMap::default(),
        co_change: None,
    };
    let (targets, _) = compute_refactoring_targets(&scores, &aux, &[], 30.0);
    assert!(targets.is_empty());
}

#[test]
fn rule_split_high_impact_moderate_fan_in_many_functions() {
    let score = make_score(|s| {
        s.complexity_density = 0.5;
        s.fan_in = 10; // equals p75 in default thresholds
        s.function_count = 8;
    });
    let t = default_thresholds();
    let result = try_match_rules(
        RuleMatchContext {
            score: &score,
            hotspot: None,
            is_circular: false,
            is_entry: false,
            is_unused_file: false,
            top_fns: None,
            value_exports: 0,
            strong_pair: None,
        },
        &t,
    );
    assert!(result.is_some());
    let (cat, _) = result.unwrap();
    assert!(matches!(cat, RecommendationCategory::SplitHighImpact));
}
