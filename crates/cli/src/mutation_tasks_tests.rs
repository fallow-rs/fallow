#![expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]

use super::*;
use crate::mutation_authored_saved::AuthoredDocument;
use crate::mutation_inspect::{SavedReport, sha256_hex};
use fallow_mutation::{MutationOptions, SourceKind, instrument};
use fallow_mutation_runner::mutation_tasks::{covering_test_files, tasks};
use fallow_output::MutationStaleReason;
use std::path::Path;

const SOURCE: &str = "export function add(a: number, b: number) {\n  return a + b;\n}\n\nexport function isPositive(n: number) {\n  return n > 0;\n}\n";

fn mutants(source: &str) -> Vec<fallow_mutation::Mutant> {
    instrument(
        source,
        "src/math.ts",
        SourceKind::Ts,
        &MutationOptions::default(),
    )
    .unwrap()
    .mutants
}

fn find(source: &str, original: &str, replacement: &str) -> fallow_mutation::Mutant {
    mutants(source)
        .into_iter()
        .find(|mutant| mutant.original == original && mutant.replacement == replacement)
        .unwrap()
}

fn entry(
    mutant: &fallow_mutation::Mutant,
    function: &str,
    status: &str,
    covering: &[&str],
) -> serde_json::Value {
    serde_json::json!({
        "mutant_id": mutant.id.as_str(), "file": "src/math.ts", "line": mutant.line,
        "column": mutant.column, "span": [mutant.span.0, mutant.span.1],
        "operator": "x", "function": function, "status": status,
        "covering_tests": covering,
    })
}

fn report(mutants: &[serde_json::Value], completion: &str) -> SavedReport {
    let value = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "schema_version": "2",
        "completion": { "status": completion, "reasons": [] },
        "mutants": mutants,
        "files": [{
            "path": "src/math.ts",
            "source_sha256": sha256_hex(SOURCE.as_bytes()),
            "static_test_files": ["test/math.test.ts", "test/a.test.ts"],
        }],
    });
    serde_json::from_value(value).unwrap()
}

fn project(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/math.ts"), source).unwrap();
    dir
}

#[test]
fn only_survived_and_uncovered_mutants_become_tasks_in_source_order() {
    let plus = find(SOURCE, "+", "-");
    let greater = find(SOURCE, ">", ">=");
    let other = mutants(SOURCE)
        .into_iter()
        .find(|mutant| mutant.id != plus.id && mutant.id != greater.id)
        .unwrap();
    let report = report(
        &[
            entry(&greater, "isPositive", "no_coverage", &[]),
            entry(&other, "add", "killed", &["test/math.test.ts::adds"]),
            entry(
                &plus,
                "add",
                "survived",
                &["test/math.test.ts::adds", "test/math.test.ts::adds twice"],
            ),
        ],
        "complete",
    );
    let dir = project(SOURCE);

    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    assert_eq!(
        batch
            .tasks
            .iter()
            .map(|task| task.mutant_id.as_str())
            .collect::<Vec<_>>(),
        [plus.id.as_str(), greater.id.as_str()]
    );
    let first = &batch.tasks[0];
    assert_eq!(first.status, MutantStatus::Survived);
    assert_eq!(first.original_lines.as_deref(), Some("  return a + b;"));
    assert_eq!(first.mutated_lines.as_deref(), Some("  return a - b;"));
    assert_eq!(first.covering_test_files, ["test/math.test.ts"]);
    assert_eq!(batch.tasks[1].status, MutantStatus::NoCoverage);
    assert!(batch.tasks[1].covering_test_files.is_empty());
    assert_eq!(
        batch.summary,
        MutationTasksSummary {
            tasks: 2,
            survived: 1,
            no_coverage: 1,
            stale: 0
        }
    );
    assert_eq!(
        batch.report_completion,
        Some(fallow_output::MutationCompletionStatus::Complete)
    );
}

