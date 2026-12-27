//! The target report, its nested findings and its export trace must agree.
use super::{Checkout, Mcp, env, fixture, surfaces};
use serde_json::{Value, json};
use std::path::Path;

mod projects;

fn project(config: &Value) -> Checkout {
    let run = fixture();
    for (name, value) in [
        (".fallowrc.json", json!({"typeAware":config})),
        ("alt.json", json!({"include":["src"]})),
        ("partial.json", json!({"files":["src/tiny.ts"]})),
    ] {
        std::fs::write(run.root.join(name), value.to_string()).unwrap();
    }
    run
}

fn cli(root: &Path, args: &[&str], vars: surfaces::Env<'_>) -> Value {
    let out = surfaces::command(&crate::fallow_binary(), vars)
        .current_dir(root)
        .args(args)
        .args(["--no-cache", "--format", "json", "--quiet"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}: {}", String::from_utf8_lossy(&out.stdout)));
    assert_eq!(value["exit_code"], out.status.code().unwrap(), "{args:?}");
    value
}

fn bindings(
    root: &Path,
    tool: &str,
    mut params: Value,
    settings: &Value,
    vars: surfaces::Env<'_>,
) -> Vec<Value> {
    let mut reports = Vec::new();
    if let Some(addon) = surfaces::node_addon() {
        let mut options = params.clone();
        options["root"] = json!(root);
        options["typeAware"] = settings.clone();
        if let Some(gate) = options.as_object_mut().unwrap().remove("findings_gate") {
            options["findingsGate"] = gate;
        }
        if let Some(only) = options.as_object_mut().unwrap().remove("only_analyses") {
            options["onlyAnalyses"] = only;
        }
        if tool == "inspect" {
            options.as_object_mut().unwrap().remove("kind");
            if options["target"]["type"] == "symbol" {
                let name = options["target"]
                    .as_object_mut()
                    .unwrap()
                    .remove("export_name")
                    .unwrap();
                options["target"]["exportName"] = name;
            }
        }
        let out = surfaces::command(Path::new("node"), vars)
            .current_dir(root)
            .args([
                "-e",
                r"
const api = require(process.argv[1]);
api[process.argv[2]](JSON.parse(process.argv[3])).then(
  report => console.log(JSON.stringify(report)),
  error => console.log(JSON.stringify({exit_code:error.exitCode,message:error.message,error:true}))
);
",
            ])
            .arg(addon.join("index.js"))
            .arg(tool)
            .arg(options.to_string())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        reports.push(serde_json::from_slice(&out.stdout).unwrap());
    }
    for (key, param) in [
        ("enabled", "type_aware"),
        ("projects", "type_aware_projects"),
        ("require", "type_aware_require"),
    ] {
        if let Some(value) = settings.get(key) {
            params[param] = value.clone();
        }
    }
    let (_, report) = Mcp::start(root, vars).call_report(tool, root, params);
    reports.push(report);
    reports
}

fn cli_with_settings<'a>(
    root: &Path,
    mut args: Vec<&'a str>,
    settings: &'a Value,
    vars: surfaces::Env<'_>,
) -> Value {
    if let Some(on) = settings["enabled"].as_bool() {
        args.push(if on {
            "--type-aware"
        } else {
            "--no-type-aware"
        });
    }
    if let Some(path) = settings["projects"][0].as_str() {
        args.extend(["--type-aware-project", path]);
    }
    if let Some(policy) = settings["require"].as_str() {
        args.extend(["--type-aware-require", policy]);
    }
    cli(root, &args, vars)
}

fn inspect(root: &Path, symbol: bool, settings: &Value, vars: surfaces::Env<'_>) -> Vec<Value> {
    let (target, args) = if symbol {
        (
            json!({"type":"symbol","file":"src/a.ts","export_name":"compute"}),
            vec!["inspect", "--symbol", "src/a.ts:compute"],
        )
    } else {
        (
            json!({"type":"file","file":"src/a.ts"}),
            vec!["inspect", "--file", "src/a.ts"],
        )
    };
    let mut reports = bindings(
        root,
        "inspect",
        json!({"kind":"target","target":target}),
        settings,
        vars,
    );
    reports.push(cli_with_settings(root, args, settings, vars));
    reports
}

