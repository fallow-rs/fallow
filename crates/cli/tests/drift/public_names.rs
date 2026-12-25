//! Check identifiers and enum values. Prose can name an old spelling to explain a migration.
use std::path::PathBuf;

use rustc_hash::FxHashSet;
use serde_json::{Value, json};

use crate::common::{parse_json, run_fallow_raw};

const RETIRED: &[&str] = &[
    "dupes",
    "duplicates",
    "issue",
    "select",
    "deselect",
    "--only",
    "--skip",
];

/// Fields of the `fallow feedback` report about a GitHub issue. They do not use
/// "issue" as the retired word for a finding.
const GITHUB_ISSUE_FIELDS: &[&str] = &["issue_url", "new_issue_url", "new_issue_url_truncated"];

fn check_name(surface: &str, name: &str) {
    let lower = name.to_ascii_lowercase();
    for word in RETIRED {
        // A bare flag can be a prefix of a valid flag such as `--only-rules`.
        let retired = if word.starts_with("--") {
            lower
                .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
                .any(|token| token == *word)
        } else if matches!(*word, "select" | "deselect") {
            // Keep unrelated words such as CSS selector and reach-selection.
            lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|token| token == *word)
        } else if *word == "issue" {
            lower
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|token| token.contains(word) && !GITHUB_ISSUE_FIELDS.contains(&token))
        } else {
            lower.contains(word)
        };
        assert!(!retired, "{surface} exposes the retired name {name}");
    }
}

fn check_rule_names(manifest: &Value) {
    let rows = manifest["rules"].as_array().expect("manifest rules");
    assert!(!rows.is_empty());
    let mut codes = FxHashSet::default();
    for row in rows {
        let code = row["id"].as_str().expect("report code");
        let rule_id = row["rule_id"].as_str().expect("namespaced rule ID");
        for field in [
            "aliases",
            "config_key",
            "filter_flag",
            "select",
            "result_key",
        ] {
            assert!(row.get(field).is_none(), "rule {code} exposes {field}");
        }
        assert!(
            !code.is_empty() && codes.insert(code),
            "invalid or repeated rule code {code:?}"
        );
        assert_eq!(
            rule_id.strip_prefix("fallow/"),
            Some(code),
            "rule {code} also has the name {rule_id}"
        );
    }
}

fn check_json(surface: &str, value: &Value) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                check_name(surface, key);
                check_json(surface, field);
            }
        }
        Value::Array(values) => {
            for item in values {
                check_json(surface, item);
            }
        }
        Value::String(name) if !name.contains(char::is_whitespace) => check_name(surface, name),
        _ => {}
    }
}