#[test]
fn a_changed_file_gives_stale_tasks_without_code() {
    let plus = find(SOURCE, "+", "-");
    let report = report(&[entry(&plus, "add", "survived", &[])], "complete");
    let dir = project(&SOURCE.replace("a + b", "b + a"));

    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    let task = &batch.tasks[0];
    assert_eq!(task.stale_reason, Some(MutationStaleReason::SourceChanged));
    assert_eq!(task.original_lines, None);
    assert_eq!(batch.summary.stale, 1);
    let text = render_text(&batch);
    assert!(
        text.contains("1 open (1 survived); 1 stale, without code"),
        "{text}"
    );
    assert!(
        text.contains("stale: src/math.ts changed after the run"),
        "{text}"
    );
}

#[test]
fn a_plan_document_and_an_escaping_path_are_refused() {
    let plan: SavedReport =
        serde_json::from_value(serde_json::json!({"kind": "mutation-plan", "mutants": []}))
            .unwrap();
    let error = tasks(&plan, Path::new("/"), &AuthoredDocument::new(), &|_, _| {
        None
    })
    .unwrap_err();
    assert!(error.message.contains("mutation plan"), "{}", error.message);

    let escaping: SavedReport = serde_json::from_value(serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [{"mutant_id": "m1", "file": "../x.ts", "line": 1, "column": 1,
                     "span": [0, 1], "operator": "x", "status": "survived"}],
    }))
    .unwrap();
    let error = tasks(
        &escaping,
        Path::new("/tmp"),
        &AuthoredDocument::new(),
        &|_, _| None,
    )
    .unwrap_err();
    assert!(
        error.message.contains("not inside the project root"),
        "{}",
        error.message
    );
}

#[test]
fn a_project_prefixed_test_id_maps_to_its_static_test_file() {
    let files = covering_test_files(
        &[
            "web::test/math.test.ts::adds".to_owned(),
            "test/other.test.ts::x".to_owned(),
            "api::test/api.test.ts::y".to_owned(),
            "no file here::x".to_owned(),
        ],
        &["test/math.test.ts".to_owned()],
    );
    assert_eq!(
        files,
        [
            "test/api.test.ts",
            "test/math.test.ts",
            "test/other.test.ts"
        ]
    );
}

#[test]
fn a_test_title_with_a_file_name_does_not_change_the_test_file() {
    let files = covering_test_files(
        &["test/z.test.ts::test/a.test.ts::case".to_owned()],
        &["test/a.test.ts".to_owned(), "test/z.test.ts".to_owned()],
    );
    assert_eq!(files, ["test/z.test.ts"]);
}

#[test]
fn covering_tests_rank_the_files_by_test_count_then_path() {
    let plus = find(SOURCE, "+", "-");
    let greater = find(SOURCE, ">", ">=");
    let mut ids = vec!["test/z.test.ts::only".to_owned()];
    for index in 0..5 {
        ids.push(format!("test/math.test.ts::case {index}"));
        ids.push(format!("web::test/a.test.ts::case {index}"));
    }
    ids.extend(["test/k.test.ts::one", "test/k.test.ts::two"].map(str::to_owned));
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let report = report(
        &[
            entry(&plus, "add", "survived", &ids),
            entry(&greater, "isPositive", "no_coverage", &[]),
        ],
        "complete",
    );
    let dir = project(SOURCE);

    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    let json = serde_json::to_value(&batch).unwrap();
    assert_eq!(
        json["tasks"][0]["covering_tests"],
        serde_json::json!([
            { "file": "test/a.test.ts", "tests": 5 },
            { "file": "test/math.test.ts", "tests": 5 },
            { "file": "test/k.test.ts", "tests": 2 },
            { "file": "test/z.test.ts", "tests": 1 },
        ])
    );
    assert_eq!(
        json["tasks"][0]["covering_test_files"],
        serde_json::json!([
            "test/a.test.ts",
            "test/k.test.ts",
            "test/math.test.ts",
            "test/z.test.ts"
        ])
    );
    assert!(json["tasks"][1].get("covering_tests").is_none());
    let text = render_text(&batch);
    assert!(
        text.contains(
            "tests: test/a.test.ts (5 tests), test/math.test.ts (5 tests), test/k.test.ts (2 tests), and 1 more file\n"
        ),
        "{text}"
    );
}

