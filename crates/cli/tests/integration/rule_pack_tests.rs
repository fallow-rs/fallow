#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::process::Command;

use crate::common::{CommandOutput, fallow_bin, parse_json};

fn run_rule_pack(root: &std::path::Path, args: &[&str]) -> CommandOutput {
    crate::common::run_fallow_in_root("config rule-pack", root, args)
}

fn write_project(root: &std::path::Path) {
    std::fs::write(root.join("package.json"), "{\"name\":\"t\"}\n").expect("write package.json");
    std::fs::write(root.join(".fallowrc.json"), "{\n  \"rules\": {}\n}\n")
        .expect("write fallow config");
}

fn write_project_with_rule_pack(root: &std::path::Path) {
    write_project(root);
    std::fs::create_dir_all(root.join("rule-packs")).expect("create rule-packs dir");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
  "rules": {
    "policy-violation": "warn"
  },
  "rulePacks": ["rule-packs/team-policy.jsonc"]
}
"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("rule-packs/team-policy.jsonc"),
        r#"{
  "version": 1,
  "name": "team-policy",
  "description": "Repository policy guardrails",
  "rules": [
    {
      "id": "no-moment",
      "kind": "banned-import",
      "specifiers": ["moment"],
      "severity": "error",
      "message": "Use date-fns."
    },
    {
      "id": "no-network",
      "kind": "banned-effect",
      "effects": ["network"],
      "files": ["src/domain/**"]
    }
  ]
}
"#,
    )
    .expect("write rule pack");
}

fn write_policy_test_project(root: &std::path::Path, banned_specifier: &str) {
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::create_dir_all(root.join("packs")).expect("create packs dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "t",
  "main": "src/index.ts"
}
"#,
    )
    .expect("write package.json");
    std::fs::write(root.join(".fallowrc.json"), "{\n  \"rules\": {}\n}\n")
        .expect("write fallow config");
    std::fs::write(
        root.join("src/index.ts"),
        "import value from 'moment';\nconsole.log(value);\n",
    )
    .expect("write source");
    std::fs::write(
        root.join("packs/p.jsonc"),
        format!(
            r#"{{
  "version": 1,
  "name": "team-policy",
  "rules": [
    {{
      "id": "no-import",
      "kind": "banned-import",
      "specifiers": ["{banned_specifier}"]
    }}
  ]
}}
"#
        ),
    )
    .expect("write rule pack");
}

#[test]
fn rule_pack_schema_matches_legacy_top_level_command() {
    let dir = tempfile::tempdir().expect("create temp dir");
    std::fs::write(dir.path().join("package.json"), "{\"name\":\"t\"}\n")
        .expect("write package.json");

    let new = run_rule_pack(dir.path(), &["schema"]);
    let old = Command::new(fallow_bin())
        .arg("--root")
        .arg(dir.path())
        .args(["schema", "rule-pack"])
        .output()
        .expect("run legacy schema command");

    assert_eq!(new.code, 0, "stderr: {}", new.stderr);
    assert_eq!(new.stdout, String::from_utf8_lossy(&old.stdout));
    let schema = parse_json(&new);
    assert!(
        schema
            .get("properties")
            .and_then(|properties| properties.get("rules"))
            .is_some()
    );
}

#[test]
fn rule_pack_init_creates_pack_and_updates_json_config() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());

    let output = run_rule_pack(dir.path(), &["init"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(dir.path().join("rule-packs/team-policy.jsonc").exists());
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join(".fallowrc.json")).unwrap())
            .expect("parse config");
    assert_eq!(
        config["rulePacks"],
        serde_json::json!(["rule-packs/team-policy.jsonc"])
    );
}

