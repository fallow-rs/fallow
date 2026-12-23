#![expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]

use super::*;

const SOURCE: &str = "export const add = (a, b) => a + b;\n";

fn project(report: &serde_json::Value) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/add.js"), SOURCE).unwrap();
    let path = dir.path().join("report.json");
    std::fs::write(&path, serde_json::to_vec(report).unwrap()).unwrap();
    (dir, path)
}

fn mutant(id: &str, line: u32, status: &str) -> serde_json::Value {
    serde_json::json!({
        "mutant_id": id, "file": "src/add.js", "line": line, "column": 1,
        "span": [0, 1], "operator": "x", "status": status,
    })
}

fn report_value(mutants: &[serde_json::Value], sha: &str) -> serde_json::Value {
    serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": mutants,
        "files": [{ "path": "src/add.js", "source_sha256": sha }],
    })
}

fn current_sha() -> String {
    sha256_hex(SOURCE.as_bytes())
}

#[test]
fn without_ids_the_open_tasks_are_selected() {
    let value = report_value(
        &[
            mutant("a", 1, "survived"),
            mutant("b", 1, "killed"),
            mutant("c", 1, "no_coverage"),
        ],
        &current_sha(),
    );
    let (dir, path) = project(&value);

    let selection = select(&path, dir.path(), &[], None).unwrap();

    assert_eq!(selection.mutant_ids(), ["a", "c"]);
    assert_eq!(selection.files(), [dir.path().join("src/add.js")]);
}

#[test]
fn named_ids_select_any_status_and_an_unknown_id_is_refused() {
    let value = report_value(
        &[mutant("a", 1, "survived"), mutant("b", 1, "killed")],
        &current_sha(),
    );
    let (dir, path) = project(&value);

    let selection = select(&path, dir.path(), &["b".to_owned()], None).unwrap();
    assert_eq!(selection.mutant_ids(), ["b"]);

    let error = select(&path, dir.path(), &["b".to_owned(), "zz".to_owned()], None).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_UNKNOWN_MUTANT")
    );
    assert!(error.message.contains("`zz`"), "{}", error.message);
}

#[test]
fn a_report_without_open_tasks_and_a_changed_source_are_refused() {
    let (dir, path) = project(&report_value(&[mutant("a", 1, "killed")], &current_sha()));
    let error = select(&path, dir.path(), &[], None).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_NOTHING_TO_RECHECK")
    );

    let (dir, path) = project(&report_value(&[mutant("a", 1, "survived")], "0000"));
    let error = select(&path, dir.path(), &[], None).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_SOURCE_CHANGED")
    );
    assert!(error.message.contains("src/add.js"), "{}", error.message);
}

#[test]
fn each_status_maps_to_one_outcome() {
    use MutantStatus as S;
    use MutationRecheckOutcome as O;
    let cases = [
        (S::Killed, false, O::Killed),
        (S::Timeout, false, O::Killed),
        (S::Killed, true, O::Killed),
        (S::Survived, false, O::Survived),
        (S::NoCoverage, false, O::NoCoverage),
        (S::Survived, true, O::TestsFailOnOriginal),
        (S::NoCoverage, true, O::TestsFailOnOriginal),
        (S::RuntimeError, false, O::Unsettled),
        (S::Flaky, false, O::Unsettled),
        (S::Pending, false, O::Unsettled),
    ];
    for (status, fails, expected) in cases {
        assert_eq!(outcome(status, fails), expected, "{status:?} {fails}");
    }
}

#[test]
fn the_summary_names_the_next_step() {
    let mut recheck = MutationRecheck {
        report_sha256: String::new(),
        killed: 2,
        survived: 1,
        no_coverage: 0,
        tests_fail_on_original: 0,
        unsettled: 0,
        mutants: Vec::new(),
        carried: 0,
        stale_files: Vec::new(),
    };
    let text = render(&recheck);
    assert!(text.contains("     2  killed\n"), "{text}");
    assert!(text.contains("     1  still survived\n"), "{text}");
    assert!(text.contains("fallow mutation tasks"), "{text}");

    recheck.survived = 0;
    assert!(render(&recheck).contains("Each rechecked mutant is killed."));

    recheck.tests_fail_on_original = 1;
    assert!(render(&recheck).contains("fails on the original code"));
}

