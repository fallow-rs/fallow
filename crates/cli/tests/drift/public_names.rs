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
        } else {
            lower.contains(word)
        };
        assert!(!retired, "{surface} exposes the retired name {name}");
    }
}

fn check_rule_names(manifest: &Value, results: &Value) {
    let rows = manifest["rules"].as_array().expect("manifest rules");
    assert!(!rows.is_empty());
    let mut codes = FxHashSet::default();
    for row in rows {
        let code = row["id"].as_str().expect("report code");
        let rule_id = row["rule_id"].as_str().expect("namespaced rule ID");
        for field in ["aliases", "config_key", "filter_flag", "select"] {
            assert!(row.get(field).is_none(), "rule {code} exposes {field}");
        }
        if !row["result_key"].is_null() {
            let key = row["result_key"].as_str().expect("result member name");
            assert!(
                results.get(key).is_some(),
                "rule {code} has no result member {key}"
            );
        }
        assert!(
            !code.is_empty() && codes.insert(code),
            "invalid or repeated rule code {code:?}"
        );
        assert_eq!(
            rule_id.rsplit('/').next(),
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
    let results = &output_schema["definitions"]["AnalysisResults"]["properties"];
    assert!(results.is_object());
    check_rule_names(&cli, results);
    check_rule_names(&manifest, results);
    check_rule_names(&read("npm/fallow/rule-registry.json"), results);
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