/// The config loader reads `rulePacks` relative to the config directory, so
/// the entry for a pack of a package holds the path of the package.
#[test]
fn rule_pack_init_in_a_package_writes_an_entry_that_the_repository_config_loads() {
    let repo = tempfile::tempdir().expect("create repo dir");
    std::fs::create_dir(repo.path().join(".git")).expect("create .git");
    write_project(repo.path());
    let app = repo.path().join("packages/app");
    std::fs::create_dir_all(&app).expect("create package dir");
    std::fs::write(app.join("package.json"), "{\"name\":\"app\"}\n").expect("write package.json");

    let output = run_rule_pack(&app, &["init"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let pack = std::fs::read_to_string(app.join("rule-packs/team-policy.jsonc")).expect("pack");
    assert!(pack.contains("\"packages/app/scripts/**\""), "{pack}");
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(repo.path().join(".fallowrc.json")).unwrap())
            .expect("parse config");
    assert_eq!(
        config["rulePacks"],
        serde_json::json!(["packages/app/rule-packs/team-policy.jsonc"])
    );
    for root in [repo.path(), app.as_path()] {
        let output = run_rule_pack(root, &["list"]);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    }
}

#[test]
fn rule_pack_init_refuses_to_overwrite_existing_pack() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());
    let first = run_rule_pack(dir.path(), &["init"]);
    assert_eq!(first.code, 0, "stderr: {}", first.stderr);

    let pack = dir.path().join("rule-packs/team-policy.jsonc");
    std::fs::write(&pack, "sentinel").expect("write sentinel");
    let second = run_rule_pack(dir.path(), &["init"]);

    assert_eq!(second.code, 2);
    assert!(second.stderr.contains("already exists"));
    assert_eq!(std::fs::read_to_string(pack).unwrap(), "sentinel");
}

/// A pack directory that links out of the project gives the same refusal
/// whether the target file exists or not.
#[cfg(unix)]
#[test]
fn rule_pack_init_refuses_a_link_out_of_the_project_before_the_exists_check() {
    let mut stderrs = Vec::new();
    for target_exists in [true, false] {
        let dir = tempfile::tempdir().expect("create temp dir");
        let outside = tempfile::tempdir().expect("create outside dir");
        write_project(dir.path());
        if target_exists {
            std::fs::write(outside.path().join("team-policy.jsonc"), "{}").expect("write file");
        }
        std::os::unix::fs::symlink(outside.path(), dir.path().join("rule-packs"))
            .expect("link pack dir");

        let output = run_rule_pack(dir.path(), &["init"]);

        assert_eq!(output.code, 2, "stderr: {}", output.stderr);
        assert!(
            !output.stderr.contains("already exists"),
            "{}",
            output.stderr
        );
        stderrs.push(output.stderr);
    }
    assert_eq!(stderrs[0], stderrs[1]);
}

#[test]
fn rule_pack_init_unknown_template_lists_available_templates() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());

    let output = run_rule_pack(dir.path(), &["init", "--template", "nope"]);

    assert_eq!(output.code, 2);
    assert!(output.stderr.contains("unknown rule-pack template"));
    assert!(output.stderr.contains("ai-safe-repo"));
}

#[test]
fn rule_pack_init_no_config_leaves_config_unchanged() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());
    let config_path = dir.path().join(".fallowrc.json");
    let before = std::fs::read_to_string(&config_path).expect("read config");

    let output = run_rule_pack(dir.path(), &["init", "--no-config"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert_eq!(
        std::fs::read_to_string(config_path).expect("read config"),
        before
    );
    assert!(output.stdout.contains("\"rulePacks\""));
}

#[test]
fn rule_pack_init_json_output_reports_config_update() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());

    let output = run_rule_pack(dir.path(), &["init", "--format", "json"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["kind"], "rule-pack-init");
    assert_eq!(json["pack_path"], "rule-packs/team-policy.jsonc");
    assert_eq!(json["template"], "starter");
    assert_eq!(json["config_updated"], true);
    assert_eq!(json["config_path"], ".fallowrc.json");
}