#[test]
fn a_carried_narrow_survivor_keeps_the_merged_report_narrow() {
    use fallow_output::MutationRetryScopeOutput::Covering;
    let carried = |status: &str| -> fallow_output::MutantResult {
        let mut value = mutant("m1", 1, status);
        value["covering_tests"] = serde_json::json!([]);
        value["killing_tests"] = serde_json::json!([]);
        value["kill_matrix_complete"] = serde_json::json!(false);
        value["carried"] = serde_json::json!(true);
        serde_json::from_value(value).unwrap()
    };
    let wide = merge::Previous::parse(br#"{"mutants": []}"#);
    let narrow = merge::Previous::parse(br#"{"mutants": [], "retry_scope": "covering"}"#);
    let survivor = [carried("survived")];
    let kill = [carried("killed")];
    assert_eq!(merge::merged_retry_scope(None, &wide, &survivor), None);
    assert_eq!(
        merge::merged_retry_scope(None, &narrow, &survivor),
        Some(Covering)
    );
    assert_eq!(
        merge::merged_retry_scope(None, &narrow, &kill),
        None,
        "a recheck that ran each survivor again clears the mark"
    );
    assert_eq!(
        merge::merged_retry_scope(Some(Covering), &wide, &kill),
        Some(Covering)
    );
}

/// A mutant at the byte span `span` of an anonymous function that starts
/// on line 1. `function_span: None` is a mutant of an older report.
fn callback_mutant(
    id: &str,
    span: (u32, u32),
    function_span: Option<(u32, u32)>,
    status: &str,
) -> fallow_output::MutantResult {
    let mut value = mutant(id, 1, status);
    value["span"] = serde_json::json!([span.0, span.1]);
    value["function_line"] = serde_json::json!(1);
    if let Some((start, end)) = function_span {
        value["function_span"] = serde_json::json!([start, end]);
    }
    value["covering_tests"] = serde_json::json!([]);
    value["killing_tests"] = serde_json::json!([]);
    value["kill_matrix_complete"] = serde_json::json!(false);
    serde_json::from_value(value).unwrap()
}

/// An anonymous function on line 1 with the byte span `span`, with
/// `pruned` mutants. `span: None` is a function entry of an older report.
fn callback(span: Option<(u32, u32)>, pruned: usize) -> fallow_output::MutationFunctionResult {
    let mut value = serde_json::json!({
        "file": "src/add.js", "name": null, "line": 1, "end_line": 1,
        "in_diff": false, "score": null,
    });
    let mut counts = fallow_output::MutationStatusCounts::default();
    for _ in 0..pruned {
        counts.add(MutantStatus::Pruned);
    }
    value["counts"] = serde_json::to_value(counts).unwrap();
    if let Some(span) = span {
        value["span"] = serde_json::json!([span.0, span.1]);
    }
    serde_json::from_value(value).unwrap()
}

// `xs.map((x) => x + 1).filter((y) => y > 0)`: two callbacks, one key.
const FIRST: (u32, u32) = (7, 19);
const SECOND: (u32, u32) = (27, 39);

#[test]
fn the_recount_puts_each_carried_mutant_in_its_own_callback_of_one_line() {
    let mut functions = vec![callback(Some(FIRST), 0), callback(Some(SECOND), 0)];
    let mutants = [
        callback_mutant("first", (16, 17), Some(FIRST), "killed"),
        callback_mutant("second", (36, 37), Some(SECOND), "survived"),
    ];
    merge::recount_functions(&mut functions, &mutants);
    assert_eq!(functions[0].counts.killed, 1);
    assert_eq!(functions[0].counts.survived, 0);
    assert_eq!(functions[1].counts.killed, 0);
    assert_eq!(functions[1].counts.survived, 1);
    assert_eq!(functions[1].survived, ["second"]);
}

#[test]
fn the_recount_keeps_a_mutant_of_an_outer_callback_that_spans_the_inner_one() {
    // `xs.map((x) => (y) => y + x)`: the `return-value` mutant of the outer
    // callback has the span of the whole inner callback.
    let outer = (7, 26);
    let inner = (14, 26);
    let mut functions = vec![callback(Some(outer), 0), callback(Some(inner), 0)];
    let mutants = [
        callback_mutant("outer", inner, Some(outer), "killed"),
        callback_mutant("inner", (23, 24), Some(inner), "survived"),
    ];
    merge::recount_functions(&mut functions, &mutants);
    assert_eq!(functions[0].counts.killed, 1);
    assert_eq!(functions[0].counts.survived, 0);
    assert_eq!(functions[1].counts.killed, 0);
    assert_eq!(functions[1].counts.survived, 1);
}

#[test]
fn a_carried_mutant_moves_in_its_own_callback_of_one_line() {
    let mut functions = vec![callback(Some(FIRST), 1), callback(Some(SECOND), 1)];
    let second = callback_mutant("second", (36, 37), Some(SECOND), "pruned");
    merge::move_in_function(&mut functions, &second, MutantStatus::Survived);
    assert_eq!(functions[0].counts.pruned, 1);
    assert_eq!(functions[1].counts.pruned, 0);
    assert_eq!(functions[1].survived, ["second"]);
}

#[test]
fn a_report_without_spans_keeps_the_first_entry_of_the_key() {
    let mut functions = vec![callback(None, 0), callback(None, 0)];
    let mutants = [callback_mutant("second", (36, 37), None, "killed")];
    merge::recount_functions(&mut functions, &mutants);
    assert_eq!(functions[0].counts.killed, 1);
    assert_eq!(functions[1].counts.killed, 0);

    let mut functions = vec![callback(Some(FIRST), 1), callback(Some(SECOND), 1)];
    let older = callback_mutant("second", (36, 37), None, "pruned");
    merge::move_in_function(&mut functions, &older, MutantStatus::Killed);
    assert_eq!(functions[0].counts.killed, 1, "a mutant without a span");
}

fn authored_spec(id: &str, replace: &str) -> AuthoredMutantSpec {
    AuthoredMutantSpec {
        id: id.to_owned(),
        source: "src/add.js".to_owned(),
        find: "a + b".to_owned(),
        replace: replace.to_owned(),
        intent: "i".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    }
}

fn authored_entry(id: &str, status: &str, sha: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "author": "reviewer", "intent": "i", "file": "src/add.js",
        "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&authored_spec(id, "a - b")),
        "source_sha256": sha, "status": status,
        "result": {
            "mutant_id": format!("{id}-mutant"), "line": 1, "column": 29,
            "span": [29, 34], "covering_tests": [],
        },
    })
}

