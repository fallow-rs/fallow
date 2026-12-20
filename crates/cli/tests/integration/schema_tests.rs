#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow_raw};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use syn::spanned::Spanned;

#[test]
fn packaged_rules_match_explain_and_config_schema() {
    use fallow_output::explain::{all_rules, bare_rule_id, explain_rule};
    use fallow_types::rules::RULE_GROUPS;
    use rustc_hash::FxHashSet;
    use serde_json::Value;

    let registry: Value =
        serde_json::from_str(include_str!("../../../../npm/fallow/rule-registry.json")).unwrap();
    let config: Value = serde_json::from_str(include_str!("../../../../schema.json")).unwrap();
    let rows = registry["rules"].as_array().unwrap();
    assert!(rows.is_sorted_by_key(|row| (
        row["registry_index"].as_u64().unwrap_or(u64::MAX),
        row["id"].as_str().unwrap(),
    )));
    let ids: FxHashSet<_> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), rows.len(), "duplicate registry id");
    assert_eq!(ids, all_rules().map(bare_rule_id).collect());
    for id in ids {
        assert!(explain_rule(id).is_ok(), "{id}");
    }

    // Groups are shortcuts for several rule keys and have no report ID.
    let properties = config["$defs"]["RulesConfig"]["properties"]
        .as_object()
        .unwrap();
    let mut keys: FxHashSet<_> = properties.keys().map(String::as_str).collect();
    for (group, _) in RULE_GROUPS {
        assert!(keys.remove(group), "missing rule group {group}");
    }
    let configurable: FxHashSet<_> = rows
        .iter()
        .filter(|row| row["configurable"].as_bool().expect("boolean configurable"))
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(configurable, keys);
    let output = run_fallow_raw(&["schema", "rules", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(parse_json(&output), registry);
}

#[test]
fn cli_reference_preserves_the_rule_schema_version() {
    for args in [
        &["schema", "--cli-reference"][..],
        &["schema", "--cli-reference", "--pretty"],
    ] {
        let output = run_fallow_raw(args);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let doc = parse_json(&output);
        assert_eq!(
            doc["protocol_version"],
            fallow_output::wire::REPORT_PROTOCOL_VERSION
        );
        assert_eq!(doc["schema_version"], 2);
        assert_eq!(
            doc["type_aware"],
            serde_json::json!({"enabled": false, "version": null})
        );
        assert!(doc["rules"].is_array());
        assert!(doc.get("issue_types").is_none());
    }
}

#[test]
fn unknown_extension_suggests_the_closest_command() {
    let output = run_fallow_raw(&["chekc"]);
    assert_eq!(output.code, 2);
    assert!(
        output.stderr.contains("similar subcommand") && output.stderr.contains("'check'"),
        "{}",
        output.stderr
    );
    assert!(output.stderr.contains("fallow dead-code"));
}

#[test]
fn removed_cli_spellings_report_the_replacement() {
    for (args, hint) in [
        (&["check"][..], "fallow --format json --quiet dead-code"),
        (&["review"], "fallow --format json --quiet audit --brief"),
        (
            &["setup-hooks"],
            "fallow --format json --quiet setup hooks install",
        ),
        (
            &["config-schema"],
            "fallow --format json --quiet schema config",
        ),
        (
            &["plugin-schema"],
            "fallow --format json --quiet schema plugin",
        ),
        (
            &["rule-pack-schema"],
            "fallow --format json --quiet schema rule-pack",
        ),
        (&["trace-error"], "fallow --format json --quiet trace error"),
        (
            &["audit-cache", "remove"],
            "fallow --format json --quiet config cache clear",
        ),
        (&["init", "--branch", "main"], "Remove `--branch`"),
        (&["--only-analyses", "check"], "--only-analyses dead-code"),
        (&["--skip-analyses=check"], "--skip-analyses dead-code"),
        (&["dupes"], "fallow --format json --quiet duplication"),
        (&["explain", "dupes"], "fallow explain duplication"),
        (&["dead-code", "--include-dupes"], "--include-duplication"),
        (&["--only-analyses", "dupes"], "--only-analyses duplication"),
        (&["--skip-analyses=dupes"], "--skip-analyses duplication"),
        (&["--production-dupes"], "--production-duplication"),
        (
            &["audit", "--only-analyses", "dupes"],
            "--only-analyses duplication",
        ),
        (
            &["config", "show", "--resolved", "--skip-analyses=dupes"],
            "--skip-analyses duplication",
        ),
        (
            &["config", "baselines", "prune", "--only-analyses", "dupes"],
            "--only-analyses duplication",
        ),
        (
            &["dead-code", "--only-rules", "dupes"],
            "--only-analyses duplication",
        ),
        (
            &["audit", "--dupes-baseline", "a.json"],
            "--duplication-baseline",
        ),
        (&["--dupes-mode", "exact"], "fallow duplication --mode"),
        (&["--score"], "fallow health --score"),
        (&["dead-code", "--output=json"], "--format"),
    ] {
        let output = run_fallow_raw(&[&["--format", "json", "--quiet"][..], args].concat());
        assert_eq!(output.code, 2, "{args:?}: {}", output.stderr);
        let error = parse_json(&output);
        assert!(error.to_string().contains(hint), "{args:?}: {error}");
    }
}

#[test]
fn nested_commands_reject_options_of_the_parent_operation() {
    for args in [
        &["schema", "--cli-reference", "config"][..],
        &["trace", "--depth", "2", "error", "-"],
    ] {
        let output = run_fallow_raw(args);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stderr);
    }
}

