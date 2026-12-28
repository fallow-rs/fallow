use crate::mutation::MutationPlanRequestFlags;
use fallow_config::ResolvedConfigFlags;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::*;
use crate::session::AnalysisSession;

#[path = "build_tool_tests.rs"]
mod build_tool;
#[path = "child_roots_tests.rs"]
mod child_roots;
#[path = "content_files_tests.rs"]
mod content_files;
#[path = "data_file_tests.rs"]
mod data_file;
#[path = "server_fn_tests.rs"]
mod server_fn;

const PLANNED: MutantDisposition = MutantDisposition::Planned;
const NO_COVERAGE: MutantDisposition = MutantDisposition::NoCoverage;

#[test]
fn the_output_epoch_matches_the_instrumenter() {
    assert_eq!(
        fallow_output::MUTATION_ID_EPOCH,
        fallow_mutation::IdEpoch::CURRENT.0
    );
}

pub(super) fn fixture(name: &str) -> PathBuf {
    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures")
    .join(name);
    dunce::canonicalize(root).expect("fixture exists")
}

fn session(root: &Path) -> AnalysisSession {
    AnalysisSession::load_with_config(root, None, |config| {
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::SECURITY_FACTS_REQUESTED);
    })
    .expect("fixture loads")
}

/// Runs the analysis one time and plans each request against it.
fn plans(
    root: &Path,
    exports: Option<&FrameworkConfigExports>,
    requests: &[MutationPlanRequest],
) -> Vec<MutationPlan> {
    let session = session(root);
    let artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .expect("analysis succeeds");
    let mutation_include =
        build_mutation_glob_set(&session.config().mutation.include, "mutation.include")
            .expect("valid mutation.include");
    let mutation_ignore =
        build_mutation_glob_set(&session.config().mutation.ignore, "mutation.ignore")
            .expect("valid mutation.ignore");
    let inputs = MutationPlanInputs {
        root: session.root(),
        graph: artifacts.graph.as_ref().expect("graph"),
        modules: artifacts.modules.as_deref().expect("modules"),
        results: &artifacts.results,
        framework_config_exports: exports,
        setup_files: &[],
        ignore_patterns: Some(&session.config().ignore_patterns),
        ignore_workspaces: Some(&session.config().ignore_workspaces),
        mutation_include: mutation_include.as_ref(),
        mutation_ignore: mutation_ignore.as_ref(),
        test_includes: None,
    };
    requests
        .iter()
        .map(|request| plan_mutations(&inputs, request).expect("unique mutant IDs"))
        .collect()
}

pub(super) fn plan_all(root: &Path) -> MutationPlan {
    plans(root, None, &[MutationPlanRequest::new(MutationScope::All)]).remove(0)
}

fn dispositions(plan: &MutationPlan) -> BTreeMap<String, BTreeSet<MutantDisposition>> {
    let mut map: BTreeMap<String, BTreeSet<MutantDisposition>> = BTreeMap::new();
    for entry in &plan.mutants {
        map.entry(entry.file.clone())
            .or_default()
            .insert(entry.disposition);
    }
    map
}

fn function_dispositions(plan: &MutationPlan, file: &str) -> BTreeMap<String, MutantDisposition> {
    let mut map = BTreeMap::new();
    for entry in plan.mutants.iter().filter(|entry| entry.file == file) {
        let name = entry
            .function
            .as_ref()
            .and_then(|function| function.name.clone())
            .unwrap_or_else(|| "<top-level>".to_owned());
        let previous = map.insert(name.clone(), entry.disposition);
        assert!(
            previous.is_none_or(|previous| previous == entry.disposition),
            "{file} {name} has two dispositions"
        );
    }
    map
}

fn set(items: &[MutantDisposition]) -> BTreeSet<MutantDisposition> {
    items.iter().copied().collect()
}

#[test]
fn two_authored_edits_cannot_share_a_switch_id() {
    let session = session(&fixture("mutation-plan"));
    let edit = AuthoredRequest {
        key: "subtract".to_owned(),
        file: "src/math.ts".to_owned(),
        find: "a + b".to_owned(),
        replace: "a - b".to_owned(),
        source_sha256: None,
    };
    let mut request = MutationPlanRequest::new(MutationScope::All);
    request.authored.push(edit.clone());
    let plan = plan_mutations_for_session(&session, &request).expect("one edit");
    let AuthoredBinding::Switch(id) = &plan.authored[0].binding else {
        panic!("the edit needs a switch");
    };
    request.authored.push(edit);
    assert_eq!(
        plan_mutations_for_session(&session, &request),
        Err(MutationPlanError::IdCollision(id.clone()))
    );
}

#[test]
fn each_file_gets_the_disposition_of_its_static_facts() {
    let plan = plan_all(&fixture("mutation-plan"));
    let pruned = MutantDisposition::Pruned;
    let expected: BTreeMap<String, BTreeSet<MutantDisposition>> = [
        ("src/dead.ts", set(&[pruned(PruneReason::DeadCode)])),
        ("src/dependency.ts", set(&[NO_COVERAGE])),
        ("src/index.ts", set(&[NO_COVERAGE])),
        ("src/math.ts", set(&[PLANNED])),
        ("src/page.ts", set(&[PLANNED])),
        (
            "src/schema.generated.ts",
            set(&[pruned(PruneReason::Generated)]),
        ),
        ("src/untested.ts", set(&[NO_COVERAGE])),
        ("src/wrapper.ts", set(&[PLANNED])),
        (
            "src/writer.ts",
            set(&[PLANNED, pruned(PruneReason::SideEffectSink)]),
        ),
    ]
    .into_iter()
    .map(|(file, dispositions)| (file.to_owned(), dispositions))
    .collect();
    assert_eq!(dispositions(&plan), expected);
    assert!(!plan.no_test_files);
}

#[test]
fn a_function_that_calls_a_side_effect_sink_is_pruned_unless_allowed() {
    let root = fixture("mutation-plan");
    let mut allowed = MutationPlanRequest::new(MutationScope::All);
    allowed
        .flags
        .insert(MutationPlanRequestFlags::ALLOW_SIDE_EFFECTS);
    let [default, allowed] = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::All), allowed],
    )
    .try_into()
    .expect("two plans");
    let expected_default = BTreeMap::from([
        (
            "save".to_owned(),
            MutantDisposition::Pruned(PruneReason::SideEffectSink),
        ),
        ("size".to_owned(), PLANNED),
        ("target".to_owned(), PLANNED),
    ]);
    assert_eq!(
        function_dispositions(&default, "src/writer.ts"),
        expected_default
    );
    let expected_allowed = BTreeMap::from([
        ("save".to_owned(), PLANNED),
        ("size".to_owned(), PLANNED),
        ("target".to_owned(), PLANNED),
    ]);
    assert_eq!(
        function_dispositions(&allowed, "src/writer.ts"),
        expected_allowed
    );
}

#[test]
fn a_framework_config_export_is_pruned_but_functions_stay() {
    let root = fixture("mutation-plan");
    let mut exports = FrameworkConfigExports::default();
    exports.insert("src/page.ts", "revalidate");
    exports.insert("src/page.ts", "config");
    let with_exports = plans(
        &root,
        Some(&exports),
        &[MutationPlanRequest::new(MutationScope::All)],
    )
    .remove(0);
    let expected = BTreeMap::from([
        (
            "<top-level>".to_owned(),
            MutantDisposition::Pruned(PruneReason::FrameworkConfig),
        ),
        ("compute".to_owned(), PLANNED),
        ("render".to_owned(), PLANNED),
    ]);
    assert_eq!(
        function_dispositions(&with_exports, "src/page.ts"),
        expected
    );

    let without = plan_all(&root);
    let control = BTreeMap::from([
        ("<top-level>".to_owned(), PLANNED),
        ("compute".to_owned(), PLANNED),
        ("render".to_owned(), PLANNED),
    ]);
    assert_eq!(function_dispositions(&without, "src/page.ts"), control);
}

#[test]
fn the_plan_says_whether_the_framework_config_rule_ran() {
    let root = fixture("mutation-plan");
    let checked = plans(
        &root,
        Some(&FrameworkConfigExports::default()),
        &[MutationPlanRequest::new(MutationScope::All)],
    )
    .remove(0);
    assert!(checked.framework_config_checked);

    let unchecked = plan_all(&root);
    assert!(!unchecked.framework_config_checked);
}

#[test]
fn the_session_entry_point_prunes_plugin_known_config_exports() {
    let root = fixture("mutation-plan-framework");
    let from_session = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    assert!(from_session.framework_config_checked);
    let config = MutantDisposition::Pruned(PruneReason::FrameworkConfig);
    assert_eq!(
        function_dispositions(&from_session, "app/blog/page.tsx"),
        BTreeMap::from([
            ("<top-level>".to_owned(), config),
            ("Page".to_owned(), PLANNED),
            ("heading".to_owned(), PLANNED),
        ])
    );
    let route = function_dispositions(&from_session, "src/routes/index.tsx");
    assert_eq!(route.get("<top-level>"), Some(&config));
    assert_eq!(
        route
            .values()
            .filter(|&&disposition| disposition == PLANNED)
            .count(),
        1,
        "the loader function stays planned: {route:?}"
    );

    let without = plan_all(&root);
    assert_eq!(
        function_dispositions(&without, "app/blog/page.tsx").get("<top-level>"),
        Some(&PLANNED)
    );
}

