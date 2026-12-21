#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;

use crate::common::{git, parse_json, run_fallow, run_fallow_in_root};
use tempfile::TempDir;

/// Find the per-file entry for `path` in the inventory JSON.
fn file_entry<'a>(json: &'a serde_json::Value, path: &str) -> &'a serde_json::Value {
    json["files"]
        .as_array()
        .expect("files array")
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("no inventory entry for {path}: {json}"))
}

#[test]
fn json_envelope_has_kind_and_schema_version() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(out.code, 0, "read-only inventory always exits 0");
    let json = parse_json(&out);
    assert_eq!(json["kind"], "suppression-inventory");
    assert_eq!(json["schema_version"], 1);
}

#[test]
fn line_level_marker_reports_line_kind_and_reason() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache", "--format", "json", "--quiet"],
    );
    let json = parse_json(&out);

    let reasoned = file_entry(&json, "src/reasoned.ts");
    let entries = reasoned["suppressions"].as_array().expect("suppressions");
    assert_eq!(entries[0]["line"], 1);
    assert_eq!(entries[0]["kind"], "unused-export");
    assert_eq!(entries[0]["level"], "line");
    assert_eq!(entries[0]["origin"], "comment");
    assert_eq!(entries[0]["reason"], "public compatibility export");
    assert_eq!(entries[0]["reason_present"], true);
    // The second marker sits on line 3 and carries no reason.
    assert_eq!(entries[1]["line"], 3);
    assert!(entries[1]["reason"].is_null());
    assert_eq!(entries[1]["reason_present"], false);
}

#[test]
fn file_level_blanket_marker_reports_file_level_and_null_kind() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache", "--format", "json", "--quiet"],
    );
    let json = parse_json(&out);

    let blanket = file_entry(&json, "src/blanket.ts");
    let entry = &blanket["suppressions"][0];
    assert_eq!(entry["line"], 2, "file-level marker sits on line 2");
    assert!(
        entry["kind"].is_null(),
        "blanket marker keeps JSON kind null"
    );
    assert_eq!(entry["level"], "file");
    assert_eq!(entry["reason_present"], false);
}

#[test]
fn summary_counts_totals_reasons_stale_and_by_kind() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache", "--format", "json", "--quiet"],
    );
    let json = parse_json(&out);

    let summary = &json["summary"];
    assert_eq!(summary["total"], 4);
    assert_eq!(summary["files"], 3);
    assert_eq!(summary["without_reason"], 3);
    // src/stale.ts suppresses unused-export on an export that IS used, so the
    // stale-suppression detector reports it and the inventory join counts it.
    assert_eq!(summary["stale"], 1);

    let by_kind = summary["by_kind"].as_array().expect("by_kind array");
    assert_eq!(by_kind[0]["kind"], "unused-export");
    assert_eq!(by_kind[0]["count"], 3);
    assert!(
        by_kind[1]["kind"].is_null(),
        "blanket bucket keeps null kind"
    );
    assert_eq!(by_kind[1]["count"], 1);
}

#[test]
fn file_scope_limits_inventory_to_selected_file() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &[
            "--no-cache",
            "--format",
            "json",
            "--quiet",
            "--file",
            "src/reasoned.ts",
        ],
    );
    assert_eq!(out.code, 0);
    let json = parse_json(&out);

    assert_eq!(json["summary"]["total"], 2);
    assert_eq!(json["summary"]["files"], 1);
    assert_eq!(json["files"][0]["path"], "src/reasoned.ts");
}

#[test]
fn human_output_renders_inventory_and_totals() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache"],
    );
    assert_eq!(out.code, 0);
    assert!(
        out.stdout.contains("Suppression inventory (4)"),
        "stdout should carry the inventory header: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("blanket") && out.stdout.contains("(file-wide)"),
        "blanket file-level marker should render as such: {}",
        out.stdout
    );
    assert!(
        out.stdout.contains("Totals by kind"),
        "stdout should carry the totals section: {}",
        out.stdout
    );
    assert!(
        out.stderr.contains("4 suppressions in 3 files") && out.stderr.contains("1 stale"),
        "stderr should carry the summary line: {}",
        out.stderr
    );
}