#[test]
fn rule_pack_list_json_reports_loaded_packs() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project_with_rule_pack(dir.path());

    let output = run_rule_pack(dir.path(), &["list", "--format", "json"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["kind"], "rule-pack-list");
    assert_eq!(json["packs"][0]["name"], "team-policy");
    assert_eq!(json["packs"][0]["source"], "rule-packs/team-policy.jsonc");
    assert_eq!(
        json["packs"][0]["description"],
        "Repository policy guardrails"
    );
    assert_eq!(json["packs"][0]["rules"][0]["id"], "no-moment");
    assert_eq!(json["packs"][0]["rules"][0]["kind"], "banned-import");
    assert_eq!(json["packs"][0]["rules"][0]["severity"], "error");
    assert_eq!(
        json["packs"][0]["rules"][0]["patterns"],
        serde_json::json!(["moment"])
    );
    assert_eq!(json["packs"][0]["rules"][1]["id"], "no-network");
    assert_eq!(json["packs"][0]["rules"][1]["kind"], "banned-effect");
    assert_eq!(json["packs"][0]["rules"][1]["severity"], "warn");
    assert_eq!(
        json["packs"][0]["rules"][1]["patterns"],
        serde_json::json!(["network"])
    );
    assert_eq!(
        json["packs"][0]["rules"][1]["files"],
        serde_json::json!(["src/domain/**"])
    );
}