/// A framework plugin can read a config value of a route with a static
/// parse of the file that the runner loads, so the instrumented copy keeps
/// each pruned mutant out. A planned mutant stays in the copy.
#[test]
fn the_instrumented_copy_holds_no_pruned_mutant() {
    let root = fixture("mutation-plan-framework");
    let plan = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    let file = "src/routes/index.tsx";
    let code = &plan
        .files
        .iter()
        .find(|planned| planned.path == file)
        .expect("the route file is instrumented")
        .instrumented_code;
    let (pruned, kept): (Vec<_>, Vec<_>) = plan
        .mutants
        .iter()
        .filter(|entry| entry.file == file)
        .partition(|entry| matches!(entry.disposition, MutantDisposition::Pruned(_)));
    assert!(!pruned.is_empty() && !kept.is_empty());
    for entry in &pruned {
        assert!(
            !code.contains(entry.mutant.id.as_str()),
            "pruned mutant {} is in the copy:\n{code}",
            entry.mutant.id
        );
    }
    for entry in &kept {
        assert!(code.contains(entry.mutant.id.as_str()));
    }
    assert!(code.contains(r#"createFileRoute("/")"#), "{code}");
}

fn pruned_count(plan: &MutationPlan, file: &str) -> usize {
    plan.mutants
        .iter()
        .filter(|entry| {
            entry.file == file
                && entry.disposition == MutantDisposition::Pruned(PruneReason::FrameworkConfig)
        })
        .count()
}

/// The VitePress plugin lists its config file as always used, not as a
/// config glob. The file is still a tool config file.
#[test]
fn an_always_used_config_file_of_a_plugin_is_pruned() {
    let root = fixture("mutation-plan-always-used-config");
    let plan = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    assert_eq!(
        function_dispositions(&plan, "docs/.vitepress/config.ts"),
        BTreeMap::from([(
            "<top-level>".to_owned(),
            MutantDisposition::Pruned(PruneReason::FrameworkConfig)
        )]),
    );
    assert_eq!(
        function_dispositions(&plan, "src/math.ts"),
        BTreeMap::from([("add".to_owned(), PLANNED)]),
    );
}

#[test]
fn each_mutant_of_a_tool_config_file_is_pruned() {
    let root = fixture("mutation-plan-tool-config");
    let plan = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    let config = MutantDisposition::Pruned(PruneReason::FrameworkConfig);

    let vite = function_dispositions(&plan, "vite.config.ts");
    assert_eq!(
        vite,
        BTreeMap::from([
            ("<top-level>".to_owned(), config),
            ("transform".to_owned(), config),
        ]),
        "no test reaches the config file, so the inline plugin function is pruned too"
    );
    assert_eq!(pruned_count(&plan, "vite.config.ts"), VITE_CONFIG_PRUNED);

    let nested = function_dispositions(&plan, "packages/app/vite.config.ts");
    assert_eq!(
        nested,
        BTreeMap::from([("<top-level>".to_owned(), config)]),
        "a config file of a workspace package is pruned"
    );
    assert_eq!(
        pruned_count(&plan, "packages/app/vite.config.ts"),
        NESTED_CONFIG_PRUNED
    );

    let eslint = function_dispositions(&plan, ".eslintrc.cjs");
    assert_eq!(
        eslint,
        BTreeMap::from([("<top-level>".to_owned(), config)]),
        "a CommonJS config counts as the default export"
    );

    let external = function_dispositions(&plan, "my-tool.config.ts");
    assert_eq!(
        external,
        BTreeMap::from([("<top-level>".to_owned(), config)]),
        "the config glob of an external plugin counts"
    );

    for source in ["src/math.ts", "src/codegen-helpers.ts", "src/legacy.cjs"] {
        assert_eq!(
            dispositions(&plan).get(source),
            Some(&set(&[PLANNED])),
            "{source} is not a tool config file, so its default export stays planned"
        );
    }
}

/// The string mutants of the plugin name and the include glob in the root
/// `vite.config.ts`, and the mutants of the inline plugin function.
const VITE_CONFIG_PRUNED: usize = 7;
/// The string mutant of `"a"` in `defineConfig({ test: { include: ["a"] } })`.
const NESTED_CONFIG_PRUNED: usize = 1;

#[test]
fn only_a_glob_that_names_a_config_file_is_a_tool_config_glob() {
    for config in [
        "vite.config.{ts,js}",
        "**/vitest.config.ts",
        ".eslintrc.{js,cjs}",
        "adonisrc.ts",
        "config/taprc",
        "stryker.conf.js",
        "tsconfig.json",
    ] {
        assert!(super::is_tool_config_glob(config), "{config}");
    }
    for source in [
        "codegen*.{ts,js,cjs,mjs}",
        "src/module.{ts,js}",
        "app/routes.{ts,js,mts,mjs}",
        "gatsby-node.{ts,js,mjs}",
        "serverless.{js,ts}",
    ] {
        assert!(!super::is_tool_config_glob(source), "{source}");
    }
}

#[test]
fn a_wildcard_plugin_export_does_not_prune_a_commonjs_module() {
    let root = fixture("mutation-plan-tool-config");
    let mut exports = FrameworkConfigExports::default();
    exports.insert("src/legacy.cjs", "*");
    let plan = plans(
        &root,
        Some(&exports),
        &[MutationPlanRequest::new(MutationScope::All)],
    )
    .remove(0);
    assert_eq!(pruned_count(&plan, "src/legacy.cjs"), 0);
    assert!(
        plan.mutants
            .iter()
            .any(|entry| entry.file == "src/legacy.cjs"),
        "the fixture has mutants in the CommonJS module"
    );
}

#[test]
fn a_file_reached_only_by_a_test_that_mocks_it_has_no_coverage() {
    let plan = plan_all(&fixture("mutation-plan"));
    let map = dispositions(&plan);
    assert_eq!(map.get("src/dependency.ts"), Some(&set(&[NO_COVERAGE])));
    assert_eq!(map.get("src/wrapper.ts"), Some(&set(&[PLANNED])));
    let wrapper = plan
        .files
        .iter()
        .find(|file| file.path == "src/wrapper.ts")
        .expect("wrapper is planned");
    assert_eq!(wrapper.static_test_files, vec!["src/wrapper.test.ts"]);
    assert!(
        plan.files
            .iter()
            .all(|file| file.path != "src/dependency.ts")
    );
}

#[test]
fn a_test_that_mocks_the_file_is_not_a_static_test_of_it() {
    let plan = plan_all(&fixture("mutation-plan-mixed-mock"));
    let static_tests = |path: &str| {
        plan.files
            .iter()
            .find(|file| file.path == path)
            .unwrap_or_else(|| panic!("{path} is planned"))
            .static_test_files
            .clone()
    };
    assert_eq!(
        static_tests("src/dependency.ts"),
        vec!["src/dependency.test.ts"]
    );
    assert_eq!(static_tests("src/wrapper.ts"), vec!["src/wrapper.test.ts"]);
}

#[test]
fn a_test_helper_module_and_a_bench_file_are_not_static_test_files() {
    let plan = plan_all(&fixture("mutation-plan-test-helpers"));
    let add = plan
        .files
        .iter()
        .find(|file| file.path == "src/add.js")
        .expect("add is planned");
    assert_eq!(add.static_test_files, vec!["src/__tests__/add.test.js"]);
    assert_eq!(plan.test_files, vec!["src/__tests__/add.test.js"]);
    assert_eq!(
        dispositions(&plan).get("src/fast.js"),
        Some(&set(&[NO_COVERAGE])),
        "only the bench file reaches it"
    );
}

/// The static test files of `file` in a plan from the session path, which
/// reads the test include globs of the plugins.
fn session_static_tests(root: &Path, file: &str) -> Vec<String> {
    let request = MutationPlanRequest::new(MutationScope::All);
    let plan = plan_mutations_for_session_with(&session(root), &request, |_| PlanChoice {
        skip_component_files: false,
        probes: true,
    })
    .expect("plan succeeds");
    plan.files
        .iter()
        .find(|planned| planned.path == file)
        .unwrap_or_else(|| panic!("{file} is planned"))
        .static_test_files
        .clone()
}

#[test]
fn a_vitest_tests_dir_helper_is_not_a_static_test_file() {
    assert_eq!(
        session_static_tests(&fixture("mutation-plan-vitest-helpers"), "src/sum.js"),
        vec!["src/__tests__/sum.test.js"],
        "a test- prefix and a file with no importer do not make a test"
    );
    assert_eq!(
        session_static_tests(&fixture("mutation-plan-test-helpers"), "src/add.js"),
        vec!["src/__tests__/add.test.js"],
        "an imported helper stays out"
    );
}

#[test]
fn a_tests_dir_file_that_a_configured_include_selects_is_a_static_test_file() {
    assert_eq!(
        session_static_tests(&fixture("mutation-plan-vitest-tests-include"), "src/sum.js"),
        vec!["src/__tests__/sum-check.js"]
    );
}

#[test]
fn a_tests_dir_file_that_node_test_runs_is_a_static_test_file() {
    assert_eq!(
        session_static_tests(&fixture("mutation-plan-node-test-tests-dir"), "src/sum.js"),
        vec!["src/__tests__/test-sum.js"]
    );
}

#[test]
fn test_code_and_test_support_are_never_mutated() {
    let plan = plan_all(&fixture("mutation-plan"));
    let files: BTreeSet<&str> = plan
        .mutants
        .iter()
        .map(|entry| entry.file.as_str())
        .collect();
    for test_file in [
        "src/math.test.ts",
        "src/wrapper.test.ts",
        "src/fixtures/data.ts",
    ] {
        assert!(!files.contains(test_file), "{test_file} was mutated");
    }
    assert!(files.contains("src/math.ts"));
}

#[test]
fn planned_files_carry_static_tests_digest_and_instrumented_code() {
    let root = fixture("mutation-plan");
    let plan = plan_all(&root);
    let paths: Vec<&str> = plan.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "src/math.ts",
            "src/page.ts",
            "src/wrapper.ts",
            "src/writer.ts"
        ]
    );
    let math = &plan.files[0];
    assert_eq!(math.static_test_files, vec!["src/math.test.ts"]);
    let bytes = std::fs::read(root.join("src/math.ts")).expect("read math.ts");
    let digest = Sha256::digest(&bytes);
    assert_eq!(math.source_sha256.len(), 64);
    let parsed: Vec<u8> = (0..32)
        .map(|index| {
            u8::from_str_radix(&math.source_sha256[index * 2..index * 2 + 2], 16).expect("hex")
        })
        .collect();
    assert_eq!(parsed, digest.as_slice());
    assert_eq!(math.source_sha256, math.source_sha256.to_ascii_lowercase());
    assert!(math.instrumented_code.contains("function __fallow_m_a(id)"));
    assert!(
        math.instrumented_code.contains("return a + b") || math.instrumented_code.contains("a + b")
    );
    assert_eq!(
        plan.test_files,
        vec!["src/math.test.ts", "src/wrapper.test.ts"]
    );
}