#[test]
fn the_text_batch_has_a_header_and_one_dedented_item_per_task() {
    let plus = find(SOURCE, "+", "-");
    let greater = find(SOURCE, ">", ">=");
    let report = report(
        &[
            entry(&plus, "add", "survived", &["test/math.test.ts::adds"]),
            entry(&greater, "isPositive", "no_coverage", &[]),
        ],
        "partial",
    );
    let dir = project(SOURCE);
    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    let text = render_text(&batch);

    assert_eq!(
        text,
        format!(
            "Mutation tasks: 2 open (1 survived, 1 without coverage)\n\
             \n\
             Each item is a small change to the code that made no test fail. Write tests that pass on the current code and fail on the changed code. One test can cover several items. Skip an item when no input can detect the change; a verdict document (`--verdicts`) can mark it as equivalent.\n\
             \n\
             The report is partial, so this list can miss a mutant that did not run.\n\
             \n\
             1. src/math.ts:2, function add (survived) [{plus}]\n   \
             current: return a + b;\n   \
             changed: return a - b;\n   \
             tests: test/math.test.ts (1 test)\n\
             \n\
             2. src/math.ts:6, function isPositive (no test reaches it) [{greater}]\n   \
             current: return n > 0;\n   \
             changed: return n >= 0;\n",
            plus = plus.id.as_str(),
            greater = greater.id.as_str(),
        )
    );
}

/// Markdown reads `\'` in plain text as `'`, so a copied command would have
/// an open quote.
#[test]
fn the_markdown_batch_fences_the_recheck_command() {
    let plus = find(SOURCE, "+", "-");
    let report = report(&[entry(&plus, "add", "survived", &[])], "complete");
    let dir = project(SOURCE);
    let mut batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    for (path, fence) in [
        (r"'it'\''s saved/report.json'", "```"),
        ("'a```b.json'", "````"),
    ] {
        let command = format!("fallow mutation --recheck --mutant m1 --report {path}");
        batch.tasks[0].recheck = Some(command.clone());
        let markdown = render_markdown(&batch);
        assert!(
            markdown.ends_with(&format!(
                "\n\n   recheck:\n\n   {fence}sh\n   {command}\n   {fence}\n"
            )),
            "{markdown}"
        );
    }
}

#[test]
fn the_markdown_batch_fences_the_code_longer_than_its_backticks() {
    let source = "export const quote = (a: number) => a > 1 && `x`;\n";
    let plus = find(source, ">", ">=");
    let value = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [{"mutant_id": plus.id.as_str(), "file": "src/math.ts", "line": 1,
                     "column": 1, "span": [plus.span.0, plus.span.1], "operator": "x",
                     "status": "survived"}],
        "files": [{"path": "src/math.ts", "source_sha256": sha256_hex(source.as_bytes())}],
    });
    let report: SavedReport = serde_json::from_value(value).unwrap();
    let dir = project(source);
    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    let markdown = render_markdown(&batch);

    assert!(
        markdown.starts_with("## Mutation tasks\n\n1 open (1 survived)\n"),
        "{markdown}"
    );
    let item = format!(
        "1. `src/math.ts:1` (survived) `{}`\n\n   ```text\n   current: export const quote = (a: number) => a > 1 && `x`;\n",
        plus.id.as_str()
    );
    assert!(markdown.contains(&item), "{markdown}");
    assert!(
        markdown.contains("changed: export const quote = (a: number) => a >= 1 && `x`;\n   ```\n"),
        "{markdown}"
    );
}

#[test]
fn an_empty_batch_says_so() {
    let batch = tasks(
        &report(&[], "complete"),
        Path::new("/"),
        &AuthoredDocument::new(),
        &|_, _| None,
    )
    .unwrap();
    assert_eq!(batch.summary.tasks, 0);
    assert_eq!(
        render_text(&batch),
        "No open mutation tasks: no mutant survived and each mutant has coverage.\n"
    );
}

