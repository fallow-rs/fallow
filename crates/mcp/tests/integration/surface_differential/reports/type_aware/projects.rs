//! A partial project selection can pass a completeness gate while silently
//! omitting evidence from a named tsconfig.
use super::{
    Checkout, Value, bindings, cli, cli_with_settings, env, inspect, json, project, surfaces,
};

const PROJECTS: &str = "FALLOW_TYPE_AWARE_PROJECTS";

fn every_reader(run: &Checkout, settings: &Value, vars: surfaces::Env<'_>, check: impl Fn(&Value)) {
    for symbol in [false, true] {
        for report in inspect(&run.root, symbol, settings, vars) {
            check(&report);
        }
    }
    for kind in ["dead-code", "health", "combined", "report"] {
        let (tool, params, mut args) = match kind {
            "report" => (
                "audit",
                json!({"kind":kind,"base":run.base,"findings_gate":false}),
                vec!["audit", "--base", run.base.as_str()],
            ),
            _ => (
                "analyze",
                json!({"kind":kind,"findings_gate":false}),
                if kind == "combined" {
                    vec![]
                } else {
                    vec![kind]
                },
            ),
        };
        for report in bindings(&run.root, tool, params, settings, vars) {
            check(&report);
        }
        args.extend(["--no-findings-gate", "--report-only"]);
        check(&cli_with_settings(&run.root, args, settings, vars));
    }
}

fn disabled(report: &Value) {
    assert_eq!(report["exit_code"], 2, "{}", report["message"]);
    assert!(report.get("gate_outcomes").is_none());
    let message = report["message"].as_str().unwrap();
    assert!(message.contains("FALLOW_TYPE_AWARE"), "{message}");
}

#[test]
fn explicit_inputs_require_enablement_for_every_selection() {
    for config in [json!({}), json!({"enabled":false}), json!({"enabled":true})] {
        let run = project(&config);
        for mut settings in [
            json!({"projects":["alt.json"]}),
            json!({"require":"complete"}),
            json!({"require":"best-effort"}),
        ] {
            if config["enabled"] == true {
                settings["enabled"] = json!(false);
            }
            every_reader(&run, &settings, env(), disabled);
        }
    }
}

fn assert_selection_errors(
    reports: &[Value],
    enabled: bool,
    settings: &Value,
    tool: &str,
    reason: &str,
) {
    for report in reports {
        if !enabled && settings.get("enabled").is_none() {
            disabled(report);
        } else {
            assert_eq!(report["exit_code"], 2, "{tool} {settings}: {report}");
            assert!(
                report["message"].as_str().unwrap().contains(reason),
                "{tool} {settings}: {report}"
            );
        }
    }
}

/// A disabled explicit list or policy fails before the selection check.
/// The bare CLI project flag has its own earlier startup check.
#[test]
fn explicit_type_aware_inputs_need_a_reader_in_the_selected_passes() {
    for enabled in [false, true] {
        let run = project(&json!({"enabled":enabled}));
        for (tool, only) in [
            ("analyze", "duplication"),
            ("audit", "health"),
            ("audit", "duplication"),
        ] {
            let (params, args, reason) = if tool == "audit" {
                (
                    json!({"kind":"report","base":run.base,"only_analyses":[only]}),
                    vec![
                        "audit",
                        "--base",
                        run.base.as_str(),
                        "--only-analyses",
                        only,
                    ],
                    "this audit skips the dead-code analysis",
                )
            } else {
                (
                    json!({"kind":"combined","only_analyses":[only]}),
                    vec!["--only-analyses", only],
                    "this run skips the dead-code and health analyses",
                )
            };
            for settings in [
                json!({"enabled":true}),
                json!({"enabled":false}),
                json!({"projects":["alt.json"]}),
                json!({"require":"complete"}),
                json!({"require":"best-effort"}),
            ] {
                let mut reports = bindings(&run.root, tool, params.clone(), &settings, env());
                let cli_report = cli_with_settings(&run.root, args.clone(), &settings, env());
                if tool == "analyze" && settings.get("projects").is_some() {
                    assert_eq!(cli_report["exit_code"], 2);
                    assert!(
                        cli_report["message"]
                            .as_str()
                            .unwrap()
                            .contains("option has no effect")
                    );
                } else {
                    reports.push(cli_report);
                }
                assert_selection_errors(&reports, enabled, &settings, tool, reason);
            }
            let mut vars = env().to_vec();
            vars.extend([
                ("FALLOW_TYPE_AWARE", "bogus"),
                ("FALLOW_TYPE_AWARE_REQUIRE", "bogus"),
            ]);
            let mut inherited = bindings(&run.root, tool, params, &json!({}), &vars);
            inherited.push(cli(&run.root, &args, &vars));
            for report in inherited {
                assert_ne!(
                    report["exit_code"], 2,
                    "{tool} {only}: {}",
                    report["message"]
                );
            }
        }
    }
}