#[test]
fn inspect_precedence() {
    for (configured, environment, explicit, expected) in [
        (false, None, Some(true), true),
        (true, None, Some(false), false),
        (false, Some("1"), None, true),
        (true, Some("0"), None, false),
        (false, Some("0"), Some(true), true),
        (true, Some("1"), Some(false), false),
    ] {
        let run = project(
            &json!({"enabled":configured,"projects":["partial.json"],"require":"best-effort"}),
        );
        let mut vars = env().to_vec();
        if environment.is_some() {
            vars.extend([
                ("FALLOW_TYPE_AWARE_PROJECTS", "alt.json"),
                ("FALLOW_TYPE_AWARE_REQUIRE", "complete"),
            ]);
        }
        if let Some(value) = environment {
            vars.push(("FALLOW_TYPE_AWARE", value));
        }
        let mut settings = json!({});
        if let Some(value) = explicit {
            settings["enabled"] = json!(value);
        }
        let (project, policy) = if explicit == Some(true) {
            let policy = if environment.is_some() {
                "best-effort"
            } else {
                "complete"
            };
            settings["projects"] = json!(["tsconfig.json"]);
            settings["require"] = json!(policy);
            ("tsconfig.json", policy)
        } else {
            ("alt.json", "complete")
        };
        for symbol in [false, true] {
            for report in inspect(&run.root, symbol, &settings, &vars) {
                assert_precedence(&report, symbol, expected, project, policy);
            }
        }
    }
}

fn assert_precedence(report: &Value, symbol: bool, enabled: bool, project: &str, policy: &str) {
    assert_eq!(
        report["type_aware"]["enabled"], enabled,
        "{}",
        report["message"]
    );
    let dead = &report["evidence"]["dead_code"]["data"]["_meta"]["type_aware"];
    assert_eq!(dead.is_object(), enabled);
    if symbol {
        assert_eq!(
            report["evidence"]["trace_export"]["data"]["semantic"].is_object(),
            enabled
        );
        assert_eq!(report["_meta"]["type_aware"].is_object(), enabled);
    }
    if enabled {
        assert_eq!(dead["executed"], true);
        assert_eq!(dead["selected_tsconfigs"], json!([project]));
        assert_eq!(dead["required_completeness"], policy);
        if symbol {
            assert_eq!(
                report["_meta"]["type_aware"]["required_completeness"],
                policy
            );
            assert_eq!(
                report["_meta"]["type_aware"]["selected_tsconfigs"],
                json!([project])
            );
        }
    }
}

#[test]
fn invalid_policy_environment_matches_dead_code() {
    let run = project(&json!({"enabled":false}));
    for symbol in [false, true] {
        let vars = [("FALLOW_TYPE_AWARE_REQUIRE", "bogus")];
        let control = cli(&run.root, &["dead-code"], &vars);
        assert_eq!(control["exit_code"], 2);
        let mut controls = bindings(
            &run.root,
            "analyze",
            json!({"kind":"dead-code"}),
            &json!({}),
            &vars,
        );
        controls.push(control);
        for (report, control) in inspect(&run.root, symbol, &json!({}), &vars)
            .iter()
            .zip(controls)
        {
            assert_eq!(report["exit_code"], 2);
            assert_eq!(report["message"], control["message"]);
        }
    }
}

#[test]
fn incomplete_evidence_follows_dead_code() {
    check_policy(None, "complete", 1);
    check_policy(None, "best-effort", 0);
}

#[test]
fn missing_companion_follows_dead_code() {
    check_policy(Some("missing-companion"), "complete", 2);
    check_policy(Some("missing-companion"), "best-effort", 0);
}