#[test]
fn planned_mutants_rank_by_operator_tier_then_complexity_file_and_span() {
    let plan = plan_all(&fixture("mutation-plan"));
    let ranked: Vec<&PlannedMutant> = plan
        .mutants
        .iter()
        .take_while(|entry| entry.rank.is_some())
        .collect();
    assert_eq!(ranked.len(), plan.counts.planned);
    let ranks: Vec<u32> = ranked.iter().filter_map(|entry| entry.rank).collect();
    let expected_ranks: Vec<u32> = (1..=u32::try_from(ranked.len()).expect("fits")).collect();
    assert_eq!(ranks, expected_ranks);
    let mut order: Vec<(String, String)> = Vec::new();
    for entry in &ranked {
        let name = entry
            .function
            .as_ref()
            .and_then(|function| function.name.clone())
            .unwrap_or_else(|| "<top-level>".to_owned());
        let key = (entry.file.clone(), name);
        if order.last() != Some(&key) {
            order.push(key);
        }
    }
    let expected: Vec<(String, String)> = [
        // Behavioral tier, ordered by cyclomatic complexity then file and span.
        ("src/math.ts", "clamp"),
        ("src/page.ts", "render"),
        ("src/math.ts", "add"),
        ("src/page.ts", "compute"),
        ("src/wrapper.ts", "renderWrapper"),
        ("src/writer.ts", "size"),
        ("src/writer.ts", "target"),
        ("src/page.ts", "<top-level>"),
        // String-literal tier, ordered by cyclomatic complexity then file and span.
        ("src/page.ts", "render"),
        ("src/writer.ts", "target"),
    ]
    .into_iter()
    .map(|(file, name)| (file.to_owned(), name.to_owned()))
    .collect();
    assert_eq!(order, expected);
    let clamp = ranked[0].function.as_ref().expect("clamp facts");
    assert_eq!(clamp.cyclomatic, Some(3));
    assert_eq!((clamp.line, clamp.end_line), (5, 13));
}

#[test]
fn max_mutants_applies_after_ranking_and_marks_the_rest_pending() {
    let root = fixture("mutation-plan");
    let mut limited = MutationPlanRequest::new(MutationScope::All);
    limited.max_mutants = Some(2);
    let [full, limited] = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::All), limited],
    )
    .try_into()
    .expect("two plans");
    assert_eq!(limited.counts.planned, 2);
    assert_eq!(limited.counts.pending, full.counts.planned - 2);
    assert_eq!(limited.counts.total, full.counts.total);
    let first_two: Vec<&MutantId> = full.mutants[..2]
        .iter()
        .map(|entry| &entry.mutant.id)
        .collect();
    let planned: Vec<&MutantId> = limited
        .mutants
        .iter()
        .filter(|entry| entry.disposition == PLANNED)
        .map(|entry| &entry.mutant.id)
        .collect();
    assert_eq!(planned, first_two);
    let pending_ranks: Vec<u32> = limited
        .mutants
        .iter()
        .filter(|entry| entry.disposition == MutantDisposition::Pending)
        .filter_map(|entry| entry.rank)
        .collect();
    assert_eq!(pending_ranks.first(), Some(&3));
    assert_eq!(pending_ranks.len(), limited.counts.pending);
}

#[test]
fn mutants_per_line_keeps_one_planned_mutant_per_line_and_is_stable() {
    let root = fixture("mutation-plan");
    let mut sampled = MutationPlanRequest::new(MutationScope::All);
    sampled.mutants_per_line = Some(1);
    let [full, first, second] = plans(
        &root,
        None,
        &[
            MutationPlanRequest::new(MutationScope::All),
            sampled.clone(),
            sampled,
        ],
    )
    .try_into()
    .expect("three plans");
    let mut per_line: BTreeMap<(&str, u32), usize> = BTreeMap::new();
    for entry in first
        .mutants
        .iter()
        .filter(|entry| entry.disposition == PLANNED)
    {
        *per_line
            .entry((entry.file.as_str(), entry.mutant.line))
            .or_default() += 1;
    }
    assert!(per_line.values().all(|&count| count == 1), "{per_line:?}");
    assert!(
        first.counts.sampled_out > 0,
        "the fixture has a crowded line"
    );
    assert_eq!(
        first.counts.planned + first.counts.sampled_out,
        full.counts.planned
    );
    assert_eq!(first.counts.total, full.counts.total);
    let sampled_ids = |plan: &MutationPlan| -> Vec<String> {
        plan.mutants
            .iter()
            .filter(|entry| entry.disposition == MutantDisposition::SampledOut)
            .map(|entry| entry.mutant.id.to_string())
            .collect()
    };
    assert_eq!(sampled_ids(&first), sampled_ids(&second));
    assert!(
        first
            .mutants
            .iter()
            .filter(|entry| entry.disposition == MutantDisposition::SampledOut)
            .all(|entry| entry.rank.is_none())
    );
}

#[test]
fn changed_scope_mutates_only_the_added_lines() {
    let root = fixture("mutation-plan");
    let diff = "\
diff --git a/src/math.ts b/src/math.ts
--- a/src/math.ts
+++ b/src/math.ts
@@ -8,0 +9,3 @@
+  if (value > high) {
+    return high;
+  }
";
    let index = DiffIndex::from_unified_diff(diff);
    let plan = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::ChangedSinceBase(
            index,
        ))],
    )
    .remove(0);
    assert!(!plan.mutants.is_empty());
    for entry in &plan.mutants {
        assert_eq!(entry.file, "src/math.ts");
        assert!((9..=11).contains(&entry.mutant.line), "{:?}", entry.mutant);
        let function = entry.function.as_ref().expect("in clamp");
        assert_eq!(function.name.as_deref(), Some("clamp"));
        assert!(function.in_diff);
    }
    let originals: BTreeSet<&str> = plan
        .mutants
        .iter()
        .map(|entry| entry.mutant.original.as_str())
        .collect();
    assert!(originals.contains(">"), "{originals:?}");
    assert!(!originals.contains("<"), "{originals:?}");
}

