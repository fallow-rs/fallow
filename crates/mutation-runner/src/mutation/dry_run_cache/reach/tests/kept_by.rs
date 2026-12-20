//! The changed item of the first cause that keeps a test file (issue #5524).

use super::*;
use crate::mutation::scheduler::KeptBy;

/// The changed item of the cause that keeps [`TEST`].
fn kept_by(store: &ReachStore, run: &Run, extra_reach: &[&str]) -> KeptBy {
    let cause = store
        .decide_cause(&run.facts(extra_reach), TEST, (ENV, CONFIG))
        .unwrap_err();
    let item = *cause.item.unwrap();
    assert_eq!(item.reason, cause.reason.name());
    item
}

fn item(reason: KeepReason, file: &str) -> KeptBy {
    KeptBy {
        reason: reason.name(),
        file: file.to_owned(),
        ..KeptBy::default()
    }
}

fn binding(file: &str, name: &str, via: Option<&str>, rule: Option<&'static str>) -> KeptBy {
    KeptBy {
        name: Some(name.to_owned()),
        via: via.map(str::to_owned),
        rule,
        ..item(KeepReason::ChangedBinding, file)
    }
}

#[test]
fn changed_module_code_names_the_file_only() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(
        B,
        "register(b);\nexport const b = (x: number): number => x * 2;\nexport function c() { return 1; }\n",
    );
    assert_eq!(
        kept_by(&store, &run, &[]),
        item(KeepReason::ChangedSkeleton, B)
    );
}

#[test]
fn a_changed_entered_function_names_its_key() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    let source =
        "export const b = (x: number): number => x * 3;\nexport function c() { return 1; }\n";
    run.edit(B, source);
    let key = outline(B_SOURCE, SourceKind::Ts).unwrap().bodies[0]
        .key
        .clone();
    assert_eq!(
        kept_by(&store, &run, &[]),
        KeptBy {
            name: Some(key),
            ..item(KeepReason::ChangedEnteredFunction, B)
        }
    );
}

#[test]
fn a_changed_binding_names_the_module_that_reads_it() {
    // An entered function of the file itself names the constant.
    let mut run = Run::new();
    run.edit(B, B_WITH_LIMIT);
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(B, &B_WITH_LIMIT.replace("LIMIT = 2", "LIMIT = 3"));
    assert_eq!(
        kept_by(&store, &run, &[]),
        binding(B, "LIMIT", Some(B), None)
    );

    // Module code of a loaded barrel reads the new export.
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.edit(
        INDEX,
        "import { c } from './a';\nexport * from './a';\nexport { b, c } from './b';\nregister(c);\n",
    );
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        kept_by(&store, &run, &[]),
        binding(A, "c", Some(INDEX), None)
    );

    // A reached script without probes imports the new export.
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    run.write("src/setup.js", "import { c } from './a';\n");
    let store = recorded(&run, &calls_b(), &["src/setup.js"]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        kept_by(&store, &run, &["src/setup.js"]),
        binding(A, "c", Some("src/setup.js"), None)
    );
}

#[test]
fn a_file_without_an_outline_reads_each_export_and_can_merge_stars() {
    // The test file is not on disk, so it has no outline. A new value of an
    // export keeps the export list, so only a reader can keep the file.
    let mut run = Run::new();
    run.edit(B, B_WITH_EXPORTED_LIMIT);
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(B, &B_WITH_EXPORTED_LIMIT.replace("LIMIT = 2", "LIMIT = 3"));
    assert_eq!(
        kept_by(&store, &run, &[]),
        binding(B, "LIMIT", Some(TEST), None)
    );
    // A new export name: the star check comes first, and a file without an
    // outline can hold two `export *` statements.
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        kept_by(&store, &run, &[]),
        KeptBy {
            via: Some(TEST.to_owned()),
            rule: Some("export-star-clash"),
            ..item(KeepReason::ChangedBinding, A)
        }
    );
}

#[test]
fn a_rule_without_a_reader_names_the_rule() {
    let mut run = Run::new();
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, &format!("{A_SOURCE}export const then = () => 1;\n"));
    assert_eq!(
        kept_by(&store, &run, &[]),
        binding(A, "then", None, Some("then-export"))
    );

    let mut run = Run::new();
    run.edit(INDEX, TWO_STARS);
    run.write(TEST, &test_importing("b"));
    let store = recorded(&run, &calls_b(), &[]);
    run.edit(A, A_WITH_C);
    assert_eq!(
        kept_by(&store, &run, &[]),
        KeptBy {
            via: Some(INDEX.to_owned()),
            rule: Some("export-star-clash"),
            ..item(KeepReason::ChangedBinding, A)
        }
    );
}

#[test]
fn a_mutant_names_its_file_and_a_new_reach_file_names_itself() {
    let mut run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    run.mutant(B, "x * 2");
    let key = outline(B_SOURCE, SourceKind::Ts).unwrap().bodies[0]
        .key
        .clone();
    assert_eq!(
        kept_by(&store, &run, &[]),
        KeptBy {
            name: Some(key),
            ..item(KeepReason::MutantInEnteredFunction, B)
        }
    );

    let run = Run::new();
    let store = recorded(&run, &calls_b(), &[]);
    assert_eq!(
        kept_by(&store, &run, &["src/new.ts"]),
        item(KeepReason::NewReachFile, "src/new.ts")
    );
}

#[test]
fn a_reason_without_a_changed_item_has_no_item() {
    let run = Run::new();
    let cause = ReachStore::default()
        .decide_cause(&run.facts(&[]), TEST, (ENV, CONFIG))
        .unwrap_err();
    assert_eq!(cause.reason, KeepReason::NoRecord);
    assert_eq!(cause.item, None);
    let store = recorded(&run, &calls_b(), &[]);
    let cause = store
        .decide_cause(&run.facts(&[]), TEST, ("env-2", CONFIG))
        .unwrap_err();
    assert_eq!(cause.reason, KeepReason::Environment);
    assert_eq!(cause.item, None);
}