#[test]
fn quiet_suppresses_human_summary_line() {
    let out = run_fallow(
        "project suppressions",
        "suppression-inventory",
        &["--no-cache", "--quiet"],
    );
    assert_eq!(out.code, 0);
    assert!(
        !out.stderr.contains("suppressions in"),
        "--quiet suppresses the stderr summary: {}",
        out.stderr
    );
}

#[test]
fn workspace_scope_limits_inventory_to_selected_package() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"ws-root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    for pkg in ["pkg-a", "pkg-b"] {
        let pkg_dir = root.join("packages").join(pkg).join("src");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(
            root.join("packages").join(pkg).join("package.json"),
            format!(r#"{{"name":"{pkg}","main":"src/index.ts"}}"#),
        )
        .unwrap();
        fs::write(
            pkg_dir.join("index.ts"),
            "// fallow-ignore-next-line unused-export\nexport const kept = 1;\n",
        )
        .unwrap();
    }

    let out = run_fallow_in_root(
        "project suppressions",
        root,
        &[
            "--no-cache",
            "--format",
            "json",
            "--quiet",
            "--workspace",
            "pkg-a",
        ],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out);

    let files = json["files"].as_array().expect("files array");
    assert_eq!(files.len(), 1, "only pkg-a should remain: {json}");
    let path = files[0]["path"].as_str().unwrap();
    assert!(
        path.starts_with("packages/pkg-a/"),
        "workspace-scoped path should be in packages/pkg-a/, got: {path}"
    );
}

#[test]
fn changed_since_scope_limits_inventory_to_changed_files() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"changed-suppressions","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "// fallow-ignore-next-line unused-export\nexport const base = 1;\n",
    )
    .unwrap();

    git(root, &["init", "--quiet"]);
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);

    fs::write(
        root.join("src/added.ts"),
        "// fallow-ignore-next-line unused-export\nexport const added = 2;\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--no-gpg-sign", "-m", "add"]);

    let out = run_fallow_in_root(
        "project suppressions",
        root,
        &[
            "--no-cache",
            "--format",
            "json",
            "--quiet",
            "--changed-since",
            "HEAD~1",
        ],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out);

    let files = json["files"].as_array().expect("files array");
    assert_eq!(
        files.len(),
        1,
        "only the file added since HEAD~1 should remain: {json}"
    );
    assert_eq!(files[0]["path"], "src/added.ts");
    assert_eq!(json["summary"]["total"], 1);
}

#[test]
fn non_core_markers_report_stale_unchecked_kinds_in_json_and_human() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"unchecked-suppressions","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import './core-only.ts';\n\
         // fallow-ignore-next-line code-duplication -- intentional template\n\
         export function dup(): number { return 1; }\n\
         // fallow-ignore-next-line complexity -- state machine\n\
         export function complex(): number { return 2; }\n",
    )
    .unwrap();
    fs::write(
        root.join("src/core-only.ts"),
        "// fallow-ignore-next-line unused-export -- public api\n\
         export const kept = 1;\n",
    )
    .unwrap();

    let json_out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(json_out.code, 0, "stderr: {}", json_out.stderr);
    let json = parse_json(&json_out);
    assert_eq!(json["summary"]["stale"], 0, "{json}");
    assert_eq!(
        json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["code-duplication", "complexity"]),
        "non-core markers in scope must appear in stale_unchecked_kinds: {json}"
    );

    // Narrowing to a file with only core markers omits stale_unchecked_kinds.
    let scoped_out = run_fallow_in_root(
        "project suppressions",
        root,
        &[
            "--no-cache",
            "--format",
            "json",
            "--quiet",
            "--file",
            "src/core-only.ts",
        ],
    );
    assert_eq!(scoped_out.code, 0, "stderr: {}", scoped_out.stderr);
    let scoped_json = parse_json(&scoped_out);
    assert!(
        scoped_json["summary"]
            .get("stale_unchecked_kinds")
            .is_none(),
        "core-only scope must omit empty stale_unchecked_kinds: {scoped_json}"
    );

    // Human output names all unchecked non-core kinds without claiming a
    // type-aware verification failure.
    let human_out = run_fallow_in_root("project suppressions", root, &["--no-cache"]);
    assert_eq!(human_out.code, 0, "stderr: {}", human_out.stderr);
    assert!(
        human_out.stderr.contains("code-duplication, complexity")
            && human_out.stderr.contains("`fallow duplication`"),
        "human stderr should list unchecked non-core kinds: {}",
        human_out.stderr
    );
    assert!(
        !human_out.stderr.contains("type-aware staleness"),
        "non-core kinds must not emit a type-aware staleness warning: {}",
        human_out.stderr
    );
}

