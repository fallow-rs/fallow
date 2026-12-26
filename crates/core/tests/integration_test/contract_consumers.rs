//! Integration tests for OpenAPI `contractConsumers` export and file credits.

use std::path::Path;

use fallow_config::{ContractConsumerConfig, FallowConfig, OutputFormat, ResolvedConfig};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(path, content).expect("write fixture file");
    }
}

fn config_with_consumers(root: &Path, consumers: Vec<ContractConsumerConfig>) -> ResolvedConfig {
    let config = FallowConfig {
        contract_consumers: consumers,
        ..FallowConfig::default()
    };
    config.resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        2,
        true,
        false,
        None,
    )
}

fn rel_unused_files(root: &Path, results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|item| {
            item.file
                .path
                .strip_prefix(root)
                .unwrap_or(&item.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

fn unused_export_pairs(
    root: &Path,
    results: &fallow_core::results::AnalysisResults,
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|item| {
            let rel = item
                .export
                .path
                .strip_prefix(root)
                .unwrap_or(&item.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, item.export.export_name.clone())
        })
        .collect();
    pairs.sort();
    pairs
}

const OPENAPI_JSON: &str = r#"{
  "openapi": "3.0.3",
  "info": { "title": "Mixed Repo API", "version": "1.0.0" },
  "paths": {
    "/users/{id}": {
      "get": { "operationId": "getUserProfile" },
      "delete": { "operationId": "deleteLegacyAccount" }
    },
    "/orders": {
      "post": { "operationId": "createOrder" }
    }
  }
}"#;

const OPENAPI_YAML: &str = r#"
openapi: 3.1.0
info:
  title: Mixed Repo API
  version: "1.0.0"
paths:
  /users/{id}:
    get:
      operationId: getUserProfile
    delete:
      operationId: deleteLegacyAccount
  /orders:
    post:
      operationId: createOrder
"#;

#[test]
fn json_spec_credits_swift_and_rust_handlers_and_keeps_transitive_helpers_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"mixed-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/handlers.ts",
                r#"
import { formatUser } from "../lib/format";

export async function getUserProfile(id: string) {
  return formatUser(id);
}

export async function createOrder(payload: string) {
  return { id: payload };
}

export async function deleteLegacyAccount(id: string) {
  return id;
}
"#,
            ),
            (
                "src/lib/format.ts",
                "export function formatUser(id: string) { return id.trim(); }\n",
            ),
            (
                "ios/Sources/UserService.swift",
                r"
struct UserService {
    func load(client: ApiClient, id: String) async throws {
        _ = try await client.getUserProfile(id: id)
    }
}
",
            ),
            (
                "crates/cli/src/orders.rs",
                r#"
pub fn submit(client: &ApiClient) {
    client.create_order("ord_1");
}
"#,
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string(), "crates/**/*.rs".to_string()],
            handlers: vec!["src/routes/**/*.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(
        rel_unused_files(root, &results).is_empty(),
        "credited handler and transitive helper should stay reachable: {:?}",
        rel_unused_files(root, &results)
    );
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/handlers.ts".to_string(),
            "deleteLegacyAccount".to_string()
        )],
        "unreferenced OpenAPI operation must still be reported as unused-export"
    );
}

#[test]
fn yaml_spec_credits_matching_operations_identically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"yaml-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("specs/openapi.yaml", OPENAPI_YAML),
            (
                "src/routes/handlers.ts",
                r"
export async function getUserProfile() { return {}; }
export async function createOrder() { return {}; }
export async function deleteLegacyAccount() { return {}; }
",
            ),
            (
                "clients/api.py",
                r"
def run(client):
    client.get_user_profile()
    client.create_order()
",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "specs/openapi.yaml".to_string(),
            clients: vec!["clients/**/*.py".to_string()],
            handlers: vec![],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(rel_unused_files(root, &results).is_empty());
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/handlers.ts".to_string(),
            "deleteLegacyAccount".to_string()
        )]
    );
}

#[test]
fn commented_out_calls_do_not_credit_handlers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"comments-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/handlers.ts",
                r"
export async function getUserProfile() { return {}; }
export async function deleteLegacyAccount() { return {}; }
",
            ),
            (
                "ios/Client.swift",
                r"
// client.deleteLegacyAccount()
/*
  client.deleteLegacyAccount()
*/
func run() {
    client.getUserProfile()
}
",
            ),
            (
                "crates/cli/src/main.rs",
                r"
// client.delete_legacy_account();
fn main() {}
",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string(), "crates/**/*.rs".to_string()],
            handlers: vec!["src/routes/**/*.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/handlers.ts".to_string(),
            "deleteLegacyAccount".to_string()
        )]
    );
}