/// The diff of one added line: the signature line of `clamp`, which holds
/// the parameters and no mutant.
const CLAMP_SIGNATURE_DIFF: &str = "\
diff --git a/src/math.ts b/src/math.ts
--- a/src/math.ts
+++ b/src/math.ts
@@ -4,0 +5,1 @@
+export function clamp(value: number, low: number, high: number): number {
";

#[test]
fn function_scope_selects_the_whole_function_of_a_changed_parameter_line() {
    let root = fixture("mutation-plan");
    let request = |function_scope: bool| {
        let mut request = MutationPlanRequest::new(MutationScope::ChangedSinceBase(
            DiffIndex::from_unified_diff(CLAMP_SIGNATURE_DIFF),
        ));
        request.flags = request
            .flags
            .with_value(MutationPlanRequestFlags::FUNCTION_SCOPE, function_scope);
        request
    };
    let [lines, widened, all] = plans(
        &root,
        None,
        &[
            request(false),
            request(true),
            MutationPlanRequest::new(MutationScope::Paths(vec![PathBuf::from("src/math.ts")])),
        ],
    )
    .try_into()
    .expect("three plans");
    assert!(
        lines.mutants.is_empty(),
        "the signature line holds no mutant: {:?}",
        lines.mutants
    );
    assert!(!widened.mutants.is_empty());
    for entry in &widened.mutants {
        let function = entry.function.as_ref().expect("in clamp");
        assert_eq!(
            function.name.as_deref(),
            Some("clamp"),
            "{:?}",
            entry.mutant
        );
        assert!(function.in_diff, "the changed line is in the function");
    }
    let clamp_ids = |plan: &MutationPlan| -> BTreeSet<String> {
        plan.mutants
            .iter()
            .filter(|entry| {
                entry
                    .function
                    .as_ref()
                    .and_then(|function| function.name.as_deref())
                    == Some("clamp")
            })
            .map(|entry| entry.mutant.id.to_string())
            .collect()
    };
    assert_eq!(clamp_ids(&widened), clamp_ids(&all), "each mutant of clamp");
    assert!(
        widened
            .mutants
            .iter()
            .all(|entry| !entry.mutant.original.is_empty()),
        "the plan holds instrumented mutants"
    );
}

#[test]
fn function_scope_reads_the_functions_from_the_syntax_tree_not_from_the_mutants() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(project.path()).expect("root");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"adder","private":true,"type":"module","main":"src/adder.ts","devDependencies":{"vitest":"^3.2.4"}}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/adder.ts"),
        "export function makeAdder(\n  base: number,\n): (n: number) => number {\n  return (n) => base + n;\n}\n",
    )
    .expect("adder.ts");
    std::fs::write(
        root.join("src/adder.test.ts"),
        "import { expect, test } from \"vitest\";\nimport { makeAdder } from \"./adder\";\n\ntest(\"adds\", () => {\n  expect(makeAdder(1)(2)).toBe(3);\n});\n",
    )
    .expect("adder.test.ts");
    let diff = "\
diff --git a/src/adder.ts b/src/adder.ts
--- a/src/adder.ts
+++ b/src/adder.ts
@@ -1,0 +2,1 @@
+  base: number,
";
    let request = |function_scope: bool| {
        let mut request = MutationPlanRequest::new(MutationScope::ChangedSinceBase(
            DiffIndex::from_unified_diff(diff),
        ));
        request.operators = Some(vec![Operator::ArithmeticOperator]);
        request.flags = request
            .flags
            .with_value(MutationPlanRequestFlags::FUNCTION_SCOPE, function_scope);
        request
    };
    let [lines, widened] = plans(&root, None, &[request(false), request(true)])
        .try_into()
        .expect("two plans");
    assert!(lines.mutants.is_empty(), "{:?}", lines.mutants);
    let originals: Vec<&str> = widened
        .mutants
        .iter()
        .map(|entry| entry.mutant.original.as_str())
        .collect();
    assert_eq!(
        originals,
        ["+"],
        "the parameter line selects the whole outer function, which holds the arithmetic mutant of its inner arrow"
    );
}

/// A project with a source file, a test file with a skipped test, a test file
/// with a todo test, and a test file with a skipped test that no diff touches.
fn skip_project() -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(project.path()).expect("root");
    let files = [
        (
            "package.json",
            r#"{"name":"adder","private":true,"type":"module","main":"src/adder.ts","devDependencies":{"vitest":"^3.2.4"}}"#,
        ),
        (
            "src/adder.ts",
            "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
        ),
        (
            "src/adder.test.ts",
            "import { expect, it } from \"vitest\";\nimport { add } from \"./adder\";\n\nit(\"adds\", () => expect(add(1, 2)).toBe(3));\nit.skip(\"adds negatives\", () => {});\n",
        ),
        (
            "src/other.test.ts",
            "import { it } from \"vitest\";\n\nit(\"other\", () => {});\nit.todo(\"later\");\n",
        ),
        (
            "src/untouched.test.ts",
            "import { it } from \"vitest\";\n\nit.skip(\"untouched\", () => {});\n",
        ),
    ];
    for (path, text) in files {
        let target = root.join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        std::fs::write(target, text).expect("write");
    }
    (project, root)
}

fn added_line(file: &str) -> String {
    format!(
        "diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n@@ -1,0 +2,1 @@\n+// changed\n"
    )
}

fn removed_line(file: &str) -> String {
    format!(
        "diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n@@ -2,1 +1,0 @@\n-// removed\n"
    )
}

fn deleted_file(file: &str) -> String {
    format!(
        "diff --git a/{file} b/{file}\ndeleted file mode 100644\n--- a/{file}\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-it.skip(\"gone\", () => {{}});\n"
    )
}

fn skips(root: &Path, diff: &str) -> (Vec<String>, usize) {
    let plan = plans(
        root,
        None,
        &[MutationPlanRequest::new(MutationScope::ChangedSinceBase(
            DiffIndex::from_unified_diff(diff),
        ))],
    )
    .remove(0);
    let found = plan
        .skipped_tests
        .iter()
        .map(|test| {
            format!(
                "{}:{} {:?} {}",
                test.file,
                test.line,
                test.kind,
                test.name.as_deref().unwrap_or("-")
            )
        })
        .collect();
    (found, plan.mutants.len())
}

#[test]
fn a_changed_scope_reports_the_skipped_tests_of_the_test_files_that_the_diff_changes() {
    let (_project, root) = skip_project();
    let adder_skip = "src/adder.test.ts:5 Skip adds negatives";
    let other_todo = "src/other.test.ts:4 Todo later";

    let (mixed, mutants) = skips(
        &root,
        &[added_line("src/adder.ts"), added_line("src/adder.test.ts")].concat(),
    );
    assert_eq!(mixed, [adder_skip]);
    assert!(mutants > 0, "the source change has mutants");

    let (test_only, mutants) = skips(&root, &added_line("src/adder.test.ts"));
    assert_eq!(test_only, [adder_skip]);
    assert_eq!(mutants, 0, "no source changed");

    let (deletion_only, _) = skips(&root, &removed_line("src/other.test.ts"));
    assert_eq!(
        deletion_only,
        [other_todo],
        "a removed line changes the file"
    );

    let (both, _) = skips(
        &root,
        &[
            added_line("src/other.test.ts"),
            added_line("src/adder.test.ts"),
        ]
        .concat(),
    );
    assert_eq!(both, [adder_skip, other_todo], "sorted by file and line");

    let (source_only, _) = skips(&root, &added_line("src/adder.ts"));
    assert!(source_only.is_empty(), "{source_only:?}");

    let (outside, _) = skips(&root, &added_line("src/other.test.ts"));
    assert!(
        outside.iter().all(|found| !found.contains("untouched")),
        "a skip in a test file outside the diff is not reported: {outside:?}"
    );

    let (deleted, _) = skips(&root, &deleted_file("src/gone.test.ts"));
    assert!(
        deleted.is_empty(),
        "a deleted file has no test: {deleted:?}"
    );
}

#[test]
fn a_full_run_and_explicit_paths_report_no_skipped_test() {
    let (_project, root) = skip_project();
    let [full, paths] = plans(
        &root,
        None,
        &[
            MutationPlanRequest::new(MutationScope::All),
            MutationPlanRequest::new(MutationScope::Paths(vec![PathBuf::from("src")])),
        ],
    )
    .try_into()
    .expect("two plans");
    assert!(full.skipped_tests.is_empty(), "{:?}", full.skipped_tests);
    assert!(paths.skipped_tests.is_empty(), "{:?}", paths.skipped_tests);
}

#[test]
fn paths_scope_selects_only_the_named_files() {
    let root = fixture("mutation-plan");
    let plan = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::Paths(vec![
            PathBuf::from("src/math.ts"),
        ]))],
    )
    .remove(0);
    let files: BTreeSet<&str> = plan
        .mutants
        .iter()
        .map(|entry| entry.file.as_str())
        .collect();
    assert_eq!(files, BTreeSet::from(["src/math.ts"]));
}

#[test]
fn the_operator_filter_limits_the_mutants() {
    let root = fixture("mutation-plan");
    let mut request = MutationPlanRequest::new(MutationScope::All);
    request.operators = Some(vec![Operator::ArithmeticOperator]);
    let plan = plans(&root, None, &[request]).remove(0);
    assert!(!plan.mutants.is_empty());
    assert!(
        plan.mutants
            .iter()
            .all(|entry| entry.mutant.operator == Operator::ArithmeticOperator)
    );
}

#[test]
fn counts_match_the_dispositions() {
    let plan = plan_all(&fixture("mutation-plan"));
    let count = |wanted: MutantDisposition| {
        plan.mutants
            .iter()
            .filter(|entry| entry.disposition == wanted)
            .count()
    };
    let counts = plan.counts;
    assert_eq!(counts.total, plan.mutants.len());
    assert_eq!(counts.planned, count(PLANNED));
    assert_eq!(counts.no_coverage, count(NO_COVERAGE));
    assert_eq!(
        counts.pruned.dead_code,
        count(MutantDisposition::Pruned(PruneReason::DeadCode))
    );
    assert_eq!(
        counts.pruned.generated,
        count(MutantDisposition::Pruned(PruneReason::Generated))
    );
    assert_eq!(
        counts.pruned.side_effect_sink,
        count(MutantDisposition::Pruned(PruneReason::SideEffectSink))
    );
    assert!(counts.pruned.dead_code > 0 && counts.pruned.generated > 0);
}