#[test]
fn a_task_carries_the_equivalence_hint_of_its_survivor() {
    let plus = find(SOURCE, "+", "-");
    let greater = find(SOURCE, ">", ">=");
    let mut hinted = entry(&plus, "add", "survived", &["test/math.test.ts::add"]);
    hinted["equivalence_hint"] = serde_json::json!("type-non-nullish");
    let plain = entry(&greater, "isPositive", "survived", &[]);
    let dir = project(SOURCE);
    let output = tasks(
        &report(&[hinted, plain], "complete"),
        dir.path(),
        &AuthoredDocument::new(),
        &|_, _| None,
    )
    .unwrap();
    let hints: Vec<_> = output
        .tasks
        .iter()
        .map(|task| (task.mutant_id.as_str(), task.equivalence_hint))
        .collect();
    assert!(hints.contains(&(
        plus.id.as_str(),
        Some(fallow_output::MutantEquivalenceHint::TypeNonNullish)
    )));
    assert!(hints.contains(&(greater.id.as_str(), None)));
    let text = render_text(&output);
    assert_eq!(
        text.matches("hint: the type of the receiver").count(),
        1,
        "{text}"
    );
    let json = serde_json::to_value(&output).unwrap();
    let json_hints = json["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|task| task["equivalence_hint"] == "type-non-nullish")
        .count();
    assert_eq!(json_hints, 1, "{json}");
}

#[test]
fn a_witness_with_a_verdict_of_a_later_version_reads_as_absent() {
    let json = r#"{"kind":"mutation","mutants":[{"mutant_id":"m1","file":"src/a.ts","line":1,"column":0,"span":[0,1],"operator":"arithmetic-operator","status":"survived","witness":{"verdict":"a_later_verdict","inputs_checked":1}}],"files":[]}"#;
    let report =
        crate::mutation_inspect::parse_saved_report(json.as_bytes()).expect("the report reads");
    assert!(report.mutants[0].witness.is_none());
}

fn scoped_report(scope: Option<serde_json::Value>) -> SavedReport {
    let plus = find(SOURCE, "+", "-");
    let mut value = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "schema_version": "2",
        "completion": { "status": "complete", "reasons": [] },
        "mutants": [
            entry(&plus, "add", "survived", &[]),
            status_entry("src/b.ts", "b", "killed"),
            status_entry("src/a.ts", "a", "timeout"),
        ],
        "files": [
            { "path": "src/math.ts", "source_sha256": sha256_hex(SOURCE.as_bytes()) },
            { "path": "src/b.ts", "source_sha256": "00" },
            { "path": "src/a.ts", "source_sha256": "00" },
        ],
    });
    if let Some(scope) = scope {
        value["scope"] = scope;
    }
    serde_json::from_value(value).unwrap()
}

fn tasks_json(report: &SavedReport) -> serde_json::Value {
    let dir = project(SOURCE);
    let output = tasks(report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    fallow_output::serialize_mutation_tasks_json_output(output).unwrap()
}

#[test]
fn the_scope_lists_each_mutated_file_also_without_a_task() {
    let json = tasks_json(&scoped_report(Some(serde_json::json!({ "kind": "paths" }))));
    assert_eq!(
        json["scope"],
        serde_json::json!({
            "kind": "paths",
            "files": ["src/a.ts", "src/b.ts", "src/math.ts"],
        })
    );
}

#[test]
fn a_changed_scope_keeps_its_base_ref() {
    let json = tasks_json(&scoped_report(Some(
        serde_json::json!({ "kind": "changed", "base_ref": "origin/main" }),
    )));
    assert_eq!(json["scope"]["kind"], "changed");
    assert_eq!(json["scope"]["base_ref"], "origin/main");
    let all = tasks_json(&scoped_report(Some(serde_json::json!({ "kind": "all" }))));
    assert_eq!(all["scope"]["kind"], "all");
    assert!(all["scope"].get("base_ref").is_none());
}

#[test]
fn a_report_without_a_known_scope_gives_no_scope() {
    let json = tasks_json(&scoped_report(None));
    assert!(json.get("scope").is_none());
    let unknown = tasks_json(&scoped_report(Some(serde_json::json!({ "kind": "later" }))));
    assert!(unknown.get("scope").is_none());
}

fn status_entry(file: &str, id: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "mutant_id": id, "file": file, "line": 1, "column": 1, "span": [0, 1],
        "operator": "x", "status": status,
    })
}

