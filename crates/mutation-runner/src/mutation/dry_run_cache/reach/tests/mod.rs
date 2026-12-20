use std::collections::{BTreeMap, BTreeSet};

use fallow_engine::mutation::{SourceKind, function_probe, module_probe, outline, probe_key};
use rustc_hash::FxHashMap;

use super::{KeepReason, ReachFacts, ReachStore};
use crate::mutation::scheduler::ShareProbes;

const TEST: &str = "src/a.test.ts";
const A: &str = "src/a.ts";
const B: &str = "src/b.ts";
const INDEX: &str = "src/index.ts";
const ENV: &str = "env-1";
const CONFIG: &str = "config-1";

const A_SOURCE: &str = "export const a = (x: number): number => (x > 0 ? x + 1 : x - 1);\n";
const B_SOURCE: &str =
    "export const b = (x: number): number => x * 2;\nexport function c() { return 1; }\n";
/// One `export *`: a name clash of two `export *` statements has its own
/// tests (see `TWO_STARS`).
const INDEX_SOURCE: &str = "export * from './a';\nexport { b, c } from './b';\n";
const TWO_STARS: &str = "export * from './a';\nexport * from './b';\n";

/// The project of one run: the source of each probed file, the mutant
/// spans, and files without probes on disk.
struct Run {
    sources: BTreeMap<&'static str, String>,
    mutants: FxHashMap<String, Vec<(u32, u32)>>,
    dir: tempfile::TempDir,
}

impl Run {
    fn new() -> Self {
        let sources = [(A, A_SOURCE), (B, B_SOURCE), (INDEX, INDEX_SOURCE)]
            .into_iter()
            .map(|(path, source)| (path, source.to_owned()))
            .collect();
        Self {
            sources,
            mutants: FxHashMap::default(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn edit(&mut self, path: &'static str, source: &str) -> &mut Self {
        self.sources.insert(path, source.to_owned());
        self
    }

    /// Adds a mutant at the first `text` of `path`.
    fn mutant(&mut self, path: &'static str, text: &str) -> &mut Self {
        let start = self.sources[path].find(text).unwrap() as u32;
        self.mutants
            .entry(path.to_owned())
            .or_default()
            .push((start, start + text.len() as u32));
        self
    }

    fn facts(&self, extra_reach: &[&str]) -> ReachFacts {
        let probed = self
            .sources
            .iter()
            .map(|(path, source)| ((*path).to_owned(), outline(source, SourceKind::Ts).unwrap()))
            .collect();
        let mut files: Vec<String> = self.sources.keys().map(|path| (*path).to_owned()).collect();
        files.extend(extra_reach.iter().map(|path| (*path).to_owned()));
        let reach = std::iter::once((TEST.to_owned(), files)).collect();
        ReachFacts::from_parts(self.dir.path(), probed, reach, self.mutants.clone())
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.dir.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

/// The probe ids of a test file that loads the barrel and both files, and
/// calls `b` only.
fn calls_b() -> ShareProbes {
    share(
        &[
            module_probe(&probe_key(INDEX)),
            module_probe(&probe_key(A)),
            module_probe(&probe_key(B)),
        ],
        &[function_probe(&probe_key(B), 0)],
    )
}

fn share(statics: &[String], entered: &[String]) -> ShareProbes {
    ShareProbes {
        files: vec![TEST.to_owned()],
        statics: statics.iter().cloned().collect(),
        entered: std::iter::once((TEST.to_owned(), entered.iter().cloned().collect())).collect(),
        failed: BTreeSet::new(),
    }
}

fn recorded(run: &Run, probes: &ShareProbes, extra_reach: &[&str]) -> ReachStore {
    let mut store = ReachStore::default();
    let count = store.record(
        &run.facts(extra_reach),
        std::slice::from_ref(probes),
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        1,
    );
    assert_eq!(count, 1);
    store
}

fn decide(store: &ReachStore, run: &Run, extra_reach: &[&str]) -> Result<(), KeepReason> {
    store.decide(&run.facts(extra_reach), TEST, (ENV, CONFIG))
}

#[test]
fn a_test_file_without_a_record_stays() {
    let run = Run::new();
    assert_eq!(
        ReachStore::default().decide(&run.facts(&[]), TEST, (ENV, CONFIG)),
        Err(KeepReason::NoRecord)
    );
}

#[test]
fn an_unchanged_project_drops_the_file_when_no_mutant_is_in_entered_code() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.mutant(A, "x + 1");
    assert_eq!(
        decide(&store, &run, &[]),
        Ok(()),
        "a body that the file never entered"
    );
    run.mutant(B, "x * 2");
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInEnteredFunction)
    );
}

#[test]
fn a_change_of_a_body_that_the_file_never_entered_drops_the_file() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        A,
        "export const a = (x: number): number => (x >= 0 ? x + 2 : x - 1);\n",
    )
    .mutant(A, "x + 2");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_change_of_an_entered_body_keeps_the_file() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        B,
        "export const b = (x: number): number => x * 3;\nexport function c() { return 1; }\n",
    );
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::ChangedEnteredFunction)
    );
}

#[test]
fn code_outside_the_bodies_of_a_loaded_file_keeps_the_file() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    // A new parameter: arity checks read it without a call. The test file
    // is not on disk, so each export counts as read.
    run.edit(
        A,
        "export const a = (x: number, y = 1): number => (x > 0 ? x + 1 : x - 1);\n",
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
    run.edit(A, A_SOURCE).edit(B, "register(b);\nexport const b = (x: number): number => x * 2;\nexport function c() { return 1; }\n");
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedSkeleton));
}

#[test]
fn a_change_of_a_file_that_the_test_file_never_loaded_drops_the_file() {
    let mut run = Run::new();
    let probes = share(
        &[module_probe(&probe_key(B))],
        &[function_probe(&probe_key(B), 0)],
    );
    let store = recorded(&run, &probes, &[]);
    run.edit(
        A,
        "import './side';\nexport const a = (x: number): number => x;\n",
    )
    .mutant(A, "x");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_mutant_in_the_skeleton_of_a_loaded_file_keeps_the_file() {
    let mut run = Run::new();
    run.edit(
        B,
        "export const LIMIT = 2 + 1;\nexport const b = (x: number): number => x * 2;\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.mutant(B, "2 + 1");
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInLoadedCode)
    );
}

