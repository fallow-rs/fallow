//! Offline checks for the arguments and responses of the Cargo routes.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};
use syn::visit::Visit;

use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    contract_version: u32,
    min_cargo_fallow: String,
    routes: Vec<Route>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    id: String,
    argv: Vec<String>,
    mode_map: Option<BTreeMap<String, String>>,
    pub(super) exit_codes: Vec<i32>,
    root_required: Vec<String>,
    root_values: Value,
    finding_array: Option<String>,
    finding_required: Option<Vec<String>>,
    pub(super) error_code: Option<String>,
}

fn contract() -> Fixture {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/cargo-fallow-contract.json"
    ))
    .expect("cargo-fallow contract")
}

#[cfg(unix)]
pub fn route(id: &str) -> Route {
    contract()
        .routes
        .into_iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("missing cargo-fallow route {id}"))
}

pub(super) fn inspect_params(mutant_id: &str) -> MutationInspectParams {
    MutationInspectParams {
        mutant_id: mutant_id.into(),
        report: None,
        mutants: None,
        root: None,
        config: None,
        allow_remote_extends: None,
        package: None,
    }
}

pub(super) const MUTANT: &str = "6ad04d2500ebd995";
const MISSING_MAP: &str = "mutants-inspect-no-cached-map";

impl Route {
    fn is_list(&self) -> bool {
        matches!(
            self.id.as_str(),
            "mutants-list" | "mutants-list-files" | "mutants-list-in-diff"
        )
    }

    fn args(&self, mode: Option<&str>) -> Vec<String> {
        self.argv
            .iter()
            .map(|arg| match arg.as_str() {
                "--mode={mode}" => {
                    format!("--mode={}", self.mode_map.as_ref().unwrap()[mode.unwrap()])
                }
                _ => arg.clone(),
            })
            .collect()
    }

    /// The stub adds one example of each variable field to the fixed values.
    /// The field lists must match these examples in both directions.
    pub fn report(&self) -> Value {
        let mut body = self.root_values.clone();
        if self.id == MISSING_MAP {
            body["message"] =
                json!("the cache has no coverage map for this source of package `core`");
            body["help"] = json!(format!(
                "Run `cargo fallow mutants --package core --inspect {MUTANT}` once to build the map. Then run this command again."
            ));
            return body;
        }
        body["version"] = json!("0.8.0");
        if self.id == "mutants-inspect" {
            body["package"] = json!("core");
            body["mutant"] = json!({
                "id": MUTANT, "tier": "schema", "operator": "return-value", "file": "src/lib.rs",
                "line": 1, "column": 31, "replacement": "{ true }", "under_cfg": false,
                "before": "pub fn is_two(a: u32) -> bool { a == 2 }",
                "after": "pub fn is_two(a: u32) -> bool { true }"
            });
            body["coverage"] = json!({"map": "cached", "state": "covered", "tests": ["two"], "tests_without_data": []});
            return body;
        }
        body["gate_outcomes"] = json!({});
        if self.id == "check" {
            body["workspace"] = json!({"members": []});
            body["checks"] = json!(["deps", "visibility"]);
            body["sections"] = json!({"deps": {}, "visibility": {}});
        } else {
            body["summary"] = json!({});
        }
        if self.is_list() {
            if self.id == "mutants-list-in-diff" {
                body["in_diff"] = json!({"ref": "HEAD", "base": "0123456789abcdef0123456789abcdef01234567", "changed_files": 1, "mutants_outside": 0});
            }
            body["package"] = json!("core");
            body["package_version"] = json!("0.1.0");
            body["total_issues"] = json!(0);
            body["elapsed_ms"] = json!(0);
            body["stopped_by"] = Value::Null;
            body["workspace_tests"] = Value::Null;
            for name in [
                "baseline",
                "schema",
                "rebuild",
                "gaps",
                "selection",
                "guard",
            ] {
                body[name] = json!({});
            }
            body["mutants"] = json!([{
                "id": MUTANT, "tier": "schema", "operator": "return-value", "file": "src/lib.rs",
                "line": 1, "column": 31, "original": "{ a == 2 }", "replacement": "{ true }",
                "status": "pending", "retried": false, "removed_from_schema": false,
                "under_cfg": false, "duration_ms": 0, "tests_run": 0, "doctests_run": 0, "actions": []
            }]);
        } else {
            body["total_issues"] = json!(1);
            body["findings"] = json!([finding(&self.id)]);
        }
        body
    }