#[test]
fn the_scope_lists_only_files_with_a_run_result() {
    let report: SavedReport = serde_json::from_value(serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "schema_version": "2",
        "completion": { "status": "partial", "reasons": ["mutant-limit"] },
        "scope": { "kind": "all" },
        "mutants": [
            status_entry("src/killed.ts", "a", "killed"),
            status_entry("src/pruned.ts", "b", "pruned"),
            status_entry("src/pending.ts", "c", "pending"),
            status_entry("src/changed-during-run.ts", "d", "no_coverage"),
        ],
        "files": [
            { "path": "src/killed.ts", "source_sha256": "00" },
            { "path": "src/pruned.ts", "source_sha256": "00" },
            { "path": "src/pending.ts", "source_sha256": "00" },
        ],
    }))
    .unwrap();
    let json = tasks_json(&report);
    assert_eq!(
        json["scope"]["files"],
        serde_json::json!(["src/changed-during-run.ts", "src/killed.ts"])
    );
    assert_eq!(json["tasks"][0]["file"], "src/changed-during-run.ts");
}

#[test]
fn tasks_of_a_narrow_report_say_that_a_test_can_already_detect_a_survivor() {
    let plus = find(SOURCE, "+", "-");
    let survivor = entry(&plus, "add", "survived", &["test/math.test.ts::adds"]);
    let dir = project(SOURCE);
    let wide = report(std::slice::from_ref(&survivor), "complete");
    let wide = tasks(&wide, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    assert_eq!(wide.retry_scope, None);
    assert!(!render_text(&wide).contains("--retry-scope"));

    let mut narrow = report(&[survivor], "complete");
    narrow.retry_scope = Some(fallow_output::MutationRetryScopeOutput::Covering);
    let narrow = tasks(&narrow, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    assert_eq!(
        narrow.retry_scope,
        Some(fallow_output::MutationRetryScopeOutput::Covering)
    );
    let note = "\nRetry scope: covering. Each survivor ran again with its first-run tests only, so a test that reads a value that an earlier test cached can still detect it. Run fallow mutation --recheck --retry-scope file before you write a test.\n";
    assert!(
        render_text(&narrow).contains(note),
        "{}",
        render_text(&narrow)
    );
    assert!(render_markdown(&narrow).contains(note));
}

#[test]
fn a_static_survivor_task_names_the_test_files_of_its_export() {
    let plus = find(SOURCE, "+", "-");
    let greater = find(SOURCE, ">", ">=");
    let mut survivor = entry(
        &plus,
        "add",
        "survived",
        &["test/a.test.ts::loads", "test/math.test.ts::adds"],
    );
    survivor["static_mutant"] = serde_json::json!(true);
    survivor["test_reach"] = serde_json::json!({
        "reach": "direct", "export_name": "add", "tests": ["test/math.test.ts"],
    });
    let mut unknown = entry(&greater, "isPositive", "survived", &["test/a.test.ts::x"]);
    unknown["test_reach"] = serde_json::json!({ "reach": "a-later-class" });
    let report = report(&[survivor, unknown], "complete");
    let dir = project(SOURCE);

    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();

    let reach = batch.tasks[0].test_reach.as_ref().unwrap();
    assert_eq!(reach.tests, ["test/math.test.ts"]);
    assert!(
        batch.tasks[1].test_reach.is_none(),
        "a reach class of a later version reads as absent"
    );
    let value = serde_json::to_value(&batch).unwrap();
    assert_eq!(
        value["tasks"][0]["test_reach"]["tests"],
        serde_json::json!(["test/math.test.ts"])
    );
    assert!(value["tasks"][1].get("test_reach").is_none());
    let text = render_text(&batch);
    assert!(
        text.contains("test files that name `add`: test/math.test.ts\n"),
        "{text}"
    );

    let mut many = batch.clone();
    if let Some(reach) = many.tasks[0].test_reach.as_mut() {
        reach.tests = (1..=12)
            .map(|index| format!("test/t{index:02}.test.ts"))
            .collect();
    }
    let text = render_text(&many);
    assert!(
        text.contains("test/t10.test.ts, +2 more\n") && !text.contains("t11"),
        "the text names at most ten files, and the JSON keeps the full list: {text}"
    );
    assert_eq!(
        serde_json::to_value(&many).unwrap()["tasks"][0]["test_reach"]["tests"]
            .as_array()
            .map(Vec::len),
        Some(12)
    );
}

#[test]
fn a_surviving_reverted_change_mutant_is_no_task() {
    let plus = find(SOURCE, "+", "-");
    let mut revert = entry(&plus, "add", "survived", &["test/math.test.ts::adds"]);
    revert["mutant_id"] = serde_json::json!("revert0000000000");
    revert["operator"] = serde_json::json!("reverted-change");
    let report = report(&[revert], "complete");
    let dir = project(SOURCE);
    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    assert!(batch.tasks.is_empty(), "{:?}", batch.tasks);
    assert_eq!(batch.summary.survived, 0);
}

fn authored_spec(replace: &str) -> fallow_mutation_runner::AuthoredMutantSpec {
    fallow_mutation_runner::AuthoredMutantSpec {
        id: "positive-zero".to_owned(),
        source: "src/math.ts".to_owned(),
        find: "n > 0".to_owned(),
        replace: replace.to_owned(),
        intent: "zero counts as positive".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    }
}

fn authored_report(status: &str) -> SavedReport {
    let start = u32::try_from(SOURCE.find("n > 0").unwrap()).unwrap();
    let value = serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [],
        "files": [],
        "authored": {
            "counts": { "total": 1, "detected": 0, "survived": 1, "does_not_apply": 0, "other": 0 },
            "mutants": [{
                "id": "positive-zero",
                "author": "reviewer",
                "intent": "zero counts as positive",
                "file": "src/math.ts",
                "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&authored_spec("n >= 0")),
                "source_sha256": sha256_hex(SOURCE.as_bytes()),
                "status": status,
                "result": {
                    "mutant_id": "00000000000000aa",
                    "line": 6,
                    "column": 9,
                    "span": [start, start + 5],
                    "function": "isPositive",
                    "covering_tests": ["test/math.test.ts::positive"],
                },
            }],
        },
    });
    serde_json::from_value(value).unwrap()
}