#[test]
fn brief_keeps_its_semantic_pass_even_with_a_duplication_selector() {
    let run = project(&json!({"enabled":true}));
    let report = cli(
        &run.root,
        &[
            "audit",
            "--brief",
            "--base",
            &run.base,
            "--only-analyses",
            "duplication",
            "--type-aware-require",
            "complete",
        ],
        env(),
    );
    assert_ne!(report["exit_code"], 2, "{}", report["message"]);
    assert_eq!(report["kind"], "audit-brief");
}

fn input_error(report: &Value) -> &str {
    assert_eq!(report["exit_code"], 2, "{}", report["message"]);
    assert!(report.get("gate_outcomes").is_none());
    let message = report["message"].as_str().unwrap();
    assert!(
        message.contains("missing.json") && message.contains("remove the entry"),
        "{message}"
    );
    message
}

#[test]
fn one_missing_project_rejects_the_whole_selection_under_either_policy() {
    for policy in ["best-effort", "complete"] {
        for paths in [vec!["missing.json"], vec!["tsconfig.json", "missing.json"]] {
            let config = project(&json!({"enabled":true,"require":policy,"projects":paths}));
            every_reader(&config, &json!({}), env(), |report| {
                let message = input_error(report);
                assert!(
                    message.contains("typeAware.projects") && message.contains(".fallowrc.json"),
                    "{message}"
                );
            });
            let inherited = project(&json!({"enabled":true,"require":policy}));
            let list = std::env::join_paths(&paths).unwrap();
            let mut vars = env().to_vec();
            vars.push((PROJECTS, list.to_str().unwrap()));
            every_reader(&inherited, &json!({}), &vars, |report| {
                let message = input_error(report);
                assert!(message.contains(PROJECTS), "{message}");
            });
        }
    }
}

#[test]
fn explicit_missing_project_wins_over_a_valid_environment_list() {
    let run = project(&json!({"enabled":true}));
    let mut vars = env().to_vec();
    vars.push((PROJECTS, "tsconfig.json"));
    let settings = json!({"projects":[run.root.join("missing.json")]});
    every_reader(&run, &settings, &vars, |report| {
        let message = input_error(report);
        assert!(
            [
                "--type-aware-project",
                "type_aware_projects",
                "typeAware.projects"
            ]
            .iter()
            .any(|name| message.contains(name)),
            "{message}"
        );
    });
}

#[test]
fn disabled_and_shadowed_lists_do_not_require_files() {
    let success = |report: &Value| assert_eq!(report["exit_code"], 0, "{}", report["message"]);
    for enabled in [false, true] {
        let run = project(&json!({"enabled":enabled,"projects":["missing.json"]}));
        let mut vars = env().to_vec();
        if enabled {
            vars.push((PROJECTS, "tsconfig.json"));
        }
        every_reader(&run, &json!({}), &vars, success);
        let mut vars = env().to_vec();
        vars.push((PROJECTS, "missing.json"));
        let explicit = if enabled {
            json!({"projects":["alt.json"]})
        } else {
            json!({})
        };
        every_reader(&run, &explicit, &vars, success);
    }
}