#[test]
fn the_probes_outside_each_test_belong_to_each_file_of_the_share() {
    let mut run = Run::new();
    // The share entered `a` while a module loaded, so the test file entered
    // it too.
    let probes = share(
        &[
            module_probe(&probe_key(A)),
            function_probe(&probe_key(A), 0),
        ],
        &[],
    );
    let store = recorded(&run, &probes, &[]);
    run.mutant(A, "x + 1");
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInEnteredFunction)
    );
}

#[test]
fn another_environment_keeps_the_file() {
    let run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    assert_eq!(
        store.decide(&run.facts(&[]), TEST, ("env-2", CONFIG)),
        Err(KeepReason::Environment)
    );
}

#[test]
fn a_changed_runner_config_keeps_the_file() {
    let run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    assert_eq!(
        store.decide(&run.facts(&[]), TEST, (ENV, "config-2")),
        Err(KeepReason::RunnerConfigChanged)
    );
}

#[test]
fn a_new_reached_file_keeps_the_file() {
    let run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.write("src/new.ts", "export const n = 1;\n");
    assert_eq!(
        decide(&store, &run, &["src/new.ts"]),
        Err(KeepReason::NewReachFile)
    );
}

#[test]
fn a_changed_file_without_probes_keeps_the_file() {
    let run = Run::new();
    run.write("src/data.json", "{\"a\": 1}");
    let store = recorded(&run, &calls_b(), &["src/data.json"]);
    assert_eq!(decide(&store, &run, &["src/data.json"]), Ok(()));
    run.write("src/data.json", "{\"a\": 2}");
    assert_eq!(
        decide(&store, &run, &["src/data.json"]),
        Err(KeepReason::ChangedFileWithoutProbes)
    );
}

#[test]
fn a_failed_or_incomplete_dry_run_writes_no_record() {
    let run = Run::new();
    let mut failed = calls_b();
    failed.failed.insert(TEST.to_owned());
    let mut store = ReachStore::default();
    let facts = run.facts(&[]);
    assert_eq!(
        store.record(
            &facts,
            &[failed],
            true,
            (|_: &str| ENV.to_owned(), CONFIG),
            1
        ),
        0
    );
    assert_eq!(
        store.decide(&facts, TEST, (ENV, CONFIG)),
        Err(KeepReason::NoRecord)
    );
    assert_eq!(
        store.record(
            &facts,
            &[calls_b()],
            false,
            (|_: &str| ENV.to_owned(), CONFIG),
            1
        ),
        0
    );
    assert_eq!(
        store.decide(&facts, TEST, (ENV, CONFIG)),
        Err(KeepReason::NoRecord)
    );
}

#[test]
fn a_failed_dry_run_removes_an_earlier_record() {
    let run = Run::new();
    let mut store = recorded(&run, &calls_b(), &[]);
    let mut failed = calls_b();
    failed.failed.insert(TEST.to_owned());
    store.record(
        &run.facts(&[]),
        &[failed],
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        2,
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::NoRecord));
}

#[test]
fn a_dropped_file_keeps_its_record_for_the_next_change() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        A,
        "export const a = (x: number): number => (x > 0 ? x + 3 : x - 1);\n",
    );
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    // A second change on top of the first: the record still holds the
    // facts of the recorded run, so the rule compares with them.
    run.edit(
        A,
        "export const a = (x: number): number => (x > 0 ? x + 4 : x - 1);\n",
    );
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.edit(
        B,
        "export const b = (x: number): number => x * 5;\nexport function c() { return 1; }\n",
    );
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::ChangedEnteredFunction)
    );
}

#[test]
fn prune_keeps_only_the_parts_that_an_entry_names() {
    let run = Run::new();
    let mut store = recorded(&run, &calls_b(), &[]);
    let mut other = calls_b();
    other.files = vec!["src/b.test.ts".to_owned()];
    other.entered = BTreeMap::new();
    other.statics.clear();
    let facts = run.facts(&[]);
    store.record(
        &facts,
        &[other],
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        2,
    );
    store.prune(1);
    assert_eq!(store.tests.len(), 1);
    assert!(store.tests.contains_key("src/b.test.ts"));
    assert_eq!(store.statics.len(), 1);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::NoRecord));
}

const B_WITH_LIMIT: &str = "const LIMIT = 2;\nexport const b = (x: number): number => x * LIMIT;\nexport function c() { return 1; }\n";