#[test]
fn code_duplication_range_marker_populates_stale_unchecked_kinds_and_human_note() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"range-unchecked","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "// fallow-ignore-start code-duplication -- generated boilerplate\n\
         export const a = 1;\n\
         // fallow-ignore-end code-duplication\n",
    )
    .unwrap();

    let json_out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(json_out.code, 0, "stderr: {}", json_out.stderr);
    let json = parse_json(&json_out);
    assert_eq!(
        json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["code-duplication"]),
        "valid code-duplication range marker must populate stale_unchecked_kinds: {json}"
    );

    let human_out = run_fallow_in_root("project suppressions", root, &["--no-cache"]);
    assert_eq!(human_out.code, 0, "stderr: {}", human_out.stderr);
    assert!(
        human_out.stderr.contains("code-duplication")
            && human_out.stderr.contains("`fallow duplication`"),
        "human stderr should explain code-duplication omission: {}",
        human_out.stderr
    );
    assert!(
        !human_out.stderr.contains("type-aware staleness"),
        "code-duplication marker must not emit a type-aware staleness warning: {}",
        human_out.stderr
    );
}

#[test]
fn a_group_has_one_marker_and_only_checked_members_can_make_it_stale() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"markers","main":"index.ts"}"#,
    )
    .unwrap();
    for (level, source, stale) in [
        ("warn", "export const x = 1;", 1),
        ("off", "export const x = 1;", 0),
        (
            "warn",
            "export function show(el, text){el.innerHTML=text;}",
            0,
        ),
    ] {
        fs::write(
            root.join(".fallowrc.json"),
            serde_json::json!({"rules":{"security-sinks":level}}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("index.ts"),
            format!("// fallow-ignore-next-line security-sinks -- reviewed\n{source}"),
        )
        .unwrap();
        let out = run_fallow_in_root(
            "project suppressions",
            root,
            &["--format", "json", "--quiet"],
        );
        let report = parse_json(&out);
        let summary = &report["summary"];
        assert_eq!(summary["total"], 1, "{report}");
        assert_eq!(summary["without_reason"], 0, "{report}");
        assert_eq!(summary["stale"], stale, "{report}");
        assert_eq!(
            summary["by_kind"],
            serde_json::json!([{"kind":"security-sinks","count":1}])
        );
    }
}

#[test]
fn unknown_tokens_appear_in_inventory_and_join_stale_counts() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"unknown-tokens","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { used } from './mod';\nconsole.log(used);\n",
    )
    .unwrap();
    fs::write(
        root.join("src/mod.ts"),
        "export const used = 1;\n\
         // fallow-ignore-next-line unused-exports -- typo one\n\
         export const a = 1;\n\
         // fallow-ignore-next-line unused_exports\n\
         export const b = 2;\n\
         // fallow-ignore-next-line unused-export, bogus-kind -- mixed reason\n\
         export const c = 3;\n",
    )
    .unwrap();

    let out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out);
    assert_eq!(json["summary"]["total"], 4, "{json}");
    assert_eq!(json["summary"]["files"], 1, "{json}");
    assert_eq!(json["summary"]["without_reason"], 1, "{json}");
    assert_eq!(json["summary"]["stale"], 3, "{json}");

    let entries = json["files"][0]["suppressions"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "{json}");
    let find_entry = |kind: &str| {
        entries
            .iter()
            .find(|e| e["kind"].as_str() == Some(kind))
            .unwrap_or_else(|| panic!("missing entry for {kind}: {json}"))
    };

    let e1 = find_entry("unused-exports");
    assert_eq!(e1["line"], 2);
    assert_eq!(e1["level"], "line");
    assert_eq!(e1["reason"], "typo one");
    assert_eq!(e1["reason_present"], true);
    assert_eq!(e1["kind_known"], false);

    let e2 = find_entry("unused_exports");
    assert_eq!(e2["line"], 4);
    assert_eq!(e2["level"], "line");
    assert!(e2["reason"].is_null());
    assert_eq!(e2["reason_present"], false);
    assert_eq!(e2["kind_known"], false);

    let e_known = find_entry("unused-export");
    assert_eq!(e_known["line"], 6);
    assert_eq!(e_known["reason"], "mixed reason");
    assert!(e_known.get("kind_known").is_none(), "{e_known}");

    let e_unknown = find_entry("bogus-kind");
    assert_eq!(e_unknown["line"], 6);
    assert_eq!(e_unknown["reason"], "mixed reason");
    assert_eq!(e_unknown["kind_known"], false);
}