fn authored_report(
    operator: &[serde_json::Value],
    authored: &[serde_json::Value],
) -> serde_json::Value {
    let mut value = report_value(operator, &current_sha());
    value["authored"] = serde_json::json!({ "mutants": authored });
    value
}

fn document(specs: &[AuthoredMutantSpec]) -> AuthoredDocument {
    specs
        .iter()
        .map(|spec| (spec.id.clone(), spec.clone()))
        .collect()
}

#[test]
fn a_document_adds_the_open_authored_mutants_bound_to_the_report_digest() {
    let value = authored_report(
        &[mutant("a", 1, "survived")],
        &[
            authored_entry("open", "survived", &current_sha()),
            authored_entry("done", "killed", &current_sha()),
        ],
    );
    let (dir, path) = project(&value);
    let doc = document(&[
        authored_spec("open", "a - b"),
        authored_spec("done", "a - b"),
    ]);

    let selection = select(&path, dir.path(), &[], Some(&doc)).unwrap();

    assert_eq!(selection.mutant_ids(), ["a", "open-mutant"]);
    let specs = selection.authored_specs();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].id, "open");
    assert_eq!(
        specs[0].source_sha256.as_deref(),
        Some(current_sha().as_str())
    );

    let named = select(&path, dir.path(), &["done-mutant".to_owned()], Some(&doc)).unwrap();
    assert_eq!(named.mutant_ids(), ["done-mutant"]);
}