#[test]
fn handlers_glob_restricts_credits_to_matching_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"scoped-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            (
                "src/index.ts",
                r#"
import { usedHelper } from "./internal/helpers";
export const boot = usedHelper();
"#,
            ),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/users.ts",
                "export async function getUserProfile() { return {}; }\n",
            ),
            (
                "src/internal/helpers.ts",
                r"
export function usedHelper() { return 1; }
export function getUserProfile() { return 2; }
",
            ),
            (
                "ios/Client.swift",
                "func run() { client.getUserProfile() }\n",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string()],
            handlers: vec!["src/routes/**/*.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(rel_unused_files(root, &results).is_empty());
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/internal/helpers.ts".to_string(),
            "getUserProfile".to_string()
        )],
        "export outside configured handlers glob must still be reported as unused"
    );
}

#[test]
fn traversal_and_outside_symlinks_are_safely_ignored() {
    let outer = tempfile::tempdir().expect("outer tempdir");
    let project_root = outer.path().join("project");
    std::fs::create_dir_all(&project_root).expect("create project root");

    // Write a spec and client file OUTSIDE the project root.
    std::fs::write(outer.path().join("outside-openapi.json"), OPENAPI_JSON)
        .expect("write outside spec");
    std::fs::write(
        outer.path().join("OutsideClient.swift"),
        "func run() { client.getUserProfile() }\n",
    )
    .expect("write outside client");

    write_files(
        &project_root,
        &[
            (
                "package.json",
                r#"{"name":"boundary-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/users.ts",
                "export async function getUserProfile() { return {}; }\n",
            ),
        ],
    );

    #[cfg(unix)]
    {
        std::fs::create_dir_all(project_root.join("ios")).expect("create ios dir");
        std::os::unix::fs::symlink(
            outer.path().join("OutsideClient.swift"),
            project_root.join("ios/Escaped.swift"),
        )
        .expect("create client symlink");
        std::os::unix::fs::symlink(
            outer.path().join("outside-openapi.json"),
            project_root.join("escaped-openapi.json"),
        )
        .expect("create spec symlink");
    }

    let config = config_with_consumers(
        &project_root,
        vec![
            ContractConsumerConfig {
                spec: "../outside-openapi.json".to_string(),
                clients: vec!["../OutsideClient.swift".to_string()],
                handlers: vec![],
            },
            ContractConsumerConfig {
                spec: "escaped-openapi.json".to_string(),
                clients: vec!["ios/**/*.swift".to_string()],
                handlers: vec![],
            },
            ContractConsumerConfig {
                spec: "openapi.json".to_string(),
                clients: vec!["ios/**/*.swift".to_string()],
                handlers: vec![],
            },
        ],
    );

    let results = crate::run(&config).expect("analysis");
    assert_eq!(
        rel_unused_files(&project_root, &results),
        vec!["src/routes/users.ts".to_string()],
        "traversal and outside symlinks must not credit any handler"
    );
}

#[test]
fn empty_contract_consumers_keeps_default_behavior() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"default-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/users.ts",
                "export async function getUserProfile() { return {}; }\n",
            ),
            (
                "ios/Client.swift",
                "func run() { client.getUserProfile() }\n",
            ),
        ],
    );

    let config = config_with_consumers(root, vec![]);
    let results = crate::run(&config).expect("analysis");
    assert_eq!(
        rel_unused_files(root, &results),
        vec!["src/routes/users.ts".to_string()]
    );
}

#[test]
fn type_only_exports_matching_operation_id_are_not_credited() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"types-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            (
                "src/index.ts",
                r#"
import { usedType } from "./dto";
export const boot = usedType;
"#,
            ),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/orders.ts",
                "export async function createOrder() { return {}; }\n",
            ),
            (
                "src/dto.ts",
                r"
export const usedType = 1;
export interface CreateOrder { id: string; }
",
            ),
            (
                "src/orphan_types.ts",
                "export type CreateOrder = { id: string };\n",
            ),
            (
                "crates/cli/src/main.rs",
                "pub fn run(c: &Client) { c.create_order(); }\n",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["crates/**/*.rs".to_string()],
            handlers: vec![],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert_eq!(
        rel_unused_files(root, &results),
        vec!["src/orphan_types.ts".to_string()],
        "type-only file must not become a credited entry point"
    );
    let mut unused_types: Vec<(String, String)> = results
        .unused_types
        .iter()
        .map(|item| {
            let rel = item
                .export
                .path
                .strip_prefix(root)
                .unwrap_or(&item.export.path)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, item.export.export_name.clone())
        })
        .collect();
    unused_types.sort();
    assert_eq!(
        unused_types,
        vec![("src/dto.ts".to_string(), "CreateOrder".to_string())],
        "type-only export with same name as credited operation must still be reported as unused-type"
    );
}