#[test]
fn off_by_default_security_marker_discloses_stale_unchecked_kind() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"security-unchecked","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "// fallow-ignore-next-line weak-crypto -- legacy hash\nexport const answer = 42;\n",
    )
    .unwrap();

    let json_out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(json_out.code, 0, "stderr: {}", json_out.stderr);
    let json = parse_json(&json_out);
    assert_eq!(json["summary"]["total"], 1, "{json}");
    assert_eq!(json["summary"]["stale"], 0, "{json}");
    assert_eq!(
        json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["weak-crypto"]),
        "off-by-default security marker must disclose stale_unchecked_kinds: {json}"
    );

    let human_out = run_fallow_in_root("project suppressions", root, &["--no-cache"]);
    assert_eq!(human_out.code, 0, "stderr: {}", human_out.stderr);
    assert!(
        human_out.stderr.contains("weak-crypto"),
        "human stderr should mention weak-crypto: {}",
        human_out.stderr
    );
    assert!(
        !human_out.stderr.contains("type-aware staleness"),
        "off-by-default security marker must not emit a type-aware staleness warning: {}",
        human_out.stderr
    );

    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"weak-crypto":"warn"}}"#,
    )
    .unwrap();
    let enabled_out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(enabled_out.code, 0, "stderr: {}", enabled_out.stderr);
    let enabled_json = parse_json(&enabled_out);
    assert_eq!(enabled_json["summary"]["stale"], 1, "{enabled_json}");
    assert!(
        enabled_json["summary"]
            .get("stale_unchecked_kinds")
            .is_none(),
        "enabled security rule must not appear in stale_unchecked_kinds: {enabled_json}"
    );
}

#[test]
fn per_file_override_disabling_global_security_rule_discloses_stale_unchecked_kind() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"override-security-off","main":"index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        serde_json::json!({
            "rules": { "security-sinks": "warn" },
            "overrides": [
                { "files": ["index.ts"], "rules": { "security-sinks": "off" } }
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("index.ts"),
        "// fallow-ignore-next-line security-sinks -- reviewed\nexport function show(el: HTMLElement, text: string) { el.innerHTML = text; }\n",
    )
    .unwrap();

    let out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out);
    assert_eq!(json["summary"]["total"], 1, "{json}");
    assert_eq!(json["summary"]["stale"], 0, "{json}");
    assert_eq!(
        json["summary"]["stale_unchecked_kinds"],
        serde_json::json!(["security-sinks"]),
        "per-file override disabling security-sinks must disclose stale_unchecked_kinds: {json}"
    );
}

#[test]
fn malformed_range_unsupported_kind_distinguishes_known_and_unknown_tokens() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"range-unsupported-kind","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "// fallow-ignore-start unused-exprt, unused-export\n\
         export const a = 1;\n\
         // fallow-ignore-end code-duplication\n",
    )
    .unwrap();

    let out = run_fallow_in_root(
        "project suppressions",
        root,
        &["--no-cache", "--format", "json", "--quiet"],
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let json = parse_json(&out);
    assert_eq!(json["summary"]["stale"], 0, "{json}");

    let entries = json["files"][0]["suppressions"].as_array().unwrap();
    let typo = entries
        .iter()
        .find(|e| e["kind"].as_str() == Some("unused-exprt"))
        .unwrap_or_else(|| panic!("missing unused-exprt entry: {json}"));
    assert_eq!(typo["problem"], "unsupported_kind");
    assert_eq!(typo["kind_known"], false);

    let known = entries
        .iter()
        .find(|e| e["kind"].as_str() == Some("unused-export"))
        .unwrap_or_else(|| panic!("missing unused-export entry: {json}"));
    assert_eq!(known["problem"], "unsupported_kind");
    assert!(known.get("kind_known").is_none(), "{known}");
}
