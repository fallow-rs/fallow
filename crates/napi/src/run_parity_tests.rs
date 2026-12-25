//! The Node row of the run parity matrix. The translator is the option
//! mapping of the exported functions, [`ToApiOptions::to_api`] over
//! `map_common_options`, then [`fallow_engine::programmatic::run::resolve_programmatic_run`] with the
//! entry of the Rust API runner that the function calls.

use std::collections::BTreeSet;
use std::path::Path;

use fallow_engine::programmatic::run::parity::{
    Case, RowFailure, RowResult, assert_rows, load_cases,
};
use fallow_engine::programmatic::run::{
    EnvSnapshot, ProgrammaticEntry, Surface, resolve_programmatic_run,
};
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
) -> Option<
    napi::Result<(
        fallow_engine::programmatic::AnalysisOptions,
        ProgrammaticEntry,
    )>,
> {
    let root = Some(input.root.clone());
    let threads = Some(1);
    if function != "analyze" {
        let entry = match function {
            "project" => ProgrammaticEntry::List,
            "security" => ProgrammaticEntry::Security,
            "impactClosure" => ProgrammaticEntry::DeadCode,
            _ => return None,
        };
        let common = CommonOptionsInput {
            root,
            threads,
            production: input.bool("production"),
            ..Default::default()
        };
        return Some(map_common_options(common, env).map(|analysis| (analysis, entry)));
    }
    let result = match input.options["kind"].as_str()? {
        "dead-code" => DeadCodeOptions {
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
        "duplication" => DuplicationOptions {
            root,
            threads,
            production: input.bool("production"),
            no_package_baselines: input.bool("noPackageBaselines"),
            ..DuplicationOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::Duplication)),
        "health" => ComplexityOptions {
            root,
            threads,
            production: input.bool("production"),
            ..ComplexityOptions::default()
        }
        .to_api(env)
        .map(|options| (options.analysis, ProgrammaticEntry::Health)),
        "flags" => FeatureFlagsOptions {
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
    change: impl Fn(&mut fallow_engine::programmatic::AnalysisOptions),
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
    let mut fields = BTreeSet::new();
    if let Some(parents) = base.trim().strip_prefix("extends ") {
        for parent in parents.split(',') {
            fields.extend(declared_options(parent.trim()));
        }
    }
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

/// Serde flattens the analysis options into the public report input.
fn native_options(input: &str, native: &mut BTreeSet<String>) {
    let (_, rest) = include_str!("lib.rs")
        .split_once(&format!("struct {input} {{"))
        .unwrap();
    let (body, _) = rest.split_once("\n}").unwrap();
    let mut lines = body.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line == "#[serde(flatten)]" {
            let (_, ty) = lines.next().unwrap().split_once(':').unwrap();
            native_options(ty.trim().trim_end_matches(','), native);
            continue;
        }
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let (field, ty) = line.split_once(':').unwrap();
        let mut words = field.split('_');
        let mut name = words.next().unwrap().to_owned();
        for word in words {
            let mut chars = word.chars();
            name.push(chars.next().unwrap().to_ascii_uppercase());
            name.push_str(chars.as_str());
        }
        let js_type = match ty.trim().trim_end_matches(',') {
            "Option<bool>" => "boolean",
            "Option<String>" if name == "groupBy" => {
                r#""directory" | "owner" | "package" | "section""#
            }
            "Option<String>" if name == "codeConfig" => r#""allow" | "deny""#,
            "Option<String>" | "Option<std::path::PathBuf>" => "string",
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
}

#[test]
fn dead_code_options_match_typescript() {
    let mut native = BTreeSet::new();
    native_options("DeadCodeInput", &mut native);
    // analyze reads summary before it decodes DeadCodeInput.
    let with_summary = |summary: Value| {
        analyze(Some(
            serde_json::json!({"kind": "dead-code", "summary": summary}),
        ))
    };
    assert!(with_summary(Value::Bool(true)).is_ok());
    assert!(with_summary(Value::Bool(false)).is_ok());
    assert!(with_summary(Value::from("true")).is_err());
    assert!(native.insert("summary?: boolean".to_owned()));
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

#[test]
fn native_dead_code_lists_select_exact_rules_and_groups() {
    use fallow_types::rules::RuleSurface;

    for (name, set) in RuleSurface::DeadCode.names() {
        for (only_rules, skip_rules, expected) in [
            (
                Some(vec![name.to_owned()]),
                None,
                fallow_types::finding_filter_set::Selection::Only(set),
            ),
            (
                None,
                Some(vec![name.to_owned()]),
                fallow_types::finding_filter_set::Selection::AllExcept(set),
            ),
        ] {
            let options = DeadCodeOptions {
                only_rules,
                skip_rules,
                ..Default::default()
            }
            .to_api(EnvSnapshot::none())
            .unwrap();
            assert_eq!(options.selection, expected, "{name}");
        }
    }
}

/// Drift guard: the addon's `#[napi(js_name = ...)]` function exports must match the
/// `napi_export` column of the cross-surface capability parity table
/// (`fallow_types::mcp_manifest::CAPABILITY_PARITY`). A new export that is
/// not recorded in the table, or a stale table entry, fails here. Mirrors
/// the include_str source-scan the schemars-alias guards use.
fn scanned_function_exports() -> BTreeSet<String> {
    let source = include_str!("lib.rs");
    let mut scanned = BTreeSet::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("#[napi(js_name = \"") {
            let name = rest.split('"').next().expect("js_name literal is closed");
            let declaration = lines.next().unwrap_or_default().trim_start();
            if declaration.starts_with("pub fn ") {
                scanned.insert(name.to_string());
            }
        }
    }
    scanned
}

/// Drift guard: the root README and the package README name every
/// `#[napi(js_name = ...)]` function export.
#[test]
fn readmes_list_every_napi_export() {
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    for relative in ["README.md", "../../README.md"] {
        let path = manifest_dir.join(relative);
        let readme = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let missing: Vec<String> = scanned_function_exports()
            .into_iter()
            .filter(|name| !readme.contains(&format!("`{name}")))
            .collect();
        assert!(
            missing.is_empty(),
            "{} does not name these Node exports: {missing:?}",
            path.display()
        );
    }
}

#[test]
fn napi_exports_match_capability_parity_table() {
    let scanned: BTreeSet<String> = scanned_function_exports();
    let table: BTreeSet<String> = fallow_types::mcp_manifest::CAPABILITY_PARITY
        .iter()
        .filter_map(|row| row.napi_export)
        .map(str::to_string)
        .collect();

    assert_eq!(
        scanned, table,
        "the #[napi(js_name = ...)] exports must equal the CAPABILITY_PARITY napi_export \
         column exactly (missing => a new export is not in the table; extra => a stale \
         table entry)"
    );
}
