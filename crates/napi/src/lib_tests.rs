use fallow_engine::programmatic::ComplexityFlags;
use std::path::Path;

use super::*;

/// The translation with an empty environment.
fn to_api<T: ToApiOptions>(value: T) -> napi::Result<T::Api> {
    value.to_api(EnvSnapshot::none())
}

fn error_reason<T>(result: napi::Result<T>) -> String {
    match result {
        Ok(_) => panic!("option validation should fail"),
        Err(error) => error.reason,
    }
}

#[test]
fn selector_lists_reject_conflicts_and_suggest_registered_names() {
    for (only_rules, skip_rules, message) in [
        (
            Some(vec![]),
            Some(vec![]),
            "either `onlyRules` or `skipRules`",
        ),
        (
            Some(vec!["unused-fil".into()]),
            None,
            "Did you mean 'unused-file'",
        ),
        (None, Some(vec!["shared-state".into()]), "Unknown rule"),
        (Some(vec!["cycles".into()]), None, "kind = architecture"),
        (None, Some(vec!["--unused-files".into()]), "Unknown rule"),
    ] {
        let error = to_api(DeadCodeOptions {
            only_rules,
            skip_rules,
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(error.status, Status::InvalidArg);
        assert!(error.reason.contains(message), "{}", error.reason);
    }
}

#[test]
fn empty_only_selects_nothing_and_skip_does_not_opt_in() {
    let empty = fallow_types::rules::RuleSet::empty();
    assert_eq!(
        DeadCodeOptions::default().selection().unwrap(),
        fallow_types::finding_filter_set::Selection::Default
    );
    let options = DeadCodeOptions {
        only_rules: Some(vec![]),
        ..Default::default()
    };
    assert_eq!(
        options.selection().unwrap(),
        fallow_types::finding_filter_set::Selection::Only(empty)
    );
    let options = DeadCodeOptions {
        skip_rules: Some(vec!["unused-file".into()]),
        ..Default::default()
    };
    let selection = options.selection().unwrap();
    assert_eq!(
        selection,
        fallow_types::finding_filter_set::Selection::AllExcept(
            empty.with(fallow_types::rules::Rule::UnusedFile)
        )
    );
    assert!(selection.explicit().is_empty());
}

#[test]
fn dead_code_options_map_common_fields_filters_and_files() {
    let options = to_api(DeadCodeOptions {
        root: Some("/repo".to_string()),
        config_path: Some("/repo/fallow.toml".to_string()),
        allow_remote_extends: Some(true),
        code_config: Some("allow".to_string()),
        no_cache: Some(true),
        threads: Some(4),
        diff_file: Some("/tmp/diff.patch".to_string()),
        production: Some(true),
        changed_since: Some("origin/main".to_string()),
        no_package_baselines: Some(true),
        no_baseline: Some(true),
        workspace: Some(vec!["apps/web".to_string()]),
        changed_workspaces: None,
        explain: Some(true),
        type_aware: Some(TypeAwareOptions {
            enabled: Some(true),
            projects: Some(vec!["tsconfig.json".to_string()]),
            require: Some("complete".to_string()),
        }),
        only_rules: Some(vec!["unused-file".into(), "unused-deps".into()]),
        skip_rules: None,
        files: Some(vec!["src/app.ts".to_string(), "src/lib.ts".to_string()]),
        include_entry_exports: Some(true),
        show_cascade: Some(true),
        finding_ids: None,
    })
    .expect("options should map");

    assert_eq!(options.analysis.root.as_deref(), Some(Path::new("/repo")));
    assert_eq!(
        options.analysis.code_config,
        Some(fallow_config::CodeConfigTrust::Allow)
    );
    let config_path = options.analysis.config_path.as_deref();
    assert_eq!(config_path, Some(Path::new("/repo/fallow.toml")));
    assert!(options.analysis.no_cache);
    assert_eq!(options.analysis.threads, Some(4));
    assert_eq!(
        options.analysis.diff_file.as_deref(),
        Some(Path::new("/tmp/diff.patch"))
    );
    assert!(options.analysis.no_baseline);
    assert!(options.analysis.no_package_baselines);
    assert!(options.analysis.production);
    assert_eq!(options.analysis.production_override, Some(true));
    assert_eq!(
        options.analysis.changed_since.as_deref(),
        Some("origin/main")
    );
    assert_eq!(
        options.analysis.workspace,
        Some(vec!["apps/web".to_string()])
    );
    assert!(options.analysis.explain);
    assert_eq!(
        options.selection,
        fallow_types::finding_filter_set::Selection::Only(
            fallow_types::rules::RuleSet::empty()
                .with(fallow_types::rules::Rule::UnusedFile)
                .union(fallow_types::rules::Selector::UnusedDeps.rules())
        )
    );
    assert_eq!(
        options.files,
        vec![Path::new("src/app.ts"), Path::new("src/lib.ts")]
    );
    assert!(options.include_entry_exports);
    assert!(options.show_cascade);
}

#[test]
fn dead_code_options_map_finding_ids() {
    let id = "dc1:unused-export:0123456789abcdef".to_string();
    let options = to_api(DeadCodeOptions {
        finding_ids: Some(vec![id.clone()]),
        ..DeadCodeOptions::default()
    })
    .expect("options should map");

    assert_eq!(options.finding_ids, vec![id]);
}

#[test]
fn explicit_production_false_is_forwarded_as_override() {
    let options = to_api(DeadCodeOptions {
        production: Some(false),
        ..DeadCodeOptions::default()
    })
    .expect("options should map");

    assert_eq!(options.analysis.production_override, Some(false));
}

#[test]
fn detect_duplication_rejects_unknown_mode() {
    let Err(error) = to_api(DuplicationOptions {
        mode: Some("strictest".to_string()),
        ..DuplicationOptions::default()
    }) else {
        panic!("option validation should fail");
    };

    assert_eq!(error.status, Status::InvalidArg);
    assert_eq!(
        error.reason,
        "invalid `mode` value `strictest`; expected one of: exact, structural, loose"
    );
}

#[test]
fn code_config_rejects_unknown_value_and_accepts_deny() {
    let denied = to_api(DeadCodeOptions {
        code_config: Some("deny".to_string()),
        ..DeadCodeOptions::default()
    })
    .expect("deny maps");
    assert_eq!(
        denied.analysis.code_config,
        Some(fallow_config::CodeConfigTrust::Deny)
    );

    let Err(error) = to_api(DeadCodeOptions {
        code_config: Some("always".to_string()),
        ..DeadCodeOptions::default()
    }) else {
        panic!("invalid codeConfig must fail");
    };
    assert_eq!(error.status, Status::InvalidArg);
    assert!(error.reason.contains("codeConfig"), "{}", error.reason);
}

#[test]
fn detect_duplication_rejects_single_min_occurrence() {
    let reason = error_reason(to_api(DuplicationOptions {
        min_occurrences: Some(1),
        ..DuplicationOptions::default()
    }));

    assert_eq!(reason, "minOccurrences must be at least 2 (got 1)");
}

/// The status and the message of the error that `run` gives for `options`.
fn refusal(
    run: fn(Value, EnvSnapshot) -> napi::Result<ProgrammaticTask>,
    options: Value,
) -> (Status, String) {
    match run(options, EnvSnapshot::none()) {
        Ok(_) => panic!("option validation should fail"),
        Err(error) => (error.status, error.reason),
    }
}

#[test]
fn a_number_that_cannot_work_is_an_invalid_argument_with_its_option_name() {
    type Run = fn(Value, EnvSnapshot) -> napi::Result<ProgrammaticTask>;
    let audit: Run = |options, env| {
        decode::<AuditInput>(options)?
            .options(env)
            .map(|_| ProgrammaticTask::new(|| Ok(Value::Null)))
    };
    let cases: [(Run, Value, &str); 5] = [
        (
            health_task,
            serde_json::json!({ "minScore": 101 }),
            "minScore",
        ),
        (
            health_task,
            serde_json::json!({ "minScore": -1 }),
            "minScore",
        ),
        (health_task, serde_json::json!({ "maxCrap": -1 }), "maxCrap"),
        (audit, serde_json::json!({ "maxCrap": -1 }), "maxCrap"),
        (
            duplication_task,
            serde_json::json!({ "minOccurrences": 1 }),
            "minOccurrences",
        ),
    ];
    for (run, options, name) in cases {
        let (status, reason) = refusal(run, options);
        assert_eq!(status, Status::InvalidArg, "{reason}");
        assert!(reason.contains(name), "{reason}");
    }
}

#[test]
fn a_tolerance_is_checked_without_the_regression_gate() {
    for tolerance in ["zz-bogus", "-1", "NaN%"] {
        let (status, reason) = refusal(
            dead_code_task,
            serde_json::json!({ "tolerance": tolerance }),
        );
        assert_eq!(status, Status::InvalidArg, "{reason}");
        assert!(reason.contains("tolerance"), "{reason}");
    }
    assert!(
        dead_code_task(
            serde_json::json!({ "tolerance": "2%" }),
            EnvSnapshot::none()
        )
        .is_ok()
    );
}

#[test]
fn compute_complexity_rejects_unknown_sort() {
    let reason = error_reason(to_api(ComplexityOptions {
        sort: Some("risk".to_string()),
        ..ComplexityOptions::default()
    }));

    assert_eq!(
        reason,
        "invalid `sort` value `risk`; expected one of: cyclomatic, cognitive, lines, severity"
    );
}

#[test]
fn compute_complexity_rejects_unknown_ownership_email_mode() {
    let reason = error_reason(to_api(ComplexityOptions {
        ownership_emails: Some("masked".to_string()),
        ..ComplexityOptions::default()
    }));

    assert_eq!(
        reason,
        "invalid `ownershipEmails` value `masked`; expected one of: raw, handle, anonymized"
    );
}

#[test]
fn compute_complexity_rejects_removed_hash_ownership_email_mode() {
    let reason = error_reason(to_api(ComplexityOptions {
        ownership_emails: Some("hash".to_string()),
        ..ComplexityOptions::default()
    }));

    assert_eq!(
        reason,
        "ownershipEmails \"hash\" was removed in v4. Use \"anonymized\"."
    );
}

#[test]
fn compute_complexity_rejects_unknown_target_effort() {
    let reason = error_reason(to_api(ComplexityOptions {
        effort: Some("tiny".to_string()),
        ..ComplexityOptions::default()
    }));

    assert_eq!(
        reason,
        "invalid `effort` value `tiny`; expected one of: low, medium, high"
    );
}

#[test]
fn near_miss_enum_value_names_the_literal_the_caller_meant() {
    let reason = error_reason(to_api(ComplexityOptions {
        sort: Some("cyclomatc".to_string()),
        ..ComplexityOptions::default()
    }));

    assert_eq!(
        reason,
        "invalid `sort` value `cyclomatc` (did you mean `cyclomatic`?); \
         expected one of: cyclomatic, cognitive, lines, severity"
    );
}

#[test]
fn compute_complexity_rejects_out_of_range_u16_options() {
    let reason = error_reason(to_api(ComplexityOptions {
        max_cyclomatic: Some(u32::from(u16::MAX) + 1),
        ..ComplexityOptions::default()
    }));

    assert_eq!(reason, "`maxCyclomatic` must be between 0 and 65535");
}

#[test]
fn duplication_options_map_modes_thresholds_and_flags() {
    let options = to_api(DuplicationOptions {
        mode: Some(" LOOSE ".to_string()),
        near: Some(true),
        min_tokens: Some(30),
        min_lines: Some(4),
        min_occurrences: Some(3),
        threshold: Some(2.5),
        skip_local: Some(true),
        ignore_symlinks: Some(true),
        cross_language: Some(true),
        ignore_imports: Some(true),
        top: Some(7),
        ..DuplicationOptions::default()
    })
    .expect("options should map");

    assert!(matches!(
        options.mode,
        Some(fallow_config::DetectionMode::Loose)
    ));
    assert_eq!(options.near, Some(true));
    assert_eq!(options.min_tokens, Some(30));
    assert_eq!(options.min_lines, Some(4));
    assert_eq!(options.min_occurrences, Some(3));
    assert_eq!(options.threshold, Some(2.5));
    assert_eq!(options.skip_local, Some(true));
    assert_eq!(options.ignore_symlinks, Some(true));
    assert_eq!(options.cross_language, Some(true));
    assert_eq!(options.ignore_imports, Some(true));
    assert_eq!(options.top, Some(7));
}

#[test]
fn duplication_options_reject_invalid_threshold_and_normalize_neg_zero() {
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 101.0] {
        let err = to_api(DuplicationOptions {
            threshold: Some(invalid),
            ..DuplicationOptions::default()
        })
        .expect_err(&format!("threshold {invalid:?} must fail"));
        assert_eq!(err.status, Status::InvalidArg);
    }

    let neg_zero = to_api(DuplicationOptions {
        threshold: Some(-0.0),
        ..DuplicationOptions::default()
    })
    .expect("-0.0 must succeed");
    assert_eq!(neg_zero.threshold, Some(0.0));
    assert!(!neg_zero.threshold.unwrap().is_sign_negative());
}

#[test]
fn feature_flags_options_map_common_fields_and_top() {
    let options = to_api(FeatureFlagsOptions {
        enforcement: Enforcement::default(),
        root: Some("/repo".to_string()),
        config_path: Some("/repo/fallow.toml".to_string()),
        allow_remote_extends: Some(true),
        code_config: None,
        no_cache: Some(true),
        threads: Some(2),
        diff_file: Some("/tmp/flags.diff".to_string()),
        production: Some(false),
        changed_since: Some("HEAD".to_string()),
        workspace: Some(vec!["apps/web".to_string()]),
        changed_workspaces: Some("origin/main".to_string()),
        explain: Some(true),
        top: Some(3),
    })
    .expect("feature flag options should map");

    assert_eq!(options.analysis.root.as_deref(), Some(Path::new("/repo")));
    assert_eq!(
        options.analysis.config_path.as_deref(),
        Some(Path::new("/repo/fallow.toml"))
    );
    assert!(options.analysis.no_cache);
    assert_eq!(options.analysis.threads, Some(2));
    assert_eq!(
        options.analysis.diff_file.as_deref(),
        Some(Path::new("/tmp/flags.diff"))
    );
    assert!(!options.analysis.production);
    assert_eq!(options.analysis.production_override, Some(false));
    assert_eq!(options.analysis.changed_since.as_deref(), Some("HEAD"));
    assert_eq!(
        options.analysis.workspace,
        Some(vec!["apps/web".to_string()])
    );
    assert_eq!(
        options.analysis.changed_workspaces.as_deref(),
        Some("origin/main")
    );
    assert!(options.analysis.explain);
    assert_eq!(options.top, Some(3));
}

#[test]
fn complexity_options_map_sections_sort_ownership_effort_and_coverage() {
    let options = to_api(ComplexityOptions {
        max_cyclomatic: Some(42),
        max_cognitive: Some(21),
        max_crap: Some(18.5),
        max_file_lines: Some(500),
        top: Some(5),
        sort: Some(" Severity ".to_string()),
        complexity_breakdown: Some(true),
        complexity: Some(true),
        file_scores: Some(true),
        coverage_gaps: Some(true),
        hotspots: Some(true),
        ownership: Some(true),
        ownership_emails: Some("anonymized".to_string()),
        targets: Some(true),
        css: Some(true),
        css_deep: Some(true),
        effort: Some("HIGH".to_string()),
        score: Some(true),
        since: Some("90d".to_string()),
        min_commits: Some(3),
        coverage: Some("coverage/coverage-final.json".to_string()),
        coverage_root: Some("/ci/workspace".to_string()),
        ..ComplexityOptions::default()
    })
    .expect("options should map");

    assert_eq!(options.max_cyclomatic, Some(42));
    assert_eq!(options.max_cognitive, Some(21));
    assert_eq!(options.max_crap, Some(18.5));
    assert_eq!(options.max_file_lines, Some(500));
    assert_eq!(options.top, Some(5));
    assert!(matches!(options.sort, api::ComplexitySort::Severity));
    assert!(
        options
            .flags
            .contains(ComplexityFlags::COMPLEXITY_BREAKDOWN)
    );
    assert!(options.flags.contains(ComplexityFlags::COMPLEXITY));
    assert!(options.flags.contains(ComplexityFlags::FILE_SCORES));
    assert!(options.flags.contains(ComplexityFlags::COVERAGE_GAPS));
    assert!(options.flags.contains(ComplexityFlags::HOTSPOTS));
    assert!(options.flags.contains(ComplexityFlags::OWNERSHIP));
    assert!(matches!(
        options.ownership_emails,
        Some(api::OwnershipEmailMode::Anonymized)
    ));
    assert!(options.flags.contains(ComplexityFlags::TARGETS));
    assert!(options.flags.contains(ComplexityFlags::CSS));
    assert!(options.flags.contains(ComplexityFlags::CSS_DEEP));
    assert!(matches!(options.effort, Some(api::TargetEffort::High)));
    assert!(options.flags.contains(ComplexityFlags::SCORE));
    assert_eq!(options.since.as_deref(), Some("90d"));
    assert_eq!(options.min_commits, Some(3));
    assert_eq!(
        options.coverage.as_deref(),
        Some(Path::new("coverage/coverage-final.json"))
    );
    assert_eq!(
        options.coverage_root.as_deref(),
        Some(Path::new("/ci/workspace"))
    );
}

#[test]
fn programmatic_task_runs_once_and_preserves_compute_errors() {
    let project = tiny_dead_code_project();
    let options = api::DeadCodeOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(project.path().to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        selection: fallow_types::finding_filter_set::Selection::Only(
            fallow_types::rules::RuleSet::empty().with(fallow_types::rules::Rule::UnusedExport),
        ),
        ..api::DeadCodeOptions::default()
    };
    let mut task = ProgrammaticTask::new(move || {
        api::run_dead_code(&options).and_then(api::serialize_dead_code_programmatic_json)
    });

    let output = task.compute().expect("task should succeed");
    let json = output;
    assert_eq!(json["kind"], "dead-code");
    assert_eq!(unused_export_names(&json), vec!["dead"]);

    let consumed = task.compute().expect_err("task should only run once");
    assert!(consumed.reason.contains("already consumed"));

    let mut failing_task = ProgrammaticTask::new(|| {
        Err(fallow_output::ProgrammaticError::new("analysis failed", 2)
            .with_code("FALLOW_TEST_FAILURE"))
    });

    let error = failing_task.compute().expect_err("task should fail");
    assert_eq!(error.reason, "analysis failed");
    let stored = failing_task
        .error
        .as_ref()
        .expect("programmatic error should be retained for reject");
    assert_eq!(stored.code.as_deref(), Some("FALLOW_TEST_FAILURE"));
}

/// `ignoreSymlinks` must reach the engine: the pair that only exists
/// because `link.ts` is a symlink to `real.ts` leaves the report.
#[cfg(unix)]
#[test]
fn duplication_ignore_symlinks_reaches_the_engine() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let block = |name: &str| {
        (0..4)
            .map(|index| {
                format!(
                    "export function {name}{index}(a: number, b: number): number {{\n  const x = a * {index} + b;\n  const y = x - {index} * b;\n  if (x > y) {{\n    return x + y + {index};\n  }}\n  return x - y - {index};\n}}\n"
                )
            })
            .collect::<Vec<_>>()
            .concat()
    };
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(root.join("package.json"), r#"{"name":"napi-symlinks"}"#).expect("package");
    std::fs::write(root.join("src/real.ts"), block("linked")).expect("real");
    std::os::unix::fs::symlink("real.ts", root.join("src/link.ts")).expect("link");
    std::fs::write(root.join("src/a.ts"), block("copied")).expect("a");
    std::fs::write(root.join("src/b.ts"), block("copied")).expect("b");

    let clone_files = |ignore_symlinks: Option<bool>| -> Vec<Vec<String>> {
        let options = to_api(DuplicationOptions {
            root: Some(root.to_string_lossy().into_owned()),
            no_cache: Some(true),
            threads: Some(1),
            ignore_symlinks,
            ..DuplicationOptions::default()
        })
        .expect("options should map");
        let mut task = ProgrammaticTask::new(move || {
            api::run_duplication(&options).and_then(api::serialize_duplication_programmatic_json)
        });
        let json = task.compute().expect("task should succeed");
        let mut groups: Vec<Vec<String>> = json["findings"]
            .as_array()
            .expect("clone groups array")
            .iter()
            .map(|group| {
                let mut files: Vec<String> = group["details"]["instances"]
                    .as_array()
                    .expect("instances array")
                    .iter()
                    .map(|instance| instance["file"].as_str().expect("file").to_owned())
                    .collect();
                files.sort();
                files
            })
            .collect();
        groups.sort();
        groups
    };
    let real = vec!["src/a.ts".to_owned(), "src/b.ts".to_owned()];
    let linked = vec!["src/link.ts".to_owned(), "src/real.ts".to_owned()];

    assert_eq!(clone_files(None), vec![real.clone()]);
    assert_eq!(clone_files(Some(false)), vec![real.clone(), linked]);
    assert_eq!(clone_files(Some(true)), vec![real]);
}

fn tiny_dead_code_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"napi-dead-code","main":"src/index.ts"}"#,
    )
    .expect("package");
    std::fs::write(
        root.join("src/index.ts"),
        "import './feature';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .expect("entry");
    std::fs::write(root.join("src/feature.ts"), "export const dead = 1;\n").expect("feature");
    project
}

fn unused_export_names(json: &serde_json::Value) -> Vec<&str> {
    json["findings"]
        .as_array()
        .expect("unused exports array")
        .iter()
        .filter(|row| row["rule"] == "unused-export")
        .map(|row| &row["details"])
        .map(|item| {
            item["name"]
                .as_str()
                .or_else(|| item["export_name"].as_str())
                .expect("unused export name")
        })
        .collect()
}