#[test]
fn a_new_internal_helper_of_a_loaded_file_drops_the_file() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        B,
        "import type { Shape } from './shape';\nconst K = 3;\nfunction helper(x: number) { return x + K; }\nexport const b = (x: number): number => x * 2;\nexport function c() { return helper(1); }\n",
    )
    .mutant(B, "x + K");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_changed_constant_that_an_entered_function_reads_keeps_the_file() {
    let mut run = Run::new();
    run.edit(B, B_WITH_LIMIT);
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(B, &B_WITH_LIMIT.replace("LIMIT = 2", "LIMIT = 3"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_binding_that_hides_a_global_keeps_the_file() {
    let mut run = Run::new();
    run.edit(
        B,
        "export const b = (x: number): number => Math.max(x, 2);\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        B,
        "const Math = { max: () => 0 };\nexport const b = (x: number): number => Math.max(x, 2);\n",
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_import_name_from_a_loaded_module_drops_the_file() {
    let mut run = Run::new();
    run.edit(INDEX, "import { a } from './a';\nexport * from './a';\nexport * from './b';\nexport const unused = () => a(1);\n");
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(INDEX, "import { a, b } from './a';\nexport * from './a';\nexport * from './b';\nexport const unused = () => a(1) + b(1);\n");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

const B_WITH_KINDS: &str = "const KINDS = ['bar'];\nfunction isBar(kind: string) { return KINDS.includes(kind); }\nexport const b = (x: number): number => x * 2;\nexport function c() { return isBar('x') ? 1 : 0; }\n";

#[test]
fn a_mutant_in_a_constant_that_no_entered_function_reads_drops_the_file() {
    let mut run = Run::new();
    run.edit(B, B_WITH_KINDS);
    // The file loaded the module and entered `b` (ordinal 1) only.
    let probes = share(
        &[module_probe(&probe_key(B))],
        &[function_probe(&probe_key(B), 1)],
    );
    let store = recorded(&run, &probes, &[]);
    run.mutant(B, "'bar'");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_mutant_in_a_constant_that_an_entered_function_reads_keeps_the_file() {
    let mut run = Run::new();
    run.edit(B, B_WITH_KINDS);
    // The file entered `isBar` (ordinal 0) and `b` (ordinal 1).
    let probes = share(
        &[module_probe(&probe_key(B))],
        &[
            function_probe(&probe_key(B), 0),
            function_probe(&probe_key(B), 1),
        ],
    );
    let store = recorded(&run, &probes, &[]);
    run.mutant(B, "'bar'");
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInLoadedCode)
    );
}

#[test]
fn a_mutant_in_a_constant_that_module_code_reads_keeps_the_file() {
    let mut run = Run::new();
    run.edit(B, "const KINDS = ['bar'];\nregister(KINDS);\nexport const b = (x: number): number => x * 2;\n");
    let store = recorded(&run, &calls_b(), &[]);
    run.mutant(B, "'bar'");
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInLoadedCode)
    );
}

#[test]
fn one_loader_stays_for_a_mutant_in_a_constant_that_no_dropped_file_reads() {
    let mut run = Run::new();
    run.edit(B, B_WITH_KINDS);
    let other = "src/z.test.ts";
    let files: Vec<String> = run.sources.keys().map(|path| (*path).to_owned()).collect();
    let facts = |run: &Run| {
        let probed = run
            .sources
            .iter()
            .map(|(path, source)| ((*path).to_owned(), outline(source, SourceKind::Ts).unwrap()))
            .collect();
        let reach = [
            (TEST.to_owned(), files.clone()),
            (other.to_owned(), files.clone()),
        ]
        .into_iter()
        .collect();
        ReachFacts::from_parts(run.dir.path(), probed, reach, run.mutants.clone())
    };
    // Both files load the module and enter `b` (ordinal 1) only.
    let mut probes = share(
        &[module_probe(&probe_key(B))],
        &[function_probe(&probe_key(B), 1)],
    );
    probes.files.push(other.to_owned());
    probes.entered.insert(
        other.to_owned(),
        std::iter::once(function_probe(&probe_key(B), 1)).collect(),
    );
    let mut store = ReachStore::default();
    store.record(
        &facts(&run),
        &[probes],
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        1,
    );
    run.mutant(B, "'bar'");
    let dry_files = vec![TEST.to_owned(), other.to_owned()];
    let selection = store.select(&facts(&run), &dry_files, (|_: &str| ENV.to_owned(), CONFIG));
    assert_eq!(selection.dropped, vec![other.to_owned()]);
    assert_eq!(selection.kept.get("loads-mutated-declarator"), Some(&1));
    let start = B_WITH_KINDS.find("'bar'").unwrap();
    assert_eq!(
        selection.kept_by,
        vec![(
            crate::mutation::scheduler::KeptBy {
                reason: "loads-mutated-declarator",
                file: B.to_owned(),
                mutant_id: Some(format!("{B}@{start}")),
                ..Default::default()
            },
            1
        )]
    );
}

/// The test file text that imports `names` from the barrel.
fn test_importing(names: &str) -> String {
    format!(
        "import {{ expect, test }} from 'vitest';\nimport {{ {names} }} from './index';\ntest('b', () => {{ expect(b(2)).toBe(4); }});\n"
    )
}

const A_WITH_C: &str = "export const a = (x: number): number => (x > 0 ? x + 1 : x - 1);\nexport const c = (x: number): number => x - 3;\n";

#[test]
fn a_new_export_that_no_run_code_reads_drops_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C).mutant(A, "x - 3");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_new_or_a_removed_export_under_a_file_with_two_stars_keeps_the_file() {
    // Babel CommonJS defines each name of an `export *` as a property that
    // is not configurable, so a name that two stars give throws on load.
    for (before, after) in [(A_SOURCE, A_WITH_C), (A_WITH_C, A_SOURCE)] {
        let mut run = Run::new();
        run.edit(INDEX, TWO_STARS).edit(A, before);
        run.write(TEST, &test_importing("b"));
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, after);
        assert_eq!(
            decide(&store, &run, &[]),
            Err(KeepReason::ChangedBinding),
            "{after}"
        );
    }
}

#[test]
fn a_new_value_of_an_export_under_a_file_with_two_stars_drops_the_file() {
    let mut run = Run::new();
    run.edit(INDEX, TWO_STARS);
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, "export const a = (x: number): number => x;\n");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_new_export_at_the_end_of_a_star_chain_keeps_the_file() {
    const Z: &str = "src/z.ts";
    let mut run = Run::new();
    run.edit(INDEX, TWO_STARS)
        .edit(A, &format!("{A_SOURCE}export * from './z';\n"))
        .edit(Z, "export const z = 1;\n");
    run.write(TEST, &test_importing("b"));
    let probes = share(
        &[INDEX, A, B, Z].map(|path| module_probe(&probe_key(path))),
        &[function_probe(&probe_key(B), 0)],
    );
    let store = recorded(&run, &probes, &[]);
    run.edit(Z, "export const z = 1;\nexport const c = 2;\n");
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_local_export_of_the_file_with_two_stars_keeps_the_file() {
    let mut run = Run::new();
    run.edit(INDEX, TWO_STARS);
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(INDEX, &format!("{TWO_STARS}export const d = 4;\n"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn two_stars_in_a_reached_file_without_probes_keep_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.write("src/setup.ts", TWO_STARS);
    let store = recorded(&run, &calls_b(), &["src/setup.ts"]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        decide(&store, &run, &["src/setup.ts"]),
        Err(KeepReason::ChangedBinding)
    );
}

#[test]
fn a_new_export_that_the_test_file_imports_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b, c"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_export_that_clashes_with_an_import_through_a_star_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    // `export *` of the barrel now gets `b` from two modules.
    run.edit(
        A,
        &format!("{A_SOURCE}export const b = (x: number): number => x;\n"),
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_namespace_or_a_dynamic_import_reads_each_new_export() {
    for test_text in [
        "import * as all from './index';\ntest('b', () => { expect(Object.keys(all)).toContain('b'); });\n",
        "test('b', async () => { const all = await import('./index'); expect(Object.keys(all)).toContain('b'); });\n",
        "vi.mock('./a', async (importOriginal) => helper(importOriginal));\nimport { b } from './index';\n",
        "const load = require;\nconst { b } = load('./index');\n",
    ] {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(
            decide(&store, &run, &[]),
            Err(KeepReason::ChangedBinding),
            "{test_text}"
        );
    }
    let mut run = Run::new();
    run.write(
        TEST,
        &format!(
            "import * as path from 'node:path';\n{}",
            test_importing("b")
        ),
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        decide(&store, &run, &[]),
        Ok(()),
        "a namespace of a Node built-in module holds no project export"
    );
}

#[test]
fn a_loaded_file_that_reads_a_new_export_in_module_code_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "import { c } from './a';\nexport * from './a';\nexport { b, c } from './b';\nregister(c);\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_loaded_file_that_reads_a_new_export_only_in_a_function_that_never_ran_drops_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "import { c } from './a';\nexport * from './a';\nexport { b, c } from './b';\nexport const later = () => c(1);\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_loaded_file_that_gives_a_namespace_away_reads_each_new_export() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "export * as all from './a';\nexport { b, c } from './b';\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_reached_script_without_probes_reads_each_new_export() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.write(
        "src/view.vue",
        "<script setup>import { c } from './a';</script>\n",
    );
    let store = recorded(&run, &calls_b(), &["src/view.vue"]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        decide(&store, &run, &["src/view.vue"]),
        Err(KeepReason::ChangedBinding)
    );
}

#[test]
fn a_test_file_that_is_not_on_disk_reads_each_new_export() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

const B_WITH_EXPORTED_LIMIT: &str = "export const LIMIT = 2;\nexport const b = (x: number): number => x * 2;\nexport function c() { return 1; }\n";

#[test]
fn a_changed_exported_constant_keeps_only_a_file_that_can_read_it() {
    let mut run = Run::new();
    run.edit(B, B_WITH_EXPORTED_LIMIT);
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(B, &B_WITH_EXPORTED_LIMIT.replace("LIMIT = 2", "LIMIT = 3"));
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.write(TEST, &test_importing("b, LIMIT"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_mutant_in_an_exported_constant_counts_only_for_a_file_that_can_read_it() {
    let mut run = Run::new();
    run.edit(B, B_WITH_EXPORTED_LIMIT);
    run.write(TEST, &test_importing("b"));
    let probes = share(
        &[module_probe(&probe_key(INDEX)), module_probe(&probe_key(B))],
        &[function_probe(&probe_key(B), 0)],
    );
    let store = recorded(&run, &probes, &[]);
    run.mutant(B, "= 2");
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.write(TEST, &test_importing("b, LIMIT"));
    assert_eq!(
        decide(&store, &run, &[]),
        Err(KeepReason::MutantInLoadedCode)
    );
}

#[test]
fn new_parameters_of_an_export_that_no_run_code_reads_drop_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        B,
        "export const b = (x: number): number => x * 2;\nexport function c(y = 1) { return y; }\n",
    );
    assert_eq!(decide(&store, &run, &[]), Ok(()));
}

#[test]
fn a_new_export_with_the_name_of_a_module_code_declaration_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let with_namespace = format!("{B_SOURCE}export namespace d {{ export const x = 1; }}\n");
    run.edit(B, &with_namespace);
    let store = recorded(&run, &calls_b(), &[]);
    // The function merges with the namespace.
    run.edit(
        B,
        &format!("{with_namespace}export function d() {{ return 2; }}\n"),
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedSkeleton));
}

#[test]
fn a_new_export_with_a_getter_is_module_code() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        A,
        &format!("{A_SOURCE}export const o = {{ get v() {{ return 1; }} }};\n"),
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedSkeleton));
}