#[test]
fn a_project_without_tests_says_so_once_and_keeps_no_coverage_data() {
    let plan = plan_all(&fixture("mutation-plan-no-tests"));
    assert!(plan.no_test_files);
    assert!(plan.files.is_empty());
    assert!(plan.test_files.is_empty());
    assert!(plan.counts.total > 0);
    assert_eq!(plan.counts.no_coverage, plan.counts.total);

    let control = plan_all(&fixture("mutation-plan"));
    assert!(!control.no_test_files);
}

#[test]
fn the_session_entry_point_plans_the_same_as_the_inputs_entry_point() {
    let root = fixture("mutation-plan");
    let from_session = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    let from_inputs = plans(
        &root,
        Some(&FrameworkConfigExports::default()),
        &[MutationPlanRequest::new(MutationScope::All)],
    )
    .remove(0);
    assert_eq!(from_session, from_inputs);
}

#[test]
fn a_file_that_declares_a_reserved_name_is_skipped_with_a_reason() {
    let plan = plan_all(&fixture("mutation-plan"));
    assert_eq!(
        plan.skipped_files,
        vec![SkippedFile {
            path: "src/reserved.ts".to_owned(),
            reason: SkipReason::ReservedName,
        }]
    );
    assert!(
        plan.mutants
            .iter()
            .all(|entry| entry.file != "src/reserved.ts")
    );
    assert!(plan.files.iter().any(|file| file.path == "src/math.ts"));
}

#[test]
fn a_top_level_side_effect_sink_prunes_the_top_level_mutants() {
    let root = fixture("mutation-plan-top-level-sink");
    let mut allowed = MutationPlanRequest::new(MutationScope::All);
    allowed
        .flags
        .insert(MutationPlanRequestFlags::ALLOW_SIDE_EFFECTS);
    let [default, allowed] = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::All), allowed],
    )
    .try_into()
    .expect("two plans");
    assert_eq!(
        function_dispositions(&default, "src/startup.ts"),
        BTreeMap::from([
            (
                "<top-level>".to_owned(),
                MutantDisposition::Pruned(PruneReason::SideEffectSink),
            ),
            ("double".to_owned(), PLANNED),
        ])
    );
    assert_eq!(
        function_dispositions(&allowed, "src/startup.ts"),
        BTreeMap::from([
            ("<top-level>".to_owned(), PLANNED),
            ("double".to_owned(), PLANNED),
        ])
    );
}

#[test]
fn a_function_is_in_the_diff_when_an_added_line_lies_in_its_lines() {
    let lines = [2, 7, 9];
    assert!(plan::has_line_between(&lines, 1, 2));
    assert!(plan::has_line_between(&lines, 3, 7));
    assert!(plan::has_line_between(&lines, 9, 9));
    assert!(!plan::has_line_between(&lines, 3, 6));
    assert!(!plan::has_line_between(&lines, 10, 20));
    assert!(!plan::has_line_between(&[], 1, 5));
}

#[test]
fn a_graph_file_without_module_facts_is_skipped_with_a_reason() {
    let session = session(&fixture("mutation-plan"));
    let artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .expect("analysis succeeds");
    let graph = artifacts.graph.as_ref().expect("graph");
    let math = graph
        .as_graph()
        .modules()
        .iter()
        .find(|node| node.path.ends_with("src/math.ts"))
        .expect("math.ts is in the graph")
        .file_id;
    let modules: Vec<_> = artifacts
        .modules
        .as_deref()
        .expect("modules")
        .iter()
        .filter(|module| module.file_id != math)
        .cloned()
        .collect();
    let inputs = MutationPlanInputs {
        root: session.root(),
        graph,
        modules: &modules,
        results: &artifacts.results,
        framework_config_exports: None,
        setup_files: &[],
        ignore_patterns: None,
        ignore_workspaces: None,
        mutation_include: None,
        mutation_ignore: None,
        test_includes: None,
    };
    let plan = plan_mutations(&inputs, &MutationPlanRequest::new(MutationScope::All))
        .expect("unique mutant IDs");
    assert!(plan.skipped_files.contains(&SkippedFile {
        path: "src/math.ts".to_owned(),
        reason: SkipReason::NotAnalyzed,
    }));
    assert!(plan.mutants.iter().all(|entry| entry.file != "src/math.ts"));
}

#[test]
fn a_paths_scope_reports_the_paths_that_select_no_file() {
    let root = fixture("mutation-plan");
    let plan = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::Paths(vec![
            PathBuf::from("src/math.ts"),
            PathBuf::from("src/missing.ts"),
            PathBuf::from("src/math.test.ts"),
        ]))],
    )
    .remove(0);
    assert_eq!(
        plan.unmatched_paths,
        vec![
            UnmatchedPath {
                path: "src/math.test.ts".to_owned(),
                reason: UnmatchedReason::NoSourceFile,
            },
            UnmatchedPath {
                path: "src/missing.ts".to_owned(),
                reason: UnmatchedReason::NotFound,
            },
        ]
    );
}

#[test]
fn a_path_that_ignore_patterns_exclude_is_unmatched_as_ignored() {
    let root = fixture("mutation-plan-ignored");
    let plan = plans(
        &root,
        None,
        &[MutationPlanRequest::new(MutationScope::Paths(vec![
            PathBuf::from("pkg"),
            PathBuf::from("pkg/src/add.ts"),
            root.join("pkg"),
        ]))],
    )
    .remove(0);
    let reasons: Vec<UnmatchedReason> = plan
        .unmatched_paths
        .iter()
        .map(|entry| entry.reason)
        .collect();
    assert_eq!(plan.unmatched_paths.len(), 3, "{:?}", plan.unmatched_paths);
    assert!(
        reasons
            .iter()
            .all(|reason| *reason == UnmatchedReason::Ignored)
    );
}

#[test]
fn a_test_file_that_the_runner_config_includes_is_never_mutated() {
    let plan = plan_all(&fixture("mutation-plan-custom-tests"));
    let files: BTreeSet<&str> = plan
        .mutants
        .iter()
        .map(|entry| entry.file.as_str())
        .collect();
    assert!(
        !files.contains("checks/sign.ts"),
        "the test file was mutated"
    );
    assert_eq!(
        dispositions(&plan).get("src/sign.ts"),
        Some(&set(&[PLANNED]))
    );
    assert_eq!(plan.test_files, vec!["checks/sign.ts"]);
}

#[test]
fn a_mutant_on_an_added_line_ranks_first_without_an_enclosing_function() {
    let plan = plan_all(&fixture("mutation-plan"));
    let pick = |file: &str, top_level: bool| {
        plan.mutants
            .iter()
            .find(|entry| {
                entry.file == file
                    && entry.function.is_none() == top_level
                    && entry.disposition == PLANNED
            })
            .cloned()
            .unwrap_or_else(|| panic!("{file} has a planned mutant"))
    };
    let in_function = pick("src/math.ts", false);
    let top_level = pick("src/page.ts", true);
    let mut entries = vec![
        sampling::RankEntry {
            in_diff: false,
            planned: in_function.clone(),
        },
        sampling::RankEntry {
            in_diff: true,
            planned: top_level.clone(),
        },
    ];
    plan::rank(&mut entries, Some(1));
    let order: Vec<(&MutantId, Option<u32>, MutantDisposition)> = entries
        .iter()
        .map(|entry| {
            (
                &entry.planned.mutant.id,
                entry.planned.rank,
                entry.planned.disposition,
            )
        })
        .collect();
    assert_eq!(
        order,
        vec![
            (&top_level.mutant.id, Some(1), PLANNED),
            (&in_function.mutant.id, Some(2), MutantDisposition::Pending),
        ]
    );
}

#[test]
fn response_shaping_sinks_do_not_prune_but_network_calls_do() {
    let plan = plan_all(&fixture("mutation-plan-response"));
    assert_eq!(
        function_dispositions(&plan, "src/response.ts"),
        BTreeMap::from([
            ("back".to_owned(), PLANNED),
            ("cached".to_owned(), PLANNED),
            ("remember".to_owned(), PLANNED),
            (
                "notify".to_owned(),
                MutantDisposition::Pruned(PruneReason::SideEffectSink),
            ),
        ])
    );
}

#[test]
fn each_response_shaping_row_names_a_catalogue_row_with_an_io_effect() {
    for id in plan::RESPONSE_SHAPING_ROWS {
        assert!(
            fallow_security::catalogue()
                .matchers()
                .iter()
                .any(|matcher| matcher.id == id && plan::SIDE_EFFECTS.contains(&matcher.effect)),
            "{id} is not a catalogue row with an IO effect"
        );
    }
}