#[cfg(unix)]
#[test]
fn installed_companion_that_cannot_start_follows_dead_code() {
    use std::os::unix::fs::PermissionsExt;
    let install = tempfile::tempdir().unwrap();
    let path = install.path().join("broken-companion");
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    check_policy(path.to_str(), "complete", 2);
    check_policy(path.to_str(), "best-effort", 0);
}

fn check_verdict(report: &Value, control: &Value, code: i32, binary: Option<&str>) {
    assert_eq!(control["exit_code"], code, "{}", control["message"]);
    assert_eq!(report["exit_code"], code, "{}", report["message"]);
    for name in ["type-aware-fallback", "type-aware-require"] {
        assert_eq!(
            report["gate_outcomes"][name],
            control["gate_outcomes"][name]
        );
    }
    if code == 2 {
        assert!(report.get("gate_outcomes").is_none());
        assert!(
            report["message"]
                .as_str()
                .unwrap()
                .contains("Type-aware analysis failed")
        );
    } else if let Some(path) = binary {
        let section = &report["evidence"]["dead_code"];
        assert_eq!(section["status"], "unavailable");
        assert!(section["message"].as_str().unwrap().contains(path));
        assert!(section["data"]["unused_exports"].is_array());
    }
}

fn check_policy(binary: Option<&str>, policy: &str, code: i32) {
    let run = project(&json!({"enabled":true,"require":policy,"projects":["partial.json"]}));
    let mut vars = env().to_vec();
    if let Some(path) = binary {
        vars.push(("FALLOW_TYPE_AWARE_BIN", path));
    }
    let mut controls = bindings(
        &run.root,
        "analyze",
        json!({"kind":"dead-code","findings_gate":false}),
        &json!({}),
        &vars,
    );
    controls.push(cli(&run.root, &["dead-code", "--no-findings-gate"], &vars));
    for symbol in [false, true] {
        let reports = inspect(&run.root, symbol, &json!({}), &vars);
        assert_eq!(reports.len(), controls.len());
        for (report, control) in reports.iter().zip(&controls) {
            check_verdict(report, control, code, binary);
        }
        let target = if symbol {
            ["--symbol", "src/a.ts:compute"]
        } else {
            ["--file", "src/a.ts"]
        };
        if policy == "complete" {
            let advisory = cli(
                &run.root,
                &["inspect", target[0], target[1], "--report-only"],
                &vars,
            );
            assert_eq!(advisory["exit_code"], if binary.is_some() { 2 } else { 0 });
            if binary.is_none() {
                assert_eq!(
                    advisory["gate_outcomes"]["type-aware-require"],
                    json!({"status":"fail","enforced":false})
                );
            }
        } else if let Some(path) = binary {
            let human = surfaces::command(&crate::fallow_binary(), &vars)
                .current_dir(&run.root)
                .args([
                    "inspect", target[0], target[1], "--format", "human", "--quiet",
                ])
                .output()
                .unwrap();
            assert!(human.status.success());
            let text = String::from_utf8_lossy(&human.stdout);
            assert!(text.contains("type-aware refinement unavailable") && text.contains(path));
        }
    }
}

#[test]
fn enabled_analysis_uses_explicit_projects_and_policy() {
    let run = project(&json!({"enabled":false}));
    for (tool, params) in [
        ("analyze", json!({"kind":"dead-code"})),
        ("analyze", json!({"kind":"combined"})),
        ("analyze", json!({"kind":"health"})),
        ("audit", json!({"kind":"report","base":run.base})),
    ] {
        let settings = json!({"enabled":true,"projects":["alt.json"],"require":"complete"});
        for report in bindings(&run.root, tool, params.clone(), &settings, env()) {
            let meta = if params["kind"] == "combined" {
                &report["_meta"]["dead_code"]
            } else {
                &report["_meta"]
            };
            assert_eq!(
                meta["type_aware"]["selected_tsconfigs"],
                json!(["alt.json"]),
                "{params} {}",
                report["message"]
            );
            assert_eq!(meta["type_aware"]["required_completeness"], "complete");
        }
    }
}

