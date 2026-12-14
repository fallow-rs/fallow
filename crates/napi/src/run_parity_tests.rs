//! The Node row of the run parity matrix. The translator is the option
//! mapping of the exported functions, [`ToApiOptions::to_api`] over
//! `map_common_options`, then [`api::run::resolve_programmatic_run`] with the
//! entry of the Rust API runner that the function calls.

use std::collections::BTreeSet;
use std::path::Path;

use fallow_api::run::parity::{Case, RowFailure, RowResult, assert_rows, load_cases};
use fallow_api::run::{EnvSnapshot, ProgrammaticEntry, Surface, resolve_programmatic_run};
use serde_json::Value;

use super::*;

const ROW: &str = "node";

/// The options of a `node` input that change a decision, as camelCase keys.
struct NodeInput<'a> {
    root: String,
    options: &'a Value,
}

impl NodeInput<'_> {
    fn bool(&self, key: &str) -> Option<bool> {
        self.options.get(key).and_then(Value::as_bool)
    }
}

/// The analysis options and the runner entry of one exported function.
fn analysis_of(
    function: &str,
    input: &NodeInput<'_>,
    env: EnvSnapshot,
) -> Option<napi::Result<(api::AnalysisOptions, ProgrammaticEntry)>> {
    let root = Some(input.root.clone());
    let threads = Some(1);
    let result = match function {
        "detectDeadCode" => DeadCodeOptions {
            root,
            threads,
            production: input.bool("production"),
            no_package_baselines: input.bool("noPackageBaselines"),
            type_aware: input
                .options
                .get("typeAware")
                .map(|type_aware| TypeAwareOptions {
                    enabled: type_aware.get("enabled").and_then(Value::as_bool),
                    ..TypeAwareOptions::default()
                }),
            ..DeadCodeOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::DeadCode)),
        "detectDuplication" => DuplicationOptions {
            root,
            threads,
            production: input.bool("production"),
            no_package_baselines: input.bool("noPackageBaselines"),
            ..DuplicationOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::Duplication)),
        "computeHealth" => ComplexityOptions {
            root,
            threads,
            production: input.bool("production"),
            ..ComplexityOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::Health)),
        "detectFeatureFlags" => FeatureFlagsOptions {
            root,
            threads,
            production: input.bool("production"),
            ..FeatureFlagsOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::FeatureFlags)),
        _ => return None,
    };
    Some(result)
}

/// The translator of the row, with a hook that changes the API options
/// before the resolve.
fn translate_with(
    case: &Case,
    root: &Path,
    env: EnvSnapshot,
    change: impl Fn(&mut api::AnalysisOptions),
) -> RowResult {
    let input = &case.inputs[ROW];
    if input.get("not_expressible").is_some() {
        return RowResult::NotExpressible;
    }
    let function = input["function"].as_str().unwrap_or_default();
    let node = NodeInput {
        root: root.display().to_string(),
        options: input.get("options").unwrap_or(&Value::Null),
    };
    let Some(mapped) = analysis_of(function, &node, env) else {
        return RowResult::Failed(format!("the row has no function `{function}`"));
    };
    let (mut analysis, entry) = match mapped {
        Ok(mapped) => mapped,
        Err(err) => return RowResult::Failed(err.reason),
    };
    change(&mut analysis);
    match resolve_programmatic_run(&analysis, &entry) {
        Ok(run) => RowResult::Run(Box::new(run)),
        Err(err) => RowResult::Failed(err.message),
    }
}

fn translate(case: &Case, root: &Path, env: EnvSnapshot) -> RowResult {
    translate_with(case, root, env, |_| {})
}

fn failed_keys(failures: &[RowFailure]) -> Vec<(&str, &str)> {
    failures
        .iter()
        .map(|failure| (failure.case.as_str(), failure.key.as_str()))
        .collect()
}

/// Follow the same base interfaces that TypeScript includes in the public options.
fn declared_options(interface: &str) -> BTreeSet<String> {
    let source = include_str!("../types/index.d.ts");
    let header = format!("export interface {interface} ");
    let (base, rest) = source
        .split_once(&header)
        .unwrap_or_else(|| panic!("missing interface {interface}"))
        .1
        .split_once('{')
        .unwrap();
    let mut fields = match base.trim() {
        "" => BTreeSet::new(),
        parent => declared_options(parent.strip_prefix("extends ").unwrap()),
    };
    let (mut body, _) = rest.split_once("\n}").unwrap();
    while !body.trim().is_empty() {
        body = body.trim_start();
        if let Some(comment) = body.strip_prefix("/*") {
            body = comment.split_once("*/").unwrap().1;
            continue;
        }
        let (property, rest) = body.split_once(';').expect("option declaration");
        let (name, ty) = property.split_once(':').expect("option type");
        assert!(
            fields.insert(format!("{}: {}", name.trim(), ty.trim())),
            "duplicate declaration for {name}"
        );
        body = rest;
    }
    fields
}