#[test]
fn a_constant_that_moves_after_module_code_that_reads_it_keeps_the_file() {
    let mut run = Run::new();
    run.edit(
        B,
        "const K = 1;\nregister(K);\nexport const b = (x: number): number => x * 2;\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    // `register(K)` now meets `K` before its value.
    run.edit(
        B,
        "register(K);\nconst K = 1;\nexport const b = (x: number): number => x * 2;\n",
    );
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_name_in_a_re_export_list_drops_a_file_that_cannot_read_it() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "export { a } from './a';\nexport { b, c } from './b';\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        INDEX,
        "export { a, a as first } from './a';\nexport { b, c } from './b';\n",
    );
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.write(TEST, &test_importing("b, first"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_changed_constant_in_an_export_list_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let with_list = format!("const K = 1;\nexport {{ K }};\n{B_SOURCE}");
    run.edit(B, &with_list);
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(B, &with_list.replace("K = 1", "K = 2"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_export_with_the_name_of_a_re_export_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let with_reexport = format!("export {{ a as d }} from './a';\n{B_SOURCE}");
    run.edit(B, &with_reexport);
    let store = recorded(&run, &calls_b(), &[]);
    // Two exports of `d` are a syntax error, so the module no longer loads.
    run.edit(B, &format!("{with_reexport}export const d = 1;\n"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedSkeleton));
}

#[test]
fn other_ways_to_read_each_export_keep_the_file() {
    for test_text in [
        "import m = require('./index');\ntest('b', () => { expect(m.b(2)).toBe(4); });\n",
        "vi.mock('./a', async (orig) => keep(await orig()));\nimport { b } from './index';\n",
        "const { importActual } = vi;\nconst all = await importActual('./index');\n",
        "import * as path from 'path';\nimport { b } from './index';\ncheck(path);\n",
    ] {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(
            decide(&store, &run, &[]),
            Err(KeepReason::ChangedBinding),
            "{test_text}"
        );
    }
}

#[test]
fn a_loaded_file_that_reads_its_commonjs_exports_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "export * from './a';\nexport { b, c } from './b';\ncheck(Object.keys(exports));\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_new_then_export_keeps_the_file() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, &format!("{A_SOURCE}export const then = () => 1;\n"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_reached_script_without_probes_reads_only_the_names_that_it_imports() {
    let part = "src/part.ts";
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.write(
        part,
        "import { b } from './b';\nexport const twice = (x: number) => b(b(x));\n",
    );
    let store = recorded(&run, &calls_b(), &[part]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        decide(&store, &run, &[part]),
        Ok(()),
        "the file has no probes, so each part of it counts as run, but it names no new export"
    );
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.write(
        part,
        "import { c } from './a';\nexport const later = () => c(1);\n",
    );
    let store = recorded(&run, &calls_b(), &[part]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        decide(&store, &run, &[part]),
        Err(KeepReason::ChangedBinding)
    );
}

#[test]
fn a_re_export_reads_a_name_only_when_code_reads_its_exported_name() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "export { c as later } from './a';\nexport { b, c } from './b';\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Ok(()));
    run.write(TEST, &test_importing("b, later"));
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn a_dynamic_import_that_code_takes_apart_reads_only_its_names() {
    let lazy = |name: &str| {
        format!(
            "export async function run() {{ const {{ {name} }} = await import('./a'); return {name}(1); }}\nexport * from './a';\nexport {{ b, c }} from './b';\n"
        )
    };
    for (name, expected) in [("a", Ok(())), ("c", Err(KeepReason::ChangedBinding))] {
        let mut run = Run::new();
        run.write(TEST, &test_importing("b"));
        run.edit(INDEX, &lazy(name));
        // The test file entered `run` (ordinal 0 of the barrel) and `b`.
        let probes = share(
            &[
                module_probe(&probe_key(INDEX)),
                module_probe(&probe_key(A)),
                module_probe(&probe_key(B)),
            ],
            &[
                function_probe(&probe_key(INDEX), 0),
                function_probe(&probe_key(B), 0),
            ],
        );
        let store = recorded(&run, &probes, &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), expected, "{name}");
    }
}

#[test]
fn a_namespace_member_reads_only_its_name() {
    for (test_text, expected) in [
        (
            "import * as all from './index';\ntest('b', () => { expect(all.b(2)).toBe(4); });\n",
            Ok(()),
        ),
        (
            "import * as all from './index';\ntest('c', () => { expect(all.c(2)).toBe(1); });\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "test('b', () => import('./index').then(({ b }) => expect(b(2)).toBe(4)));\n",
            Ok(()),
        ),
        (
            "test('b', () => import('./index').then((all) => expect(all.b(2)).toBe(4)));\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "vi.mock('./b', () => ({ b: () => 4 }));\nimport { b } from './index';\n",
            Ok(()),
        ),
    ] {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), expected, "{test_text}");
    }
}

