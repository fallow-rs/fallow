use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_config::{FallowConfig, OutputFormat};
use rustc_hash::FxHashMap;

use super::{Abstain, FnId, GateStats, ReasonCount};
use crate::extract::ModuleInfo;
use crate::graph::ModuleGraph;
use crate::results::{AnalysisResults, ConstantParameterReason};

/// The abstain reason of each function in each analyzed project, keyed by
/// the module path.
static ABSTAINED: Mutex<Vec<(PathBuf, String, &'static str)>> = Mutex::new(Vec::new());

/// The gate counts of each analyzed project, with the module paths of the
/// project.
static STATS: Mutex<Vec<(Vec<PathBuf>, GateStats)>> = Mutex::new(Vec::new());

pub(super) fn record(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    abstained: &FxHashMap<FnId, Abstain>,
    stats: Option<&GateStats>,
) {
    if let Some(stats) = stats {
        let paths = graph
            .modules()
            .iter()
            .map(|node| node.path.clone())
            .collect();
        STATS
            .lock()
            .expect("recorder lock")
            .push((paths, stats.clone()));
    }
    let by_file: FxHashMap<_, _> = modules.iter().map(|m| (m.file_id, m)).collect();
    let mut rows = ABSTAINED.lock().expect("recorder lock");
    for (&(file, index), reason) in abstained {
        let Some(node) = graph.module(file) else {
            continue;
        };
        let Some(name) = by_file
            .get(&file)
            .and_then(|module| module.function_contracts.as_deref())
            .and_then(|facts| facts.declarations.get(index as usize))
            .map(|contract| contract.binding_name.to_string())
        else {
            continue;
        };
        rows.push((node.path.clone(), name, reason.code()));
    }
}

fn reason_for(root: &Path, file: &str, function: &str) -> Option<&'static str> {
    let path = root.join(file);
    ABSTAINED
        .lock()
        .expect("recorder lock")
        .iter()
        .find(|(module, name, _)| {
            name == function
                && (module == &path || dunce::canonicalize(module).ok().as_ref() == Some(&path))
        })
        .map(|(_, _, reason)| *reason)
}

struct Project {
    _directory: tempfile::TempDir,
    root: PathBuf,
    results: AnalysisResults,
}

type Row = (String, ConstantParameterReason, Option<String>);

impl Project {
    fn findings(&self, function: &str) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .results
            .constant_parameters
            .iter()
            .filter(|finding| finding.parameter.function_name == function)
            .map(|finding| {
                (
                    finding.parameter.parameter_name.clone(),
                    finding.parameter.reason,
                    finding
                        .parameter
                        .value
                        .as_ref()
                        .map(|value| value.text.clone()),
                )
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    }

    fn reason(&self, file: &str, function: &str) -> Option<&'static str> {
        reason_for(&self.root, file, function)
    }

    fn stats(&self) -> GateStats {
        STATS
            .lock()
            .expect("recorder lock")
            .iter()
            .find(|(paths, _)| paths.iter().any(|path| path.starts_with(&self.root)))
            .map(|(_, stats)| stats.clone())
            .expect("gate stats of the project")
    }
}

fn write_project(
    package: &serde_json::Value,
    files: &[(&str, &str)],
) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("temporary project");
    let root = dunce::canonicalize(directory.path()).expect("canonical root");
    std::fs::write(root.join("package.json"), package.to_string()).expect("package.json");
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, source).expect("source");
    }
    (directory, root)
}

/// The unit test build of the detector records gate counts and abstentions.
/// The engine links the normal build, so use its parser and run the local
/// detector on the parsed fixture.
fn run_detectors(config: fallow_config::ResolvedConfig) -> AnalysisResults {
    let parts = fallow_engine::session::AnalysisSession::from_resolved_config(config)
        .expect("load session")
        .parsed_parts(false);
    let candidates = parts.files.iter().map(|file| file.path.clone()).collect();
    let discovery = crate::AnalysisDiscovery::from_parts(
        parts.files,
        parts.workspaces,
        fallow_config::load_dir_package_json(&parts.config.root),
        candidates,
        0.0,
        0.0,
    );
    let prelude = crate::prepare_dead_code_backend_prelude(&parts.config, discovery)
        .expect("prepare detector inputs");
    let entries = crate::discover_dead_code_entry_points(&prelude, &parts.modules);
    let mut resolved = crate::resolve_dead_code_imports(&prelude, &parts.modules);
    let built =
        crate::build_dead_code_graph(&prelude, &mut resolved.project, &entries, &parts.modules);
    crate::run_dead_code_detectors(
        &prelude,
        &built.graph,
        &resolved.project.modules,
        &parts.modules,
        &entries,
        crate::DeadCodeDetectorOptions::default(),
    )
    .results
}

fn analyze_with(
    package: &serde_json::Value,
    config: &serde_json::Value,
    files: &[(&str, &str)],
) -> Project {
    let (directory, root) = write_project(package, files);
    let mut config = config.clone();
    config["rules"] = serde_json::json!({ "constant-parameter": "warn" });
    let config: FallowConfig = serde_json::from_value(config).expect("valid config");
    let config = config.resolve(root.clone(), OutputFormat::Human, 2, true, true, None);
    let results = run_detectors(config);
    Project {
        _directory: directory,
        root,
        results,
    }
}

fn private_package() -> serde_json::Value {
    serde_json::json!({ "name": "fixture", "private": true })
}

fn entry_config() -> serde_json::Value {
    serde_json::json!({ "entry": ["src/main.ts"] })
}

fn analyze(files: &[(&str, &str)]) -> Project {
    analyze_with(&private_package(), &entry_config(), files)
}

const FORMAT: &str = "export function format(value: number, compact: boolean, locale?: string) {\n  if (compact) return String(value);\n  return value.toLocaleString(locale);\n}\n";
const MAIN: &str =
    "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";

fn base_with<'a>(extra: &[(&'a str, &'a str)], main: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut files = vec![("src/format.ts", FORMAT), ("src/main.ts", main)];
    files.extend_from_slice(extra);
    files
}

fn never_passed_locale() -> Vec<Row> {
    vec![(
        "locale".to_string(),
        ConstantParameterReason::NeverPassed,
        None,
    )]
}

fn assert_abstains(project: &Project, file: &str, function: &str, reason: &str) {
    assert!(
        project.findings(function).is_empty(),
        "{reason}: unexpected findings {:?}",
        project.findings(function)
    );
    assert_eq!(project.reason(file, function), Some(reason));
}

/// The control project reports both parameters, so each variant below
/// proves that its own condition stops the finding.
#[test]
fn reports_an_identical_argument_and_a_parameter_that_no_call_passes() {
    let project = analyze(&base_with(&[], MAIN));
    assert_eq!(
        project.findings("format"),
        vec![
            (
                "compact".to_string(),
                ConstantParameterReason::IdenticalArgument,
                Some("true".to_string())
            ),
            (
                "locale".to_string(),
                ConstantParameterReason::NeverPassed,
                None
            ),
        ]
    );
    let compact = project
        .results
        .constant_parameters
        .iter()
        .find(|finding| finding.parameter.parameter_name == "compact")
        .expect("compact finding");
    assert_eq!(compact.parameter.condition_reads, 1);
    assert_eq!(compact.parameter.call_site_count, 3);
    assert_eq!(compact.parameter.parameter_index, 1);
    assert_eq!(compact.parameter.line, 1);
    assert_eq!(compact.parameter.col, 38);
    assert_eq!(compact.parameter.inspected_call_sites.len(), 3);
    assert_eq!(compact.parameter.inspected_call_sites[0].line, 2);
}

#[test]
fn a_parse_error_blocks_each_function_that_the_broken_module_can_import() {
    let broken = "import { format } from './format';\nformat(4, false);\nexport const = ;\n";
    let main = "import { format } from './format';\nimport './broken';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let project = analyze(&base_with(&[("src/broken.ts", broken)], main));
    assert_abstains(&project, "src/format.ts", "format", "parse-incomplete");
}

#[test]
fn a_parse_error_in_a_module_that_imports_no_project_module_keeps_the_findings() {
    let package = serde_json::json!({
        "name": "fixture",
        "private": true,
        "dependencies": { "react": "^18.0.0" }
    });
    let broken = "import React from 'react';\nimport { join } from 'node:path';\nconst url = new URL('https://example.com');\nexport const = ;\n";
    let declaration = "declare function broken(: void;\n";
    let project = analyze_with(
        &package,
        &entry_config(),
        &base_with(
            &[("src/broken.ts", broken), ("src/types.d.ts", declaration)],
            MAIN,
        ),
    );
    assert_eq!(project.findings("format").len(), 2);
}

fn workspace_files(broken: &str) -> Vec<(&str, &str)> {
    vec![
        (
            "packages/ui/package.json",
            r#"{ "name": "@acme/ui", "private": true }"#,
        ),
        ("packages/ui/src/format.ts", FORMAT),
        (
            "packages/app/package.json",
            r#"{ "name": "app", "private": true, "dependencies": { "@acme/ui": "workspace:*" } }"#,
        ),
        (
            "packages/app/src/main.ts",
            "import { format } from '@acme/ui/src/format';\nimport './broken';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n",
        ),
        ("packages/app/src/broken.ts", broken),
    ]
}

#[test]
fn a_parse_error_blocks_the_workspace_package_that_it_imports() {
    let package = serde_json::json!({
        "name": "root",
        "private": true,
        "workspaces": ["packages/*"]
    });
    let config = serde_json::json!({ "entry": ["packages/app/src/main.ts"] });
    let control = analyze_with(
        &package,
        &config,
        &workspace_files("export const value = 1;\n"),
    );
    assert_eq!(control.findings("format").len(), 2);

    let project = analyze_with(
        &package,
        &config,
        &workspace_files("import { format } from '@acme/ui/src/format';\nexport const = ;\n"),
    );
    assert_abstains(
        &project,
        "packages/ui/src/format.ts",
        "format",
        "parse-incomplete",
    );
}

#[test]
fn an_inline_script_with_a_root_relative_import_abstains() {
    let html = "<!doctype html>\n<script type=\"module\">\n  import { format } from '/src/format.ts';\n  format(4, false);\n</script>\n";
    let config = serde_json::json!({ "entry": ["src/main.ts", "index.html"] });
    let project = analyze_with(
        &private_package(),
        &config,
        &base_with(&[("index.html", html)], MAIN),
    );
    assert_abstains(&project, "src/format.ts", "format", "template-callers");
}

#[test]
fn a_dependency_name_that_a_project_path_reuses_blocks_that_path() {
    let package = serde_json::json!({
        "name": "fixture",
        "private": true,
        "dependencies": { "lib": "^1.0.0" }
    });
    let main = "import { format } from './lib/format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let broken = "import { format } from 'lib/format';\nexport const = ;\n";
    let project = analyze_with(
        &package,
        &entry_config(),
        &[
            ("src/lib/format.ts", FORMAT),
            ("src/main.ts", main),
            ("src/broken.ts", broken),
        ],
    );
    assert_abstains(&project, "src/lib/format.ts", "format", "parse-incomplete");
}

#[test]
fn a_parse_error_with_a_computed_or_unknown_import_blocks_each_export() {
    for broken in [
        "const m = await import('./form' + 'at');\nexport const = ;\n",
        "const m = require(name);\nexport const = ;\n",
        "const m = import(`./${name}`);\nexport const = ;\n",
        "import { format } from '@/format';\nexport const = ;\n",
    ] {
        let project = analyze(&base_with(&[("src/broken.ts", broken)], MAIN));
        assert_abstains(&project, "src/format.ts", "format", "parse-incomplete");
    }
}

