//! A partial project selection can pass a completeness gate while silently
//! omitting evidence from a named tsconfig.
use super::{Checkout, Value, bindings, cli, env, inspect, json, project, surfaces};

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
        if let Some(path) = settings["projects"][0].as_str() {
            args.extend(["--type-aware-project", path]);
        }
        check(&cli(&run.root, &args, vars));
    }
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