/// The entry id `z-mutant` is also the `mutant_id` of the entry `z`.
#[test]
fn a_mutant_id_wins_over_the_same_entry_id_of_another_entry() {
    let sha = current_sha();
    let value = authored_report(
        &[],
        &[
            authored_entry("z-mutant", "survived", &sha),
            authored_entry("z", "survived", &sha),
        ],
    );
    let (dir, path) = project(&value);
    let doc = document(&[
        authored_spec("z-mutant", "a - b"),
        authored_spec("z", "a - b"),
    ]);

    let selection = select(&path, dir.path(), &["z-mutant".to_owned()], Some(&doc)).unwrap();

    assert_eq!(selection.authored_specs()[0].id, "z");
}

#[test]
fn an_authored_recheck_needs_the_document_patch_and_the_report_source() {
    let value = authored_report(&[], &[authored_entry("open", "survived", &current_sha())]);
    let (dir, path) = project(&value);

    let error = select(&path, dir.path(), &[], None).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_NOTHING_TO_RECHECK")
    );
    assert!(
        error
            .help
            .as_deref()
            .unwrap_or_default()
            .contains("--mutants"),
        "{error:?}"
    );

    let error = select(&path, dir.path(), &["open".to_owned()], None).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_AUTHORED_INVALID")
    );

    let changed = document(&[authored_spec("open", "a * b")]);
    let error = select(&path, dir.path(), &[], Some(&changed)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_AUTHORED_INVALID")
    );
    assert!(error.message.contains("patch_sha256"), "{}", error.message);

    let mut pinned = authored_spec("open", "a - b");
    pinned.source_sha256 = Some("0".repeat(64));
    let error = select(&path, dir.path(), &[], Some(&document(&[pinned]))).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_SOURCE_CHANGED")
    );

    let moved = authored_report(&[], &[authored_entry("open", "survived", "0000")]);
    let (dir, path) = project(&moved);
    let doc = document(&[authored_spec("open", "a - b")]);
    let error = select(&path, dir.path(), &[], Some(&doc)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_SOURCE_CHANGED")
    );
}

#[test]
fn recheck_selects_open_overlay_entries_and_skips_earlier_not_switchable() {
    let mut overlay = authored_entry("ov-open", "survived", &current_sha());
    overlay["result"]["mode"] = serde_json::json!("overlay");
    let not_switchable = serde_json::json!({
        "id": "old-not-switchable",
        "author": "reviewer",
        "intent": "old entry",
        "file": "src/a.ts",
        "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&authored_spec("old-not-switchable", "a - b")),
        "source_sha256": current_sha(),
        "status": "does_not_apply",
        "reason": "not-switchable",
    });
    let no_runtime = serde_json::json!({
        "id": "type-only",
        "author": "reviewer",
        "intent": "type only",
        "file": "src/a.ts",
        "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&authored_spec("type-only", "a - b")),
        "source_sha256": current_sha(),
        "status": "does_not_apply",
        "reason": "no-runtime-change",
    });
    let value = authored_report(&[], &[overlay, not_switchable, no_runtime]);
    let (dir, path) = project(&value);
    let doc = document(&[
        authored_spec("ov-open", "a - b"),
        authored_spec("old-not-switchable", "a - b"),
        authored_spec("type-only", "a - b"),
    ]);

    let selection = select(&path, dir.path(), &[], Some(&doc)).unwrap();
    assert_eq!(selection.mutant_ids(), ["ov-open-mutant"]);
    assert_eq!(selection.authored_specs().len(), 1);
    assert_eq!(selection.authored_specs()[0].id, "ov-open");

    let by_id = select(&path, dir.path(), &["ov-open".to_owned()], Some(&doc)).unwrap();
    assert_eq!(by_id.mutant_ids(), ["ov-open-mutant"]);

    let error = select(
        &path,
        dir.path(),
        &["old-not-switchable".to_owned()],
        Some(&doc),
    )
    .unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_UNKNOWN_MUTANT")
    );
}