#[test]
fn an_open_contract_abstains() {
    let format = "export function format(value: number, compact: boolean) {\n  if (compact) return arguments.length;\n  return value;\n}\n";
    let project = analyze(&[("src/format.ts", format), ("src/main.ts", MAIN)]);
    assert_abstains(&project, "src/format.ts", "format", "open-contract");
}

#[test]
fn a_public_api_export_abstains() {
    let package = serde_json::json!({
        "name": "fixture",
        "version": "1.0.0",
        "exports": { "./format": "./src/format.ts" }
    });
    let project = analyze_with(&package, &entry_config(), &base_with(&[], MAIN));
    assert_abstains(&project, "src/format.ts", "format", "public-api");
}

#[test]
fn a_public_visibility_tag_abstains() {
    let format = "/** @public */\nexport function format(value: number, compact: boolean) {\n  return compact ? value : 0;\n}\n";
    let project = analyze(&[("src/format.ts", format), ("src/main.ts", MAIN)]);
    assert_abstains(&project, "src/format.ts", "format", "public-api");
}

#[test]
fn an_entry_point_export_abstains() {
    let config = serde_json::json!({ "entry": ["src/main.ts", "src/format.ts"] });
    let project = analyze_with(&private_package(), &config, &base_with(&[], MAIN));
    assert_abstains(&project, "src/format.ts", "format", "entry-export");
}

#[test]
fn a_dynamically_loaded_module_abstains() {
    let config = serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/format.ts"]
    });
    let project = analyze_with(&private_package(), &config, &base_with(&[], MAIN));
    assert_abstains(&project, "src/format.ts", "format", "entry-export");
}

#[test]
fn a_dynamic_import_abstains() {
    let main = "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\nexport const later = () => import('./format');\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "dynamic-import");
}

const OPAQUE: &str = "const name = process.argv[2];\n";
const OPAQUE_REASON: &str = "opaque-module-load";

fn main_with(load: &str) -> String {
    format!("{MAIN}{OPAQUE}{load}")
}

fn analyze_load(extra: &[(&str, &str)], load: &str) -> Project {
    let main = main_with(load);
    analyze(&base_with(extra, &main))
}