#[test]
fn a_function_that_writes_through_an_orm_is_pruned_unless_allowed() {
    let root = fixture("mutation-plan-orm-write");
    let default = MutationPlanRequest::new(MutationScope::All);
    let mut allowed = MutationPlanRequest::new(MutationScope::All);
    allowed
        .flags
        .insert(MutationPlanRequestFlags::ALLOW_SIDE_EFFECTS);
    let [default, allowed] = plans(&root, None, &[default, allowed])
        .try_into()
        .expect("two plans");
    let pruned = MutantDisposition::Pruned(PruneReason::SideEffectSink);
    assert_eq!(
        function_dispositions(&default, "src/save.ts"),
        BTreeMap::from([("clamp".to_owned(), PLANNED), ("save".to_owned(), pruned)])
    );
    assert_eq!(
        function_dispositions(&default, "src/person.ts"),
        BTreeMap::from([("addPerson".to_owned(), pruned)])
    );
    assert_eq!(
        function_dispositions(&default, "src/cache.ts"),
        BTreeMap::from([("evict".to_owned(), PLANNED)])
    );
    assert_eq!(
        function_dispositions(&default, "src/pgjs.ts").get("countUsers"),
        Some(&PLANNED),
        "a read template is not a write"
    );
    assert_eq!(
        function_dispositions(&default, "src/runner.ts"),
        BTreeMap::from([("runTask".to_owned(), PLANNED)]),
        "`run` counts only in a module that loads a database package itself"
    );
    assert_eq!(
        function_dispositions(&default, "src/statements.ts").get("findStored"),
        Some(&PLANNED),
        "a prepared `SELECT` statement is not a write"
    );
    assert_eq!(
        function_dispositions(&default, "src/statements.ts").get("countStored"),
        Some(&PLANNED),
        "a prepared `SELECT` in a tagged template is not a write"
    );
    assert_eq!(
        function_dispositions(&default, "src/routes.ts"),
        BTreeMap::from([
            ("<top-level>".to_owned(), PLANNED),
            ("app.delete(\"/items/:id\")".to_owned(), PLANNED),
            ("delete".to_owned(), PLANNED),
            ("pageCount".to_owned(), PLANNED),
        ]),
        "a route registration with a path is not a database delete"
    );
    assert_eq!(
        function_dispositions(&default, "src/pattern.ts"),
        BTreeMap::from([
            ("<top-level>".to_owned(), PLANNED),
            ("parseId".to_owned(), PLANNED),
            ("parseStored".to_owned(), PLANNED),
            ("parseWord".to_owned(), PLANNED),
        ]),
        "`exec` on a regular expression is not a statement run"
    );
    for (file, function) in [
        ("src/cjs.cjs", "cjsSave"),
        ("src/lazy.ts", "lazySave"),
        ("src/mongo.ts", "addRecord"),
        ("src/remove.ts", "removeRecord"),
        ("src/prisma.ts", "runAll"),
        ("src/prisma.ts", "clearAll"),
        ("src/typed.ts", "insertRow"),
        ("src/pgjs.ts", "addUser"),
        ("src/vercel.ts", "addValue"),
        ("src/lite.ts", "insertValue"),
        ("src/lite.ts", "clearValues"),
        ("src/lite.ts", "insertPrepared"),
        ("src/pg.ts", "addRow"),
        ("src/computed.ts", "addComputed"),
        ("src/statements.ts", "addStored"),
        ("src/statements.ts", "addInline"),
    ] {
        assert_eq!(
            function_dispositions(&default, file).get(function),
            Some(&pruned),
            "{file} {function}"
        );
        assert_eq!(
            function_dispositions(&allowed, file).get(function),
            Some(&PLANNED),
            "{file} {function} with --allow-side-effects"
        );
    }
    assert_eq!(
        function_dispositions(&allowed, "src/save.ts"),
        BTreeMap::from([("clamp".to_owned(), PLANNED), ("save".to_owned(), PLANNED)])
    );
    assert_eq!(
        function_dispositions(&allowed, "src/person.ts"),
        BTreeMap::from([("addPerson".to_owned(), PLANNED)])
    );
}

#[test]
fn a_prepared_statement_in_a_class_field_or_an_assignment_is_pruned() {
    let plan = plan_all(&fixture("mutation-plan-orm-write"));
    let pruned = MutantDisposition::Pruned(PruneReason::SideEffectSink);
    let functions = function_dispositions(&plan, "src/repository.ts");
    for function in ["clearAssigned", "addField", "setField"] {
        assert_eq!(functions.get(function), Some(&pruned), "{function}");
    }
    assert_eq!(
        functions.get("findField"),
        Some(&PLANNED),
        "a prepared `SELECT` class field is not a write"
    );
}

#[test]
fn a_prepared_statement_in_a_map_a_private_field_or_a_static_field_is_pruned() {
    let plan = plan_all(&fixture("mutation-plan-orm-write"));
    let pruned = MutantDisposition::Pruned(PruneReason::SideEffectSink);
    let functions = function_dispositions(&plan, "src/holders.ts");
    for function in ["addMapped", "addPrivate", "addStatic"] {
        assert_eq!(functions.get(function), Some(&pruned), "{function}");
    }
    assert_eq!(
        functions.get("findMapped"),
        Some(&PLANNED),
        "a prepared `SELECT` in a statement map is not a write"
    );
}

#[test]
fn a_provenance_row_prunes_only_the_calls_of_its_import_source() {
    let plan = plan_all(&fixture("mutation-plan-provenance"));
    let pruned = MutantDisposition::Pruned(PruneReason::SideEffectSink);
    let all = plan
        .mutants
        .iter()
        .filter(|entry| entry.file.starts_with("src/") && !entry.file.ends_with(".test.ts"))
        .fold(BTreeMap::new(), |mut map, entry| {
            let name = entry
                .function
                .as_ref()
                .and_then(|function| function.name.clone())
                .unwrap_or_else(|| "<top-level>".to_owned());
            map.insert(format!("{}::{name}", entry.file), entry.disposition);
            map
        });
    assert_eq!(
        all,
        BTreeMap::from([
            ("src/download.ts::download".to_owned(), pruned),
            ("src/download.ts::fetchNamed".to_owned(), pruned),
            ("src/get.ts::get".to_owned(), PLANNED),
            ("src/get.ts::getOr".to_owned(), PLANNED),
            ("src/legacy.ts::legacyDownload".to_owned(), pruned),
            ("src/pick.ts::<arrow>".to_owned(), PLANNED),
            ("src/pick.ts::pick".to_owned(), PLANNED),
        ])
    );
}

/// `(file, line, reach, export, mocked targets)` of a mutant.
type ReachRow = (String, u32, String, Option<String>, Vec<String>);

/// The test reach of each mutant that no rule prunes.
fn reach_rows(plan: &MutationPlan) -> BTreeSet<ReachRow> {
    plan.mutants
        .iter()
        .filter(|entry| !matches!(entry.disposition, MutantDisposition::Pruned(_)))
        .map(|entry| {
            let reach = entry
                .test_reach
                .as_ref()
                .unwrap_or_else(|| panic!("{} has a test reach", entry.mutant.id.as_str()));
            (
                entry.file.clone(),
                entry.mutant.line,
                format!("{:?}", reach.reach),
                reach.export_name.clone(),
                reach.mocked_targets.clone(),
            )
        })
        .collect()
}

#[test]
fn each_mutant_gets_the_test_reach_of_its_export_or_its_file() {
    let plan = plan_all(&fixture("mutation-test-reach"));
    let mocked = vec!["src/service.ts".to_owned()];
    let row = |file: &str,
               line: u32,
               reach: ExportTestReach,
               export: Option<&str>,
               targets: &[String]| {
        (
            file.to_owned(),
            line,
            format!("{reach:?}"),
            export.map(str::to_owned),
            targets.to_vec(),
        )
    };
    let expected: BTreeSet<ReachRow> = [
        row(
            "src/consumer.ts",
            4,
            ExportTestReach::Direct,
            Some("total"),
            &[],
        ),
        row(
            "src/index.ts",
            5,
            ExportTestReach::NoneFile,
            Some("main"),
            &[],
        ),
        row("src/math.ts", 1, ExportTestReach::None, None, &[]),
        row("src/math.ts", 4, ExportTestReach::Direct, Some("add"), &[]),
        row(
            "src/service.ts",
            2,
            ExportTestReach::MockedOnly,
            None,
            &mocked,
        ),
        row(
            "src/service.ts",
            6,
            ExportTestReach::MockedOnly,
            Some("price"),
            &mocked,
        ),
    ]
    .into_iter()
    .collect();
    assert_eq!(reach_rows(&plan), expected);
    assert!(
        plan.mutants
            .iter()
            .filter(|entry| entry.file == "src/service.ts")
            .all(|entry| entry.disposition == NO_COVERAGE)
    );
}

#[test]
fn a_project_without_tests_labels_each_mutant_none_file() {
    let plan = plan_all(&fixture("mutation-plan-no-tests"));
    assert!(!plan.mutants.is_empty());
    assert!(plan.mutants.iter().all(|entry| {
        matches!(entry.disposition, MutantDisposition::Pruned(_))
            || entry
                .test_reach
                .as_ref()
                .is_some_and(|reach| reach.reach == ExportTestReach::NoneFile)
    }));
}