#[test]
fn rule_pack_list_empty_human_points_to_init() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());

    let output = run_rule_pack(dir.path(), &["list"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(output.stdout.contains("No rule packs configured."));
    assert!(output.stdout.contains("fallow config rule-pack init"));
}

#[test]
fn rule_pack_test_explicit_pack_reports_policy_findings() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_policy_test_project(dir.path(), "moment");

    let output = run_rule_pack(dir.path(), &["test", "packs/p.jsonc", "--format", "json"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    assert_eq!(json["kind"], "rule-pack-test");
    assert_eq!(json["packs"], serde_json::json!(["team-policy"]));
    assert_eq!(json["forced_severity"], false);
    assert_eq!(json["rules"][0]["pack"], "team-policy");
    assert_eq!(json["rules"][0]["rule_id"], "no-import");
    assert_eq!(json["rules"][0]["kind"], "banned-import");
    assert_eq!(json["rules"][0]["findings"], 1);
    assert_eq!(json["findings"][0]["rule_id"], "no-import");
}

#[test]
fn rule_pack_test_lists_zero_finding_rules() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_policy_test_project(dir.path(), "lodash");

    let output = run_rule_pack(dir.path(), &["test", "packs/p.jsonc", "--format", "json"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    assert_eq!(json["rules"][0]["findings"], 0);
    assert_eq!(json["findings"], serde_json::json!([]));
}

#[test]
fn rule_pack_test_without_pack_requires_configured_packs() {
    let dir = tempfile::tempdir().expect("create temp dir");
    write_project(dir.path());

    let output = run_rule_pack(dir.path(), &["test"]);

    assert_eq!(output.code, 2);
    assert!(output.stderr.contains(
        "no rule packs configured; pass a pack path or run: fallow config rule-pack init"
    ));
}

#[test]
fn rule_pack_test_traces_the_local_name_of_an_aliased_require() {
    let output = crate::common::run_fallow(
        "config rule-pack",
        "policy-node-bindings",
        &["test", "packs/no-shell.jsonc", "--format", "json"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    let mut matched: Vec<(String, u64, String)> = json["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .map(|finding| {
            (
                finding["path"].as_str().unwrap_or_default().to_string(),
                finding["line"].as_u64().unwrap_or_default(),
                finding["matched"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    matched.sort();
    assert_eq!(
        matched,
        [
            (
                "src/aliased-require.ts".to_string(),
                4,
                "shell: run".to_string()
            ),
            (
                "src/shadowed-import.ts".to_string(),
                27,
                "shell: run".to_string()
            ),
            (
                "src/shadowed-import.ts".to_string(),
                28,
                "shell: cp.exec".to_string()
            ),
            (
                "src/shadowed-wrapped.ts".to_string(),
                20,
                "shell: run".to_string()
            ),
            ("src/split.vue".to_string(), 5, "shell: run".to_string()),
        ],
        "only a callee that the require() or import binding reaches is a shell call; \
         a parameter, a catch parameter or an inner const with the import name hides the import, \
         also behind a comment, a type assertion or in another script block"
    );
}

#[test]
fn rule_pack_banned_call_skips_a_constructor_that_hides_an_import() {
    let output = crate::common::run_fallow(
        "config rule-pack",
        "policy-node-bindings",
        &["test", "packs/no-worker.jsonc", "--format", "json"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_analysis(&output);
    let matched: Vec<(String, u64, String)> = json["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .map(|finding| {
            (
                finding["path"].as_str().unwrap_or_default().to_string(),
                finding["line"].as_u64().unwrap_or_default(),
                finding["matched"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        matched,
        [(
            "src/shadowed-wrapped.ts".to_string(),
            21,
            "new W".to_string()
        )],
        "a parameter with the name of the Worker import is not the import"
    );
}

#[cfg(unix)]
#[test]
fn rule_pack_init_does_not_create_a_pack_through_a_dangling_link() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let outside = tempfile::tempdir().expect("create outside dir");
    write_project(dir.path());
    std::fs::create_dir(dir.path().join("rule-packs")).expect("create rule-packs dir");
    let planted = outside.path().join("pack.jsonc");
    std::os::unix::fs::symlink(&planted, dir.path().join("rule-packs/team-policy.jsonc"))
        .expect("symlink");

    let output = run_rule_pack(dir.path(), &["init"]);

    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    assert!(!planted.exists());
}

#[cfg(unix)]
#[test]
fn rule_pack_init_does_not_edit_a_linked_config_outside_the_project() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let outside = tempfile::tempdir().expect("create outside dir");
    std::fs::write(dir.path().join("package.json"), "{\"name\":\"t\"}\n")
        .expect("write package.json");
    let target = outside.path().join("shared.json");
    let original = "{\n  \"rules\": {}\n}\n";
    std::fs::write(&target, original).expect("write outside config");
    std::os::unix::fs::symlink(&target, dir.path().join(".fallowrc.json")).expect("symlink");

    run_rule_pack(dir.path(), &["init"]);

    assert_eq!(std::fs::read_to_string(&target).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn rule_pack_init_does_not_edit_a_linked_repo_config_above_the_root() {
    let repo = tempfile::tempdir().expect("create repo dir");
    let outside = tempfile::tempdir().expect("create outside dir");
    std::fs::create_dir(repo.path().join(".git")).expect("create .git");
    let project = repo.path().join("packages/app");
    std::fs::create_dir_all(&project).expect("create project dir");
    std::fs::write(project.join("package.json"), "{\"name\":\"app\"}\n")
        .expect("write package.json");
    let target = outside.path().join("shared.json");
    let original = "{\n  \"rules\": {}\n}\n";
    std::fs::write(&target, original).expect("write outside config");
    std::os::unix::fs::symlink(&target, repo.path().join(".fallowrc.json")).expect("symlink");

    run_rule_pack(&project, &["init"]);

    assert_eq!(std::fs::read_to_string(&target).unwrap(), original);
}

/// An absolute `--config` that names a linked config file inside the project
/// gets the same check as a relative one.
#[cfg(unix)]
#[test]
fn rule_pack_init_does_not_edit_a_linked_config_named_by_an_absolute_path() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let outside = tempfile::tempdir().expect("create outside dir");
    std::fs::write(dir.path().join("package.json"), "{\"name\":\"t\"}\n")
        .expect("write package.json");
    let target = outside.path().join("shared.json");
    let original = "{\n  \"rules\": {}\n}\n";
    std::fs::write(&target, original).expect("write outside config");
    let link = dir.path().join(".fallowrc.json");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");

    let mut cmd = crate::common::fallow_command();
    cmd.args(["config", "rule-pack"])
        .arg("--root")
        .arg(dir.path())
        .arg("--config")
        .arg(&link)
        .arg("init");
    let output = CommandOutput::from_process(cmd.output().expect("run fallow"));

    // The pack is written and the config edit falls back to the manual
    // snippet, as for a relative `--config`.
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        output.stdout.contains("Could not update ")
            && output.stdout.contains(
                ".fallowrc.json is a symlink that dangles or resolves outside the project root"
            ),
        "stdout: {}",
        output.stdout
    );
    assert!(
        output.stdout.contains("\"rulePacks\""),
        "stdout: {}",
        output.stdout
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), original);
}

/// An absolute `--config` outside the project is the choice of the caller,
/// so it is still edited.
#[test]
fn rule_pack_init_edits_an_absolute_config_outside_the_project() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let outside = tempfile::tempdir().expect("create outside dir");
    std::fs::write(dir.path().join("package.json"), "{\"name\":\"t\"}\n")
        .expect("write package.json");
    let config = outside.path().join("shared.json");
    std::fs::write(&config, "{\n  \"rules\": {}\n}\n").expect("write outside config");

    let mut cmd = crate::common::fallow_command();
    cmd.args(["config", "rule-pack"])
        .arg("--root")
        .arg(dir.path())
        .arg("--config")
        .arg(&config)
        .arg("init");
    let output = cmd.output().expect("run fallow");

    assert!(output.status.success(), "{output:?}");
    assert!(
        std::fs::read_to_string(&config)
            .unwrap()
            .contains("rulePacks")
    );
}

/// A package run warns when only the package has source files for the globs.
/// Files that no analysis reads do not count, and `**` inside a name is not a
/// path separator.
#[test]
fn a_package_run_warns_about_globs_relative_to_the_package() {
    for (glob, ignore, warns) in [
        ("src/foo**", "", false),
        ("src/foo**", "/src/", true),
        ("src/**", "", false),
        ("src/**", "/src/", true),
    ] {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        let app = root.join("packages/app");
        for folder in [&root.join(".git"), &root.join("src"), &app.join("src")] {
            std::fs::create_dir_all(folder).expect("create folder");
        }
        let pack = format!(
            r#"{{"version":1,"name":"team","rules":[
                {{"id":"app","kind":"banned-import","specifiers":["fs"],"files":["{glob}"]}}]}}"#
        );
        for (path, text) in [
            (".gitignore", ignore),
            (".fallowrc.json", r#"{"rulePacks":["pack.json"]}"#),
            ("pack.json", &pack),
            ("src/foobar.ts", "export const a = 1;\n"),
            ("packages/app/package.json", r#"{"name":"app"}"#),
            ("packages/app/src/foobar.ts", "export const b = 1;\n"),
        ] {
            std::fs::write(root.join(path), text).expect("write fixture");
        }
        let output = crate::common::run_fallow_raw_with_env(
            &[
                "architecture",
                "--root",
                app.to_str().expect("UTF-8 path"),
                "--format",
                "json",
                "--quiet",
            ],
            &[("RUST_LOG", "warn")],
        );
        assert_eq!(
            output.stderr.contains("match only relative to"),
            warns,
            "{glob} with .gitignore {ignore:?}: {}",
            output.stderr
        );
    }
}

/// The globs of a rule pack are relative to the config directory. A rule that
/// scopes one package reports the same import from either root, and a rule for
/// another package reports nothing.
#[test]
fn a_rule_pack_scope_gives_the_same_findings_from_the_package_root() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    let app = root.join("packages/app");
    std::fs::create_dir(root.join(".git")).expect("create .git");
    std::fs::create_dir_all(app.join("src")).expect("create src dir");
    for (path, text) in [
        (
            "package.json",
            r#"{"name":"repo","private":true,"workspaces":["packages/*"]}"#,
        ),
        (".fallowrc.json", r#"{"rulePacks":["pack.json"]}"#),
        (
            "pack.json",
            r#"{"version":1,"name":"team","rules":[
                {"id":"app","kind":"banned-import","specifiers":["fs"],"files":["packages/app/src/**"]},
                {"id":"other","kind":"banned-import","specifiers":["fs"],"files":["packages/other/**"]},
                {"id":"excluded","kind":"banned-import","specifiers":["fs"],"exclude":["packages/app/src/**"]}
            ]}"#,
        ),
        (
            "packages/app/package.json",
            r#"{"name":"app","main":"src/index.ts"}"#,
        ),
        (
            "packages/app/src/index.ts",
            "import fs from \"fs\";\nconsole.log(fs);\n",
        ),
    ] {
        std::fs::write(root.join(path), text).expect("write fixture");
    }

    for (analysis_root, path) in [(&root, "packages/app/src/index.ts"), (&app, "src/index.ts")] {
        let output = crate::common::run_fallow_in_root(
            "architecture",
            analysis_root,
            &[
                "--only-rules",
                "policy-violation",
                "--format",
                "json",
                "--quiet",
            ],
        );
        let json = parse_json(&output);
        let findings: Vec<(&str, &str)> = json["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .map(|finding| {
                (
                    finding["details"]["rule_id"].as_str().unwrap_or_default(),
                    finding["details"]["path"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(findings, [("app", path)], "{json}");
    }
}

#[test]
fn a_package_run_warns_about_exceptions_relative_to_the_package() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    let app = root.join("packages/app");
    for folder in [&root.join(".git"), &app.join("src/gen")] {
        std::fs::create_dir_all(folder).expect("create folder");
    }
    for (path, text) in [
        (".fallowrc.json", r#"{"rulePacks":["pack.json"]}"#),
        (
            "packages/app/package.json",
            r#"{"name":"app","main":"src/gen/a.ts"}"#,
        ),
        (
            "packages/app/src/gen/a.ts",
            "import fs from \"fs\";\nconsole.log(fs);\n",
        ),
    ] {
        std::fs::write(root.join(path), text).expect("write fixture");
    }

    for (rule_json, field, expected_code, warns) in [
        (
            r#"{"id":"ban","kind":"banned-import","specifiers":["fs"],"severity":"error","exclude":["src/gen/**"]}"#,
            "exclude",
            1,
            true,
        ),
        (
            r#"{"id":"ban","kind":"banned-import","specifiers":["fs"],"severity":"error","exclude":["**/*.test.ts","src/gen/**"]}"#,
            "exclude",
            1,
            true,
        ),
        (
            r#"{"id":"ban","kind":"banned-import","specifiers":["fs"],"severity":"error","exclude":["packages/app/src/gen/**"]}"#,
            "exclude",
            0,
            false,
        ),
        (
            r#"{"id":"ban","kind":"banned-import","specifiers":["fs"],"severity":"error","exclude":["**/gen/**"]}"#,
            "exclude",
            0,
            false,
        ),
        (
            r#"{"id":"ban","kind":"banned-import","specifiers":["fs"],"severity":"error","exclude":["packages/other/**"]}"#,
            "exclude",
            1,
            false,
        ),
        (
            r#"{"id":"proof","kind":"gdp-proof-producer","allowedFiles":["src/gen/**"]}"#,
            "allowedFiles",
            0,
            true,
        ),
        (
            r#"{"id":"proof","kind":"gdp-proof-producer","allowedFiles":["packages/app/src/gen/**"]}"#,
            "allowedFiles",
            0,
            false,
        ),
    ] {
        let pack = format!(r#"{{"version":1,"name":"team","rules":[{rule_json}]}}"#);
        std::fs::write(root.join("pack.json"), &pack).expect("write pack");
        let output = crate::common::run_fallow_raw_with_env(
            &[
                "architecture",
                "--root",
                app.to_str().expect("UTF-8 path"),
                "--format",
                "json",
                "--quiet",
            ],
            &[("RUST_LOG", "warn")],
        );
        assert_eq!(
            output.code, expected_code,
            "{rule_json}: stderr={}",
            output.stderr
        );
        let hint = format!("`{field}` globs that match only relative to");
        assert_eq!(
            output.stderr.contains(&hint),
            warns,
            "{rule_json}: stderr={}",
            output.stderr
        );
    }
}