#[test]
fn an_authored_survivor_is_a_task_with_the_document_patch() {
    let dir = project(SOURCE);
    let document: AuthoredDocument =
        std::iter::once(("positive-zero".to_owned(), authored_spec("n >= 0"))).collect();

    let batch = tasks(
        &authored_report("survived"),
        dir.path(),
        &document,
        &|_, _| None,
    )
    .unwrap();

    assert_eq!(batch.tasks.len(), 1);
    let task = &batch.tasks[0];
    assert_eq!(task.mutant_id, "00000000000000aa");
    assert_eq!(task.operator, "authored");
    assert_eq!(task.status, MutantStatus::Survived);
    assert_eq!(task.original_lines.as_deref(), Some("  return n > 0;"));
    assert_eq!(task.mutated_lines.as_deref(), Some("  return n >= 0;"));
    assert_eq!(task.covering_test_files, ["test/math.test.ts"]);
    assert_eq!(task.authored.as_ref().unwrap().id, "positive-zero");
    assert_eq!(batch.summary.survived, 1);
    assert_eq!(batch.scope, None);
    let text = render_text(&batch);
    assert!(
        text.contains("authored `positive-zero` by reviewer: zero counts as positive"),
        "{text}"
    );
}

#[test]
fn an_authored_task_without_its_patch_has_no_code() {
    let dir = project(SOURCE);
    let report = authored_report("survived");

    let missing = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    assert_eq!(
        missing.tasks[0].stale_reason,
        Some(MutationStaleReason::PatchMissing)
    );
    assert!(render_text(&missing).contains("--mutants <file>"));
    let mut control = missing;
    control.tasks[0].authored.as_mut().unwrap().author = "a\nforged line".to_owned();
    assert!(render_text(&control).contains("by aforged line:"));

    let changed: AuthoredDocument =
        std::iter::once(("positive-zero".to_owned(), authored_spec("n >= 1"))).collect();
    let changed = tasks(&report, dir.path(), &changed, &|_, _| None).unwrap();
    assert_eq!(
        changed.tasks[0].stale_reason,
        Some(MutationStaleReason::PatchChanged)
    );
    assert_eq!(changed.tasks[0].mutated_lines, None);
}

#[test]
fn a_detected_authored_mutant_is_no_task() {
    let dir = project(SOURCE);
    let batch = tasks(
        &authored_report("killed"),
        dir.path(),
        &AuthoredDocument::new(),
        &|_, _| None,
    )
    .unwrap();
    assert!(batch.tasks.is_empty());
}

