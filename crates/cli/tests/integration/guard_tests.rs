#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests keep fixture setup concise"
)]

use crate::common::{CommandOutput, parse_json, run_fallow_in_root};

fn run_guard(root: &std::path::Path, args: &[&str]) -> CommandOutput {
    run_fallow_in_root("guard", root, args)
}

fn write_base_project(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("src/app")).expect("create app dir");
    std::fs::create_dir_all(root.join("src/domain")).expect("create domain dir");
    std::fs::create_dir_all(root.join("src/shared")).expect("create shared dir");
    std::fs::write(root.join("package.json"), "{\"name\":\"guard-fixture\"}\n")
        .expect("write package json");
    std::fs::write(root.join("src/domain/user.ts"), "export const user = 1;\n")
        .expect("write source");
}

fn write_guard_project(root: &std::path::Path) {
    write_base_project(root);
    std::fs::create_dir_all(root.join("rule-packs")).expect("create rule pack dir");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
  "rules": {
    "boundary-violation": "error",
    "policy-violation": "warn"
  },
  "boundaries": {
    "zones": [
      { "name": "domain", "patterns": ["src/domain/**"] },
      { "name": "app", "patterns": ["src/app/**"] },
      { "name": "shared", "patterns": ["src/shared/**"] }
    ],
    "rules": [
      { "from": "domain", "allow": ["shared"], "allowTypeOnly": ["shared"] }
    ],
    "calls": {
      "forbidden": [
        { "from": "domain", "callee": "child_process.*" }
      ]
    }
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
  "rules": [
    {
      "id": "pure-domain",
      "kind": "banned-effect",
      "effects": ["network"],
      "zones": ["domain"],
      "severity": "error",
      "message": "Domain code must inject network access through ports."
    }
  ]
}
"#,
    )
    .expect("write rule pack");
}

#[test]
fn guard_json_reports_zone_boundary_and_policy_rules() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    let output = run_guard(
        dir.path(),
        &["src/domain/user.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let file = &json["files"][0];
    assert_eq!(json["kind"], "guard");
    assert_eq!(file["path"], "src/domain/user.ts");
    assert_eq!(file["zone"]["name"], "domain");
    assert_eq!(
        file["boundary"]["allowed_zones"],
        serde_json::json!(["domain", "shared"])
    );
    assert_eq!(
        file["boundary"]["forbidden_calls"],
        serde_json::json!(["child_process.*"])
    );
    assert_eq!(file["policy_rules"][0]["rule_id"], "pure-domain");
    assert_eq!(
        file["policy_rules"][0]["suppress_token"],
        "policy-violation:team-policy/pure-domain"
    );
}

#[test]
fn guard_json_honors_zone_scoped_policy_rules() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    let output = run_guard(
        dir.path(),
        &["src/app/page.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let file = &json["files"][0];
    assert_eq!(file["zone"]["name"], "app");
    assert_eq!(file["policy_rules"], serde_json::json!([]));
}

#[test]
fn guard_json_reports_nonexistent_target_without_failing() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    let output = run_guard(
        dir.path(),
        &["src/domain/new-file.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["files"][0]["exists"], false);
    assert_eq!(json["files"][0]["path"], "src/domain/new-file.ts");
}

#[test]
fn guard_rejects_path_outside_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    let output = run_guard(
        dir.path(),
        &["../outside.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 2);
    let json = parse_json(&output);
    assert_eq!(json["error"], true);
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|message| message.contains("outside project root"))
    );
}

#[test]
fn guard_human_reports_zone_and_suppress_hint() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    let output = run_guard(dir.path(), &["src/domain/user.ts", "--quiet"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(output.stdout.contains("src/domain/user.ts (zone: domain)"));
    assert!(output.stdout.contains("policy rules:"));
    assert!(
        output
            .stdout
            .contains("fallow-ignore-next-line policy-violation:team-policy/pure-domain")
    );
}

fn write_required_coverage_project(root: &std::path::Path) {
    write_base_project(root);
    std::fs::create_dir_all(root.join("src/generated")).expect("create generated dir");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
  "boundaries": {
    "zones": [
      { "name": "domain", "patterns": ["src/domain/**"] }
    ],
    "coverage": {
      "requireAllFiles": true,
      "allowUnmatched": ["src/generated/**"]
    }
  }
}
"#,
    )
    .expect("write config");
}

#[test]
fn guard_human_states_coverage_requirement_for_unzoned_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_required_coverage_project(dir.path());

    let required = run_guard(dir.path(), &["src/app/page.ts", "--quiet"]);

    assert_eq!(required.code, 0, "stderr: {}", required.stderr);
    assert!(
        required.stdout.contains("requireAllFiles")
            && required.stdout.contains("boundary-coverage"),
        "human output must state the coverage requirement: {}",
        required.stdout
    );
    assert!(
        !required.stdout.contains("unrestricted for boundary checks"),
        "the unrestricted note must not claim to cover the coverage check: {}",
        required.stdout
    );

    let exempt = run_guard(dir.path(), &["src/generated/client.ts", "--quiet"]);

    assert_eq!(exempt.code, 0, "stderr: {}", exempt.stderr);
    assert!(
        !exempt.stdout.contains("requireAllFiles"),
        "allowUnmatched paths must not state a coverage requirement: {}",
        exempt.stdout
    );
}