#[test]
fn dead_code_options_match_typescript() {
    let (_, rest) = include_str!("lib.rs")
        .split_once("pub struct DeadCodeOptions {")
        .unwrap();
    let (body, _) = rest.split_once("\n}").unwrap();
    let mut native = BTreeSet::new();
    for line in body.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (field, ty) = line.strip_prefix("pub ").unwrap().split_once(':').unwrap();
        let mut words = field.split('_');
        let mut name = words.next().unwrap().to_owned();
        for word in words {
            let mut chars = word.chars();
            name.push(chars.next().unwrap().to_ascii_uppercase());
            name.push_str(chars.as_str());
        }
        let js_type = match ty.trim().trim_end_matches(',') {
            "Option<bool>" => "boolean",
            "Option<String>" => "string",
            "Option<Vec<String>>" => "string[]",
            "Option<u32>" => "number",
            "Option<TypeAwareOptions>" => "TypeAwareOptions",
            other => panic!("unknown native option type for {name}: {other}"),
        };
        assert!(
            native.insert(format!("{name}?: {js_type}")),
            "duplicate native property {name}"
        );
    }
    let declared = declared_options("DeadCodeOptions");
    assert!(
        native == declared,
        "missing from TypeScript: {:?}, missing from Rust: {:?}",
        &native - &declared,
        &declared - &native,
    );
}

#[test]
fn the_node_row_passes_every_case() {
    let cases = load_cases();
    assert_eq!(assert_rows(ROW, &cases, translate), Vec::new());
}

#[test]
fn a_translator_with_the_api_surface_fails() {
    let cases = load_cases();
    let failures = assert_rows(ROW, &cases, |case, root, env| {
        translate_with(case, root, env, |analysis| {
            if let Some(host) = analysis.host.as_mut() {
                host.surface = Surface::Api;
            }
        })
    });
    let failed = failed_keys(&failures);
    assert!(
        failed.contains(&("analyze-production-env", "surface")),
        "{failures:?}"
    );
    assert!(
        failed.contains(&("given-production-flag", "analyses.dead_code.production")),
        "{failures:?}"
    );
}

#[test]
fn a_translator_that_drops_an_explicit_production_off_fails() {
    let cases = load_cases();
    let failures = assert_rows(ROW, &cases, |case, root, env| {
        translate_with(case, root, env, |analysis| {
            if analysis.production_override == Some(false) {
                analysis.production_override = None;
            }
        })
    });
    assert!(
        failed_keys(&failures)
            .contains(&("explicit-production-off", "analyses.dead_code.production")),
        "{failures:?}"
    );
}

/// NAPI converts each Rust field name to lower camel case.
fn js_property(field: &str) -> String {
    let mut parts = field.split('_');
    let mut name = parts.next().unwrap().to_owned();
    for part in parts {
        let mut chars = part.chars();
        name.push(chars.next().unwrap().to_ascii_uppercase());
        name.push_str(chars.as_str());
    }
    name
}

#[test]
fn native_dead_code_properties_match_the_host_matrix() {
    use fallow_types::issue_filter_set::DeadCodeFilter;
    use fallow_types::issue_meta::ISSUE_KIND_META;
    use std::collections::{BTreeMap, BTreeSet};

    macro_rules! fields {
        (
            registered { $($variant:ident $field:ident $selector:literal,)* }
            inventory { $($inventory:tt)* }
            baseline { $($local:tt)* }
        ) => {{
            // Name every non-selector so that a new property needs an explicit classification.
            let DeadCodeOptions {
                root: _, config_path: _, allow_remote_extends: _, no_cache: _, threads: _,
                diff_file: _, production: _, changed_since: _, no_package_baselines: _,
                no_baseline: _, workspace: _, changed_workspaces: _, explain: _, type_aware: _,
                files: _, include_entry_exports: _, show_cascade: _, finding_ids: _,
                $($field: _,)*
            } = DeadCodeOptions::default();
            BTreeMap::from([$(
                (js_property(stringify!($field)), DeadCodeOptions {
                    $field: Some(true),
                    ..DeadCodeOptions::default()
                }.to_api(EnvSnapshot::none()).unwrap().filters.to_filter_set()),
            )*])
        }};
    }

    let fields = api::dead_code_filter_fields!(fields);
    let mut declared = BTreeSet::new();
    for row in ISSUE_KIND_META {
        if let Some(property) = row.hosts.napi.binding() {
            declared.insert(property);
            let flag = row.filter_flag.expect(row.code);
            let expected = DeadCodeFilter::from_cli_flag(flag).expect(flag);
            assert!(fields[property].iter().eq([expected]), "{}", row.code);
        }
    }
    assert!(fields.keys().map(String::as_str).eq(declared));
}