    fn check_response(&self) {
        let id = self.id.as_str();
        let exits: &[i32] = match id {
            "dupes" => &[0, 1],
            MISSING_MAP => &[2],
            _ => &[0],
        };
        assert_eq!(self.exit_codes, exits, "{id}");
        assert_eq!(
            self.error_code.as_deref(),
            (id == MISSING_MAP).then_some(NO_CACHED_MAP_CODE),
            "{id}"
        );
        let fixed = if id == MISSING_MAP {
            json!({"error": true, "exit_code": 2, "code": NO_CACHED_MAP_CODE})
        } else {
            let kind = if self.is_list() { "mutants" } else { id };
            json!({"protocol_version": fallow_output::wire::REPORT_PROTOCOL_VERSION,
                   "schema_version": 1, "kind": kind, "language": "rust"})
        };
        assert_eq!(self.root_values, fixed, "{id}");
        let body = self.report();
        assert_fields(id, &self.root_required, &body);
        let array = match id {
            "mutants-inspect" | MISSING_MAP => None,
            _ if self.is_list() => Some("mutants"),
            _ => Some("findings"),
        };
        assert_eq!(self.finding_array.as_deref(), array, "{id}");
        match array {
            Some(name) => {
                assert_fields(id, self.finding_required.as_ref().unwrap(), &body[name][0]);
            }
            None => assert!(self.finding_required.is_none(), "{id}"),
        }
    }
}

fn finding(id: &str) -> Value {
    match id {
        "check" => json!({
            "id": "e5f3a4ba715f5916", "check": "deps", "rule": "unused-dependency",
            "severity": "error", "message": "Remove the unused dependency.",
            "location": {"path": "Cargo.toml", "line": 8}, "actions": []
        }),
        "dupes" => json!({
            "fingerprint": "dup:a966ed2f", "instances": [], "token_count": 78, "line_count": 19,
            "actions": [{"type": "extract-shared", "auto_fixable": false, "description": "Extract shared code."}]
        }),
        "complexity" => json!({
            "path": "src/lib.rs", "name": "branchy", "line": 4, "col": 8,
            "cyclomatic": 7, "cognitive": 10, "line_count": 16, "param_count": 2,
            "exceeded": "both", "severity": "moderate", "actions": []
        }),
        "boundaries" => json!({
            "rule": "core-stays-below-app", "kind": "crate-dependency", "from": "core", "to": "app",
            "path": "Cargo.toml", "line": 8, "col": 1, "message": "Remove the dependency.", "actions": []
        }),
        _ => panic!("unexpected finding for {id}"),
    }
}

fn assert_fields(id: &str, required: &[String], object: &Value) {
    let mut fields = object.as_object().unwrap().keys().collect::<Vec<_>>();
    fields.sort_unstable();
    let mut required = required.iter().collect::<Vec<_>>();
    required.sort_unstable();
    assert_eq!(required, fields, "{id} required fields");
}

/// Count each constructor and argument list, even if a new route shares a subcommand.
#[derive(Default)]
struct Sites {
    builders: Vec<String>,
    constructors: Vec<String>,
    commands: Vec<String>,
    function: String,
}

impl<'ast> Visit<'ast> for Sites {
    fn visit_signature(&mut self, sig: &'ast syn::Signature) {
        self.function = sig.ident.to_string();
        self.visit_return_type(&sig.output);
    }

    fn visit_type_path(&mut self, ty: &'ast syn::TypePath) {
        if ty
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "RustCall")
        {
            self.builders.push(self.function.clone());
        }
        syn::visit::visit_type_path(self, ty);
    }

    fn visit_expr_struct(&mut self, expr: &'ast syn::ExprStruct) {
        if expr.path.is_ident("RustCall") {
            self.constructors.push(self.function.clone());
        }
        syn::visit::visit_expr_struct(self, expr);
    }

    fn visit_expr_call(&mut self, expr: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*expr.func
            && path.path.is_ident("base_args")
        {
            self.commands.push(self.function.clone());
        }
        syn::visit::visit_expr_call(self, expr);
    }
}

pub(super) struct Case {
    pub(super) id: &'static str,
    builder: &'static str,
    supported: &'static [&'static str],
    supplied: Vec<String>,
    pub(super) call: RustCall,
    mode: Option<&'static str>,
}