#[test]
fn reads_of_node_modules_and_namespace_patterns_name_their_exports() {
    for (test_text, expected) in [
        (
            "vi.mock('node:timers/promises', async (importOriginal) => ({ ...(await importOriginal()) }));\nimport { b } from './index';\n",
            Ok(()),
        ),
        (
            "test('b', async () => { const fs = await import('node:fs'); fs.readFileSync; });\nimport { b } from './index';\n",
            Ok(()),
        ),
        (
            "import * as all from './index';\nconst { b } = all;\ntype Shape = typeof all.c;\n",
            Ok(()),
        ),
        (
            "import * as all from './index';\nconst { c } = all;\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "import * as all from './index';\nconst { b, ...rest } = all;\n",
            Err(KeepReason::ChangedBinding),
        ),
    ] {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), expected, "{test_text}");
    }
}

#[test]
fn hidden_ways_to_get_a_module_keep_the_file() {
    for test_text in [
        "test('c', () => import('./index').then(function () { return arguments[0].c; }));\n",
        "vi.mock('./a', function () { return arguments[0](); });\nimport { b } from './index';\n",
        "const F = Function;\nF('return 1');\nimport { b } from './index';\n",
        "export { type Shape, c as later } from './a';\nimport { later } from './index';\n",
    ] {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(
            decide(&store, &run, &[]),
            Err(KeepReason::ChangedBinding),
            "{test_text}"
        );
    }
}

#[test]
fn a_type_use_of_a_namespace_counts_in_a_decorated_file() {
    let mut run = Run::new();
    run.write(
        TEST,
        "import * as all from './index';\n@sealed class Holder { constructor(value: all.c) {} }\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

/// Runs each test file text against the new export `c` of `a.ts`.
fn decide_new_export(cases: &[(&str, Result<(), KeepReason>)]) {
    for (test_text, expected) in cases {
        let mut run = Run::new();
        run.write(TEST, test_text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), *expected, "{test_text}");
    }
}

#[test]
fn a_spread_of_the_original_module_into_the_mock_reads_no_export() {
    let tail = "import { b } from './index';\n";
    let cases: Vec<String> = [
        "vi.mock('./a', async (importOriginal) => ({ ...(await importOriginal()), a: vi.fn() }));\n",
        "vi.mock('./a', async (original) => ({ ...((await original<typeof import('./a')>()) as object) }));\n",
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  return { ...actual, a: vi.fn(actual.a) };\n});\n",
        "vi.mock('./a', async () => {\n  const actual = await vi.importActual('./a');\n  if (actual.a) return { ...actual };\n  return { ...actual, a: vi.fn() };\n});\n",
        "vi.mock(import('./a'), async (importOriginal) => ({ ...(await importOriginal()) }));\n",
        "import { vi as mocks } from 'vitest';\nmocks.doMock('./a', async (importOriginal) => {\n  const { a } = await importOriginal();\n  return { a: mocks.fn(a) };\n});\n",
        "const actual = await vi.importActual('./a');\nvi.mock('./b', () => ({ ...actual, b: actual.a }));\n",
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  actual.a(1);\n  return { ...actual, a: () => 1 };\n});\n",
        "const jestActual = jest.requireActual('./a');\njest.mock('./b', () => ({ b: jestActual.a }));\n",
        "test('b', async () => { const all = await import('./index'); expect(all.b(2)).toBe(4); });\n",
        "test('b', async () => { expect((await import('./index')).b(2)).toBe(4); });\n",
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  return { a: actual?.a };\n});\n",
        "const pick = flag ? await import('./index') : undefined;\nif (flag && pick) pick.b(1);\nif (pick === undefined) skip();\n",
        "import { createRequire } from 'node:module';\nconst load = createRequire(import.meta.url);\nfunction parse(module) { return module.body; }\n",
        // No code calls a member of a module object, or no module object can
        // hold the function as the called member, so `this` is no module.
        "function reader() { return this.c; }\n",
        "import * as all from './index';\nfunction reader() { return this.c; }\ntest('b', () => all.b(1));\n",
        "class K { static b() { return this.c; } constructor() { this.c = Object.keys(this); } }\nimport * as all from './index';\ntest('b', () => all.b(1));\n",
    ]
    .iter()
    .map(|text| format!("{text}{tail}"))
    .collect();
    let cases: Vec<(&str, Result<(), KeepReason>)> =
        cases.iter().map(|text| (text.as_str(), Ok(()))).collect();
    decide_new_export(&cases);
}