#[test]
#[ignore = "needs the fallow-mcp binary, like the other MCP drift checks"]
fn public_names_use_the_current_vocabulary() {
    let output = run_fallow_raw(&["schema", "--cli-reference", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let cli = parse_json(&output);
    assert!(!cli["commands"].as_array().unwrap().is_empty());
    check_json("CLI", &cli);
    super::with_server(|server| {
        let response = server.request("tools/list", &json!({}));
        let tools = &response["result"]["tools"];
        assert!(!tools.as_array().unwrap().is_empty());
        check_json("MCP", tools);
    });

    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let read =
        |path: &str| serde_json::from_slice(&std::fs::read(root.join(path)).unwrap()).unwrap();
    let manifest = read("npm/fallow/capabilities.json");
    let output_schema: Value = read("docs/output-schema.json");
    check_rule_names(&cli);
    check_rule_names(&manifest);
    check_rule_names(&read("npm/fallow/rule-registry.json"));
    check_json("capabilities", &manifest);
    for (path, mut schema) in [
        ("docs/output-schema.json", output_schema),
        ("schema.json", read("schema.json")),
    ] {
        // Code Climate specifies the literal type of a finding.
        if path == "docs/output-schema.json" {
            let kind = &mut schema["definitions"]["CodeClimateFindingKind"]["oneOf"][0]["const"];
            assert_eq!(kind, "issue");
            *kind = Value::Null;
        }
        check_json(path, &schema);
    }
    check_node_types(&root);
    for path in ["action.yml", "ci/gitlab-ci.yml"] {
        let yaml = std::fs::read_to_string(root.join(path)).unwrap();
        for line in yaml.lines() {
            if let Some((key, value)) = line.trim_start().trim_start_matches("# ").split_once(':')
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            {
                // Only the removal check can use a retired Action input.
                if path == "action.yml" && removed_action_input(&yaml, key, value) {
                    continue;
                }
                check_name(path, key);
                if matches!(key, "command" | "FALLOW_COMMAND" | "default") {
                    let name = value.split('#').next().unwrap().trim();
                    if !name.contains(char::is_whitespace) {
                        check_name(path, name);
                    }
                }
            }
        }
    }
}

fn removed_action_input(yaml: &str, key: &str, value: &str) -> bool {
    let name = if let Some(input) = key.strip_prefix("INPUT_") {
        let name = input.to_ascii_lowercase().replace('_', "-");
        if value.trim() != format!("${{{{ inputs.{name} }}}}") {
            return false;
        }
        name
    } else if value.is_empty() {
        key.to_owned()
    } else {
        return false;
    };
    yaml.contains(&format!(
        "    deprecationMessage: 'Fallow v4 removed {name}."
    ))
}

fn check_node_types(root: &std::path::Path) {
    for path in [
        "crates/napi/index.d.ts",
        "crates/napi/types/index.d.ts",
        "npm/fallow/types/output-contract.d.ts",
    ] {
        let types = std::fs::read_to_string(root.join(path)).unwrap();
        for line in types.lines().map(str::trim_start) {
            if !line.starts_with(['/', '*'])
                && line != r#"export type CodeClimateFindingKind = "issue""#
            {
                check_name(path, line);
            }
        }
    }
}

/// Follow a finding variant down to its discriminator, including diff-risk enums.
fn rule_values<'a>(schema: &'a Value, node: &'a Value, ids: &mut FxHashSet<&'a str>) {
    if let Some(reference) = node["$ref"].as_str() {
        let target = schema
            .pointer(reference.strip_prefix('#').unwrap())
            .expect("local reference");
        rule_values(schema, target, ids);
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        if let Some(variants) = node[key].as_array() {
            for variant in variants {
                rule_values(schema, variant, ids);
            }
        }
    }
    if let Some(rule) = node.pointer("/properties/rule") {
        rule_values(schema, rule, ids);
    }
    if let Some(code) = node["const"].as_str() {
        ids.insert(code);
    }
    if let Some(codes) = node["enum"].as_array() {
        ids.extend(codes.iter().map(|code| code.as_str().unwrap()));
    }
}

#[test]
fn manifests_cover_all_explain_ids_including_every_report_code() {
    use fallow_output::explain::{all_rules, bare_rule_id};
    use fallow_types::rules::{RULE_GROUPS, RULES};
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let read = |path: &str| {
        serde_json::from_slice::<Value>(&std::fs::read(root.join(path)).unwrap()).unwrap()
    };
    let schema = read("docs/output-schema.json");
    let mut codes = FxHashSet::default();
    for definition in schema["definitions"].as_object().unwrap().values() {
        if let Some(item) = definition.pointer("/properties/findings/items") {
            rule_values(&schema, item, &mut codes);
        }
    }
    let mut inventory = FxHashSet::default();
    let mut registry = FxHashSet::default();
    for row in RULES {
        assert!(registry.insert(row.code), "duplicate {}", row.code);
        if row.inventory {
            inventory.insert(row.code);
        }
    }
    assert_eq!(
        inventory,
        FxHashSet::from_iter(["shared-state", "feature-flag"])
    );
    assert!(inventory.is_disjoint(&codes));
    assert_eq!(codes, registry.difference(&inventory).copied().collect());
    let mut groups = FxHashSet::default();
    for &(name, members) in RULE_GROUPS {
        assert!(
            groups.insert(name) && !registry.contains(name) && !members.is_empty(),
            "{name}"
        );
    }
    // The catalog also describes inventories, audit settings and diagnostics
    // that have no discriminator in the JSON findings array.
    let explained: FxHashSet<_> = all_rules().map(bare_rule_id).collect();
    assert!(codes.is_subset(&explained));
    for path in [
        "npm/fallow/capabilities.json",
        "npm/fallow/rule-registry.json",
        "docs/cli-reference.json",
    ] {
        let manifest = read(path);
        check_rule_names(&manifest);
        let ids = manifest["rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect::<FxHashSet<_>>();
        assert_eq!(explained, ids, "{path}");
    }
}