/// A selection of three test files: two that a changed export keeps through
/// the barrel, and one without a record.
#[test]
fn the_selection_counts_each_cause_and_keeps_the_kept_counts() {
    let mut run = Run::new();
    run.edit(
        INDEX,
        "import { c } from './a';\nexport * from './a';\nexport { b, c } from './b';\nregister(c);\n",
    );
    let second = "src/z.test.ts";
    run.write(TEST, &test_importing("b"));
    run.write(second, &test_importing("b"));
    let fresh = "src/fresh.test.ts";
    let files: Vec<String> = run.sources.keys().map(|path| (*path).to_owned()).collect();
    let facts = |run: &Run| {
        let probed = run
            .sources
            .iter()
            .map(|(path, source)| ((*path).to_owned(), outline(source, SourceKind::Ts).unwrap()))
            .collect();
        let reach = [TEST, second, fresh]
            .into_iter()
            .map(|test| (test.to_owned(), files.clone()))
            .collect();
        ReachFacts::from_parts(run.dir.path(), probed, reach, run.mutants.clone())
    };
    let mut probes = calls_b();
    probes.files.push(second.to_owned());
    probes
        .entered
        .insert(second.to_owned(), probes.entered[TEST].clone());
    let mut store = ReachStore::default();
    store.record(
        &facts(&run),
        &[probes],
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        1,
    );
    run.edit(A, A_WITH_C);
    let dry_files = vec![TEST.to_owned(), second.to_owned(), fresh.to_owned()];
    let selection = store.select(&facts(&run), &dry_files, (|_: &str| ENV.to_owned(), CONFIG));
    assert!(selection.dropped.is_empty());
    let kept: BTreeMap<String, usize> = [("changed-binding", 2), ("no-record", 1)]
        .into_iter()
        .map(|(reason, count)| (reason.to_owned(), count))
        .collect();
    assert_eq!(selection.kept, kept);
    assert_eq!(
        selection.kept_by,
        vec![(binding(A, "c", Some(INDEX), None), 2)]
    );
}

#[test]
fn the_causes_sort_by_count_then_by_reason_then_by_file() {
    let mut run = Run::new();
    let tests = [
        "src/t1.test.ts",
        "src/t2.test.ts",
        "src/t3.test.ts",
        "src/t4.test.ts",
    ];
    let files: Vec<String> = run.sources.keys().map(|path| (*path).to_owned()).collect();
    let facts = |run: &Run, extra: &[(&str, &str)]| {
        let probed = run
            .sources
            .iter()
            .map(|(path, source)| ((*path).to_owned(), outline(source, SourceKind::Ts).unwrap()))
            .collect();
        let reach = tests
            .iter()
            .map(|test| {
                let mut reach = files.clone();
                reach.extend(
                    extra
                        .iter()
                        .filter(|(owner, _)| owner == test)
                        .map(|(_, path)| (*path).to_owned()),
                );
                ((*test).to_owned(), reach)
            })
            .collect();
        ReachFacts::from_parts(run.dir.path(), probed, reach, run.mutants.clone())
    };
    let mut probes = calls_b();
    probes.files = tests.iter().map(|test| (*test).to_owned()).collect();
    let entered = probes.entered.remove(TEST).unwrap();
    for test in tests {
        probes.entered.insert(test.to_owned(), entered.clone());
    }
    let mut store = ReachStore::default();
    store.record(
        &facts(&run, &[]),
        &[probes],
        true,
        (|_: &str| ENV.to_owned(), CONFIG),
        1,
    );
    // Each file runs a mutant of `b`, and t3 and t4 also reach a new file,
    // which the rule finds first. The higher count comes before the earlier
    // reason.
    run.mutant(B, "x * 2");
    let extra = [
        ("src/t3.test.ts", "src/y.ts"),
        ("src/t4.test.ts", "src/x.ts"),
    ];
    let dry_files: Vec<String> = tests.iter().map(|test| (*test).to_owned()).collect();
    let selection = store.select(
        &facts(&run, &extra),
        &dry_files,
        (|_: &str| ENV.to_owned(), CONFIG),
    );
    let order: Vec<(&str, &str, usize)> = selection
        .kept_by
        .iter()
        .map(|(item, count)| (item.reason, item.file.as_str(), *count))
        .collect();
    assert_eq!(
        order,
        vec![
            ("mutant-in-entered-function", B, 2),
            ("new-reach-file", "src/x.ts", 1),
            ("new-reach-file", "src/y.ts", 1),
        ]
    );
}

#[test]
fn the_keep_reasons_sort_in_the_order_of_the_report() {
    let reasons = [
        KeepReason::NoRecord,
        KeepReason::Environment,
        KeepReason::RunnerConfigChanged,
        KeepReason::NewReachFile,
        KeepReason::UnknownLoadedFile,
        KeepReason::ChangedFileWithoutProbes,
        KeepReason::ChangedSkeleton,
        KeepReason::ChangedEnteredFunction,
        KeepReason::ChangedBinding,
        KeepReason::MutantInLoadedCode,
        KeepReason::LoadsMutatedDeclarator,
        KeepReason::MutantInEnteredFunction,
        KeepReason::MutantInFileWithoutProbes,
    ];
    assert!(reasons.is_sorted());
    let names: Vec<&str> = reasons.iter().map(|reason| reason.name()).collect();
    assert_eq!(names, fallow_output::MUTATION_KEEP_REASONS);
}