#[test]
fn a_held_original_module_that_reads_the_export_keeps_the_file() {
    let keep = Err(KeepReason::ChangedBinding);
    decide_new_export(&[
        (
            "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  return { ...actual, a: vi.fn(actual.c) };\n});\n",
            keep,
        ),
        (
            "vi.mock('./a', async (importOriginal) => {\n  const { c } = await importOriginal();\n  return { a: c };\n});\n",
            keep,
        ),
        (
            "const actual = await vi.importActual('./a');\ntest('c', () => { actual.c(); });\n",
            keep,
        ),
    ]);
}

#[test]
fn other_uses_of_the_original_module_read_each_export() {
    let keep = Err(KeepReason::ChangedBinding);
    let tail = "import { b } from './index';\n";
    let cases: Vec<String> = [
        // The copy leaves the module object of the mock.
        "vi.mock('./a', async (importOriginal) => {\n  const copy = { ...(await importOriginal()) };\n  return copy;\n});\n",
        "vi.mock('./a', async (importOriginal) => ({ inner: { ...(await importOriginal()) } }));\n",
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  const helper = () => ({ ...actual });\n  return helper();\n});\n",
        // Code reads each key of the module object.
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  register(Object.keys(actual));\n  return actual;\n});\n",
        "vi.mock('./a', async (importOriginal) => {\n  const { a, ...rest } = await importOriginal();\n  return { a };\n});\n",
        // A function that gets the mock object or a module object as `this`.
        "vi.mock('./a', async (io) => ({ ...(await io()), get a() { return () => this.c(1); } }));\n",
        "vi.mock('./a', async (io) => ({ ...(await io()), a() { return 1; } }));\n",
        "vi.mock('./a', async (io) => ({ ...(await io()), a: function () { return 1; } }));\n",
        "import * as all from './index';\nfunction b() { return this.c; }\ntest('b', () => all.b(1));\n",
        "const b = function () { return Object.keys(this); };\ntest('b', async () => (await import('./index')).b(1));\n",
        "export { reader as b };\nfunction reader() { return this.c; }\ntest('b', async () => (await import('./index')).b(1));\n",
        "class K { static b() { return this.c; } }\nexport const b = K.b;\nimport * as all from './index';\ntest('b', () => all.b(1));\n",
        "vi.mock('./b', async (io) => ({ ...(await io()), b: K.b }));\nclass K { static b() { return this.c; } }\nimport * as all from './index';\ntest('b', () => all.b(1));\n",
        "vi.mock('./b', async (io) => ({ ...(await io()), ...helpers }));\nconst helpers = { b() { return this.c; } };\nimport * as all from './index';\ntest('b', () => all.b(1));\n",
        // Jest runs the file as CommonJS: a default import of a mock without
        // `__esModule` gives the whole mock object.
        "jest.mock('./a', () => ({ ...jest.requireActual('./a'), a: jest.fn() }));\n",
        "jest.mock('./a', () => {\n  const actual = jest.requireActual('./a');\n  return { ...actual, a: jest.fn() };\n});\n",
        // A write, a `let`, an export, an unawaited call.
        "vi.mock('./a', async (importOriginal) => {\n  const actual = await importOriginal();\n  actual.a = vi.fn();\n  return { ...actual };\n});\n",
        "vi.mock('./a', async (importOriginal) => {\n  let actual = await importOriginal();\n  return { ...actual };\n});\n",
        "export const actual = await vi.importActual('./a');\nvi.mock('./b', () => ({ ...actual }));\n",
        "vi.mock('./a', async (importOriginal) => importOriginal());\n",
        "vi.mock('./a', async (importOriginal, extra) => ({ ...(await importOriginal()) }));\n",
        "vi.mock('./a', async (importOriginal = load) => ({ ...(await importOriginal()) }));\n",
        // An object that is not the mock API.
        "const vi = { mock: (path, factory) => factory(() => import('./index')) };\nvi.mock('./a', async (importOriginal) => ({ ...(await importOriginal()) }));\n",
        "import { vi } from './fake-vitest';\nvi.mock('./a', async (importOriginal) => ({ ...(await importOriginal()) }));\n",
    ]
    .iter()
    .map(|text| format!("{text}{tail}"))
    .collect();
    let cases: Vec<(&str, Result<(), KeepReason>)> =
        cases.iter().map(|text| (text.as_str(), keep)).collect();
    decide_new_export(&cases);
}

#[test]
fn an_entered_function_that_reads_this_can_read_a_new_export() {
    // `all.b(2)` gives the namespace of the barrel to `b` as `this`, so
    // `this.c` reads the new export of `a.ts`.
    for (b_source, expected) in [
        (
            "export function b(x: number): number { return this?.c ? x : x * 2; }\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "export function b(x: number): number { return Object.keys(this).length + x; }\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "export function b(x: number): number { return this?.d ? x : x * 2; }\n",
            Ok(()),
        ),
    ] {
        let mut run = Run::new();
        run.edit(B, b_source);
        run.write(
            TEST,
            "import * as all from './index';\ntest('b', () => { expect(all.b(2)).toBe(4); });\n",
        );
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), expected, "{b_source}");
    }
}