#[test]
fn behavioral_tasks_appear_before_string_literal_and_logger_tasks() {
    let source = "\
export function check(x: number, limit: number, logger: { debug: (m: string) => void }): string {
  logger.debug(\"checking limit\");
  const label = \"threshold\";
  return x <= limit ? label : \"over\";
}
";
    let all = mutants(source);
    let pick = |op: fallow_mutation::Operator, orig: &str| {
        all.iter()
            .find(|m| m.operator == op && m.original == orig)
            .unwrap()
    };
    let logger_string = pick(
        fallow_mutation::Operator::StringLiteral,
        "\"checking limit\"",
    );
    let regular_string = pick(fallow_mutation::Operator::StringLiteral, "\"threshold\"");
    let relational = pick(fallow_mutation::Operator::RelationalOperator, "<=");
    let build_report = |entries: [(&fallow_mutation::Mutant, Option<u32>); 3]| -> SavedReport {
        let items: Vec<serde_json::Value> = entries
            .into_iter()
            .map(|(m, rank)| {
                let mut item = serde_json::json!({
                    "mutant_id": m.id.as_str(),
                    "file": "src/math.ts",
                    "line": m.line,
                    "column": m.column,
                    "span": [m.span.0, m.span.1],
                    "operator": m.operator.as_str(),
                    "function": "check",
                    "status": "survived",
                    "covering_tests": ["test/math.test.ts::checks"],
                });
                if let Some(rank) = rank {
                    item["rank"] = serde_json::json!(rank);
                }
                item
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "kind": "mutation",
            "id_epoch": fallow_output::MUTATION_ID_EPOCH,
            "schema_version": "2",
            "completion": { "status": "complete", "reasons": [] },
            "mutants": items,
            "files": [{
                "path": "src/math.ts",
                "source_sha256": sha256_hex(source.as_bytes()),
                "static_test_files": ["test/math.test.ts"],
            }],
        }))
        .unwrap()
    };
    let dir = project(source);
    let expected = [
        relational.id.as_str(),
        regular_string.id.as_str(),
        logger_string.id.as_str(),
    ];

    for entries in [
        [
            (logger_string, Some(3)),
            (regular_string, Some(2)),
            (relational, Some(1)),
        ],
        [
            (logger_string, None),
            (regular_string, None),
            (relational, None),
        ],
    ] {
        let batch = tasks(
            &build_report(entries),
            dir.path(),
            &AuthoredDocument::new(),
            &|_, _| None,
        )
        .unwrap();
        let ids: Vec<&str> = batch.tasks.iter().map(|t| t.mutant_id.as_str()).collect();
        assert_eq!(ids, expected);
    }
}

#[test]
fn stale_tasks_preserve_saved_logger_classification_behind_regular_strings() {
    let report: SavedReport = serde_json::from_value(serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "schema_version": "2",
        "completion": { "status": "complete", "reasons": [] },
        "mutants": [
            {
                "mutant_id": "logger-removed",
                "file": "src/missing.ts",
                "line": 2,
                "column": 3,
                "span": [10, 35],
                "operator": "removed-call",
                "rank": 9,
                "in_logger_call": true,
                "status": "survived",
                "covering_tests": ["test/a.test.ts::t"]
            },
            {
                "mutant_id": "regular-string",
                "file": "src/missing.ts",
                "line": 3,
                "column": 15,
                "span": [40, 44],
                "operator": "string-literal",
                "rank": 7,
                "status": "survived",
                "covering_tests": ["test/a.test.ts::t"]
            },
            {
                "mutant_id": "relational",
                "file": "src/missing.ts",
                "line": 4,
                "column": 9,
                "span": [50, 52],
                "operator": "relational-operator",
                "rank": 4,
                "status": "survived",
                "covering_tests": ["test/a.test.ts::t"]
            }
        ],
        "files": [{ "path": "src/missing.ts", "source_sha256": "00" }]
    }))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let batch = tasks(&report, dir.path(), &AuthoredDocument::new(), &|_, _| None).unwrap();
    let ids: Vec<&str> = batch.tasks.iter().map(|t| t.mutant_id.as_str()).collect();
    assert_eq!(ids, ["relational", "regular-string", "logger-removed"]);
    assert_eq!(batch.summary.stale, 3);
}

