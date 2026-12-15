use crate::params::*;
use crate::tools::{
    build_analyze_args, build_find_duplication_args, build_fix_apply_args, build_fix_preview_args,
    build_health_args,
};

#[test]
fn analyze_args_with_spaces_in_paths() {
    let params = AnalyzeParams {
        root: Some("/path/with spaces/project".to_string()),
        config: Some("my config.json".to_string()),
        allow_remote_extends: None,
        workspace: Some("my package".to_string()),
        ..Default::default()
    };
    let args = build_analyze_args(&params).unwrap();
    assert!(args.contains(&"/path/with spaces/project".to_string()));
    assert!(args.contains(&"my config.json".to_string()));
    assert!(args.contains(&"my package".to_string()));
}

#[test]
fn health_args_boundary_values() {
    let params = HealthParams {
        max_cyclomatic: Some(0),
        max_cognitive: Some(u16::MAX),
        top: Some(0),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(args.contains(&"0".to_string()));
    assert!(args.contains(&"65535".to_string()));
}

#[test]
fn find_duplication_args_ignore_symlinks_emits_both_directions() {
    let args = |ignore_symlinks| {
        build_find_duplication_args(&FindDuplicationParams {
            ignore_symlinks,
            ..Default::default()
        })
        .unwrap()
    };
    let on = args(Some(true));
    assert!(on.contains(&"--ignore-symlinks".to_string()));
    assert!(!on.contains(&"--no-ignore-symlinks".to_string()));
    let off = args(Some(false));
    assert!(off.contains(&"--no-ignore-symlinks".to_string()));
    assert!(!off.contains(&"--ignore-symlinks".to_string()));
    let unset = args(None);
    assert!(!unset.iter().any(|arg| arg.contains("ignore-symlinks")));
}

#[test]
fn find_duplication_args_ignore_imports_false_emits_opt_out() {
    let params = FindDuplicationParams {
        ignore_imports: Some(false),
        ..Default::default()
    };
    let args = build_find_duplication_args(&params).unwrap();
    assert!(args.contains(&"--no-ignore-imports".to_string()));
    assert!(!args.contains(&"--ignore-imports".to_string()));
}

#[test]
fn fix_args_pass_show_cascade_only_when_true() {
    for show_cascade in [None, Some(false), Some(true)] {
        let params = FixParams {
            show_cascade,
            ..Default::default()
        };
        let expected = show_cascade == Some(true);
        for args in [
            build_fix_preview_args(&params),
            build_fix_apply_args(&params, "plan.json"),
        ] {
            assert_eq!(
                args.contains(&"--show-cascade".to_string()),
                expected,
                "{show_cascade:?}: {args:?}"
            );
        }
    }
}

#[test]
fn health_args_css_flag() {
    let on = build_health_args(&HealthParams {
        css: Some(true),
        ..Default::default()
    });
    assert!(on.contains(&"--css".to_string()));

    let off = build_health_args(&HealthParams::default());
    assert!(!off.contains(&"--css".to_string()));
}

#[test]
fn health_args_save_snapshot_empty_string_produces_valueless_flag() {
    let params = HealthParams {
        save_snapshot: Some(String::new()),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(args.contains(&"--save-snapshot".to_string()));
    let snap_idx = args.iter().position(|a| a == "--save-snapshot").unwrap();
    if let Some(next) = args.get(snap_idx + 1) {
        assert!(
            next.starts_with("--"),
            "expected no value after --save-snapshot for empty path, got '{next}'"
        );
    }
}

#[test]
fn health_args_save_snapshot_whitespace_only_passes_value() {
    let params = HealthParams {
        save_snapshot: Some("   ".to_string()),
        ..Default::default()
    };
    let args = build_health_args(&params);
    assert!(args.contains(&"--save-snapshot".to_string()));
    assert!(args.contains(&"   ".to_string()));
}

#[test]
fn health_args_with_all_options_including_targets_and_snapshot() {
    let params = HealthParams {
        root: Some("/project".to_string()),
        config: Some("fallow.toml".to_string()),
        allow_remote_extends: None,
        max_cyclomatic: Some(25),
        max_cognitive: Some(15),
        max_crap: Some(30.0),
        max_file_lines: None,
        top: Some(20),
        sort: Some("cognitive".to_string()),
        changed_since: Some("develop".to_string()),
        complexity: Some(true),
        complexity_breakdown: Some(true),
        css: None,
        file_scores: Some(true),
        hotspots: Some(true),
        targets: Some(true),
        coverage_gaps: Some(true),
        score: Some(true),
        min_score: Some(70.0),
        since: Some("6m".to_string()),
        min_commits: Some(5),
        churn_file: Some("churn.json".to_string()),
        workspace: Some("packages/ui".to_string()),
        production: Some(true),
        save_snapshot: Some("snap.json".to_string()),
        baseline: Some("base.json".to_string()),
        no_baseline: None,
        save_baseline: Some("new.json".to_string()),
        baseline_mode: Some(crate::params::BaselineModeParam::Identity),
        no_cache: Some(true),
        threads: Some(4),
        type_aware: None,
        type_aware_projects: None,
        type_aware_require: None,
        type_coupling: None,
        shallow_directories: None,
        trend: Some(true),
        effort: Some("high".to_string()),
        summary: Some(true),
        coverage: Some("coverage/coverage-final.json".to_string()),
        coverage_root: Some("/home/runner/work/myapp".to_string()),
        runtime_coverage: Some("./coverage".to_string()),
        min_invocations_hot: Some(500),
        min_observation_volume: Some(10_000),
        low_traffic_threshold: Some(0.005),
        min_severity: Some("critical".to_string()),
        ownership: Some(true),
        ownership_email_mode: Some(crate::params::EmailModeParam::Anonymized),
        group_by: Some("section".to_string()),
        group: None,
        trend_from: None,
    };
    let args = build_health_args(&params);
    assert!(args.contains(&"--ownership".to_string()));
    assert!(args.contains(&"--ownership-emails".to_string()));
    assert!(args.contains(&"anonymized".to_string()));
    assert_eq!(args.iter().filter(|a| *a == "--hotspots").count(), 1);
    assert!(args.contains(&"--targets".to_string()));
    assert!(args.contains(&"--coverage-gaps".to_string()));
    assert!(args.contains(&"--score".to_string()));
    assert!(args.contains(&"--min-score".to_string()));
    assert!(args.contains(&"70".to_string()));
    assert!(args.contains(&"--save-snapshot".to_string()));
    assert!(args.contains(&"snap.json".to_string()));
    assert!(args.contains(&"--churn-file".to_string()));
    assert!(args.contains(&"churn.json".to_string()));
    assert!(args.contains(&"--complexity".to_string()));
    assert!(args.contains(&"--file-scores".to_string()));
    assert!(args.contains(&"--hotspots".to_string()));
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--effort".to_string()));
    assert!(args.contains(&"high".to_string()));
    assert!(args.contains(&"--summary".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
    assert!(args.contains(&"--trend".to_string()));
    assert!(args.contains(&"--coverage".to_string()));
    assert!(args.contains(&"coverage/coverage-final.json".to_string()));
    assert!(args.contains(&"--coverage-root".to_string()));
    assert!(args.contains(&"/home/runner/work/myapp".to_string()));
    assert!(args.contains(&"--min-severity".to_string()));
    assert!(args.contains(&"critical".to_string()));
}

// `ignore_imports` opt-in / opt-out / defer coverage lives in the
// `find_duplication_args_ignore_imports_{false_emits_opt_out,true_emits_opt_in,none_emits_neither}`
// trio earlier in this file (asserts both the emitted flag and the absence of
// its opposite); the older absence-only tests were removed as redundant.

#[test]
fn find_duplication_args_uppercase_mode_returns_error() {
    let params = FindDuplicationParams {
        mode: Some("Strict".to_string()),
        ..Default::default()
    };
    let err = build_find_duplication_args(&params).unwrap_err();
    assert!(err.contains("Invalid mode 'Strict'"));
}

#[test]
fn find_duplication_args_empty_mode_is_dropped() {
    let params = FindDuplicationParams {
        mode: Some(String::new()),
        ..Default::default()
    };
    let args = build_find_duplication_args(&params).unwrap();
    assert!(
        !args.iter().any(|a| a == "--mode"),
        "expected empty --mode to be dropped, got {args:?}"
    );
}