#[test]
fn a_require_that_createrequire_gives_reads_each_export_where_code_uses_it() {
    decide_new_export(&[
        (
            "import { createRequire } from 'node:module';\nconst load = createRequire(import.meta.url);\nconst all = load('./index');\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "import { createRequire } from 'node:module';\nexport const load = createRequire(import.meta.url);\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "const require = createRequire(import.meta.url);\nfunction later() { return require('./index'); }\n",
            Err(KeepReason::ChangedBinding),
        ),
        (
            "test('b', () => module.exports);\n",
            Err(KeepReason::ChangedBinding),
        ),
    ]);
}

#[test]
fn a_require_that_createrequire_gives_counts_only_in_code_that_ran() {
    for (index_source, expected) in [
        (
            "import { createRequire } from 'node:module';\nconst load = createRequire(import.meta.url);\nexport * from './a';\nexport { b, c } from './b';\nexport function later() { return load('./a'); }\n",
            Ok(()),
        ),
        (
            "import { createRequire } from 'node:module';\nconst load = createRequire(import.meta.url);\nexport * from './a';\nexport { b, c } from './b';\nload('./a');\n",
            Err(KeepReason::ChangedBinding),
        ),
    ] {
        let mut run = Run::new();
        run.write(TEST, &test_importing("b"));
        run.edit(INDEX, index_source);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), expected, "{index_source}");
    }
}

#[test]
fn each_form_of_a_member_call_and_of_a_function_export_counts_for_this() {
    let keep = Err(KeepReason::ChangedBinding);
    let reads_this = "export function b(x: number): number { return this?.c ? x : x * 2; }\n";
    let calls = [
        "test('b', () => { expect((all.b as any)(2)).toBe(4); });\n",
        "test('b', () => { expect(all.b!(2)).toBe(4); });\n",
        "test('b', () => { expect((all?.b)(2)).toBe(4); });\n",
        "test('b', () => { expect((<any>all.b)(2)).toBe(4); });\n",
    ];
    let mut cases: Vec<(String, String)> = calls
        .iter()
        .map(|call| (reads_this.to_owned(), (*call).to_owned()))
        .collect();
    // A function that a variable holds, or that code can assign, is the
    // value of the export too.
    for b_source in [
        "export let b = function (x: number): number { return this?.c ? x : x * 2; };\n",
        "export var b = function (x: number): number { return this?.c ? x : x * 2; };\n",
        "export const b = function (x: number): number { return this?.c ? x : x * 2; } as (x: number) => number;\n",
    ] {
        cases.push((b_source.to_owned(), calls[0].to_owned()));
    }
    // The test file assigns its own `b`, which any function can then be.
    cases.push((
        B_SOURCE.to_owned(),
        format!(
            "export function b() {{ return 1; }}\nclass K {{ static m() {{ return this.c; }} }}\nexport function swap() {{ b = K.m; }}\n{}",
            calls[0]
        ),
    ));
    for (b_source, call) in cases {
        let mut run = Run::new();
        run.edit(B, &b_source);
        run.write(TEST, &format!("import * as all from './index';\n{call}"));
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(decide(&store, &run, &[]), keep, "{b_source}{call}");
    }
}

#[test]
fn module_level_this_and_an_alias_of_a_load_function_read_each_export() {
    for text in [
        // `this` outside each function is `exports` in a CommonJS output.
        "export * from './index';\nconst own = this;\n",
        "import { createRequire as cr } from 'node:module';\nconst all = cr(import.meta.url)('./index');\n",
    ] {
        let text = format!("{text}import {{ b }} from './index';\n");
        let mut run = Run::new();
        run.write(TEST, &text);
        let store = recorded(&run, &calls_b(), &[]);
        run.edit(A, A_WITH_C);
        assert_eq!(
            decide(&store, &run, &[]),
            Err(KeepReason::ChangedBinding),
            "{text}"
        );
    }
}

#[test]
fn a_copy_mock_with_a_prototype_or_a_declared_require_reads_each_export() {
    let keep = Err(KeepReason::ChangedBinding);
    decide_new_export(&[
        (
            "vi.mock('./a', async (io) => ({ ...(await io()), __proto__: { get z() { return this.c; } } }));\n",
            keep,
        ),
        (
            "const proto = { z() { return this.c; } };\nvi.mock('./a', async (io) => ({ ...(await io()), '__proto__': proto }));\n",
            keep,
        ),
        (
            "declare const require: (id: string) => unknown;\nconst all = require('./index');\n",
            keep,
        ),
        (
            "declare function require(id: string): any;\nrequire('./index');\n",
            keep,
        ),
    ]);
}

#[test]
fn a_call_of_a_member_of_a_held_module_through_an_optional_chain_gives_this() {
    let mut run = Run::new();
    run.edit(
        B,
        "export function b(x: number): number { return this?.c ? x : x * 2; }\n",
    );
    run.write(
        TEST,
        "test('b', async () => { const all = await import('./index'); expect((all?.b)(2)).toBe(4); });\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(decide(&store, &run, &[]), Err(KeepReason::ChangedBinding));
}

#[test]
fn an_outline_without_a_star_export_keeps_its_stored_form() {
    let plain = outline(A_SOURCE, SourceKind::Ts).unwrap();
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("star_exports"), "{text}");
    let stars = outline(TWO_STARS, SourceKind::Ts).unwrap();
    assert!(
        serde_json::to_string(&stars)
            .unwrap()
            .contains("\"star_exports\":2")
    );
}