#[test]
fn guard_json_reports_unrestricted_when_no_boundaries_or_packs_configured() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_base_project(dir.path());
    std::fs::write(dir.path().join(".fallowrc.json"), "{}\n").expect("write config");

    let output = run_guard(
        dir.path(),
        &["src/domain/user.ts", "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let file = &json["files"][0];
    assert_eq!(file["boundary"]["unrestricted"], true);
    assert!(
        file["notes"]
            .as_array()
            .is_some_and(|notes| !notes.is_empty())
    );
}

#[cfg(unix)]
#[test]
fn guard_accepts_symlinked_root_alias_for_existing_and_future_targets() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("tempdir");
    let project = outer.path().join("project");
    let alias = outer.path().join("project-link");
    write_guard_project(&project);
    symlink(&project, &alias).expect("symlink root alias");

    let existing = alias.join("src/domain/user.ts");
    let future = alias.join("src/domain/new/z.ts");
    let existing_arg = existing.to_string_lossy().into_owned();
    let future_arg = future.to_string_lossy().into_owned();

    let output = run_guard(
        &project,
        &[&existing_arg, &future_arg, "--format", "json", "--quiet"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_json(&output);
    let files = json["files"].as_array().expect("files array");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["path"], "src/domain/user.ts");
    assert_eq!(files[0]["exists"], true);
    assert_eq!(files[0]["zone"]["name"], "domain");
    assert_eq!(files[1]["path"], "src/domain/new/z.ts");
    assert_eq!(files[1]["exists"], false);
    assert_eq!(files[1]["zone"]["name"], "domain");
}

#[cfg(unix)]
#[test]
fn guard_rejects_outward_symlinks_and_parent_traversal() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("tempdir");
    let project = outer.path().join("project");
    let outside = outer.path().join("outside");
    write_guard_project(&project);
    std::fs::create_dir_all(outside.join("src")).expect("create outside dir");
    std::fs::write(outside.join("src/a.ts"), "export const a = 1;\n").expect("write outside file");

    symlink(outside.join("src"), project.join("away")).expect("symlink outward dir");
    symlink(outside.join("src/a.ts"), project.join("src/ext.ts")).expect("symlink outward file");
    symlink(
        outside.join("src/missing.ts"),
        project.join("src/dangling.ts"),
    )
    .expect("symlink dangling");

    let physical_project = std::fs::canonicalize(&project).expect("canonicalize project");
    let abs_outward_dir = physical_project
        .join("away/a.ts")
        .to_string_lossy()
        .into_owned();

    for target in [
        "away/a.ts",
        "away/new.ts",
        "src/ext.ts",
        "src/dangling.ts",
        "../outside/src/a.ts",
        abs_outward_dir.as_str(),
    ] {
        let output = run_guard(&project, &[target, "--format", "json", "--quiet"]);
        assert_eq!(
            output.code, 2,
            "target `{target}` should be rejected, got stdout: {}, stderr: {}",
            output.stdout, output.stderr
        );
        let json = parse_json(&output);
        assert_eq!(json["error"], true, "target `{target}` json: {json}");
        assert!(
            json["message"]
                .as_str()
                .is_some_and(|message| message.contains("outside project root")),
            "target `{target}` message: {:?}",
            json["message"]
        );
    }
}

#[test]
fn threads_flag_rejects_excessive_values_and_accepts_bounded_ones() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_guard_project(dir.path());

    for excessive in ["257", "999999"] {
        let json_out = run_guard(
            dir.path(),
            &[
                "src/domain/user.ts",
                "--threads",
                excessive,
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(json_out.code, 2, "json stderr: {}", json_out.stderr);
        let json = parse_json(&json_out);
        assert_eq!(json["error"], true);
        assert_eq!(json["code"], "FALLOW_INVALID_CLI_ARGUMENTS");
        assert!(
            json["message"]
                .as_str()
                .is_some_and(|message| message.contains("256")),
            "json message: {:?}",
            json["message"]
        );

        let human_out = run_guard(
            dir.path(),
            &["src/domain/user.ts", "--threads", excessive, "--quiet"],
        );
        assert_eq!(human_out.code, 2);
        assert!(
            human_out.stderr.contains("256"),
            "human stderr: {}",
            human_out.stderr
        );
    }

    for valid in ["0", "1"] {
        let output = run_guard(
            dir.path(),
            &[
                "src/domain/user.ts",
                "--threads",
                valid,
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(
            output.code, 0,
            "--threads {valid} failed: stdout={}, stderr={}",
            output.stdout, output.stderr
        );
    }
}