#[test]
fn removed_config_values_report_the_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    for (config, replacement) in [
        (r#"{"duplicates":{}}"#, "duplication"),
        (r#"{"production":{"dupes":true}}"#, "production.duplication"),
        (r#"{"audit":{"dupes":true}}"#, "audit.duplication"),
        (
            r#"{"baselines":{"dupes":"clones.json"}}"#,
            "baselines.duplication",
        ),
        (
            r#"{"workspaces":{"packages":["libs/*"]}}"#,
            "workspaces.patterns",
        ),
        (
            r#"{"audit":{"healthBaseline":"health.json"}}"#,
            "baselines.health",
        ),
        (r#"{"rules":{"unused-file":"warning"}}"#, "'warn'"),
        (r#"{"rules":{"unused-file":"none"}}"#, "'off'"),
        (
            r#"{"duplication":{"ignoredClones":["dup:0123456789abcdef-1:2"]}}"#,
            "fallow duplication",
        ),
    ] {
        fs::write(dir.path().join(".fallowrc.json"), config).unwrap();
        let output = run_fallow_raw(&["dead-code", "--root", root, "--format", "json", "--quiet"]);
        assert_eq!(output.code, 2, "{config}: {}", output.stdout);
        let error = parse_json(&output);
        assert!(
            error["message"].as_str().unwrap().contains(replacement),
            "{error}"
        );
    }
}

#[test]
fn schema_has_commands_array() {
    let output = run_fallow_raw(&["schema"]);
    let json = parse_json(&output);
    let commands = json["commands"].as_array().unwrap();
    assert!(!commands.is_empty(), "schema should list commands");

    let names: Vec<&str> = commands
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"audit"), "should list audit command");
    assert!(
        names.contains(&"dead-code"),
        "should list dead-code command"
    );
    assert!(names.contains(&"health"), "should list health command");
    assert!(
        names.contains(&"duplication"),
        "should list duplication command"
    );
    assert!(names.contains(&"inspect"), "should list inspect command");
    assert!(names.contains(&"explain"), "should list explain command");
}

#[test]
fn explain_outputs_rule_guidance_as_json() {
    let output = run_fallow_raw(&["explain", "unused-export", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"].as_str(), Some("fallow/unused-export"));
    assert!(json["example"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(json["how_to_fix"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn explain_shared_state_in_each_supported_format() {
    for token in ["shared-state", "fallow/shared-state"] {
        for format in ["json", "human", "compact", "markdown"] {
            let output = run_fallow_raw(&["explain", token, "--format", format]);
            assert_eq!(output.code, 0, "{token} {format}: {}", output.stderr);
            assert!(output.stdout.contains("fallow/shared-state"), "{format}");
        }
    }
}

#[test]
fn explain_mirrored_directory_in_each_supported_format() {
    for token in [
        "mirrored-directory",
        "fallow/mirrored-directory",
        "mirrored_directories",
        "Mirrored directory",
    ] {
        for format in ["json", "human", "compact", "markdown"] {
            let output = run_fallow_raw(&["explain", token, "--format", format]);
            assert_eq!(output.code, 0, "{token} {format}: {}", output.stderr);
            assert!(
                output.stdout.contains("fallow/mirrored-directory"),
                "{format}"
            );
        }
    }
}

#[test]
fn explain_suggests_report_codes_for_retired_names() {
    for (old, code) in [
        ("unused-files", "unused-file"),
        ("weakened-tests", "weakened-test"),
        ("security-sink", "security-sinks"),
    ] {
        let output = run_fallow_raw(&["explain", old, "--format", "json", "--quiet"]);
        assert_eq!(output.code, 2, "{old}");
        assert!(
            output.stdout.contains(&format!("Did you mean '{code}'?")),
            "{} {}",
            output.stdout,
            output.stderr
        );
    }
}

#[test]
fn explain_compact_is_single_line() {
    let output = run_fallow_raw(&["explain", "unused-export", "--format", "compact", "--quiet"]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    assert_eq!(
        output.stdout.trim(),
        "explain:fallow/unused-export:Export is never imported:https://fallow.tools/docs/rules/unused-export/"
    );
}

#[test]
fn explain_markdown_is_markdown() {
    let output = run_fallow_raw(&[
        "explain",
        "unused-export",
        "--format",
        "markdown",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    assert!(output.stdout.starts_with("# Unused Exports\n\n"));
    assert!(output.stdout.contains("## Why it matters"));
    assert!(
        output
            .stdout
            .contains("[Docs](https://fallow.tools/docs/rules/unused-export/)")
    );
}

/// Guard against the template-complexity copy drifting back to Angular-only.
/// The metric fires on Vue, Svelte and Astro markup too (issue #2163).
#[test]
fn explain_complexity_guidance_names_every_template_dialect() {
    for rule in [
        "high-cyclomatic-complexity",
        "high-cognitive-complexity",
        "high-crap-score",
    ] {
        let output = run_fallow_raw(&["explain", rule, "--format", "json", "--quiet"]);
        assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
        let json = parse_json(&output);
        let copy = format!(
            "{} {} {}",
            json["example"].as_str().unwrap_or_default(),
            json["how_to_fix"].as_str().unwrap_or_default(),
            json["full"].as_str().unwrap_or_default(),
        );
        for dialect in ["Svelte", "Vue"] {
            assert!(
                copy.contains(dialect),
                "{rule} guidance should name {dialect}: {copy}"
            );
        }
    }
}

#[test]
fn explain_rejects_unknown_rule() {
    let output = run_fallow_raw(&["explain", "not-a-real-rule", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 2, "unknown explain id should exit 2");
    let json = parse_json(&output);
    assert_eq!(json["error"].as_bool(), Some(true));
}

#[test]
fn explain_security_group_names_opt_ins_and_evidence_setting() {
    let output = run_fallow_raw(&["explain", "security-sinks", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"], "fallow/security-sinks");
    assert!(
        json["summary"]
            .as_str()
            .unwrap()
            .contains("hardcoded-secret (opt-in)")
    );
    assert!(
        json["how_to_fix"]
            .as_str()
            .unwrap()
            .contains("security.candidates")
    );
}

#[test]
fn explain_outputs_client_server_leak_guidance_as_json() {
    let output = run_fallow_raw(&[
        "explain",
        "client-server-leak",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"].as_str(), Some("fallow/client-server-leak"));
    assert!(
        json["rationale"]
            .as_str()
            .is_some_and(|s| s.contains("process.env"))
    );
    assert!(
        json["example"]
            .as_str()
            .is_some_and(|s| s.contains("use client"))
    );
}

#[test]
fn explain_outputs_hardcoded_secret_guidance_as_json() {
    let output = run_fallow_raw(&["explain", "hardcoded-secret", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"].as_str(), Some("fallow/hardcoded-secret"));
    assert!(
        json["rationale"]
            .as_str()
            .is_some_and(|s| s.contains("rules.hardcoded-secret"))
    );
    assert!(
        json["how_to_fix"]
            .as_str()
            .is_some_and(|s| s.contains("Rotate any real credentials"))
    );
}

#[test]
fn explain_accepts_security_catalogue_ids() {
    let output = run_fallow_raw(&["explain", "sql-injection", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"].as_str(), Some("fallow/sql-injection"));
    assert_eq!(json["name"].as_str(), Some("SQL injection sink"));
    assert!(
        json["summary"]
            .as_str()
            .is_some_and(|s| s.contains("CWE-89"))
    );
    assert!(
        json["rationale"]
            .as_str()
            .is_some_and(|s| s.contains("parses this string as SQL"))
    );
    assert!(
        json["example"]
            .as_str()
            .is_some_and(|s| s.contains("db.query("))
    );

    let output = run_fallow_raw(&["explain", "fallow/ssrf", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "explain should exit 0: {}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["id"].as_str(), Some("fallow/ssrf"));
    assert_eq!(
        json["name"].as_str(),
        Some("Server-side request forgery sink")
    );
}

#[test]
fn explain_security_unknown_suggests_security_examples() {
    let output = run_fallow_raw(&[
        "explain",
        "security-not-a-real-rule",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 2, "unknown explain id should exit 2");
    let json = parse_json(&output);
    let message = json["message"]
        .as_str()
        .or_else(|| json["error_message"].as_str())
        .unwrap_or("");
    assert!(message.contains("sql-injection"), "message was: {message}");
    assert!(
        message.contains("client-server-leak"),
        "message was: {message}"
    );
    assert!(
        message.contains("hardcoded-secret"),
        "message was: {message}"
    );
}

#[test]
fn json_schema_vec_and_option_skip_fields_have_serde_default() {
    let root = workspace_root();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);

    let mut offenders: Vec<String> = files
        .par_iter()
        .flat_map(|file| {
            let source = fs::read_to_string(file)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
            if !source.contains("JsonSchema") || !source.contains("skip_serializing_if") {
                return Vec::new();
            }
            let syntax = syn::parse_file(&source)
                .unwrap_or_else(|err| panic!("failed to parse {}: {err}", file.display()));
            let mut local = Vec::new();
            collect_schema_default_offenders(&root, file, &syntax.items, &mut local);
            local
        })
        .collect();
    offenders.sort();

    assert!(
        offenders.is_empty(),
        "JsonSchema Vec<T>/Option<T> fields using skip_serializing_if must include serde(default).\n{}",
        offenders.join("\n")
    );
}

#[test]
fn json_schema_default_gate_reports_missing_default_with_fix_hint() {
    let source = r#"#[derive(schemars::JsonSchema)]
struct Example {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<String>,
}"#;
    let syntax = syn::parse_file(source).expect("synthetic schema struct should parse");
    let root = Path::new("/workspace");
    let file = root.join("crates/fake/src/lib.rs");
    let mut offenders = Vec::new();

    collect_schema_default_offenders(root, &file, &syntax.items, &mut offenders);

    assert_eq!(offenders.len(), 1);
    assert_eq!(
        offenders[0],
        "crates/fake/src/lib.rs:4: Example.items uses #[serde(skip_serializing_if = \"Vec::is_empty\")] without default; use #[serde(default, skip_serializing_if = \"Vec::is_empty\")]"
    );
}

#[test]
fn path_fields_use_serde_path_serializer() {
    let root = workspace_root();
    let mut files = Vec::new();
    for source_root in [
        root.join("crates/types/src"),
        root.join("crates/core/src"),
        root.join("crates/cli/src"),
    ] {
        collect_rs_files(&source_root, &mut files);
    }

    let mut offenders: Vec<String> = files
        .par_iter()
        .flat_map(|file| {
            let source = fs::read_to_string(file)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
            if !source.contains("PathBuf") || !source.contains("Serialize") {
                return Vec::new();
            }
            let syntax = syn::parse_file(&source)
                .unwrap_or_else(|err| panic!("failed to parse {}: {err}", file.display()));
            let mut local = Vec::new();
            collect_path_field_offenders(&root, file, &syntax.items, &mut local);
            local
        })
        .collect();
    offenders.sort();

    assert!(
        offenders.is_empty(),
        "Serialize-deriving PathBuf fields must use serde_path serializers for cross-platform JSON paths.\n{}",
        offenders.join("\n")
    );
}

#[test]
fn path_field_gate_reports_missing_scalar_option_and_vec_serializers() {
    let source = r"#[derive(Serialize)]
struct Example {
    file: PathBuf,
    maybe: Option<PathBuf>,
    files: Vec<PathBuf>,
}";
    let syntax = syn::parse_file(source).expect("synthetic path struct should parse");
    let root = Path::new("/workspace");
    let file = root.join("crates/fake/src/lib.rs");
    let mut offenders = Vec::new();

    collect_path_field_offenders(root, &file, &syntax.items, &mut offenders);

    assert_eq!(
        offenders,
        vec![
            "crates/fake/src/lib.rs:3: Example.file is PathBuf and derives Serialize without a path serializer; use #[serde(serialize_with = \"serde_path::serialize\")]",
            "crates/fake/src/lib.rs:4: Example.maybe is Option<PathBuf> and derives Serialize without a path serializer; use #[serde(serialize_with = \"serde_path::serialize_option\")]",
            "crates/fake/src/lib.rs:5: Example.files is Vec<PathBuf> and derives Serialize without a path serializer; use #[serde(serialize_with = \"serde_path::serialize_vec\")]",
        ]
    );
}

fn workspace_root() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .parent()
    .and_then(Path::parent)
    .expect("crates/cli should have a workspace parent")
    .to_path_buf()
}

fn collect_rs_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in
        fs::read_dir(dir).unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()))
    {
        let entry = entry.unwrap_or_else(|err| panic!("failed to read dir entry: {err}"));
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

fn collect_schema_default_offenders(
    root: &Path,
    file: &Path,
    items: &[syn::Item],
    offenders: &mut Vec<String>,
) {
    for item in items {
        match item {
            syn::Item::Struct(item_struct) if derives_json_schema(&item_struct.attrs) => {
                collect_fields_offenders(
                    root,
                    file,
                    &item_struct.fields,
                    &item_struct.ident.to_string(),
                    offenders,
                );
            }
            syn::Item::Enum(item_enum) if derives_json_schema(&item_enum.attrs) => {
                for variant in &item_enum.variants {
                    if matches!(variant.fields, syn::Fields::Named(_)) {
                        let owner = format!("{}::{}", item_enum.ident, variant.ident);
                        collect_fields_offenders(root, file, &variant.fields, &owner, offenders);
                    }
                }
            }
            syn::Item::Mod(item_mod) => {
                if let Some((_, nested_items)) = &item_mod.content {
                    collect_schema_default_offenders(root, file, nested_items, offenders);
                }
            }
            _ => {}
        }
    }
}

fn collect_path_field_offenders(
    root: &Path,
    file: &Path,
    items: &[syn::Item],
    offenders: &mut Vec<String>,
) {
    for item in items {
        match item {
            syn::Item::Struct(item_struct) if derives_serialize(&item_struct.attrs) => {
                collect_path_fields_offenders(
                    root,
                    file,
                    &item_struct.fields,
                    &item_struct.ident.to_string(),
                    offenders,
                );
            }
            syn::Item::Enum(item_enum) if derives_serialize(&item_enum.attrs) => {
                for variant in &item_enum.variants {
                    if matches!(variant.fields, syn::Fields::Named(_))
                        && !serde_skips_serialization(&variant.attrs)
                    {
                        let owner = format!("{}::{}", item_enum.ident, variant.ident);
                        collect_path_fields_offenders(
                            root,
                            file,
                            &variant.fields,
                            &owner,
                            offenders,
                        );
                    }
                }
            }
            syn::Item::Mod(item_mod) => {
                if let Some((_, nested_items)) = &item_mod.content {
                    collect_path_field_offenders(root, file, nested_items, offenders);
                }
            }
            _ => {}
        }
    }
}

fn collect_path_fields_offenders(
    root: &Path,
    file: &Path,
    fields: &syn::Fields,
    owner: &str,
    offenders: &mut Vec<String>,
) {
    for (index, field) in fields.iter().enumerate() {
        let Some(kind) = path_field_kind(&field.ty) else {
            continue;
        };
        if serde_skips_serialization(&field.attrs)
            || path_field_has_valid_serializer(&field.attrs, kind)
        {
            continue;
        }

        let field_name = field
            .ident
            .as_ref()
            .map_or_else(|| index.to_string(), ToString::to_string);
        let relative = file.strip_prefix(root).unwrap_or(file);
        let line = field.ident.as_ref().map_or_else(
            || field.span().start().line,
            |ident| ident.span().start().line,
        );
        offenders.push(format!(
            "{}:{line}: {owner}.{field_name} is {} and derives Serialize without a path serializer; use {}",
            relative.display(),
            kind.label(),
            kind.fix_hint()
        ));
    }
}

#[derive(Clone, Copy)]
enum PathFieldKind {
    Scalar,
    Option,
    Vec,
}

impl PathFieldKind {
    fn label(self) -> &'static str {
        match self {
            Self::Scalar => "PathBuf",
            Self::Option => "Option<PathBuf>",
            Self::Vec => "Vec<PathBuf>",
        }
    }

    fn fix_hint(self) -> &'static str {
        match self {
            Self::Scalar => "#[serde(serialize_with = \"serde_path::serialize\")]",
            Self::Option => "#[serde(serialize_with = \"serde_path::serialize_option\")]",
            Self::Vec => "#[serde(serialize_with = \"serde_path::serialize_vec\")]",
        }
    }
}

fn path_field_kind(ty: &syn::Type) -> Option<PathFieldKind> {
    if is_pathbuf_type(ty) {
        return Some(PathFieldKind::Scalar);
    }

    let syn::Type::Path(type_path) = ty else {
        return None;
    };
    let segment = type_path.path.segments.last()?;
    let inner = first_angle_bracket_type(segment)?;
    if !is_pathbuf_type(inner) {
        return None;
    }
    if segment.ident == "Option" {
        Some(PathFieldKind::Option)
    } else if segment.ident == "Vec" {
        Some(PathFieldKind::Vec)
    } else {
        None
    }
}

fn is_pathbuf_type(ty: &syn::Type) -> bool {
    let syn::Type::Path(type_path) = ty else {
        return false;
    };
    type_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "PathBuf")
}

fn first_angle_bracket_type(segment: &syn::PathSegment) -> Option<&syn::Type> {
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

fn path_field_has_valid_serializer(attrs: &[syn::Attribute], kind: PathFieldKind) -> bool {
    let Some(serializer) = serde_serialize_with(attrs) else {
        return false;
    };
    match kind {
        PathFieldKind::Scalar | PathFieldKind::Option => true,
        PathFieldKind::Vec => serializer
            .rsplit("::")
            .next()
            .is_some_and(|segment| segment == "serialize_vec"),
    }
}

fn derives_serialize(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("derive") && attr_tokens_contain(attr, "Serialize")
            || attr.path().is_ident("cfg_attr") && attr_tokens_contain(attr, "Serialize")
    })
}

fn collect_fields_offenders(
    root: &Path,
    file: &Path,
    fields: &syn::Fields,
    owner: &str,
    offenders: &mut Vec<String>,
) {
    for (index, field) in fields.iter().enumerate() {
        let Some(kind) = vec_or_option_kind(&field.ty) else {
            continue;
        };
        let skip_fn = match kind {
            FieldKind::Vec => "Vec::is_empty",
            FieldKind::Option => "Option::is_none",
        };
        if !serde_has_skip_serializing_if(&field.attrs, skip_fn) || serde_has_default(&field.attrs)
        {
            continue;
        }

        let field_name = field
            .ident
            .as_ref()
            .map_or_else(|| index.to_string(), ToString::to_string);
        let relative = file.strip_prefix(root).unwrap_or(file);
        let line = field.ident.as_ref().map_or_else(
            || field.span().start().line,
            |ident| ident.span().start().line,
        );
        offenders.push(format!(
            "{}:{line}: {owner}.{field_name} uses #[serde(skip_serializing_if = \"{skip_fn}\")] without default; use #[serde(default, skip_serializing_if = \"{skip_fn}\")]",
            relative.display(),
        ));
    }
}

#[derive(Clone, Copy)]
enum FieldKind {
    Vec,
    Option,
}

fn vec_or_option_kind(ty: &syn::Type) -> Option<FieldKind> {
    let syn::Type::Path(type_path) = ty else {
        return None;
    };
    let ident = &type_path.path.segments.last()?.ident;
    if ident == "Vec" {
        Some(FieldKind::Vec)
    } else if ident == "Option" {
        Some(FieldKind::Option)
    } else {
        None
    }
}

fn derives_json_schema(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("derive") && attr_tokens_contain(attr, "JsonSchema")
            || attr.path().is_ident("cfg_attr") && attr_tokens_contain(attr, "JsonSchema")
    })
}

fn attr_tokens_contain(attr: &syn::Attribute, needle: &str) -> bool {
    match &attr.meta {
        syn::Meta::List(list) => list.tokens.to_string().contains(needle),
        _ => false,
    }
}

fn serde_has_default(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("serde") {
            return false;
        }
        let mut has_default = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                has_default = true;
            }
            if meta.input.peek(syn::Token![=]) {
                let _value: syn::Expr = meta.value()?.parse()?;
            }
            Ok(())
        });
        has_default
    })
}

fn serde_skips_serialization(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("serde") {
            return false;
        }
        let mut skips = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") || meta.path.is_ident("skip_serializing") {
                skips = true;
            }
            if meta.input.peek(syn::Token![=]) {
                let _value: syn::Expr = meta.value()?.parse()?;
            }
            Ok(())
        });
        skips
    })
}

fn serde_serialize_with(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("serde") {
            return None;
        }
        let mut serializer = None;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("serialize_with") {
                serializer = Some(meta.value()?.parse::<syn::LitStr>()?.value());
            }
            Ok(())
        });
        serializer
    })
}

fn serde_has_skip_serializing_if(attrs: &[syn::Attribute], expected: &str) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("serde") {
            return false;
        }
        let mut has_skip = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip_serializing_if") {
                let value = meta.value()?.parse::<syn::LitStr>()?.value();
                has_skip = value == expected;
            }
            Ok(())
        });
        has_skip
    })
}