#[test]
fn each_test_file_lists_the_files_that_it_reaches_through_imports() {
    let plan = plan_all(&fixture("mutation-plan"));
    let math: Vec<&str> = plan.test_file_reach_paths("src/math.test.ts").collect();
    for file in [
        "src/fixtures/data.ts",
        "src/math.ts",
        "src/page.ts",
        "src/schema.generated.ts",
        "src/writer.ts",
    ] {
        assert!(math.contains(&file), "{file}: {math:?}");
    }
    assert!(
        !math.contains(&"src/math.test.ts"),
        "the test file is not part of its own reach"
    );
    assert!(math.is_sorted(), "{math:?}");
    let wrapper: Vec<&str> = plan.test_file_reach_paths("src/wrapper.test.ts").collect();
    assert!(
        wrapper.contains(&"src/dependency.ts"),
        "a file that `vi.mock` replaces stays in the reach, so a change to it still changes the cache key: {wrapper:?}"
    );
    assert_eq!(
        plan.test_file_reach.keys().cloned().collect::<Vec<_>>(),
        plan.test_files,
        "each plan test file has a reach entry"
    );
    assert!(plan.support_files.is_empty(), "no runner setup file");
}

#[test]
fn a_runner_setup_file_and_its_imports_are_support_files() {
    let root = fixture("mutation-plan");
    let session = session(&root);
    let artifacts = session
        .analyze_dead_code_with_artifacts(true, true)
        .expect("analysis succeeds");
    let setup_files = [
        PathBuf::from("src/wrapper"),
        root.join("src/missing-setup.ts"),
    ];
    let inputs = MutationPlanInputs {
        root: session.root(),
        graph: artifacts.graph.as_ref().expect("graph"),
        modules: artifacts.modules.as_deref().expect("modules"),
        results: &artifacts.results,
        framework_config_exports: None,
        setup_files: &setup_files,
        ignore_patterns: None,
        ignore_workspaces: None,
        mutation_include: None,
        mutation_ignore: None,
        test_includes: None,
    };
    let plan = plan_mutations(&inputs, &MutationPlanRequest::new(MutationScope::All))
        .expect("unique mutant IDs");
    assert_eq!(
        plan.support_files,
        vec!["src/dependency.ts".to_owned(), "src/wrapper.ts".to_owned()],
        "a setup path without an extension resolves to the graph file, its imports follow, and a missing setup file adds nothing"
    );
}

#[test]
fn a_runner_config_file_and_its_imports_are_support_files() {
    let root = fixture("mutation-config-reach");
    let session = session(&root);
    let plan = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("plan");
    assert_eq!(
        plan.support_files,
        vec![
            "config/environment.ts".to_owned(),
            "config/shared.ts".to_owned(),
            "vitest.config.ts".to_owned(),
        ],
        "the runner config at the root and each file that it reaches through static imports are support files, so a change to a config fragment changes the result cache key"
    );
}

#[test]
fn a_file_that_the_runner_config_reaches_only_through_type_imports_is_no_config_file() {
    let root = fixture("mutation-config-type-reach");
    let session = session(&root);
    let mut request = MutationPlanRequest::new(MutationScope::All);
    request.flags = request.flags.with(MutationPlanRequestFlags::PROBES);
    let plan = plan_mutations_for_session(&session, &request).expect("plan");
    assert_eq!(
        plan.config_support_files,
        vec![
            "config/shared.ts".to_owned(),
            "src/levels.ts".to_owned(),
            "vitest.config.ts".to_owned(),
        ],
        "an `import type` and an `export type` declaration load nothing in the main process, but an import with only inline `type` names can keep its module under `verbatimModuleSyntax`"
    );
    let probes = plan.probes.as_ref().expect("probes");
    assert!(
        probes.files.contains_key("src/modes.ts") && probes.files.contains_key("src/shapes.ts"),
        "a file that the config reaches only through type imports gets probes: {:?}",
        probes.files.keys().collect::<Vec<_>>()
    );
    for file in ["src/levels.ts", "src/modes.ts", "src/shapes.ts"] {
        assert!(
            plan.support_files.contains(&file.to_owned()),
            "the result cache key still holds {file}: {:?}",
            plan.support_files
        );
    }
    for file in ["src/modes.ts", "src/shapes.ts"] {
        assert!(
            !plan.setup_support_files.contains(&file.to_owned()),
            "config-only type imports must not enter setup_support_files: {:?}",
            plan.setup_support_files
        );
    }
}

#[test]
fn a_direct_export_lists_the_test_files_that_name_it() {
    let plan = plan_all(&fixture("mutation-test-reach"));
    let add = plan
        .mutants
        .iter()
        .filter_map(|mutant| mutant.test_reach.as_ref())
        .find(|reach| reach.export_name.as_deref() == Some("add"))
        .expect("add reach");
    assert_eq!(add.reach, ExportTestReach::Direct);
    assert_eq!(
        add.tests,
        ["src/math.test.ts"],
        "a reader of a static survivor needs the test files that name the export"
    );
    let value = serde_json::to_value(add).expect("reach JSON");
    let mocked = plan
        .mutants
        .iter()
        .filter(|mutant| mutant.file == "src/service.ts")
        .filter_map(|mutant| mutant.test_reach.as_ref())
        .find(|reach| reach.export_name.as_deref() == Some("price"))
        .expect("mocked service reach");
    assert_eq!(mocked.reach, ExportTestReach::MockedOnly);
    assert_eq!(mocked.mocked_targets, ["src/service.ts"]);
    assert_eq!(value["export_name"], "add");
    assert_eq!(value["tests"], serde_json::json!(["src/math.test.ts"]));
}

#[test]
fn bun_preload_files_and_their_imports_are_support_files_without_bun_types() {
    let root = fixture("mutation-bun-preload");
    let session = session(&root);
    let plan = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("plan");
    assert_eq!(
        plan.support_files,
        vec![
            "test/global.ts".to_owned(),
            "test/mode.ts".to_owned(),
            "test/preload.ts".to_owned(),
        ],
        "bun runs each preload file of bunfig.toml before the tests, also when no package enables the Bun plugin, so the result cache keys on each preload file and its imports"
    );
}

