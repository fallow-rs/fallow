use fallow_config::{FallowConfig, OutputFormat};
use globset::GlobSetBuilder;
use rustc_hash::FxHashMap;

use crate::health::coverage::{RuntimeCoverageAnalysisInput, build_request};
use crate::health::runtime_static_signals::build_static_signal_index;
use fallow_engine::health::RuntimeCoverageOptions;

/// `src/lib.ts` exports four functions. The importers:
///
/// - `src/a.ts` imports `one`, `two` and `three`;
/// - `src/b.ts` imports `one` and `four`;
/// - `src/lib.test.ts` imports `two`;
/// - `scripts/seed.ts` imports `three` and has no function.
fn caller_counts() -> FxHashMap<String, u32> {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let files = [
        ("package.json", r#"{"name":"demo","main":"src/a.ts"}"#),
        (
            "src/lib.ts",
            "export function one() { return 1; }\n\
             export function two() { return 2; }\n\
             export function three() { return 3; }\n\
             export const four = function inner() { return 4; };\n",
        ),
        (
            "src/a.ts",
            "import { one, two, three } from './lib';\n\
             export function a() { return one() + two() + three(); }\n",
        ),
        (
            "src/b.ts",
            "import { one, four } from './lib';\n\
             export function b() { return one() + four(); }\n",
        ),
        (
            "src/lib.test.ts",
            "import { two } from './lib';\nit('two', () => two());\n",
        ),
        (
            "scripts/seed.ts",
            "import { three } from '../src/lib';\nthree();\n",
        ),
    ];
    for (relative, content) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, content).expect("write fixture");
    }

    let root = dunce::canonicalize(root).expect("canonical root");
    let session = fallow_engine::session::AnalysisSession::from_resolved_config(
        FallowConfig::default().resolve(root.clone(), OutputFormat::Json, 1, true, true, None),
    )
    .expect("session");
    let parsed = session.parsed_parts(true);
    let modules = parsed.modules;
    let file_paths: FxHashMap<_, _> = parsed
        .files
        .iter()
        .map(|file| (file.id, &file.path))
        .collect();
    let analysis_output = session
        .analyze_dead_code_with_parsed_modules(&modules)
        .expect("analysis");
    let static_signals =
        build_static_signal_index(&modules, &analysis_output, &file_paths, None).expect("signals");
    let options = RuntimeCoverageOptions {
        path: root.join("coverage"),
        min_invocations_hot: 100,
        min_observation_volume: None,
        low_traffic_threshold: None,
        license_jwt: "test-jwt".to_owned(),
        watermark: None,
    };
    let ignore_set = GlobSetBuilder::new().build().expect("empty globset");
    let (request, _locations) = build_request(
        &options,
        &RuntimeCoverageAnalysisInput {
            root: &root,
            modules: &modules,
            analysis_output: &analysis_output,
            istanbul_coverage: None,
            file_paths: &file_paths,
            ignore_set: &ignore_set,
            changed_files: None,
            ws_roots: None,
            top: None,
            codeowners_path: None,
            quiet: true,
            output: OutputFormat::Json,
            test_reach: None,
        },
        &static_signals,
        vec![],
    );
    request
        .static_findings
        .files
        .iter()
        .find(|file| file.path == "src/lib.ts")
        .expect("src/lib.ts in the request")
        .functions
        .iter()
        .map(|function| (function.name.clone(), function.caller_count))
        .collect()
}

#[test]
fn caller_count_counts_only_importers_of_the_function() {
    let counts = caller_counts();
    assert_eq!(counts["one"], 2, "a.ts and b.ts import one");
    assert_eq!(counts["inner"], 1, "b.ts imports the binding four");
}

#[test]
fn caller_count_leaves_out_test_importers() {
    assert_eq!(caller_counts()["two"], 1, "lib.test.ts does not count");
}

#[test]
fn caller_count_leaves_out_importers_without_a_function() {
    assert_eq!(
        caller_counts()["three"],
        1,
        "scripts/seed.ts does not count"
    );
}