#[test]
fn direct_eval_in_entered_function_keeps_changed_private_binding_and_declarator_mutant() {
    for source_before in [
        "const enabled = false;\nexport function read() { return eval(\"enabled\"); }\nexport function add(x: number) { return x + 1; }\n",
        "const enabled = false;\nexport function read(eval: (s: string) => boolean) { return eval(\"enabled\"); }\nexport function add(x: number) { return x + 1; }\n",
    ] {
        let source_after = source_before.replace("const enabled = false;", "const enabled = true;");
        let mut first = Run::new();
        first.edit(A, source_before);
        first.write(
            TEST,
            "import { read } from './a';\nread(globalThis.eval);\n",
        );
        let probes = share(
            &[module_probe(&probe_key(A))],
            &[function_probe(&probe_key(A), 0)],
        );
        let store = recorded(&first, &probes, &[]);

        let mut edited = Run::new();
        edited.edit(A, &source_after);
        edited.write(
            TEST,
            "import { read } from './a';\nread(globalThis.eval);\n",
        );
        edited.mutant(A, "x + 1");
        assert_eq!(
            decide(&store, &edited, &[]),
            Err(KeepReason::ChangedBinding),
            "direct eval can read a changed private binding"
        );

        let mut mutated = Run::new();
        mutated.edit(A, source_before);
        mutated.write(
            TEST,
            "import { read } from './a';\nread(globalThis.eval);\n",
        );
        mutated.mutant(A, "false");
        assert_eq!(
            decide(&store, &mutated, &[]),
            Err(KeepReason::MutantInLoadedCode),
            "direct eval can observe a mutant in a private declarator"
        );
    }
}

#[test]
fn generator_default_parameter_keeps_changed_private_binding() {
    for source_before in [
        "const enabled = false;\nlet seen = false;\nexport function* configure(x = (seen = enabled)) { yield x; }\nexport function read() { return seen; }\nexport function add(x: number) { return x + 1; }\n",
        "const enabled = false;\nlet seen = false;\nexport const configure = function*(x = (seen = enabled)) { yield x; };\nexport function read() { return seen; }\nexport function add(x: number) { return x + 1; }\n",
    ] {
        let source_after = source_before.replace("const enabled = false;", "const enabled = true;");
        let mut first = Run::new();
        first.edit(A, source_before);
        first.write(
            TEST,
            "import { configure, read } from './a';\nconfigure();\nread();\n",
        );
        // `configure()` evaluates its default parameter without entering body 0,
        // so the record only contains module load and `read` (body 1).
        let probes = share(
            &[module_probe(&probe_key(A))],
            &[function_probe(&probe_key(A), 1)],
        );
        let store = recorded(&first, &probes, &[]);

        let mut second = Run::new();
        second.edit(A, &source_after);
        second.write(
            TEST,
            "import { configure, read } from './a';\nconfigure();\nread();\n",
        );
        second.mutant(A, "x + 1");
        assert_eq!(
            decide(&store, &second, &[]),
            Err(KeepReason::ChangedBinding),
            "a default parameter can run without body entry"
        );
    }
}

#[test]
fn a_setup_file_without_a_module_probe_keeps_on_edit_mutant_or_imported_export_change() {
    const SETUP: &str = "src/setup.ts";
    let setup_before =
        "import { flag } from './a';\nexport default function setup() { return flag; }\n";
    let setup_after =
        "import { flag } from './a';\nexport default function setup() { return !flag; }\n";
    let a_before = "export const flag = false;\nexport const a = (x: number): number => x + 1;\n";
    let a_flag_changed =
        "export const flag = true;\nexport const a = (x: number): number => x + 1;\n";

    let mut first = Run::new();
    first.edit(A, a_before);
    first.edit(SETUP, setup_before);
    first.write(TEST, "import { b } from './b';\nb(1);\n");
    // The test loads `A` and `B`, but `SETUP`'s module probe never fired.
    let probes = share(
        &[module_probe(&probe_key(A)), module_probe(&probe_key(B))],
        &[function_probe(&probe_key(B), 0)],
    );
    let mut store = ReachStore::default();
    let count = store.record(
        &first.facts(&[]).with_setup_files(&[SETUP]),
        std::slice::from_ref(&probes),
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        1,
    );
    assert_eq!(count, 1);

    // Unchanged setup file with an unrelated mutant in `A`'s uncalled function `a` still drops.
    let mut unchanged = Run::new();
    unchanged.edit(A, a_before);
    unchanged.edit(SETUP, setup_before);
    unchanged.write(TEST, "import { b } from './b';\nb(1);\n");
    unchanged.mutant(A, "x + 1");
    assert_eq!(
        store.decide(
            &unchanged.facts(&[]).with_setup_files(&[SETUP]),
            TEST,
            (ENV, CONFIG)
        ),
        Ok(()),
        "an unchanged setup file without a module probe does not cause a false keep"
    );

    // Editing the setup file keeps the test file.
    let mut edited = Run::new();
    edited.edit(A, a_before);
    edited.edit(SETUP, setup_after);
    edited.write(TEST, "import { b } from './b';\nb(1);\n");
    assert_eq!(
        store.decide(
            &edited.facts(&[]).with_setup_files(&[SETUP]),
            TEST,
            (ENV, CONFIG)
        ),
        Err(KeepReason::ChangedFileWithoutProbes),
        "an edit to a setup file without a module probe keeps the test file"
    );

    // A mutant in the setup file keeps the test file.
    let mut mutated = Run::new();
    mutated.edit(A, a_before);
    mutated.edit(SETUP, setup_before);
    mutated.write(TEST, "import { b } from './b';\nb(1);\n");
    mutated.mutant(SETUP, "flag");
    assert_eq!(
        store.decide(
            &mutated.facts(&[]).with_setup_files(&[SETUP]),
            TEST,
            (ENV, CONFIG)
        ),
        Err(KeepReason::MutantInFileWithoutProbes),
        "a mutant in a setup file without a module probe keeps the test file"
    );

    // Changing an export of a loaded module that the unprobed setup file imports keeps the test file.
    let mut export_changed = Run::new();
    export_changed.edit(A, a_flag_changed);
    export_changed.edit(SETUP, setup_before);
    export_changed.write(TEST, "import { b } from './b';\nb(1);\n");
    assert_eq!(
        store.decide(
            &export_changed.facts(&[]).with_setup_files(&[SETUP]),
            TEST,
            (ENV, CONFIG)
        ),
        Err(KeepReason::ChangedBinding),
        "changing an export imported by an unprobed setup file keeps the test file"
    );
}

mod kept_by;