#[test]
fn clients_negation_glob_excludes_generated_sdk_from_crediting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"negation-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/handlers.ts",
                r"
export async function getUserProfile() { return {}; }
export async function deleteLegacyAccount() { return {}; }
",
            ),
            (
                "ios/App/Profile.swift",
                "func load() { client.getUserProfile() }\n",
            ),
            (
                "ios/Generated/OpenApiClient.swift",
                r"
protocol OpenApiClient {
    func getUserProfile()
    func deleteLegacyAccount()
}
",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec![
                "ios/**/*.swift".to_string(),
                "!ios/Generated/**".to_string(),
            ],
            handlers: vec!["src/routes/**/*.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(rel_unused_files(root, &results).is_empty());
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/handlers.ts".to_string(),
            "deleteLegacyAccount".to_string()
        )],
        "generated SDK declarations excluded via negation glob must not credit unreferenced operations"
    );
}

#[test]
fn re_exported_handlers_and_pure_barrels_stay_live() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"reexport-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/handlers.ts",
                r#"
export { getUserProfile } from "./profile";
export { createOrderImpl as createOrder } from "./orders";
export { deleteLegacyAccount } from "./legacy";
"#,
            ),
            (
                "src/routes/profile.ts",
                r"
export async function getUserProfile() { return {}; }
export function unusedProfileHelper() { return 1; }
",
            ),
            (
                "src/routes/orders.ts",
                "export async function createOrderImpl() { return {}; }\n",
            ),
            (
                "src/routes/legacy.ts",
                "export async function deleteLegacyAccount() { return {}; }\n",
            ),
            (
                "ios/App.swift",
                "let a = api.getUserProfile()\nlet b = api.createOrder()\n",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string()],
            handlers: vec!["src/routes/handlers.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(
        rel_unused_files(root, &results).is_empty(),
        "re-export barrel and targets must stay reachable, got {:?}",
        rel_unused_files(root, &results)
    );
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![
            (
                "src/routes/handlers.ts".to_string(),
                "deleteLegacyAccount".to_string()
            ),
            (
                "src/routes/profile.ts".to_string(),
                "unusedProfileHelper".to_string()
            ),
        ],
        "re-exported live operations and their implementations must stay credited"
    );
}

#[test]
fn star_re_export_handler_barrel_credits_target_operations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"star-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            ("src/routes/handlers.ts", r#"export * from "./impl";"#),
            (
                "src/routes/impl.ts",
                r"
export async function getUserProfile() { return {}; }
export async function deleteLegacyAccount() { return {}; }
",
            ),
            ("ios/App.swift", "let a = api.getUserProfile()\n"),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string()],
            handlers: vec!["src/routes/handlers.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(rel_unused_files(root, &results).is_empty());
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/impl.ts".to_string(),
            "deleteLegacyAccount".to_string()
        )],
    );
}

#[test]
fn star_re_export_preserves_dotted_stems_and_respects_shadowing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"dotted-api","private":true,"type":"module","main":"src/index.ts"}"#,
            ),
            ("src/index.ts", "export const boot = true;\n"),
            ("openapi.json", OPENAPI_JSON),
            (
                "src/routes/handlers.ts",
                r#"
export * from "./users.handlers.js";
export { getUserProfile } from "./override.js";
"#,
            ),
            (
                "src/routes/users.handlers.ts",
                r"
export async function getUserProfile() { return {}; }
export async function createOrder() { return {}; }
",
            ),
            (
                "src/routes/override.ts",
                "export async function getUserProfile() { return {}; }\n",
            ),
            (
                "ios/App.swift",
                "let a = api.getUserProfile()\nlet b = api.createOrder()\n",
            ),
        ],
    );

    let config = config_with_consumers(
        root,
        vec![ContractConsumerConfig {
            spec: "openapi.json".to_string(),
            clients: vec!["ios/**/*.swift".to_string()],
            handlers: vec!["src/routes/handlers.ts".to_string()],
        }],
    );

    let results = crate::run(&config).expect("analysis");
    assert!(rel_unused_files(root, &results).is_empty());
    assert_eq!(
        unused_export_pairs(root, &results),
        vec![(
            "src/routes/users.handlers.ts".to_string(),
            "getUserProfile".to_string()
        )],
        "dotted stem export * must credit createOrder while shadowed getUserProfile stays uncredited"
    );
}