pub(super) fn cases() -> Vec<Case> {
    let manifest = Path::new("{manifest_path}");
    macro_rules! case {
        ($id:expr, $builder:ident, $params:expr, $supported:ident, $mode:expr) => {
            Case {
                id: $id,
                builder: stringify!($builder),
                supported: $supported,
                supplied: unsupported_params(&$params, &["root"]),
                call: $builder(&$params, manifest).expect($id),
                mode: $mode,
            }
        };
    }
    let dupes = |mode: &'static str| {
        let params = FindDuplicationParams {
            mode: Some(mode.into()),
            min_tokens: Some(10),
            min_lines: Some(2),
            threshold: Some(2.5),
            ..FindDuplicationParams::default()
        };
        case!(
            "dupes",
            duplication_call,
            params,
            DUPLICATION_PARAMS,
            Some(mode)
        )
    };
    let health = HealthParams {
        max_cyclomatic: Some(2),
        max_cognitive: Some(3),
        ..HealthParams::default()
    };
    let architecture = ArchitectureParams {
        only_rules: Some(vec!["boundaries".into()]),
        ..ArchitectureParams::default()
    };
    let list = |id, all, changed_since, paths| {
        let params = MutationPlanParams {
            package: Some("{package}".into()),
            all,
            changed_since,
            paths,
            ..MutationPlanParams::default()
        };
        case!(id, mutation_plan_call, params, MUTATION_PLAN_PARAMS, None)
    };
    let inspect = MutationInspectParams {
        package: Some("{package}".into()),
        ..inspect_params("{mutant_id}")
    };
    vec![
        case!(
            "check",
            analyze_call,
            AnalyzeParams::default(),
            ANALYZE_PARAMS,
            None
        ),
        dupes("exact"),
        dupes("loose"),
        case!("complexity", health_call, health, HEALTH_PARAMS, None),
        case!(
            "boundaries",
            architecture_call,
            architecture,
            ARCHITECTURE_PARAMS,
            None
        ),
        list("mutants-list", Some(true), None, None),
        list(
            "mutants-list-in-diff",
            None,
            Some("{changed_since}".into()),
            None,
        ),
        list(
            "mutants-list-files",
            None,
            None,
            Some(vec!["{file_1}".into(), "{file_2}".into()]),
        ),
        case!(
            "mutants-inspect",
            mutation_inspect_call,
            inspect,
            MUTATION_INSPECT_PARAMS,
            None
        ),
        case!(
            MISSING_MAP,
            mutation_inspect_call,
            inspect,
            MUTATION_INSPECT_PARAMS,
            None
        ),
    ]
}

#[test]
fn cargo_fallow_contract_matches_every_route() {
    let contract = contract();
    assert_eq!(contract.contract_version, 1);
    assert_eq!(contract.min_cargo_fallow, "0.8.0");
    let mut routes = BTreeMap::new();
    for route in &contract.routes {
        route.check_response();
        let id = route.id.as_str();
        assert_eq!(route.mode_map.is_some(), id == "dupes", "{id}");
        if let Some(modes) = &route.mode_map {
            assert_eq!(modes.len(), 2);
        }
        assert!(routes.insert(id, route).is_none(), "duplicate route {id}");
    }
    let mut ids = BTreeSet::new();
    let mut untested = BTreeMap::new();
    for case in cases() {
        let id = case.id;
        let route = routes
            .get(id)
            .unwrap_or_else(|| panic!("missing route {id}"));
        assert_eq!(case.call.args, route.args(case.mode), "{id}");
        ids.insert(id);
        let params = untested
            .entry(case.builder.to_owned())
            .or_insert_with(|| BTreeSet::from_iter(case.supported.iter().copied()));
        params.remove("root");
        for name in &case.supplied {
            params.remove(name.as_str());
        }
    }
    for (builder, params) in &untested {
        assert!(
            params.is_empty(),
            "{builder} has untested parameters: {params:?}"
        );
    }
    assert_eq!(ids, routes.keys().copied().collect());
    let mut sites = Sites::default();
    sites.visit_file(&syn::parse_file(include_str!("rust.rs")).unwrap());
    sites.builders.sort_unstable();
    sites.constructors.sort_unstable();
    sites.commands.sort_unstable();
    let expected = untested.into_keys().collect::<Vec<_>>();
    assert_eq!(sites.builders, expected, "RustCall return types");
    assert_eq!(sites.constructors, expected, "RustCall constructors");
    assert_eq!(sites.commands, expected, "base_args calls");
}