#[test]
fn combined_selections_follow_the_cli_policy() {
    for (binary, policy) in [
        (None, "complete"),
        (None, "best-effort"),
        (Some("missing-companion"), "complete"),
        (Some("missing-companion"), "best-effort"),
    ] {
        let run = project(&json!({
            "enabled": true,
            "require": policy,
            "projects": ["partial.json"],
        }));
        let mut vars = env().to_vec();
        if let Some(path) = binary {
            vars.push(("FALLOW_TYPE_AWARE_BIN", path));
        }
        for selection in [
            &["health"][..],
            &["health", "duplication"][..],
            &["health", "dead-code"][..],
        ] {
            let selected = selection.join(",");
            let control = cli(
                &run.root,
                &["--only-analyses", &selected, "--no-findings-gate"],
                &vars,
            );
            let reports = bindings(
                &run.root,
                "analyze",
                json!({
                    "kind": "combined",
                    "only_analyses": selection,
                    "findings_gate": false,
                }),
                &json!({}),
                &vars,
            );
            for report in reports {
                assert_eq!(
                    report["exit_code"], control["exit_code"],
                    "{selection:?} {policy} {binary:?}: {report} vs {control}"
                );
                assert_eq!(
                    report["gate_outcomes"]["type-aware-require"],
                    control["gate_outcomes"]["type-aware-require"],
                    "{selection:?} {policy} {binary:?}: {report} vs {control}"
                );
                if control["exit_code"] != 2 {
                    let health_meta = &report["_meta"]["health"]["type_aware"];
                    assert!(
                        health_meta.is_object(),
                        "{selection:?} {policy} {binary:?}: missing _meta.health.type_aware in {report}"
                    );
                    assert_eq!(health_meta["required_completeness"], policy);
                    if binary.is_some() {
                        assert_eq!(health_meta["executed"], false);
                        assert!(
                            health_meta["warnings"]
                                .as_array()
                                .is_some_and(|warnings| !warnings.is_empty()),
                            "{health_meta}"
                        );
                    } else {
                        assert_eq!(health_meta["executed"], true);
                        assert_eq!(health_meta["selected_tsconfigs"], json!(["partial.json"]));
                    }
                }
            }
        }
    }
}

#[test]
fn combined_explicit_and_env_complete_policy_publishes_pass_gate() {
    let run = project(&json!({"enabled": false}));
    for (settings, extra_vars) in [
        (
            json!({"enabled": true, "projects": ["alt.json"], "require": "complete"}),
            &[][..],
        ),
        (
            json!({}),
            &[
                ("FALLOW_TYPE_AWARE", "1"),
                ("FALLOW_TYPE_AWARE_PROJECTS", "alt.json"),
                ("FALLOW_TYPE_AWARE_REQUIRE", "complete"),
            ][..],
        ),
    ] {
        let mut vars = env().to_vec();
        vars.extend_from_slice(extra_vars);
        for selection in [&["health"][..], &["health", "duplication"][..]] {
            let selected = selection.join(",");
            let control = cli_with_settings(
                &run.root,
                vec!["--only-analyses", &selected, "--no-findings-gate"],
                &settings,
                &vars,
            );
            assert_eq!(control["exit_code"], 0, "{selection:?}: {control}");
            assert_eq!(
                control["gate_outcomes"]["type-aware-require"]["status"], "pass",
                "{selection:?}: {control}"
            );
            for report in bindings(
                &run.root,
                "analyze",
                json!({
                    "kind": "combined",
                    "only_analyses": selection,
                    "findings_gate": false,
                }),
                &settings,
                &vars,
            ) {
                assert_eq!(report["exit_code"], control["exit_code"], "{report}");
                assert_eq!(
                    report["gate_outcomes"]["type-aware-require"],
                    control["gate_outcomes"]["type-aware-require"],
                    "{report} vs {control}"
                );
            }
        }
    }
}