fn audit_with_project(source: &str, path: Option<&str>, remove: bool) -> Vec<Value> {
    let mut config = json!({"enabled":true, "require":"complete"});
    let mut vars = env().to_vec();
    let mut args = vec!["audit", "--base", "HEAD", "--no-findings-gate"];
    let mut settings = json!({});
    if let Some(path) = path {
        match source {
            "config" => config["projects"] = json!([path]),
            "env" => vars.push((PROJECTS, path)),
            "explicit" => {
                settings["projects"] = json!([path]);
                args.extend(["--type-aware-project", path]);
            }
            _ => unreachable!(),
        }
    }
    let run = project(&config);
    // HEAD contains tsconfig.json. The working tree adds alt.json and
    // partial.json, and a new export outside partial.json.
    std::fs::write(run.root.join("src/b.ts"), "export const added = 1;\n").unwrap();
    if remove {
        std::fs::remove_file(run.root.join("tsconfig.json")).unwrap();
    }
    let mut reports = bindings(
        &run.root,
        "audit",
        json!({"kind":"report","base":"HEAD","findings_gate":false}),
        &settings,
        &vars,
    );
    reports.push(cli(&run.root, &args, &vars));
    reports
}

fn assert_base_warning(report: &Value, path: Option<&str>) {
    let warnings: Vec<_> = report["_meta"]["type_aware"]["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|message| message.contains("audit base ran without"))
        .collect();
    if let Some(path) = path {
        assert_eq!(
            warnings.len(),
            1,
            "{}",
            report["_meta"]["type_aware"]["warnings"]
        );
        assert!(warnings[0].contains(path) && warnings[0].contains("inherited"));
    } else {
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

#[test]
fn audit_checks_paths_and_completeness_on_the_head() {
    let control = audit_with_project("config", None, false);
    for report in &control {
        assert_eq!(report["exit_code"], 0, "{}", report["message"]);
    }
    for source in ["explicit", "env", "config"] {
        for (report, reference) in audit_with_project(source, Some("alt.json"), false)
            .iter()
            .zip(&control)
        {
            assert_eq!(
                report["exit_code"], reference["exit_code"],
                "{source}: {}",
                report["message"]
            );
            assert_eq!(
                report["gate_outcomes"]["type-aware-require"]["status"],
                "pass"
            );
            assert_base_warning(report, Some("alt.json"));
            assert_eq!(
                report["_meta"]["type_aware"]["selected_tsconfigs"],
                json!(["alt.json"])
            );
        }
        for report in audit_with_project(source, Some("tsconfig.json"), false) {
            assert_eq!(report["exit_code"], 0, "{source}: {}", report["message"]);
            assert_base_warning(&report, None);
        }
        for report in audit_with_project(source, Some("partial.json"), false) {
            assert_base_warning(&report, Some("partial.json"));
            assert_eq!(report["exit_code"], 1, "{source}: {}", report["message"]);
            assert_eq!(
                report["gate_outcomes"]["type-aware-require"]["status"],
                "fail"
            );
        }
        for report in audit_with_project(source, Some("tsconfig.json"), true) {
            assert_eq!(report["exit_code"], 2, "{source}: {}", report["message"]);
            assert!(
                report["message"]
                    .as_str()
                    .unwrap()
                    .contains("tsconfig.json")
            );
            assert!(report.get("gate_outcomes").is_none());
        }
    }
}

#[test]
fn empty_audit_checks_the_head_but_duplication_does_not_read_projects() {
    let run = project(&json!({"enabled":true, "projects":["missing.json"]}));
    let mut reports = bindings(
        &run.root,
        "audit",
        json!({"kind":"report","base":"HEAD"}),
        &json!({}),
        env(),
    );
    reports.push(cli(&run.root, &["audit", "--base", "HEAD"], env()));
    for report in reports {
        input_error(&report);
    }
    for (tool, params, args) in [
        (
            "audit",
            json!({"kind":"report","base":run.base,"only_analyses":["duplication"]}),
            vec![
                "audit",
                "--base",
                run.base.as_str(),
                "--only-analyses",
                "duplication",
            ],
        ),
        (
            "analyze",
            json!({"kind":"combined","only_analyses":["duplication"]}),
            vec!["--only-analyses", "duplication"],
        ),
    ] {
        let mut reports = bindings(&run.root, tool, params, &json!({}), env());
        reports.push(cli(&run.root, &args, env()));
        for report in reports {
            assert_ne!(report["exit_code"], 2, "{tool}: {}", report["message"]);
        }
    }
}
