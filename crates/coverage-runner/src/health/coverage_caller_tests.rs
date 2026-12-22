use fallow_config::{FallowConfig, OutputFormat};
use globset::GlobSetBuilder;
use rustc_hash::FxHashMap;

use fallow_engine::health::runtime_inventory::{RuntimeInventoryInput, build_runtime_request};

use fallow_engine::health::RuntimeCoverageOptions;

/// `src/lib.ts` exports four functions. The importers:
///
/// - `src/a.ts` imports `one`, `two` and `three`;
/// - `src/b.ts` imports `one` and `four`;
/// - `src/lib.test.ts` imports `two`;
/// - `scripts/seed.ts` imports `three` and has no function.
fn caller_counts() -> FxHashMap<String, u32> {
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
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(path, content)| ((*path).to_owned(), (*content).to_owned()))
        .collect();
    request_counts(&files, "src/lib.ts")
        .into_iter()
        .map(|(name, _, count)| (name, count))
        .collect()
}

/// The `(name, line, caller_count)` of each function of `callee` in the
/// runtime coverage request of a project with `files`.
fn request_counts(files: &[(String, String)], callee: &str) -> Vec<(String, u32, u32)> {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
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
    let options = RuntimeCoverageOptions {
        path: root.join("coverage"),
        min_invocations_hot: 100,
        min_observation_volume: None,
        low_traffic_threshold: None,
    };
    let ignore_set = GlobSetBuilder::new().build().expect("empty globset");
    let request = build_runtime_request(
        &options,
        &RuntimeInventoryInput {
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

            test_reach: None,
        },
    )
    .expect("inventory");
    request
        .files
        .iter()
        .find(|file| file.path == callee)
        .expect("callee in the request")
        .functions
        .iter()
        .map(|function| {
            (
                function.name.clone(),
                function.start_line,
                function.caller_count,
            )
        })
        .collect()
}

fn project(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all = vec![(
        "package.json".to_owned(),
        r#"{"name":"demo","main":"src/main.ts"}"#.to_owned(),
    )];
    all.extend(
        files
            .iter()
            .map(|(path, content)| ((*path).to_owned(), (*content).to_owned())),
    );
    all
}

fn count_of(counts: &[(String, u32, u32)], name: &str) -> u32 {
    counts
        .iter()
        .find(|(function, _, _)| function == name)
        .map_or_else(|| panic!("no function {name} in {counts:?}"), |row| row.2)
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

/// The health identity of `exports.f = () => {}` is `<arrow>`, while the
/// inventory names it `f`. The count joins on the source of the function.
#[test]
fn caller_count_joins_a_function_whose_names_differ() {
    let counts = request_counts(
        &project(&[
            (
                "src/legacy.cjs",
                "exports.calculate = (value) => value * 2;\n",
            ),
            (
                "src/main.ts",
                "import { calculate } from './legacy.cjs';\n\
                 export function run() { return calculate(1); }\n",
            ),
        ]),
        "src/legacy.cjs",
    );
    assert_eq!(counts.len(), 1, "{counts:?}");
    assert_eq!(counts[0].2, 1, "main.ts imports calculate");
}

/// Fallow Cloud calls a file in an `e2e/` folder a test file, and a
/// `*.bench.*` file a production file.
#[test]
fn caller_count_uses_the_cloud_test_paths() {
    let counts = request_counts(
        &project(&[
            (
                "src/lib.ts",
                "export function viaE2e() { return 1; }\n\
                 export function viaBench() { return 2; }\n",
            ),
            (
                "src/e2e/scenario.ts",
                "import { viaE2e } from '../lib';\nexport function s() { return viaE2e(); }\n",
            ),
            (
                "src/app.bench.ts",
                "import { viaBench } from './lib';\nexport function b() { return viaBench(); }\n",
            ),
        ]),
        "src/lib.ts",
    );
    assert_eq!(count_of(&counts, "viaE2e"), 0);
    assert_eq!(count_of(&counts, "viaBench"), 1);
}

/// The inventory has the script functions of a Vue file, so a Vue importer with
/// a script function is a production file for Fallow Cloud. A component with
/// only a template expression, an Astro client script and an MDX file have no
/// inventory function.
#[test]
fn caller_count_leaves_out_importers_outside_the_inventory() {
    let counts = request_counts(
        &project(&[
            (
                "src/lib.ts",
                "export function fromVue() { return 1; }\nexport function fromMdx() { return 2; }\n",
            ),
            (
                "src/Widget.vue",
                "<script setup lang=\"ts\">\nimport { fromVue } from './lib';\n\
                 function onClick() { return fromVue(); }\n</script>\n",
            ),
            (
                "src/Plain.vue",
                "<script setup lang=\"ts\">\nimport { fromVue } from './lib';\n</script>\n\
                 <template><p v-if=\"a && b\">{{ fromVue() }}</p></template>\n",
            ),
            (
                "src/client.astro",
                "<script>\nimport { fromMdx } from './lib';\n\
                 function run() { return fromMdx(); }\nrun();\n</script>\n",
            ),
            (
                "src/page.mdx",
                "import { fromMdx } from './lib';\n\n<p>{fromMdx()}</p>\n",
            ),
        ]),
        "src/lib.ts",
    );
    assert_eq!(count_of(&counts, "fromVue"), 1);
    assert_eq!(count_of(&counts, "fromMdx"), 0);
}

/// Two functions on one line with one name share one inventory entry. The
/// entry keeps the first binding, so only the importer of `a` counts.
#[test]
fn caller_count_shares_the_entry_of_functions_on_one_line() {
    let counts = request_counts(
        &project(&[
            (
                "src/pair.ts",
                "export const a = function inner() { return 1; }, b = function inner() { return 2; };\n",
            ),
            (
                "src/left.ts",
                "import { a } from './pair';\nexport function l() { return a(); }\n",
            ),
            (
                "src/right.ts",
                "import { b } from './pair';\nexport function r() { return b(); }\n",
            ),
        ]),
        "src/pair.ts",
    );
    assert!(counts.iter().all(|row| row.2 == 1), "{counts:?}");
}

/// The upload keeps the first 500 importer files in path order, and Fallow
/// Cloud filters the test files out of those 500.
#[test]
fn caller_count_caps_the_importers_before_the_test_filter() {
    let mut files = vec![
        (
            "src/hub.ts".to_owned(),
            "export function hub() { return 1; }\n".to_owned(),
        ),
        (
            "src/fan/__tests__/hub.ts".to_owned(),
            "import { hub } from '../../hub';\nexport function t() { return hub(); }\n".to_owned(),
        ),
    ];
    for index in 0..500 {
        files.push((
            format!("src/fan/f{index:03}.ts"),
            "import { hub } from '../hub';\nexport function f() { return hub(); }\n".to_owned(),
        ));
    }
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    let counts = request_counts(&project(&files), "src/hub.ts");
    assert_eq!(count_of(&counts, "hub"), 499);
}