/// A Bun preload file is a setup file: `bun test` does not list it, so it
/// is no static test file, and a source file that only the preload file
/// reaches has no test coverage (#6036).
#[test]
fn bun_preload_files_are_not_static_test_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::create_dir_all(root.join("test")).expect("create test");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"bun-preload","private":true,"type":"module","exports":"./src/a.ts","scripts":{"test":"bun test"},"devDependencies":{"@types/bun":"1.4.3"}}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("bunfig.toml"),
        "[test]\npreload = [\"./test/setup.ts\"]\n",
    )
    .expect("write bunfig.toml");
    std::fs::write(
        root.join("test/setup.ts"),
        "import \"../src/a\";\nimport \"../src/setup-only\";\n",
    )
    .expect("write setup.ts");
    std::fs::write(
        root.join("src/a.ts"),
        "export function inRange(n: number): boolean {\n  return n > 0 && n < 10;\n}\n",
    )
    .expect("write a.ts");
    std::fs::write(
        root.join("src/setup-only.ts"),
        "export function flag(n: number): boolean {\n  return n > 0;\n}\n",
    )
    .expect("write setup-only.ts");
    std::fs::write(
        root.join("src/a.test.ts"),
        "import { inRange } from \"./a\";\ninRange(5);\n",
    )
    .expect("write a.test.ts");

    let plan = plan_mutations_for_session(
        &session(&root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan");
    let a_file = plan
        .files
        .iter()
        .find(|file| file.path == "src/a.ts")
        .expect("src/a.ts is planned");
    assert_eq!(a_file.static_test_files, vec!["src/a.test.ts"]);
    assert_eq!(plan.test_files, vec!["src/a.test.ts"]);
    assert!(
        plan.support_files
            .iter()
            .any(|path| path == "test/setup.ts"),
        "the result cache keys on the preload file: {:?}",
        plan.support_files
    );
    assert_eq!(
        dispositions(&plan).get("src/setup-only.ts"),
        Some(&set(&[NO_COVERAGE])),
        "a file that only a preload file reaches has no test coverage"
    );
}

/// A copy of the `mutation-config-reach` fixture, with `extra` added to the
/// end of the file at each root-relative path.
fn config_reach_copy(extra: &[(&str, &str)]) -> tempfile::TempDir {
    let source = fixture("mutation-config-reach");
    let dir = tempfile::tempdir().expect("temp dir");
    for path in [
        "package.json",
        "vitest.config.ts",
        "config/environment.ts",
        "config/shared.ts",
        "src/index.ts",
        "src/math.test.ts",
        "src/math.ts",
    ] {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("create dir");
        std::fs::copy(source.join(path), target).expect("copy");
    }
    for (path, text) in extra {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("create dir");
        let mut content = std::fs::read_to_string(&target).unwrap_or_default();
        content.push_str(text);
        std::fs::write(target, content).expect("write");
    }
    dir
}

fn imports_root_manifest(extra: &[(&str, &str)]) -> bool {
    let dir = config_reach_copy(extra);
    let root = dunce::canonicalize(dir.path()).expect("root");
    let session = session(&root);
    plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("plan")
        .imports_root_manifest
}

#[test]
fn a_keyed_module_that_imports_the_root_manifest_sets_the_plan_fact() {
    const IMPORT: &str =
        "\nimport manifest from \"../package.json\";\nexport const version = manifest.version;\n";
    assert!(
        !imports_root_manifest(&[]),
        "no module imports the manifest"
    );
    assert!(
        imports_root_manifest(&[("src/math.ts", IMPORT)]),
        "a file that a test file reaches"
    );
    assert!(
        imports_root_manifest(&[(
            "vitest.config.ts",
            "\nimport manifest from \"./package.json\";\nexport const name = manifest.name;\n",
        )]),
        "a runner config module"
    );
    assert!(
        imports_root_manifest(&[(
            "src/math.test.ts",
            "\nimport manifest from \"../package.json\" with { type: \"json\" };\nexport const name = manifest.name;\n",
        )]),
        "a test file"
    );
    assert!(
        !imports_root_manifest(&[("scripts/release.ts", IMPORT)]),
        "a file that no test file and no config reaches"
    );
}

/// The runner decides if the run needs probes, and the runner can depend on
/// the test files of the plan. The decision then comes before the probe
/// work, so a run without probes does not pay for them.
#[test]
fn the_caller_decides_the_probes_before_the_plan_computes_them() {
    let root = fixture("mutation-plan-test-helpers");
    let request = {
        let base = MutationPlanRequest::new(MutationScope::All);
        MutationPlanRequest {
            flags: base.flags.with(MutationPlanRequestFlags::PROBES),
            ..base
        }
    };
    for probes in [true, false] {
        let mut seen = None;
        let plan = plan_mutations_for_session_with(&session(&root), &request, |plan| {
            seen = Some(plan.probes.is_some());
            PlanChoice {
                skip_component_files: false,
                probes,
            }
        })
        .expect("plan succeeds");
        assert_eq!(seen, Some(false), "the decision comes before the probes");
        assert_eq!(plan.probes.is_some(), probes);
        if !probes {
            assert!(plan.config_support_files.is_empty());
        }
    }
}

#[test]
fn behavioral_mutants_rank_ahead_of_string_literals_and_logger_calls() {
    let source = "\
export function check(x: number, limit: number, logger: { debug: (m: string) => void }): boolean {
  logger.debug(\"checking limit\");
  const label = \"threshold\";
  return x <= limit && label.length > 0;
}
";
    let instrumented = instrument_source(source, "src/check.ts", &MutationOptions::default())
        .expect("supported layout")
        .expect("source parses");
    let mut entries: Vec<sampling::RankEntry> = instrumented
        .mutants
        .into_iter()
        .map(|mutant| sampling::RankEntry {
            in_diff: true,
            planned: PlannedMutant {
                mutant,
                file: "src/check.ts".to_owned(),
                rank: None,
                disposition: PLANNED,
                function: Some(FunctionFacts {
                    name: Some("check".to_owned()),
                    span: (0, u32::try_from(source.len()).expect("fits")),
                    line: 1,
                    end_line: 5,
                    cyclomatic: Some(2),
                    in_diff: true,
                }),
                test_reach: None,
                constant_parameter: false,
                in_diff: true,
            },
        })
        .collect();
    plan::rank(&mut entries, Some(1));
    let first = &entries[0].planned;
    assert_ne!(
        first.mutant.operator,
        Operator::StringLiteral,
        "a behavioral mutant must rank ahead of string literals"
    );
    let relational_rank = entries
        .iter()
        .find(|entry| entry.planned.mutant.operator == Operator::RelationalOperator)
        .and_then(|entry| entry.planned.rank)
        .expect("relational mutant ranked");
    let regular_string_rank = entries
        .iter()
        .find(|entry| {
            entry.planned.mutant.operator == Operator::StringLiteral
                && entry.planned.mutant.original == "\"threshold\""
        })
        .and_then(|entry| entry.planned.rank)
        .expect("regular string mutant ranked");
    let logger_string_rank = entries
        .iter()
        .find(|entry| {
            entry.planned.mutant.operator == Operator::StringLiteral
                && entry.planned.mutant.original == "\"checking limit\""
        })
        .and_then(|entry| entry.planned.rank)
        .expect("logger string mutant ranked");
    assert!(
        relational_rank < regular_string_rank,
        "relational ({relational_rank}) must rank ahead of regular string ({regular_string_rank})"
    );
    assert!(
        regular_string_rank < logger_string_rank,
        "regular string ({regular_string_rank}) must rank ahead of logger string ({logger_string_rank})"
    );
}

#[test]
fn behavioral_mutant_in_simpler_function_outranks_string_in_complex_function_but_diff_wins() {
    let complex_source = "export function heavy(logger: any): string { logger.debug(\"noise\"); return \"message\"; }\n";
    let simple_source =
        "export function check(x: number, limit: number): boolean { return x <= limit; }\n";
    let heavy_mutants =
        instrument_source(complex_source, "src/heavy.ts", &MutationOptions::default())
            .expect("layout")
            .expect("parses")
            .mutants;
    let simple_mutants =
        instrument_source(simple_source, "src/simple.ts", &MutationOptions::default())
            .expect("layout")
            .expect("parses")
            .mutants;
    let heavy_string = heavy_mutants
        .iter()
        .find(|m| m.operator == Operator::StringLiteral && m.original == "\"message\"")
        .expect("heavy string")
        .clone();
    let heavy_logger = heavy_mutants
        .iter()
        .find(|m| m.operator == Operator::StringLiteral && m.original == "\"noise\"")
        .expect("heavy logger")
        .clone();
    let simple_rel = simple_mutants
        .iter()
        .find(|m| m.operator == Operator::RelationalOperator && m.original == "<=")
        .expect("simple relational")
        .clone();

    let entry = |mutant: fallow_mutation::Mutant, file: &str, cyclomatic: u16, in_diff: bool| {
        sampling::RankEntry {
            in_diff,
            planned: PlannedMutant {
                mutant,
                file: file.to_owned(),
                rank: None,
                disposition: PLANNED,
                function: Some(FunctionFacts {
                    name: Some("f".to_owned()),
                    span: (0, 10),
                    line: 1,
                    end_line: 1,
                    cyclomatic: Some(cyclomatic),
                    in_diff,
                }),
                test_reach: None,
                constant_parameter: false,
                in_diff,
            },
        }
    };

    // Same diff membership: simpler function's relational mutant outranks complex function's strings.
    let mut same_diff = vec![
        entry(heavy_logger.clone(), "src/heavy.ts", 12, true),
        entry(heavy_string.clone(), "src/heavy.ts", 12, true),
        entry(simple_rel.clone(), "src/simple.ts", 2, true),
    ];
    plan::rank(&mut same_diff, Some(1));
    assert_eq!(same_diff[0].planned.mutant.id, simple_rel.id);
    assert_eq!(same_diff[1].planned.mutant.id, heavy_string.id);
    assert_eq!(same_diff[2].planned.mutant.id, heavy_logger.id);

    // Different diff membership: in-diff string still ranks ahead of out-of-diff relational.
    let mut diff_first = vec![
        entry(simple_rel.clone(), "src/simple.ts", 2, false),
        entry(heavy_string.clone(), "src/heavy.ts", 12, true),
    ];
    plan::rank(&mut diff_first, None);
    assert_eq!(diff_first[0].planned.mutant.id, heavy_string.id);
    assert_eq!(diff_first[1].planned.mutant.id, simple_rel.id);
}

#[test]
fn browser_api_queries_are_not_side_effect_sinks_while_db_queries_stay_pruned() {
    use fallow_types::discover::FileId;
    use fallow_types::extract::{
        ImportInfo, ImportedName, ModuleInfo, SinkArgKind, SinkShape, SinkSite,
    };

    let sink = |callee_path: &str| SinkSite {
        sink_shape: SinkShape::MemberCall,
        callee_path: callee_path.to_owned(),
        callee_root_local: false,
        span_start: 0,
        span_end: 0,
        arg_index: 0,
        arg_is_non_literal: true,
        arg_kind: SinkArgKind::Other,
        arg_idents: Vec::new(),
        arg_source_paths: Vec::new(),
        arg_literal: None,
        arg_reads_only_identifiers: false,
        object_properties: Vec::new(),
        object_property_keys: Vec::new(),
        object_property_keys_complete: false,
        call_options: None,
        regex_pattern: None,
        url_shape: None,
        url_arg_literal: None,
    };
    let import = |source: &str, local_name: &str| {
        ImportInfo::new(
            source.to_owned(),
            ImportedName::Default,
            local_name.to_owned(),
        )
    };

    let empty = ModuleInfo::empty(FileId(0));
    assert!(!plan::is_side_effect_sink(
        &empty,
        &sink("chrome.tabs.query")
    ));
    assert!(!plan::is_side_effect_sink(
        &empty,
        &sink("browser.tabs.query")
    ));
    assert!(!plan::is_side_effect_sink(
        &empty,
        &sink("navigator.permissions.query")
    ));
    assert!(plan::is_side_effect_sink(&empty, &sink("browser.query")));
    assert!(plan::is_side_effect_sink(&empty, &sink("db.query")));

    let polyfill = ModuleInfo {
        imports: vec![import("webextension-polyfill", "ext")],
        ..ModuleInfo::empty(FileId(0))
    };
    assert!(!plan::is_side_effect_sink(
        &polyfill,
        &sink("ext.tabs.query")
    ));

    let pg = ModuleInfo {
        imports: vec![import("pg", "browser")],
        ..ModuleInfo::empty(FileId(0))
    };
    assert!(plan::is_side_effect_sink(&pg, &sink("browser.query")));
}

#[path = "scope_filter_tests.rs"]
mod scope_filter_tests;
#[path = "vitest_config_tests.rs"]
mod vitest_config_tests;