#[test]
fn a_load_with_an_unknown_source_that_reads_the_export_name_abstains() {
    for load in [
        "const mod = await import(name);\nmod.format(4, false);\n",
        "const mod = await import(name);\nmod?.format?.(4, false);\n",
        "const mod = await import(name);\nmod['format'](4, false);\n",
        "const { format: f, default: h } = await import(name);\nf(4, false);\n",
        "const mod = await import(name);\nif ('format' in mod) console.log(1);\n",
        "import(name).then((m) => m.format(4, false));\n",
        "import(name).then(({ format }) => format(4, false));\n",
        "require(name).format(4, false);\n",
        "const mod = require(name);\nmod.format(4, false);\n",
        "(await import(name)).format(4, false);\n",
    ] {
        let project = analyze_load(&[], load);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

#[test]
fn a_load_with_an_unknown_source_that_reads_another_name_keeps_the_finding() {
    for load in [
        "const mod = await import(name);\nmod.other(4, false);\n",
        "const { other } = await import(name);\nother();\n",
        "import(name).then((m) => m.other());\n",
        "require(name).other();\n",
    ] {
        let project = analyze_load(&[], load);
        assert_eq!(project.findings("format").len(), 2, "{load}");
        assert_eq!(project.reason("src/format.ts", "format"), None, "{load}");
    }
}

#[test]
fn a_discarded_load_with_an_unknown_source_blocks_nothing() {
    for load in [
        "await import(name);\n",
        "require(name);\n",
        "void import(name);\n",
        "import(name).catch(() => {});\n",
        "import(name).then(() => console.log('loaded'));\n",
    ] {
        let project = analyze_load(&[], load);
        assert_eq!(project.findings("format").len(), 2, "{load}");
    }
}

#[test]
fn a_load_with_an_unknown_source_whose_value_escapes_blocks_each_export() {
    for load in [
        "export const later = () => import(name);\n",
        "export async function get() { return await import(name); }\n",
        "const mod = await import(name);\nconst alias = mod;\nalias.other();\n",
        "let mod;\nmod = await import(name);\nmod.other();\n",
        "console.log(await import(name));\n",
        "await Promise.all([import(name)]);\n",
        "export const box = { mod: await import(name) };\n",
        "export const list = [await import(name)];\n",
        "const mod = await import(name);\nexport { mod };\n",
        "export const copy = { ...(await import(name)) };\n",
        "Object.assign({}, await import(name));\n",
        "const mod = await import(name);\nfor (const key in mod) console.log(key);\n",
        "const mod = await import(name);\nObject.values(mod);\n",
        "const mod = await import(name);\nmod[process.argv[3]](4, false);\n",
        "require(name)();\n",
        "new (require(name))();\n",
        "const { other, ...rest } = await import(name);\n",
        "import(name).then(console.log);\n",
        "export const later = () => import(`${name}`);\n",
        "export const later = () => require(name);\n",
        "const r = require;\nr(name);\n",
    ] {
        let project = analyze_load(&[], load);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

#[test]
fn a_default_read_blocks_only_the_default_export() {
    let pad = "export default function pad(s: string, n: number) { return s + n; }\n";
    let load = "import pad from './pad';\npad('a', 1);\npad('b', 1);\n(await import(name)).default('c', 2);\n";
    let project = analyze_load(&[("src/pad.ts", pad)], load);
    assert_eq!(project.findings("format").len(), 2);
    assert_abstains(&project, "src/pad.ts", "pad", OPAQUE_REASON);
}

#[test]
fn a_read_through_a_re_export_blocks_the_origin_function() {
    for (barrel, load) in [
        (
            "export { format as leftPad } from './format';\n",
            "import './barrel';\nconst mod = await import(name);\nmod.leftPad(4, false);\n",
        ),
        (
            "export * as ns from './format';\n",
            "import './barrel';\nconst mod = await import(name);\nmod.ns.format(4, false);\n",
        ),
    ] {
        let project = analyze_load(&[("src/barrel.ts", barrel)], load);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

const LOADER: &str = "export const load = async (path: string) => await import(path);\n";
const MIGRATE: &str =
    "export function migrate(step: number, dry: boolean) { return dry ? step : step + 1; }\n";

/// A project whose `src/run.ts` holds `run`, and whose `src/load.ts` holds
/// `loader`. `format` and `migrate` each have two calls with a constant
/// argument.
fn analyze_loader(loader: &str, run: &str) -> Project {
    let main = format!(
        "import {{ migrate }} from './migrate';\nimport './run';\n{MAIN}migrate(1, true);\nmigrate(2, true);\n"
    );
    analyze(&base_with(
        &[
            ("src/load.ts", loader),
            ("src/migrate.ts", MIGRATE),
            ("src/run.ts", run),
        ],
        &main,
    ))
}

fn assert_blocks_only_migrate(project: &Project, case: &str) {
    assert_eq!(project.findings("format").len(), 2, "{case}");
    assert_eq!(project.reason("src/format.ts", "format"), None, "{case}");
    assert!(project.findings("migrate").is_empty(), "{case}");
    assert_eq!(
        project.reason("src/migrate.ts", "migrate"),
        Some(OPAQUE_REASON),
        "{case}"
    );
}

#[test]
fn each_read_of_a_loader_result_blocks_the_name() {
    let head = "import { load } from './load';\nconst name = process.argv[2];\n";
    for read in [
        "(await load(name)).migrate();\n",
        "const { migrate } = await load(name);\n",
        "load(name).then((m) => m.migrate());\n",
        "load(name).catch(() => null).then((m) => m.migrate());\n",
        "if ('migrate' in (await load(name))) console.log(1);\n",
        "await load(name);\nconst mod = await load(name);\nmod.migrate();\n",
    ] {
        let run = format!("{head}{read}");
        assert_blocks_only_migrate(&analyze_loader(LOADER, &run), &run);
    }
}

#[test]
fn each_loader_shape_counts_as_a_loader() {
    let run = "import { load } from './load';\nconst name = process.argv[2];\nconst mod = await load(name);\nmod.migrate();\n";
    let sync =
        "import { load } from './load';\nconst name = process.argv[2];\nload(name).migrate();\n";
    let then = "import { load } from './load';\nconst name = process.argv[2];\nload(name).then((m) => m.migrate());\n";
    for (loader, run) in [
        (
            "export async function load(path: string) {\n  const mod = await import(path);\n  return mod;\n}\n",
            run,
        ),
        (
            "export function load(path: string) {\n  return import(path);\n}\n",
            then,
        ),
        (
            "export const load = (path: string) => import(path).catch(() => null);\n",
            run,
        ),
        (
            "export const load = function (path: string) { return require(path); };\n",
            sync,
        ),
        (
            "export const load = (path: string) => require(path);\n",
            sync,
        ),
        (
            "const raw = (path: string) => import(path);\nexport const load = async (path: string) => raw(path);\n",
            run,
        ),
    ] {
        assert_blocks_only_migrate(&analyze_loader(loader, run), loader);
    }
}

#[test]
fn a_loader_that_its_own_module_calls_blocks_the_names() {
    // The import keeps `run.ts` a module: the top-level bindings of a
    // classic script are globals that other scripts can call.
    let run = format!(
        "import './migrate';\n{LOADER}const name = process.argv[2];\n(await load(name)).migrate();\n"
    )
    .replace("export const load", "const load");
    assert_blocks_only_migrate(&analyze_loader(LOADER, &run), &run);
}

#[test]
fn a_function_that_returns_a_loader_result_is_a_loader() {
    let loader = format!(
        "{LOADER}export async function open(path: string) {{\n  const mod = await load(path);\n  return mod;\n}}\n"
    );
    let run = "import { open } from './load';\nconst name = process.argv[2];\nconst mod = await open(name);\nmod.migrate();\n";
    assert_blocks_only_migrate(&analyze_loader(&loader, run), run);
}

#[test]
fn a_loader_that_a_barrel_re_exports_blocks_the_names() {
    let main = format!(
        "import {{ migrate }} from './migrate';\nimport './run';\n{MAIN}migrate(1, true);\nmigrate(2, true);\n"
    );
    let run = "import { load } from './barrel';\nconst name = process.argv[2];\n(await load(name)).migrate();\n";
    let project = analyze(&base_with(
        &[
            ("src/load.ts", LOADER),
            ("src/barrel.ts", "export { load } from './load';\n"),
            ("src/migrate.ts", MIGRATE),
            ("src/run.ts", run),
        ],
        &main,
    ));
    assert_blocks_only_migrate(&project, run);
}

#[test]
fn a_loader_result_or_a_loader_that_escapes_blocks_each_export() {
    let head = "import { load } from './load';\nconst name = process.argv[2];\n";
    for read in [
        "console.log(await load(name));\n",
        "const mod = await load(name);\nconst alias = mod;\nalias.migrate();\n",
        "const promise = load(name);\n",
        "[name].map(load);\n",
        "load.call(null, name);\n",
        "load?.(name);\n",
        "const mod = await import(name);\nmod.load('x');\n",
    ] {
        let run = format!("{head}{read}");
        let project = analyze_loader(LOADER, &run);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

#[test]
fn a_fallback_between_a_loaded_value_and_its_members_blocks_only_the_names() {
    let head = "const name = process.argv[2];\nconst mod = await import(name);\n";
    for read in [
        "const api = mod.default ?? mod;\napi.migrate();\n",
        "const api = mod.default || mod;\napi.migrate();\n",
        "const api = mod.default ? mod.default : mod;\napi.migrate();\n",
    ] {
        let run = format!("{head}{read}");
        assert_blocks_only_migrate(&analyze_loader(LOADER, &run), &run);
    }
    let loader = "export async function load(path: string) {\n  const mod = await import(path);\n  return mod.default ?? mod;\n}\n";
    let run = "import { load } from './load';\nconst name = process.argv[2];\nconst api = await load(name);\napi.migrate();\n";
    assert_blocks_only_migrate(&analyze_loader(loader, run), run);
}

#[test]
fn a_fallback_to_another_value_blocks_each_export() {
    let head = "const name = process.argv[2];\nconst mod = await import(name);\n";
    for read in [
        "const api = mod ?? globalThis;\napi.migrate();\n",
        "const api = process.env.X ? mod : {};\napi.migrate();\n",
    ] {
        let run = format!("{head}{read}");
        let project = analyze_loader(LOADER, &run);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

#[test]
fn a_loader_that_an_entry_point_exports_blocks_each_export() {
    let main = format!("{MAIN}export const load = async (path: string) => await import(path);\n");
    let project = analyze(&base_with(&[], &main));
    assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
}

#[test]
fn a_data_file_suffix_is_not_an_unknown_source() {
    let data = "console.log(await import(`@/locales/${name}.json`));\n";
    assert_eq!(analyze_load(&[], data).findings("format").len(), 2);
    let relative = "console.log(await import(`./locales/${name}.json`));\n";
    assert_eq!(analyze_load(&[], relative).findings("format").len(), 2);
    let required = "console.log(require('@/styles/' + name + '.css'));\n";
    assert_eq!(analyze_load(&[], required).findings("format").len(), 2);
    let mapped = "console.log(await import(`#i18n/${name}.json`));\n";
    let project = analyze_load(&[], mapped);
    assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
}

#[test]
fn a_require_of_an_unknown_source_in_another_module_abstains() {
    let main = format!("import './legacy';\n{MAIN}");
    let legacy = "const mod = require(process.env.TARGET);\nmod.format(4, false);\n";
    let project = analyze(&base_with(&[("src/legacy.js", legacy)], &main));
    assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    let stats = project.stats();
    let opaque = stats
        .reasons
        .iter()
        .find(|(reason, _)| reason.code() == OPAQUE_REASON)
        .map(|(_, count)| *count);
    assert_eq!(
        opaque,
        Some(ReasonCount {
            first: 1,
            any: 1,
            only: 1
        })
    );
}

#[test]
fn a_dynamic_import_pattern_blocks_only_the_files_it_matches() {
    let plugin = "export function boot(level: number) { return level; }\n";
    let load = "export const later = () => import(`./plugins/${name}.ts`);\n";
    let project = analyze_load(&[("src/plugins/boot.ts", plugin)], load);
    assert_eq!(project.findings("format").len(), 2);
    assert_eq!(project.reason("src/format.ts", "format"), None);
    assert_eq!(
        project.reason("src/plugins/boot.ts", "boot"),
        Some("dynamic-import")
    );
}

#[test]
fn a_function_that_no_export_exposes_stays_a_candidate() {
    let local = "function scale(n: number, flag: boolean) { return flag ? n : 0; }\nscale(1, true);\nscale(2, true);\n";
    let project = analyze_load(
        &[],
        &format!(
            "{local}const mod = await import(name);\nmod.scale(4, false);\nconsole.log(mod);\n"
        ),
    );
    assert_eq!(
        project.findings("scale"),
        vec![(
            "flag".to_string(),
            ConstantParameterReason::IdenticalArgument,
            Some("true".to_string())
        )]
    );
    assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
}

#[test]
fn an_opaque_load_in_a_test_file_counts_only_when_the_file_is_analyzed() {
    let test = "const name = process.argv[2];\ntest('x', async () => {\n  const mod = await import(name);\n  mod.format(4, false);\n});\n";
    let files = base_with(&[("src/format.test.ts", test)], MAIN);
    let default = analyze(&files);
    assert_abstains(&default, "src/format.ts", "format", OPAQUE_REASON);
    let production = analyze_with(
        &private_package(),
        &serde_json::json!({ "entry": ["src/main.ts"], "production": true }),
        &files,
    );
    assert_eq!(production.findings("format").len(), 2);
}

#[test]
fn an_opaque_load_blocks_the_type_aware_class_candidates() {
    let store = "export class Store {\n  save(id: string, retries: number): string { return id + retries; }\n}\n";
    let main = "import { Store } from './store';\nconst store = new Store();\nstore.save('a', 1);\nstore.save('b', 1);\n";
    let config = serde_json::json!({ "entry": ["src/main.ts"], "typeAware": { "enabled": true } });
    let classes = |main: &str| -> Vec<String> {
        analyze_with(
            &private_package(),
            &config,
            &[("src/store.ts", store), ("src/main.ts", main)],
        )
        .results
        .constant_parameter_candidates
        .classes
        .iter()
        .map(|class| class.class_name.clone())
        .collect()
    };
    assert_eq!(classes(main), vec!["Store".to_string()]);
    let other = format!("{main}{OPAQUE}const mod = await import(name);\nmod.Other;\n");
    assert_eq!(classes(&other), vec!["Store".to_string()]);
    let read = format!("{main}{OPAQUE}const mod = await import(name);\nnew mod.Store();\n");
    assert!(classes(&read).is_empty());
    let escape = format!("{main}{OPAQUE}export const later = () => import(name);\n");
    assert!(classes(&escape).is_empty());
}

#[test]
fn a_require_of_the_module_abstains() {
    let main = "import { format } from './format';\nimport './legacy';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let legacy = "const { format } = require('./format');\nformat(1, false);\n";
    let project = analyze(&base_with(&[("src/legacy.js", legacy)], main));
    assert_abstains(&project, "src/format.ts", "format", "commonjs");
}

#[test]
fn commonjs_exports_abstain() {
    let main =
        "import { scale } from './scale';\nscale(1, true);\nscale(2, true);\nscale(3, true);\n";
    let scale =
        "export function scale(n, flag) { return flag ? n : 0; }\nmodule.exports.extra = 1;\n";
    let project = analyze(&[("src/main.ts", main), ("src/scale.js", scale)]);
    assert_abstains(&project, "src/scale.js", "scale", "commonjs");
}

#[test]
fn a_namespace_that_escapes_abstains() {
    let main = "import * as fmt from './format';\nfmt.format(1, true);\nfmt.format(2, true);\nfmt.format(3, true);\nexport const all = [fmt];\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "namespace-escape");
}

#[test]
fn namespace_calls_count_as_calls() {
    let main = "import * as fmt from './format';\nfmt.format(1, true);\nfmt.format(2, true);\nfmt.format(3, true);\n";
    let project = analyze(&base_with(&[], main));
    assert_eq!(project.findings("format").len(), 2);
}

#[test]
fn a_value_reference_of_an_import_abstains() {
    let main = "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\nexport const mapped = [1].map(format);\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "value-reference");
}

#[test]
fn a_call_through_a_member_path_abstains() {
    let main = "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\nformat.call(null, 4, false);\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "value-reference");
}

#[test]
fn a_local_escape_abstains() {
    let main = "function pick(a: number, b: boolean) { return b ? a : 0; }\npick(1, true);\npick(2, true);\npick(3, true);\nexport const later = [pick];\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_abstains(&project, "src/main.ts", "pick", "value-reference");
}

#[test]
fn an_unresolved_call_target_with_the_same_name_abstains() {
    let main = "import { format } from './format';\nimport './other';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let other = "import { format } from './missing';\nformat(1, false);\nexport {};\n";
    let project = analyze(&base_with(&[("src/other.ts", other)], main));
    assert_abstains(&project, "src/format.ts", "format", "unresolved-target");
}

#[test]
fn a_template_host_that_imports_the_function_abstains() {
    let main = "import { format } from './format';\nimport './View.vue';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let view = "<script setup lang=\"ts\">\nimport { format } from './format';\n</script>\n<template><p>{{ format(1, false) }}</p></template>\n";
    let project = analyze(&base_with(&[("src/View.vue", view)], main));
    assert_abstains(&project, "src/format.ts", "format", "template-callers");
}

#[test]
fn a_direct_eval_in_a_caller_abstains() {
    let main = "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\neval('format(4, false)');\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "direct-eval");
}

#[test]
fn a_classic_script_abstains() {
    let script = "function greet(name, loud) { return loud ? name : ''; }\ngreet('a', true);\ngreet('b', true);\ngreet('c', true);\n";
    let config = serde_json::json!({ "entry": ["src/legacy.js"] });
    let project = analyze_with(&private_package(), &config, &[("src/legacy.js", script)]);
    assert_abstains(&project, "src/legacy.js", "greet", "classic-script");

    let module = format!("{script}export const marker = 1;\n");
    let project = analyze_with(&private_package(), &config, &[("src/legacy.js", &module)]);
    assert_eq!(project.findings("greet").len(), 1);
}

#[test]
fn fewer_than_two_calls_abstain() {
    let main = "import { format } from './format';\nformat(1, true);\n";
    let project = analyze(&base_with(&[], main));
    assert_abstains(&project, "src/format.ts", "format", "too-few-calls");
}

#[test]
fn calls_through_a_re_export_chain_reach_the_origin() {
    let main = "import { format } from './barrel';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let barrel = "export { format } from './inner';\n";
    let inner = "export * from './format';\n";
    let project = analyze(&base_with(
        &[("src/barrel.ts", barrel), ("src/inner.ts", inner)],
        main,
    ));
    assert_eq!(project.findings("format").len(), 2);
}

#[test]
fn two_imports_of_one_function_merge_their_calls() {
    let main = "import { format } from './format';\nimport { format as again } from './barrel';\nformat(1, true);\nformat(2, true);\nagain(3, false);\n";
    let barrel = "export { format } from './format';\n";
    let project = analyze(&base_with(&[("src/barrel.ts", barrel)], main));
    assert_eq!(project.findings("format"), never_passed_locale());
}

#[test]
fn a_varied_value_gives_no_finding() {
    let main = "import { format } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, false, 'nl');\n";
    let project = analyze(&base_with(&[], main));
    assert!(project.findings("format").is_empty());
}

#[test]
fn negative_zero_and_zero_are_different_values() {
    let main = "function scale(n: number, by: number) { return n * by; }\nscale(1, 0);\nscale(2, 0);\nscale(3, -0);\nexport {};\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("scale").is_empty());
}

#[test]
fn an_omitted_argument_and_undefined_are_different() {
    let main = "function pick(a: number, b?: number) { return b ?? a; }\npick(1);\npick(2);\npick(3, undefined);\nexport {};\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("pick").is_empty());
}

#[test]
fn each_call_passing_undefined_is_an_identical_argument() {
    let main = "function pick(a: number, b?: number) { return b ?? a; }\npick(1, undefined);\npick(2, undefined);\npick(3, undefined);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_eq!(
        project.findings("pick"),
        vec![(
            "b".to_string(),
            ConstantParameterReason::IdenticalArgument,
            Some("undefined".to_string())
        )]
    );
}

#[test]
fn a_required_parameter_that_no_call_passes_gives_no_finding() {
    let main = "function pick(a, b) { return b ?? a; }\npick(1);\npick(2);\npick(3);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("pick").is_empty());
}

#[test]
fn written_rest_and_array_pattern_parameters_give_no_finding() {
    let main = "function pick(a, b, [d], { c }, ...rest) { b = !b; return [a, b, c, d, rest]; }\npick(1, true, [1], { c: 1 }, 1);\npick(2, true, [1], { c: 1 }, 1);\npick(3, true, [1], { c: 1 }, 1);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    // Only the option key of the object pattern gets a finding.
    assert_eq!(project.findings("pick"), vec![identical("c", "1")]);
}

#[test]
fn a_spread_argument_hides_the_later_positions() {
    let main = "function pick(a: number, b: boolean) { return b ? a : 0; }\npick(1, true);\npick(2, true);\npick(...([3, false] as [number, boolean]));\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("pick").is_empty());
}

#[test]
fn a_self_call_that_passes_the_parameter_on_is_neutral() {
    let main = "function walk(node: number, deep: boolean): number {\n  return deep && node > 0 ? walk(node - 1, deep) : node;\n}\nwalk(1, true);\nwalk(2, true);\nwalk(3, true);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_eq!(
        project.findings("walk"),
        vec![(
            "deep".to_string(),
            ConstantParameterReason::IdenticalArgument,
            Some("true".to_string())
        )]
    );
}

#[test]
fn a_parameter_that_a_self_call_passes_on_is_not_never_passed() {
    let main = "function walk(node: number, seen?: number[]): number {\n  const list = seen ?? [];\n  list.push(node);\n  return node > 0 ? walk(node - 1, seen) : list.length;\n}\nwalk(1);\nwalk(2);\nwalk(3);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("walk").is_empty());
}

#[test]
fn a_self_call_that_moves_a_parameter_is_unknown() {
    let main = "function swap(a: boolean, b: boolean): boolean {\n  return a ? swap(b, a) : b;\n}\nswap(true, true);\nswap(true, true);\nswap(true, true);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("swap").is_empty());
}

#[test]
fn a_suppression_on_the_function_or_the_parameter_hides_the_finding() {
    let above_function = format!("// fallow-ignore-next-line constant-parameter\n{FORMAT}");
    let project = analyze(&[("src/format.ts", &above_function), ("src/main.ts", MAIN)]);
    assert!(project.findings("format").is_empty());
    assert!(project.results.stale_suppressions.is_empty());

    let above_parameter = "export function format(\n  value: number,\n  // fallow-ignore-next-line constant-parameter\n  compact: boolean,\n  locale?: string,\n) {\n  if (compact) return String(value);\n  return value.toLocaleString(locale);\n}\n";
    let project = analyze(&[("src/format.ts", above_parameter), ("src/main.ts", MAIN)]);
    assert_eq!(project.findings("format"), never_passed_locale());
}

#[test]
fn a_test_caller_counts_in_the_default_mode() {
    let test = "import { format } from './format';\ntest('x', () => format(4, false));\n";
    let project = analyze(&base_with(&[("src/format.test.ts", test)], MAIN));
    assert_eq!(project.findings("format"), never_passed_locale());
}

#[test]
fn the_rule_is_off_by_default() {
    let (_directory, root) = write_project(
        &private_package(),
        &[("src/format.ts", FORMAT), ("src/main.ts", MAIN)],
    );
    let config: FallowConfig = serde_json::from_value(entry_config()).expect("config");
    let config = config.resolve(root, OutputFormat::Human, 2, true, true, None);
    let results = run_detectors(config);
    assert!(results.constant_parameters.is_empty());
}

#[test]
fn a_framework_auto_import_abstains() {
    let package = serde_json::json!({
        "name": "fixture",
        "private": true,
        "dependencies": { "nuxt": "*" }
    });
    let composable = "export function useFlag(n: number, on: boolean) {\n  return on ? n : 0;\n}\n";
    let plugin = "export default defineNuxtPlugin(() => {\n  useFlag(1, true);\n  useFlag(2, true);\n  useFlag(3, true);\n});\n";
    let project = analyze_with(
        &package,
        &serde_json::json!({ "autoImports": true }),
        &[
            ("nuxt.config.ts", "export default defineNuxtConfig({});\n"),
            ("composables/useFlag.ts", composable),
            ("plugins/flag.ts", plugin),
        ],
    );
    assert!(project.findings("useFlag").is_empty());
    let reason = project.reason("composables/useFlag.ts", "useFlag");
    assert!(reason == Some("auto-import"), "{reason:?}");
}

#[test]
fn a_value_reference_in_a_module_without_functions_abstains() {
    let main = "import { format } from './format';\nimport './use';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    for user in [
        "import { format } from './format';\nexport const mapped = [1].map(format);\n",
        "import { format } from './format';\n[1].map(format);\nexport {};\n",
    ] {
        let project = analyze(&base_with(&[("src/use.ts", user)], main));
        assert_abstains(&project, "src/format.ts", "format", "value-reference");
    }
}

#[test]
fn a_jsx_use_in_a_module_without_functions_abstains() {
    let card = "export function Card(props: { a: number }) {\n  return props.a;\n}\n";
    let main = "import { Card } from './Card';\nimport './view';\nCard({ a: 1 });\nCard({ a: 1 });\nCard({ a: 1 });\n";
    let view = "import { Card } from './Card';\nexport const element = <Card a={2} />;\n";
    let config = serde_json::json!({ "entry": ["src/main.tsx"] });
    let project = analyze_with(
        &private_package(),
        &config,
        &[
            ("src/Card.tsx", card),
            ("src/main.tsx", main),
            ("src/view.tsx", view),
        ],
    );
    assert_abstains(&project, "src/Card.tsx", "Card", "value-reference");
}

#[test]
fn an_inline_module_script_in_html_abstains() {
    let html = "<!doctype html>\n<script type=\"module\">\n  import { format } from './src/format.ts';\n  format(4, false);\n</script>\n";
    let config = serde_json::json!({ "entry": ["src/main.ts", "index.html"] });
    let project = analyze_with(
        &private_package(),
        &config,
        &base_with(&[("index.html", html)], MAIN),
    );
    assert_abstains(&project, "src/format.ts", "format", "template-callers");

    let html_with_src =
        "<!doctype html>\n<script type=\"module\" src=\"./src/main.ts\"></script>\n";
    let project = analyze_with(
        &private_package(),
        &config,
        &base_with(&[("index.html", html_with_src)], MAIN),
    );
    assert_eq!(project.findings("format").len(), 2);
}

#[test]
fn an_inline_script_that_imports_no_module_keeps_the_findings() {
    let html = "<!doctype html>\n<script type=\"module\">\n  const title = 'from the page';\n  document.title = title;\n</script>\n<script>\n  window.name = 'page';\n</script>\n";
    let config = serde_json::json!({ "entry": ["src/main.ts", "index.html"] });
    let project = analyze_with(
        &private_package(),
        &config,
        &base_with(&[("index.html", html)], MAIN),
    );
    assert_eq!(project.findings("format").len(), 2);
}

#[test]
fn a_template_host_blocks_only_what_it_imports() {
    let main = "import { format } from './format';\nimport './View.vue';\nformat(1, true);\nformat(2, true);\nformat(3, true);\n";
    let view = "<script setup lang=\"ts\">\nimport { other } from './other';\n</script>\n<template><p>{{ other() }}</p></template>\n";
    let other = "export function other() {\n  return 1;\n}\n";
    let project = analyze(&base_with(
        &[("src/View.vue", view), ("src/other.ts", other)],
        main,
    ));
    assert_eq!(project.findings("format").len(), 2);
}

#[test]
fn an_inline_classic_script_with_a_dynamic_import_abstains() {
    let html = "<!doctype html>\n<script>\n  import('./src/format.ts').then((m) => m.format(4, false));\n</script>\n";
    let config = serde_json::json!({ "entry": ["src/main.ts", "index.html"] });
    let project = analyze_with(
        &private_package(),
        &config,
        &base_with(&[("index.html", html)], MAIN),
    );
    assert_abstains(&project, "src/format.ts", "format", "dynamic-import");
}

#[test]
fn the_gate_stats_count_the_first_any_and_only_reason() {
    let format = "export function format(value: number, compact: boolean, locale?: string) {\n  if (compact) return String(value);\n  return value.toLocaleString(locale);\n}\nexport function few(value: number) {\n  return value;\n}\n";
    let main = "import { format, few } from './format';\nformat(1, true);\nformat(2, true);\nformat(3, true);\nfew(1);\nexport function both(value: number) {\n  return arguments.length + value;\n}\nexport function onlyEntry(value: number) {\n  return value;\n}\n";
    let orphan = "export function orphan(value: number) {\n  return value;\n}\n";
    let project = analyze(&[
        ("src/format.ts", format),
        ("src/main.ts", main),
        ("src/orphan.ts", orphan),
    ]);
    let count = |first, any, only| ReasonCount { first, any, only };
    assert_eq!(
        project.stats(),
        GateStats {
            contracts: 5,
            reachable: 4,
            passed: 1,
            findings: 2,
            reasons: vec![
                (Abstain::OpenContract, count(0, 1, 0)),
                (Abstain::EntryExport, count(2, 2, 1)),
                (Abstain::TooFewCalls, count(1, 1, 1)),
            ],
        }
    );
}

fn identical(name: &str, text: &str) -> (String, ConstantParameterReason, Option<String>) {
    (
        name.to_string(),
        ConstantParameterReason::IdenticalArgument,
        Some(text.to_string()),
    )
}

fn never_passed(name: &str) -> (String, ConstantParameterReason, Option<String>) {
    (name.to_string(), ConstantParameterReason::NeverPassed, None)
}

const CONSTANTS: &str = "export const LIMIT = 10;\nexport const OTHER = 10;\nexport let MUTABLE = 10;\nexport const COMPUTED = Math.max(1, 2);\nexport enum Mode { Grid, List }\n";
const LOAD: &str = "import { Mode } from './constants';\nexport function load(limit: number, mode: Mode) {\n  return [limit, mode];\n}\n";

fn binding_project(main: &str) -> Project {
    analyze(&[
        ("src/constants.ts", CONSTANTS),
        ("src/load.ts", LOAD),
        ("src/barrel.ts", "export * from './constants';\n"),
        ("src/main.ts", main),
    ])
}

#[test]
fn the_same_const_or_enum_member_is_an_identical_argument() {
    let main = "import { load } from './load';\nimport { LIMIT, Mode } from './constants';\nimport * as barrel from './barrel';\nimport { LIMIT as Renamed } from './barrel';\nload(LIMIT, Mode.Grid);\nload(barrel.LIMIT, barrel.Mode.Grid);\nload(Renamed, Mode.Grid);\n";
    let project = binding_project(main);
    assert_eq!(
        project.findings("load"),
        vec![identical("limit", "LIMIT"), identical("mode", "Mode.Grid")]
    );
    let limit = &project.results.constant_parameters[0].parameter;
    assert_eq!(
        limit.value.as_ref().map(|value| value.kind),
        Some(crate::results::ConstantParameterValueKind::Binding)
    );
    assert_eq!(limit.option_key, None);
}

#[test]
fn a_local_const_is_an_identical_argument_in_its_own_module() {
    let main = "const SIZE = 'large';\nfunction render(size: string) { return size; }\nrender(SIZE);\nrender(SIZE);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_eq!(project.findings("render"), vec![identical("size", "SIZE")]);
}

#[test]
fn different_bindings_or_a_binding_and_its_literal_give_no_finding() {
    // Two members of one enum.
    let main = "import { load } from './load';\nimport { LIMIT, Mode } from './constants';\nload(LIMIT, Mode.Grid);\nload(LIMIT, Mode.List);\n";
    assert_eq!(
        binding_project(main).findings("load"),
        vec![identical("limit", "LIMIT")]
    );
    for main in [
        // Two constants with the same value are two bindings.
        "import { load } from './load';\nimport { LIMIT, OTHER, Mode } from './constants';\nload(LIMIT, Mode.Grid);\nload(OTHER, Mode.Grid);\n",
        // A binding and its literal value.
        "import { load } from './load';\nimport { LIMIT, Mode } from './constants';\nload(LIMIT, Mode.Grid);\nload(10, Mode.Grid);\n",
    ] {
        assert_eq!(
            binding_project(main).findings("load"),
            vec![identical("mode", "Mode.Grid")],
            "{main}"
        );
    }
}

#[test]
fn a_mutable_or_computed_binding_or_a_folded_value_is_unknown() {
    for main in [
        "import { load } from './load';\nimport { MUTABLE } from './constants';\nload(MUTABLE, 0);\nload(MUTABLE, 0);\n",
        "import { load } from './load';\nimport { COMPUTED } from './constants';\nload(COMPUTED, 0);\nload(COMPUTED, 0);\n",
        "import { load } from './load';\nload(1 + 1, 0);\nload(1 + 1, 0);\n",
        "import { load } from './load';\nload([1] as any, 0);\nload([1] as any, 0);\n",
        "import { load } from './load';\nload({ a: 1 } as any, 0);\nload({ a: 1 } as any, 0);\n",
        "import { load } from './load';\nconst local = { a: 1 };\nload(local as any, 0);\nload(local as any, 0);\n",
    ] {
        let project = binding_project(main);
        assert_eq!(
            project.findings("load"),
            vec![identical("mode", "0")],
            "{main}"
        );
    }
}

#[test]
fn local_constants_of_two_modules_are_two_bindings() {
    let first = "import { load } from './load';\nconst LIMIT = 10;\nload(LIMIT, 0);\n";
    let second = "import { load } from './load';\nconst LIMIT = 10;\nload(LIMIT, 0);\n";
    let main = "import './first';\nimport './second';\n";
    let project = analyze(&[
        ("src/constants.ts", CONSTANTS),
        ("src/load.ts", LOAD),
        ("src/first.ts", first),
        ("src/second.ts", second),
        ("src/main.ts", main),
    ]);
    assert_eq!(project.findings("load"), vec![identical("mode", "0")]);
}

#[test]
fn an_accumulator_that_only_the_recursion_passes_gives_no_finding() {
    let main = "function sum(xs: number[], total = 0): number {\n  return xs.length ? sum(xs.slice(1), total + xs[0]) : total;\n}\nsum([1]);\nsum([2]);\nsum([3]);\nfunction collect(node: number, seen: number[] = []): number[] {\n  seen.push(node);\n  return node > 0 ? collect(node - 1, seen) : seen;\n}\ncollect(1);\ncollect(2);\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert!(project.findings("sum").is_empty());
    assert!(project.findings("collect").is_empty());
}

const REQUEST: &str = "export function request(url: string, { retries = 3, signal, mode, cache: store }: { retries?: number; signal?: AbortSignal; mode?: string; cache?: string } = {}) {\n  if (store) return url;\n  return [url, retries, signal, mode];\n}\n";

fn request_project(main: &str) -> Project {
    analyze(&[("src/request.ts", REQUEST), ("src/main.ts", main)])
}

#[test]
fn an_option_key_that_no_call_sets_or_that_each_call_sets_alike_is_reported() {
    let main = "import { request } from './request';\nimport { signal } from './signal';\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', signal });\nrequest('c', { mode: 'cors', cache: 'no-store' });\n";
    let signal = "export const signal = new AbortController().signal;\n";
    let project = analyze(&[
        ("src/request.ts", REQUEST),
        ("src/signal.ts", signal),
        ("src/main.ts", main),
    ]);
    assert_eq!(
        project.findings("request"),
        vec![identical("mode", "cors"), never_passed("retries")]
    );
    let retries = project
        .results
        .constant_parameters
        .iter()
        .map(|finding| &finding.parameter)
        .find(|parameter| parameter.parameter_name == "retries")
        .expect("retries finding");
    assert_eq!(retries.option_key.as_deref(), Some("retries"));
    assert!(retries.has_default);
    assert_eq!(retries.parameter_index, 1);
    assert_eq!(retries.label(), "{ retries }");
    assert_eq!(retries.line, 1);
}

#[test]
fn an_omitted_options_object_with_an_empty_default_sets_no_key() {
    let main = "import { request } from './request';\nrequest('a');\nrequest('b', undefined);\nrequest('c', {});\n";
    let project = request_project(main);
    assert_eq!(
        project.findings("request"),
        vec![
            never_passed("mode"),
            never_passed("retries"),
            never_passed("signal"),
            never_passed("store"),
        ]
    );
    let store = project
        .results
        .constant_parameters
        .iter()
        .map(|finding| &finding.parameter)
        .find(|parameter| parameter.parameter_name == "store")
        .expect("store finding");
    assert_eq!(store.label(), "{ cache: store }");
    assert_eq!(store.condition_reads, 1);
}

#[test]
fn an_options_object_that_the_facts_cannot_read_gives_no_key_finding() {
    for main in [
        "import { request } from './request';\nconst options = { mode: 'cors' };\nrequest('a', { mode: 'cors' });\nrequest('b', options);\n",
        "import { request } from './request';\nconst extra = {};\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', ...extra });\n",
        "import { request } from './request';\nconst key = 'retries';\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', [key]: 1 });\n",
        "import { request } from './request';\nconst proto = { retries: 1 };\nrequest('a', { mode: 'cors' });\nrequest('b', { mode: 'cors', __proto__: proto });\n",
    ] {
        let project = request_project(main);
        assert!(project.findings("request").is_empty(), "{main}");
    }
}

#[test]
fn a_default_object_with_keys_or_a_written_key_gives_no_key_finding() {
    let request = "export function request(url: string, { retries }: { retries?: number } = { retries: 5 }) {\n  return [url, retries];\n}\nexport function write(url: string, { retries }: { retries?: number } = {}) {\n  retries = (retries ?? 0) + 1;\n  return [url, retries];\n}\nexport function required(url: string, { retries }: { retries?: number }) {\n  return [url, retries];\n}\n";
    let main = "import { request, write, required } from './request';\nrequest('a');\nrequest('b');\nwrite('a');\nwrite('b');\nrequired('a', {});\nrequired('b', {});\nrequired('c' as any);\n";
    let project = analyze(&[("src/request.ts", request), ("src/main.ts", main)]);
    assert!(project.findings("request").is_empty());
    assert!(project.findings("write").is_empty());
    assert!(project.findings("required").is_empty());
}

#[test]
fn a_self_call_that_passes_an_option_key_on_is_neutral() {
    let main = "function walk(node: number, { depth = 0, seen }: { depth?: number; seen?: number[] } = {}): number {\n  return node > 0 ? walk(node - 1, { depth, seen }) : depth;\n}\nwalk(1, { depth: 1 });\nwalk(2, { depth: 1 });\nexport const marker = 1;\n";
    let project = analyze(&[("src/main.ts", main)]);
    assert_eq!(project.findings("walk"), vec![identical("depth", "1")]);
}

#[test]
fn a_function_that_a_test_file_declares_is_not_a_candidate() {
    let helper =
        "export function makeUser(name: string, admin: boolean) {\n  return { name, admin };\n}\n";
    let test = "import { makeUser } from './helpers';\nimport { format } from '../format';\nfunction build(flag: boolean) { return flag; }\nbuild(true);\nbuild(true);\nmakeUser('a', true);\nmakeUser('b', true);\nformat(4, true);\n";
    let project = analyze(&base_with(
        &[
            ("src/__tests__/helpers.ts", helper),
            ("src/__tests__/user.test.ts", test),
        ],
        MAIN,
    ));
    assert_abstains(
        &project,
        "src/__tests__/helpers.ts",
        "makeUser",
        "test-file",
    );
    assert_abstains(&project, "src/__tests__/user.test.ts", "build", "test-file");
    // The test file stays a caller of the functions of other files.
    let rows = project.findings("format");
    assert!(rows.iter().any(|row| row.0 == "compact"), "{rows:?}");
}

const RUNTIME_OP: &str = "export function op(kind: string, compact: boolean) {\n  return compact ? kind : kind + '!';\n}\nfunction inner(flag: boolean) {\n  return flag;\n}\nexport const run = () => {\n  op('a', true);\n  op('b', true);\n  inner(true);\n  inner(true);\n};\n";

/// A project whose main module calls `run` and then has `extra`.
fn runtime_project(extra: &str) -> Project {
    let main = format!("import {{ run }} from './runtime/op';\nrun();\n{extra}");
    let other = "export const other = 1;\n";
    analyze(&[
        ("src/runtime/op.ts", RUNTIME_OP),
        ("src/runtime/other.ts", other),
        ("src/main.ts", main.as_str()),
    ])
}

#[test]
fn a_module_that_an_asset_import_reads_abstains() {
    // A `?raw` or `?url` import, or an inline loader, reads the module as
    // text or as a file, so a copy of the code can have callers that the
    // project does not hold.
    for extra in [
        "import source from './runtime/op.ts?raw';\nexport const text = source;\n",
        "import href from './runtime/op.ts?url';\nexport const text = href;\n",
        "import Worker from './runtime/op.ts?worker&inline';\nexport const text = Worker;\n",
        "export { default as text } from './runtime/op.ts?raw';\n",
        "export const load = () => import('./runtime/op.ts?raw');\n",
        "import source from '!!raw-loader!./runtime/op.ts';\nexport const text = source;\n",
    ] {
        let project = runtime_project(extra);
        assert_abstains(&project, "src/runtime/op.ts", "op", "asset-import");
        assert_abstains(&project, "src/runtime/op.ts", "inner", "asset-import");
    }
}

#[test]
fn an_asset_import_of_another_module_or_a_type_keeps_the_findings() {
    for extra in [
        "",
        "import source from './runtime/other.ts?raw';\nexport const text = source;\n",
        "import type Source from './runtime/op.ts?raw';\nexport type Text = Source;\n",
    ] {
        let project = runtime_project(extra);
        assert_eq!(
            project.findings("op"),
            vec![identical("compact", "true")],
            "{extra}"
        );
        assert_eq!(
            project.findings("inner"),
            vec![identical("flag", "true")],
            "{extra}"
        );
    }
}

/// The calls of an importer do not reach a function behind a wrapped default
/// export, so the rule must not report from the local calls alone.
#[test]
fn a_wrapped_default_export_gives_no_finding() {
    for wrapped in ["pad as Fn", "pad satisfies Fn", "pad!", "(pad)"] {
        let pad = format!(
            "type Fn = (s: string, n: number) => string;\nfunction pad(s: string, n: number) {{ return s + n; }}\npad('x', 1);\npad('y', 1);\nexport default {wrapped};\n"
        );
        let project = analyze(&[
            ("src/pad.ts", pad.as_str()),
            ("src/main.ts", "import pad from './pad';\npad('z', 2);\n"),
        ]);
        assert_abstains(&project, "src/pad.ts", "pad", "value-reference");
    }
}

#[test]
fn a_bare_default_export_counts_the_calls_of_the_importer() {
    let project = analyze(&[
        (
            "src/pad.ts",
            "function pad(s: string, n: number) { return s + n; }\npad('x', 1);\npad('y', 1);\nexport default pad;\n",
        ),
        ("src/main.ts", "import pad from './pad';\npad('z', 2);\n"),
    ]);
    assert!(project.findings("pad").is_empty());
}

fn return_keys(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let (_directory, root) = write_project(&private_package(), files);
    let mut config = entry_config();
    config["rules"] = serde_json::json!({ "unused-return-key": "warn" });
    let config: FallowConfig = serde_json::from_value(config).expect("valid config");
    let results = run_detectors(config.resolve(root, OutputFormat::Human, 2, true, true, None));
    let mut keys: Vec<_> = results
        .unused_return_keys
        .into_iter()
        .map(|finding| (finding.key.function_name, finding.key.key_name))
        .collect();
    keys.sort();
    keys
}

#[test]
fn return_keys_join_callers_and_count_method_reads() {
    let keys = return_keys(&[
        (
            "src/factory.ts",
            r#"
            export async function make(flag: boolean) {
                if (!flag) return;
                return {
                    x: 1, y: 2, z: 3, keep: 4, extra: 5,
                    read() { return () => this.keep + this["extra"]; },
                    // fallow-ignore-next-line unused-return-key
                    reserved: true,
                    missing: 6
                };
            }
            export const pair = () => ({ a: 1, b: 2 });
        "#,
        ),
        (
            "src/barrel.ts",
            "export { make as build, pair } from './factory';",
        ),
        (
            "src/main.ts",
            r#"
            import { build, pair } from './barrel';
            import './other';
            const { x: first, y = 0 } = await build(true);
            const obj = await build(true);
            console.log(first, y, obj["z"], pair().a);
        "#,
        ),
        (
            "src/other.ts",
            r"
            import * as f from './factory';
            (await f.make(true)).read();
        ",
        ),
    ]);
    assert_eq!(
        keys,
        [
            ("make".into(), "missing".into()),
            ("pair".into(), "b".into())
        ]
    );
}

#[test]
fn one_unsupported_use_blocks_all_keys_even_with_a_known_read() {
    let mut code =
        String::from("export {}; const control = () => ({ a: 1, b: 2 }); control().a;\n");
    for (index, use_site) in [
        "consume(r)",
        "function forward() { return r; }",
        "export { r as exposed }",
        "const copy = { ...r }",
        "target = r",
        "const array = [r]",
        "const nested = { r }",
        "const element = <Card data={r} />",
        "r[name]",
        "const {a, ...rest} = r",
        "const { [name]: value } = r",
        "r.a = 3",
        "delete r.a",
        "r.a++",
        "r === other",
        "const alias = r",
        "void r",
        "const view = () => r",
        "const x = 'b' in r",
    ]
    .iter()
    .enumerate()
    {
        let body = format!("const r = f{index}(); r.a; {use_site};");
        let body = if use_site.starts_with("export") {
            body
        } else {
            format!("{{ {body} }}")
        };
        writeln!(
            code,
            "const f{index} = () => ({{ a: 1, b: 2 }}); f{index}().a; {body}"
        )
        .unwrap();
    }
    assert_eq!(
        return_keys(&[("src/main.ts", "import './uses';"), ("src/uses.tsx", &code)]),
        [("control".into(), "b".into())]
    );
}

#[test]
fn return_keys_require_a_closed_function_and_an_actual_sibling_read() {
    let keys = return_keys(&[(
        "src/main.ts",
        r#"
        const control = () => ({ a: 1, b: 2 });
        control()["a"];
        export const publicFn = () => ({ a: 1, b: 2 }); publicFn().a;
        const callback = () => ({ a: 1, b: 2 }); callback().a; register(callback);
        function typed(): Pair { return { a: 1, b: 2 }; } typed().a;
        const annotated: () => Pair = () => ({ a: 1, b: 2 }); annotated().a;
        const spread = () => ({ a: 1, b: 2, ...other }); spread().a;
        const computed = () => ({ a: 1, ["b"]: 2 }); computed().a;
        function many() { if (x) return null; return { a: 1, b: 2 }; } many().a;
        const unknown = () => ({ a: 1, b: 2 }); unknown().other;
        const internal = () => ({ a: 1, read() { return this.a; } }); internal().other;
        const shorthand = () => { function a() { return this.b; } return { a, b: 2 }; };
        shorthand().a();
        const dynamic = () => ({ a: 1, b: 2, read() { return this[name]; } }); dynamic().a;
        const asyncFn = async () => ({ a: 1, b: 2 }); asyncFn().then(r => r.a);
        const mutable = () => ({ a: 1, b: 2 }); let result = mutable(); result.a;
        const discarded = () => ({ a: 1, b: 2 }); discarded().a; discarded();
        const exported = () => ({ a: 1, b: 2 }); export const value = exported(); value.a;
    "#,
    )]);
    assert_eq!(keys, [("control".into(), "b".into())]);
}

#[test]
fn return_keys_follow_the_receiver_and_skip_unknown_methods() {
    let keys = return_keys(&[
        (
            "src/methods.ts",
            "export function read() { return this.b; }",
        ),
        (
            "src/main.ts",
            r"
        import { read } from './methods';
        const imported = () => ({ a: 1, b: 2, read }); imported().read();
        const opaque = (read) => ({ a: 1, b: 2, read }); opaque(read).read();
        const changed = () => {
            let read = function () { return this.a; };
            if (flag) read = function () { return this.b; };
            return { a: 1, b: 2, read };
        };
        changed().read();
        const known = () => {
            function local() { return this.a; }
            const alias = local;
            return {
                a: 1, b: 2, c: 3,
                read: flag ? alias : function () { return this.b; },
            };
        };
        known().read();
        const nested = () => ({
            a: 1, b: 2,
            build() { return class Inner { [this.a] = this.b; static { use(this); } }; },
        });
        nested().build();
        const fixed = () => ({ a: 1, b: 2 } as const); fixed().a;
        const cast = () => ({ a: 1, b: 2 } as Pair); cast().a;
        const checked = () => ({ a: 1, b: 2 } satisfies Pair); checked().a;
        const factory = (() => ({ a: 1, b: 2 })) satisfies Factory; factory().a;
        ",
        ),
    ]);
    assert_eq!(
        keys,
        [
            ("fixed".into(), "b".into()),
            ("known".into(), "c".into()),
            ("nested".into(), "b".into()),
        ]
    );
}

#[test]
fn return_keys_follow_an_object_spread() {
    let keys = return_keys(&[
        (
            "src/tax.ts",
            r"
            export const imported = () => ({ a: 1, b: 2, c: 3 });
            export const wrap = () => ({ net: 1, ...imported() });
            export const outer = async () => ({ ...wrap(), b: 0 });
            ",
        ),
        (
            "src/main.ts",
            r"
        import { outer } from './tax';
        (await outer()).a; (await outer()).b;
        const basic = () => ({ a: 1, b: 2 });
        const price = { net: 100, ...basic() };
        console.log(price.net + price.a);
        const later = () => ({ a: 1, b: 2 });
        const overwritten = { ...later(), a: 0 };
        console.log(overwritten.a, overwritten.b);
        const earlier = () => ({ a: 1, b: 2 });
        const shadowed = { a: 0, ...earlier() };
        console.log(shadowed.a);
        const left = () => ({ a: 1, b: 2 });
        const right = () => ({ c: 1, d: 2 });
        const both = { ...left(), ...right(), ...unknown };
        console.log(both.a, both.c);
        const bound = async () => ({ a: 1, b: 2, c: 3 });
        const result = await bound();
        const { a, c = 1 } = { ...result, c: result.c };
        const chain = () => ({ a: 1, b: 2 });
        const first = { ...chain() } as const;
        const second = { ...first };
        console.log(second.a);
        const direct = () => ({ a: 1, b: 2, show() { return this.a; } });
        const plain: Pair = direct(); plain.a; type D = ReturnType<typeof direct>;
        const { data } = unknown; const hook = () => ({ data, b: 2 });
        const hooked = { ...hook() }; hooked.data;
        const own = () => ({ a: 1, b: 2, c: 3, show() { return this.a; } });
        const view = { ...own(), label() { return this.b; } };
        view.label(); view.show();
            ",
        ),
    ]);
    let expected = [
        ("basic", "b"),
        ("bound", "b"),
        ("chain", "b"),
        ("direct", "b"),
        ("direct", "show"),
        ("earlier", "b"),
        ("hook", "b"),
        ("imported", "b"),
        ("imported", "c"),
        ("later", "a"),
        ("left", "b"),
        ("own", "c"),
        ("right", "d"),
    ]
    .map(|(function, key)| (function.to_string(), key.to_string()));
    assert_eq!(keys, expected);
}

/// A getter, an inherited method and an import alias let code read a key that
/// no caller names (#8018). The controls keep a true unused key.
#[test]
fn a_hidden_read_of_a_direct_result_blocks_all_keys() {
    let keys = return_keys(&[
        (
            "src/dep.ts",
            r"
            export const aliased = () => ({ a: 1, b: 2 });
            export const whole = () => ({ a: 1, b: 2 });
            export const sibling = () => ({ a: 1, b: 2 });
            ",
        ),
        (
            "src/other.ts",
            "export const whole = () => ({ a: 1, b: 2 });",
        ),
        (
            "src/main.ts",
            r"
        import * as deps from './dep'; import * as other from './other';
        import alias = deps.aliased; import all = other;
        deps.aliased().a; alias().b; deps.sibling().a; deps.whole().a;
        // Only the `whole` of `./other` has a caller behind the alias.
        other.whole().a; all.whole().b;

        const plainGetter = () => ({ a: 1, b: 2, get read() { return function () { return this.b; }; } });
        const { read } = plainGetter(); plainGetter().a; plainGetter().read;
        const getter = () => ({ a: 1, b: 2, get read() { return function () { return this.b; }; } });
        getter().a; getter().read();
        const inner = () => ({ a: 1, b: 2, get get() { return read; }, run() { return this.get(); } });
        inner().a; inner().run();

        const plainInherited = () => ({ a: 1, b: 2, run() { return typeof this.valueOf; } });
        plainInherited().a; plainInherited().run(); plainInherited().valueOf;
        const inherited = () => ({ a: 1, b: 2, run() { return this.valueOf().b; } });
        inherited().a; inherited().run();
        const parent = () => ({ a: 1, b: 2, run() { return super.valueOf().b; } });
        parent().a; parent().run();
        const caller = () => ({ a: 1, b: 2 }); caller().a; caller().valueOf().b;
        const optional = () => ({ a: 1, b: 2 }); optional().a; (optional()?.valueOf)().b;
        const cast = () => ({ a: 1, b: 2 }); cast().a; (<any>cast().valueOf)().b;
        const castOptional = () => ({ a: 1, b: 2 }); castOptional().a; (<any>castOptional()?.valueOf)!().b;
        const tagged = () => ({ a: 1, b: 2 }); tagged().a; (tagged()?.valueOf)``.b;
        const decorated = () => ({ a: 1, b: 2, read }); const d = decorated(); d.a; @d.read class C {}
            ",
        ),
    ]);
    let expected = ["plainGetter", "plainInherited", "sibling", "whole"]
        .map(|function| (function.to_string(), "b".to_string()));
    assert_eq!(keys, expected);
}

/// An import alias of a function hides its callers.
#[test]
fn an_import_alias_makes_the_rule_abstain() {
    let project = analyze(&[
        (
            "src/pad.ts",
            "export function pad(n: number) { return n; }\nexport function control(n: number) { return n; }\n",
        ),
        (
            "src/main.ts",
            "import * as pads from './pad';\nimport alias = pads.pad;\npads.pad(1); pads.pad(1); alias(2);\npads.control(1); pads.control(1);\n",
        ),
    ]);
    assert_abstains(&project, "src/pad.ts", "pad", "value-reference");
    assert_eq!(project.findings("control"), vec![identical("n", "1")]);
}

/// The guards for a copied result do not change the reads of a direct call.
#[test]
fn guards_for_a_spread_do_not_apply_to_a_direct_call() {
    let keys = return_keys(&[(
        "src/main.ts",
        r"
        export const used = 1;
        const chain = () => ({ a: 1, go() {} }); (chain()?.go)();
        const cast = () => ({ a: 1, b: 2 }); (<any>cast()).a;
        const empty = () => ({ a: 1, b: 2 }); empty().a; const result = empty(); const {} = result;
        const maybe = () => ({ a: 1, go: used ? () => 0 : null }); maybe().go?.();
        ",
    )]);
    assert_eq!(keys, [("chain".into(), "a".into())]);
}

/// Each use lets code that the rule cannot follow read each key.
#[test]
fn an_object_spread_with_an_unknown_use_blocks_all_keys() {
    let mut code = String::from(
        "export const used = 1; const control = () => ({ a: 1, b: 2 }); const c = { ...control() }; c.a;\n",
    );
    for (index, body) in [
        "const p = { ...F() }; p.a; consume(p);",
        "const p = { ...F() }; p.a; const e = <Card {...p} />;",
        "const e = <Card {...F()} />;",
        "const p = { ...F(), [key]: 1 }; p.a;",
        "const p = { ...F() }; const { a, ...rest } = p;",
        "const p = { ...F() }; p.a; p[key];",
        "const p = { ...F() }; p.a; p.b = 1;",
        "const p = { ...F() }; p.a; Object.keys(p);",
        "const p = { ...F() }; p.a; for (const k in p) k;",
        "const p = { ...F() }; p.a; 'b' in p;",
        "const p = { ...F() }; p.a; p.hasOwnProperty('b');",
        "const p = { ...F() }; p.a; `${p}`;",
        "let p = { ...F() }; p.a;",
        "const p = { ...F() };",
        "const p = { x: { ...F() } }; p.x.a;",
        "const p: Pair = { ...F() }; p.a;",
        "const p = { ...F() } satisfies Pair; p.a;",
        "const p = { ...(F() as Pair) }; p.a;",
        "const r: Pair = F(); const p = { ...r }; p.a;",
        "const p = { ...F() }; p.a; type P = typeof p;",
        "const p = { ...F(), __proto__: base }; p.a;",
        "const p = { ...F(), then(done) { done(this.b); } }; p.a;",
        "const p = { ...F(), ...other }; p.a; await p;",
        "const p = { ...F(), ...other }; p.a; p.show();",
        "const p = { ...F(), show: imported }; p.a; p.show();",
        "const p = { ...F(), get show() { return imported; } }; p.a; p.show();",
        "const p = { ...F(), show() { return dump(this); } }; p.a;",
        "const p = { ...F(), show() { return super.toString(); } }; p.a;",
        "const w = () => ({ ...F() }); w().a;",
        "const p = { ...F(), show() {}, ...other }; p.a; p.show();",
        "const { show } = other; const p = { ...F(), show }; p.a; p.show();",
        "const { show } = { show() { return this.b; } }; const p = { ...F(), show }; p.a; p.show();",
        "const p = { ...F() }; p.a; (p?.valueOf)();",
        "const p = { ...F() }; (p satisfies Pair).a;",
        "const r = F() satisfies Pair; const p = { ...r }; p.a;",
        "const { a }: Pair = { ...F() };",
        "const p = { ...(F satisfies Maker)() }; p.a;",
        "const p = { ...F(), show(this: Pair) {} }; p.a; p.show();",
        "const show: Show = () => {}; const p = { ...F(), show }; p.a; p.show();",
        "const p = { ...F(), show: (() => {}) as Show }; p.a; p.show();",
        "const p = { ...F(), show() {} }; p.a; (p.show as Show)();",
        "const p = { ...F(), show: null as Show | null }; p.a; p.show?.();",
        "const p = { ...F() }; p['a' as 'a' | 'b'];",
        "const p = { ...F(), show() {} }; p.a; @p.show class C {}",
        "const p = { ...F(), show() { class C { m(@d(this.b) ...x) {} } } }; p.a; p.show();",
        "const p = { ...F(), show() { class C extends Base<typeof this.b> {} } }; p.a; p.show();",
        "const p = { ...F(), show() {}, run() { (this.show as Show)(); } }; p.a; p.run();",
        "const w = () => ({ ...F(), show() {} }); w().a; (w().show satisfies Show)();",
        "declare function show(): void; const p = { ...F(), show }; p.a; p.show();",
        "function say() {} const show = say as Show; const p = { ...F(), show }; p.a; p.show();",
        "const p = { ...(F satisfies Maker)<number>() }; p.a;",
        "const p = { ...({ F } satisfies Makers).F() }; p.a;",
        "const p = { ...F(), show() { return (this satisfies Pair).a; } }; p.show();",
    ]
    .iter()
    .enumerate()
    {
        writeln!(
            code,
            "const f{index} = () => ({{ a: 1, b: 2 }}); f{index}().a; {{ {} }}",
            body.replace('F', &format!("f{index}"))
        )
        .unwrap();
    }
    assert_eq!(
        return_keys(&[
            (
                "src/main.ts",
                "import * as uses from './uses'; publish(uses);"
            ),
            ("src/uses.tsx", &code),
        ]),
        [("control".into(), "b".into())]
    );
}

/// A method, a type or another caller can read a key of the copied result.
#[test]
fn an_unsafe_function_around_an_object_spread_blocks_all_keys() {
    let code = r"
        const control = () => ({ a: 1, b: 2 }); const c = { ...control() }; c.a;
        const getter = () => ({ a: 1, get b() { return log(); } });
        const got = { ...getter() }; got.a;
        const inherits = () => ({ a: 1, b: 2, show() { return this.valueOf().b; } });
        const inherited = { ...inherits() }; inherited.a; inherited.show();
        const accessor = () => ({ a: 1, b: 2, get show() { return imported; } });
        const accessed = { ...accessor() }; accessed.a; accessed.show();
        const receiver = () => ({ a: 1, b: 2, show(this: Pair) {} });
        const received = { ...receiver() }; received.a; received.show();
        const annotated = () => ({ a: 1, b: 2 });
        const annotatedWrap = () => ({ ...annotated() }); const pair: Pair = annotatedWrap(); pair.a;
        const queried = () => ({ a: 1, b: 2 }); queried().a;
        const queriedWrap = () => ({ ...queried() }); queriedWrap().a;
        type Wrapped = ReturnType<typeof queriedWrap>;
        const { unpacked } = { unpacked() { return this.b; } };
        const holds = () => ({ a: 1, b: 2, unpacked }); const held = { ...holds() }; held.a; held.unpacked();
        export function shown() {} function shownLater() {} export { shownLater as later };
        const adds = () => ({ a: 1, b: 2 }); const added = { ...adds(), shown }; added.a; added.shown();
        const owns = () => ({ a: 1, b: 2, shownLater }); const owned = { ...owns() }; owned.a; owned.shownLater();
        const lateHelper = () => ({ a: 1, b: 2, show() { return this.help(); } });
        const helped = { ...lateHelper(), help: imported }; helped.a; helped.show();
        const typed = () => ({ a: 1, b: 2 });
        const typedWrap = (): Pair => ({ ...typed() }); typedWrap().a;
        const branch = () => ({ a: 1, b: 2 });
        const branchWrap = () => { if (key) return null; return { ...branch() }; }; branchWrap().a;
        const late = () => ({ a: 1, b: 2 });
        const lateWrap = async () => ({ ...late() }); lateWrap().a;
        const leaked = () => ({ a: 1, b: 2 });
        const leakWrap = () => ({ ...leaked() }); leakWrap().a; consume(leakWrap());
        const callback = () => ({ a: 1, b: 2 });
        const callbackWrap = () => ({ ...callback() }); callbackWrap().a; consume(callbackWrap);
        const uncalled = () => ({ a: 1, b: 2 }); uncalled().a;
        const uncalledWrap = () => ({ ...uncalled() });
        const recursive = () => ({ a: 1, b: 2 });
        const recursiveWrap = () => ({ ...recursive(), ...recursiveWrap() }); recursiveWrap().a;
        const mutual = () => ({ a: 1, b: 2 }); mutual().a;
        const ping = () => ({ ...mutual(), ...pong() });
        const pong = () => ({ ...ping() }); pong().a;
        export const exportedWrap = () => ({ ...shared() }); exportedWrap().a;
        const shared = () => ({ a: 1, b: 2 }); shared().a;
        ";
    assert_eq!(
        return_keys(&[
            (
                "src/main.ts",
                "import * as uses from './uses'; publish(uses);"
            ),
            ("src/uses.tsx", code),
        ]),
        [("control".into(), "b".into())]
    );
}

/// A `typeof` type and a type assertion can require a key that no code reads.
#[test]
fn a_type_of_a_spread_result_blocks_all_keys() {
    assert_eq!(
        return_keys(&[
            (
                "src/main.ts",
                r"
                const control = () => ({ a: 1, b: 2 }); const c = { ...control() }; c.a;
                import { renamed } from './barrel'; import type * as ns from './barrel';
                ({ ...renamed() }).a; type A = ReturnType<typeof renamed>['b'];
                import { inNamespace } from './typed';
                ({ ...inNamespace() }).a; type B = ReturnType<typeof ns.inNamespace>;
                import { inline, nested, indexed } from './typed'; import type { api } from './nest';
                ({ ...inline() }).a; type C = ReturnType<typeof import('./typed').inline>['b'];
                ({ ...nested() }).a; type D = ReturnType<typeof api.alias>['b'];
                import type * as other from './other'; import type {} from './types';
                ({ ...indexed() }).a; type E = ReturnType<(typeof other)['g']>['b'];
                const cast = () => ({ a: 1, b: 2 });
                const casted = { ...cast() }; casted.a; (<any>casted.valueOf)().b;
                import { barrel, space } from './typed';
                ({ ...barrel() }).a; ({ ...space() }).a;
                import { augmented } from './typed'; ({ ...augmented() }).a;
                import { inModule as renamedImport } from './typed'; ({ ...renamedImport() }).a;
                import { overloaded } from './typed'; ({ ...overloaded() }).a;
                declare module './typed' {
                    type H = ReturnType<typeof inModule>['b'];
                    function overloaded(x: number): { b: number };
                    function overloaded(): { a: number };
                }
                import { shortName, api as merged } from './renames';
                ({ ...shortName() }).a; ({ ...merged.inApi() }).a;
                declare module './renames' {
                    function shortName(x: number): { b: number };
                    function shortName(): { a: number };
                    type I = ReturnType<typeof api.inApi>['b'];
                }
                import * as space2 from './typed'; ({ ...space2.aliased() }).a;
                import alias = space2.aliased; alias().b;
                declare global { type G = ReturnType<(typeof import('./typed'))['augmented']>['b']; }
                import type { exportedCopy, exportedMaker } from './exports'; import './exports';
                "
            ),
            (
                "src/barrel.ts",
                "export { queried as renamed, inNamespace, nested as alias } from './typed';"
            ),
            ("src/nest.ts", "export * as api from './barrel';"),
            (
                "src/renames.ts",
                "export { longName as shortName } from './typed'; export * as api from './api';"
            ),
            ("src/api.ts", "export const inApi = () => ({ a: 1, b: 2 });"),
            (
                "src/types.ts",
                "export type { barrel as renamedType } from './typed';
                 export type * as spaceType from './space';"
            ),
            ("src/space.ts", "export { space } from './typed';"),
            (
                "src/exports.ts",
                "const make = () => ({ a: 1, b: 2 });
                 const exportedCopy = { ...make() }; exportedCopy.a; export type { exportedCopy };
                 const exportedMaker = () => ({ a: 1, b: 2 });
                 const made = { ...exportedMaker() }; made.a; export { type exportedMaker };"
            ),
            ("src/other.ts", "export { indexed as g } from './typed';"),
            (
                "src/typed.ts",
                "export const queried = () => ({ a: 1, b: 2 });
                 export const inNamespace = () => ({ a: 1, b: 2 });
                 export const inline = () => ({ a: 1, b: 2 });
                 export const nested = () => ({ a: 1, b: 2 });
                 export const indexed = () => ({ a: 1, b: 2 });
                 export const barrel = () => ({ a: 1, b: 2 });
                 export const space = () => ({ a: 1, b: 2 });
                 export const augmented = () => ({ a: 1, b: 2 });
                 export const inModule = () => ({ a: 1, b: 2 });
                 export const aliased = () => ({ a: 1, b: 2 });
                 export function overloaded(x?: number) { return { a: 1, b: 2 }; }
                 export function longName(x?: number) { return { a: 1, b: 2 }; }"
            ),
        ]),
        [("control".into(), "b".into())]
    );
}

#[test]
fn distinct_defined_literals_report_unused_default() {
    let project = analyze(&[
        (
            "src/labels.ts",
            "\
function label(utc = false) {
  return utc ? 'utc' : 'local';
}
function configure(opts = {}) {
  return opts;
}
function nullable(val: string | null = 'x') {
  return val;
}
function recur(n = 0): number {
  return n > 10 ? recur(n) : n;
}
export function labels() {
  return [
    label(false), label(true),
    configure({ a: 1 }), configure({ b: 2 }),
    nullable(null), nullable('a'),
    recur(1), recur(2),
  ];
}
",
        ),
        (
            "src/main.ts",
            "import { labels } from './labels';\nconsole.log(labels());\n",
        ),
    ]);
    assert_eq!(
        project.findings("label"),
        vec![(
            "utc".to_string(),
            ConstantParameterReason::UnusedDefault,
            None
        )]
    );
    assert_eq!(
        project.findings("configure"),
        vec![(
            "opts".to_string(),
            ConstantParameterReason::UnusedDefault,
            None
        )]
    );
    assert_eq!(
        project.findings("nullable"),
        vec![(
            "val".to_string(),
            ConstantParameterReason::UnusedDefault,
            None
        )]
    );
    assert_eq!(
        project.findings("recur"),
        vec![(
            "n".to_string(),
            ConstantParameterReason::UnusedDefault,
            None
        )]
    );
    assert!(
        project
            .results
            .constant_parameters
            .iter()
            .all(|finding| finding.parameter.evidence.is_none()),
        "syntactic unused-default must not carry type-aware evidence"
    );
}

#[test]
fn unused_default_preserves_identical_and_quiet_controls() {
    let project = analyze(&[
        (
            "src/cases.ts",
            "\
const UNDEF = undefined;
function same(utc = false) { return utc; }
function omitted(utc = false) { return utc; }
function explicitUndef(utc = false) { return utc; }
function unknownArg(utc = false) { return utc; }
function bindingUndef(utc = false) { return utc; }
function optionalNoDefault(utc?: boolean) { return utc; }
export function run(flag?: boolean) {
  return [
    same(false), same(false),
    omitted(false), omitted(),
    explicitUndef(false), explicitUndef(undefined),
    unknownArg(false), unknownArg(flag),
    bindingUndef(false), bindingUndef(UNDEF),
    optionalNoDefault(false), optionalNoDefault(true),
  ];
}
",
        ),
        (
            "src/main.ts",
            "import { run } from './cases';\nconsole.log(run());\n",
        ),
    ]);
    assert_eq!(project.findings("same"), vec![identical("utc", "false")]);
    assert!(project.findings("omitted").is_empty());
    assert!(project.findings("explicitUndef").is_empty());
    assert!(project.findings("unknownArg").is_empty());
    assert!(project.findings("bindingUndef").is_empty());
    assert!(project.findings("optionalNoDefault").is_empty());
}

#[test]
fn dynamically_loaded_scopes_opaque_load_escape_and_named_read() {
    let files = [
        (
            "src/greet.ts",
            "export const greet = (name: string, mark: string) => name + mark;\n",
        ),
        (
            "src/shared.ts",
            "export const shared = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/plugins/hello.ts",
            "export { shared } from '../shared';\nexport const pluginFn = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/main.ts",
            r#"
import { globSync } from "node:fs";
import { resolve } from "node:path";
import { greet } from "./greet";
import { shared } from "./shared";
import { pluginFn } from "./plugins/hello";

console.log(greet("Ada", "!"), greet("Grace", "!"));
console.log(shared(1, true), shared(2, true));
console.log(pluginFn(1, true), pluginFn(2, true));

const plugins = await Promise.all(
  globSync("src/plugins/*.ts").map((file) => import(resolve(file))),
);
const named = await import(process.argv[2]);
named.greet("Grace", "?");
console.log(plugins.length);
"#,
        ),
    ];
    let config = serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/plugins/*.ts"]
    });
    let project = analyze_with(&private_package(), &config, &files);
    assert_eq!(project.findings("greet"), vec![identical("mark", "!")]);
    assert_abstains(&project, "src/plugins/hello.ts", "pluginFn", "entry-export");
    assert_abstains(&project, "src/shared.ts", "shared", "entry-export");
}

#[test]
fn dynamically_loaded_falls_back_when_no_code_module_matches() {
    let load = "const mod = await import(name);\nconsole.log(mod);\n";
    let main = main_with(load);
    let files = base_with(
        &[
            ("locales/en.json", "{\"ok\": true}\n"),
            ("styles/app.css", ".btn { color: red; }\n"),
        ],
        &main,
    );
    for patterns in [
        vec!["src/missing/*.ts"],
        vec!["locales/**/*.json"],
        vec!["styles/**/*.css"],
    ] {
        let config = serde_json::json!({
            "entry": ["src/main.ts"],
            "dynamicallyLoaded": patterns
        });
        let project = analyze_with(&private_package(), &config, &files);
        assert_abstains(&project, "src/format.ts", "format", OPAQUE_REASON);
    }
}

#[test]
fn dynamically_loaded_opaque_scope_blocks_ambiguous_star_re_exports() {
    let files = [
        (
            "src/a.ts",
            "export const collide = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/b.ts",
            "export const collide = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/unrelated.ts",
            "export const collide = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/c.ts",
            "export const nestedCollide = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/d.ts",
            "export const nestedCollide = (x: number, flag: boolean) => (flag ? x : 0);\n",
        ),
        (
            "src/nested_barrel.ts",
            "export * from './c';\nexport * from './d';\n",
        ),
        (
            "src/plugins/barrel.ts",
            "export * from '../a';\nexport * from '../b';\nexport * as ns from '../nested_barrel';\n",
        ),
        (
            "src/main.ts",
            r#"
import { collide as collideA } from "./a";
import { collide as collideB } from "./b";
import { collide as collideOther } from "./unrelated";
import { nestedCollide as nestedC } from "./c";
import { nestedCollide as nestedD } from "./d";

console.log(collideA(1, true), collideA(2, true));
console.log(collideB(1, true), collideB(2, true));
console.log(collideOther(1, true), collideOther(2, true));
console.log(nestedC(1, true), nestedC(2, true));
console.log(nestedD(1, true), nestedD(2, true));
const loaded = await import(process.argv[2]);
console.log(loaded);
"#,
        ),
    ];
    let config = serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/plugins/*.ts"]
    });
    let project = analyze_with(&private_package(), &config, &files);
    assert_eq!(project.reason("src/a.ts", "collide"), Some(OPAQUE_REASON));
    assert_eq!(project.reason("src/b.ts", "collide"), Some(OPAQUE_REASON));
    assert_eq!(
        project.reason("src/c.ts", "nestedCollide"),
        Some(OPAQUE_REASON)
    );
    assert_eq!(
        project.reason("src/d.ts", "nestedCollide"),
        Some(OPAQUE_REASON)
    );
    assert_eq!(project.reason("src/unrelated.ts", "collide"), None);
    let findings: Vec<_> = project
        .results
        .constant_parameters
        .iter()
        .filter(|finding| finding.parameter.function_name == "collide")
        .collect();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].parameter.path.ends_with("src/unrelated.ts"));
    assert_eq!(project.findings("collide"), vec![identical("flag", "true")]);
}

#[test]
fn dynamically_loaded_scopes_opaque_load_for_unused_return_key() {
    let files = [
        (
            "src/stats.ts",
            "export const stats = () => ({ used: 1, unused: 2 });\n",
        ),
        (
            "src/plugins/p.ts",
            "export const pluginStats = () => ({ used: 1, unused: 2 });\n",
        ),
        (
            "src/main.ts",
            r#"
import { stats } from "./stats";
import { pluginStats } from "./plugins/p";
console.log(stats().used, pluginStats().used);
const loaded = await import(process.argv[2]);
console.log(loaded);
"#,
        ),
    ];
    let (_directory, root) = write_project(&private_package(), &files);
    let config: FallowConfig = serde_json::from_value(serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/plugins/*.ts"],
        "rules": { "unused-return-key": "warn" }
    }))
    .expect("valid config");
    let results = run_detectors(config.resolve(root, OutputFormat::Human, 2, true, true, None));
    let keys: Vec<(String, String)> = results
        .unused_return_keys
        .into_iter()
        .map(|finding| (finding.key.function_name, finding.key.key_name))
        .collect();
    assert_eq!(keys, vec![("stats".to_string(), "unused".to_string())]);
}

#[test]
fn dynamically_loaded_falls_back_when_production_excludes_all_matches() {
    let load = "const mod = await import(name);\nconsole.log(mod);\n";
    let main = main_with(load);
    let files = base_with(
        &[(
            "src/plugins/dev.test.ts",
            "export const helper = (x: number) => x;\n",
        )],
        &main,
    );
    let default_config = serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/plugins/*.ts"]
    });
    let default_project = analyze_with(&private_package(), &default_config, &files);
    assert_eq!(default_project.findings("format").len(), 2);

    let prod_config = serde_json::json!({
        "entry": ["src/main.ts"],
        "dynamicallyLoaded": ["src/plugins/*.ts"],
        "production": true
    });
    let prod_project = analyze_with(&private_package(), &prod_config, &files);
    assert_abstains(&prod_project, "src/format.ts", "format", OPAQUE_REASON);
}