fn overlay_and_356_report(
    source: &str,
    overlay_spec: &fallow_mutation_runner::AuthoredMutantSpec,
    switch_spec: &fallow_mutation_runner::AuthoredMutantSpec,
) -> SavedReport {
    let sha = sha256_hex(source.as_bytes());
    serde_json::from_value(serde_json::json!({
        "kind": "mutation",
        "id_epoch": fallow_output::MUTATION_ID_EPOCH,
        "mutants": [],
        "authored": {
            "counts": { "total": 2, "detected": 0, "survived": 2, "does_not_apply": 0, "other": 0 },
            "mutants": [
                {
                    "id": "limit-raised",
                    "author": "reviewer",
                    "intent": "the retry admits a fourth attempt",
                    "file": "src/math.ts",
                    "patch_sha256": fallow_mutation_runner::authored_patch_sha256(overlay_spec),
                    "source_sha256": sha,
                    "status": "survived",
                    "result": {
                        "mutant_id": "9c1f0a2b7d3e4f56",
                        "line": 1,
                        "column": 0,
                        "span": [0, 23],
                        "mode": "overlay",
                        "covering_tests": ["test/retry.test.ts::retries"]
                    }
                },
                {
                    "id": "positive-zero",
                    "author": "reviewer",
                    "intent": "zero counts as positive",
                    "file": "src/math.ts",
                    "patch_sha256": fallow_mutation_runner::authored_patch_sha256(switch_spec),
                    "source_sha256": sha,
                    "status": "survived",
                    "result": {
                        "mutant_id": "00000000000000aa",
                        "line": 3,
                        "column": 9,
                        "function": "isPositive",
                        "covering_tests": ["test/math.test.ts::positive"]
                    }
                }
            ]
        }
    }))
    .unwrap()
}

#[test]
fn an_overlay_authored_survivor_carries_mode_while_a_356_report_omits_it() {
    let source =
        "export const LIMIT = 3;\nexport function isPositive(n: number) {\n  return n > 0;\n}\n";
    let dir = project(source);
    let overlay_spec = fallow_mutation_runner::AuthoredMutantSpec {
        id: "limit-raised".to_owned(),
        source: "src/math.ts".to_owned(),
        find: "export const LIMIT = 3;".to_owned(),
        replace: "export const LIMIT = 4;".to_owned(),
        intent: "the retry admits a fourth attempt".to_owned(),
        author: "reviewer".to_owned(),
        source_sha256: None,
    };
    let switch_spec = authored_spec("n >= 0");
    let report = overlay_and_356_report(source, &overlay_spec, &switch_spec);
    let document: AuthoredDocument = [
        ("limit-raised".to_owned(), overlay_spec),
        ("positive-zero".to_owned(), switch_spec),
    ]
    .into_iter()
    .collect();

    let batch = tasks(&report, dir.path(), &document, &|_, _| None).unwrap();
    assert_eq!(batch.tasks.len(), 2);
    let overlay_task = batch
        .tasks
        .iter()
        .find(|task| task.mutant_id == "9c1f0a2b7d3e4f56")
        .unwrap();
    assert_eq!(
        overlay_task.authored.as_ref().unwrap().mode,
        Some(fallow_output::AuthoredMutantMode::Overlay)
    );
    assert_eq!(
        overlay_task.original_lines.as_deref(),
        Some("export const LIMIT = 3;")
    );
    assert_eq!(
        overlay_task.mutated_lines.as_deref(),
        Some("export const LIMIT = 4;")
    );
    assert_eq!(overlay_task.covering_test_files, ["test/retry.test.ts"]);

    let switch_task = batch
        .tasks
        .iter()
        .find(|task| task.mutant_id == "00000000000000aa")
        .unwrap();
    assert_eq!(switch_task.authored.as_ref().unwrap().mode, None);
    let serialized = serde_json::to_value(&batch).unwrap();
    assert_eq!(serialized["tasks"][0]["authored"]["mode"], "overlay");
    assert!(serialized["tasks"][1]["authored"].get("mode").is_none());

    let text = render_text(&batch);
    assert!(
        text.contains(
            "authored `limit-raised` by reviewer (whole file): the retry admits a fourth attempt"
        ),
        "{text}"
    );
    assert!(
        text.contains("authored `positive-zero` by reviewer: zero counts as positive"),
        "{text}"
    );
}
