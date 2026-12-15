//! Check identifiers and enum values. Prose can name an old spelling to explain a migration.
use std::path::PathBuf;

use rustc_hash::FxHashSet;
use serde_json::{Value, json};

use crate::common::{parse_json, run_fallow_raw};

const RETIRED: &[&str] = &["dupes", "duplicates", "issue"];

fn check_name(surface: &str, name: &str) {
    let lower = name.to_ascii_lowercase();
    for word in RETIRED {
        // A bare flag can be a prefix of a valid flag such as `--only-rules`.
        let retired = if word.starts_with("--") {
            lower
                .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
                .any(|token| token == *word)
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
    check_rule_names(&manifest);
    check_json("capabilities", &manifest);
    for path in ["docs/output-schema.json", "schema.json"] {
        let mut schema: Value = read(path);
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