#[test]
fn schema_commands_emit_json_schema_documents() {
    for command in ["config", "plugin", "rule-pack"] {
        let output = run_fallow_raw(&["schema", command]);
        assert_eq!(output.code, 0, "{command} should exit 0");
        let json = parse_json(&output);
        assert!(
            json.get("$schema")
                .is_some_and(serde_json::Value::is_string),
            "{command} should be a JSON Schema document with a $schema keyword"
        );
    }
}

/// The command an editor build step calls has to emit the dialect keywords,
/// not just the in-process generator (#2623).
#[test]
fn config_schema_advertises_jsonc_dialect() {
    let output = run_fallow_raw(&["schema", "--pretty", "config"]);
    let json = parse_json(&output);
    assert_eq!(
        json.get("allowTrailingCommas").and_then(|v| v.as_bool()),
        Some(true),
        "config-schema should advertise trailing-comma support"
    );
    assert_eq!(
        json.get("allowComments").and_then(|v| v.as_bool()),
        Some(true),
        "config-schema should advertise comment support"
    );
}

/// The loader accepts `extends` as a string and as an array of strings, so
/// the shipped schema must accept both (#3351).
#[test]
fn config_schema_accepts_extends_as_string_and_array() {
    let output = run_fallow_raw(&["schema", "config"]);
    let schema = parse_json(&output);
    let validator = jsonschema::validator_for(&schema).expect("compile config schema");

    for config in [
        serde_json::json!({ "extends": "./base.json" }),
        serde_json::json!({ "extends": ["./base.json"] }),
        serde_json::json!({ "extends": [] }),
    ] {
        assert!(
            validator.is_valid(&config),
            "config schema should accept {config}"
        );
    }
    for config in [
        serde_json::json!({ "extends": 1 }),
        serde_json::json!({ "extends": [1] }),
        serde_json::json!({ "extends": null }),
    ] {
        assert!(
            !validator.is_valid(&config),
            "config schema should reject {config}"
        );
    }
}

#[test]
fn analysis_help_identifies_optional_commands_and_test_execution() {
    let help = run_fallow_raw(&["--help"]);
    for (command, marker) in [
        ("security", "opt-in"),
        ("similar-code", "opt-in, local"),
        ("mutation", "opt-in, runs tests"),
    ] {
        assert!(
            help.stdout
                .lines()
                .any(|line| line.trim_start().starts_with(command) && line.contains(marker)),
            "{command}"
        );
    }
}

#[test]
fn bare_command_groups_print_help_to_stderr_even_for_json() {
    for (group, child) in [
        ("setup", "hooks"),
        ("project", "info"),
        ("config", "fallow config show"),
    ] {
        for args in [
            vec![group],
            vec!["--format", "json", group],
            vec![group, "--format", "json"],
            vec![group, "-q"],
            vec![group, "--root", "."],
        ] {
            let result = run_fallow_raw(&args);
            assert_eq!(result.code, 2, "{args:?}");
            assert!(result.stdout.is_empty(), "{args:?}: {}", result.stdout);
            assert!(result.stderr.contains(child), "{args:?}: {}", result.stderr);
            if group == "config" {
                assert!(result.stderr.contains("plugins"));
                assert!(result.stderr.contains(&format!(
                    "fallow {}",
                    args.join(" ").replace("config", "config show")
                )));
            }
        }
        let help = run_fallow_raw(&[group, "--help"]);
        assert_eq!(help.code, 0);
        assert!(help.stdout.contains(child));
    }
}
