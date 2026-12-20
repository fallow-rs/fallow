use std::fs;
use std::path::Path;

use fallow_engine::git_fixture::fixture_git as git;
use fallow_output::{
    SimilarCodeCandidate, SimilarCodeDomainOutcome, SimilarCodeReviewedCandidate,
    SimilarCodeRuntimeCheckStatus, SimilarCodeSimilarityBand, SimilarCodeVerdict,
    SimilarCodeVerdictMatch, SimilarCodeVerificationStatus,
};

use super::*;
use crate::mutation::protocol::{ReplayOutcome, ReplayResult, ReplaySide};
use crate::mutation::{MutationRunOptions, MutationRunScope, RecordArgsMode};
use fallow_engine::programmatic::similar_code::{output_location, raw_enrichment_availability};

fn stored(input_id: &str, shape: serde_json::Value) -> StoredInput {
    StoredInput {
        input_id: input_id.to_owned(),
        args: Some(vec![serde_json::json!(1)]),
        shape,
    }
}

#[test]
fn shared_inputs_keep_only_shapes_that_both_functions_received_in_input_id_order() {
    let number = serde_json::json!(["number"]);
    let text = serde_json::json!(["string"]);
    let left = [
        stored("c", number.clone()),
        stored("a", number.clone()),
        stored("x", text),
    ];
    let mut right = vec![stored("b", number.clone()), stored("a", number.clone())];
    right.push(StoredInput {
        args: None,
        ..stored("d", number)
    });

    let inputs = shared_inputs(&left, &right);

    let ids: Vec<&str> = inputs.iter().map(|input| input.input_id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
}

#[test]
fn shared_inputs_take_at_most_the_input_limit_of_each_function() {
    let shape = serde_json::json!(["number"]);
    let left: Vec<StoredInput> = (0..5)
        .map(|index| stored(&format!("l{index}"), shape.clone()))
        .collect();
    let right = [stored("r0", shape)];

    let inputs = shared_inputs(&left, &right);

    assert_eq!(inputs.len(), MAX_INPUTS_PER_FUNCTION + 1);
}

/// A `node:test` project with pairs of exported functions that tests call
/// with other inputs. `roundHalf` and `roundAway` differ for negative
/// halves, so the recorded input `-2.5` of `roundAway` shows a
/// contradiction.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    };
    write(
        "package.json",
        r#"{"name":"runtime-check","private":true,"type":"module","scripts":{"test":"node --test"}}"#,
    );
    write(".gitignore", ".fallow\n");
    write("src/sum-a.js", "export const sumArrow = (a, b) => a + b;\n");
    write(
        "src/sum-b.js",
        "export function sumLoop(x, y) {\n  let total = x;\n  total += y;\n  return total;\n}\n",
    );
    write(
        "src/round.js",
        "export function roundHalf(n) {\n  return Math.round(n);\n}\nexport function roundAway(n) {\n  return Math.sign(n) * Math.round(Math.abs(n));\n}\n",
    );
    write(
        "src/arity.js",
        "export const one = (a) => a;\nexport const two = (a, b) => a + b;\nexport const unused = (a) => a;\n",
    );
    write(
        "test/all.test.js",
        "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { sumArrow } from \"../src/sum-a.js\";\nimport { sumLoop } from \"../src/sum-b.js\";\nimport { roundHalf, roundAway } from \"../src/round.js\";\nimport { one, two } from \"../src/arity.js\";\ntest(\"calls\", () => {\n  sumArrow(1, 2);\n  sumLoop(4, 5);\n  roundHalf(2.4);\n  roundAway(-2.5);\n  one(1);\n  two(1, 2);\n  assert.ok(true);\n});\n",
    );
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);
    dir
}

fn location(root: &Path, path: &str, name: &str) -> SimilarCodeLocation {
    let source = fs::read_to_string(root.join(path)).expect("source");
    let function = fallow_engine::source::similar_code::extract(
        Path::new(path),
        &source,
        SimilarCodeExtractionLimits::default(),
    )
    .functions
    .into_iter()
    .find(|function| function.name == name)
    .unwrap_or_else(|| panic!("no function {name} in {path}"));
    output_location(&function)
}

fn claim(root: &Path, left: (&str, &str), right: (&str, &str)) -> SimilarCodeReviewedCandidate {
    let id = format!("sc_{}_{}", left.1, right.1);
    SimilarCodeReviewedCandidate {
        candidate: SimilarCodeCandidate {
            candidate_id: id.clone(),
            review_key: format!("scr_{id}"),
            left: location(root, left.0, left.1),
            right: location(root, right.0, right.1),
            similarity: 0.9,
            similarity_band: SimilarCodeSimilarityBand::High,
            verification_status: SimilarCodeVerificationStatus::Unverified,
            enrichment: raw_enrichment_availability(),
            actions: Vec::new(),
        },
        verdict: Some(SimilarCodeVerdict {
            candidate_id: id.clone(),
            review_key: format!("scr_{id}"),
            candidate_worthy: Some(true),
            behaviorally_equivalent: Some(true),
            refactor_safe: None,
            outcome: SimilarCodeDomainOutcome::SameResponsibility,
            rationale: "Both compute the same value.".to_owned(),
        }),
        verdict_match: SimilarCodeVerdictMatch::CandidateId,
        outcome: SimilarCodeDomainOutcome::SameResponsibility,
        runtime_check: None,
    }
}

fn node_available() -> bool {
    std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

#[test]
#[expect(
    clippy::print_stderr,
    reason = "a skipped end-to-end test says why it did not run"
)]
fn the_runtime_check_reports_a_contradiction_only_for_functions_that_disagree() {
    if !node_available() {
        eprintln!("skipped: the similar-code runtime check test needs `node` on PATH");
        return;
    }
    let project = project();
    let root = project.path();
    let analysis = AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        ..AnalysisOptions::default()
    };
    let report = crate::run_mutation(&MutationRunOptions {
        analysis: analysis.clone(),
        scope: MutationRunScope::All,
        concurrency: Some(1),
        record_args: RecordArgsMode::Values,
        ..MutationRunOptions::default()
    })
    .expect("a recording run");
    assert!(
        report
            .recording
            .as_ref()
            .is_some_and(|recording| recording.saved),
        "{:?}",
        report.recording
    );

    let claims = || {
        vec![
            claim(
                root,
                ("src/sum-a.js", "sumArrow"),
                ("src/sum-b.js", "sumLoop"),
            ),
            claim(
                root,
                ("src/round.js", "roundHalf"),
                ("src/round.js", "roundAway"),
            ),
            claim(root, ("src/arity.js", "one"), ("src/arity.js", "two")),
            claim(root, ("src/arity.js", "one"), ("src/arity.js", "unused")),
        ]
    };
    let mut first = claims();
    check_candidates(&mut first, &analysis);
    let checks: Vec<&SimilarCodeRuntimeCheck> = first
        .iter()
        .map(|reviewed| reviewed.runtime_check.as_ref().expect("a check"))
        .collect();

    assert_eq!(
        checks[0].status,
        SimilarCodeRuntimeCheckStatus::NoContradictionFound,
        "{:?}",
        checks[0]
    );
    assert_eq!(checks[0].inputs_checked, 2);

    let round = checks[1];
    assert_eq!(
        round.status,
        SimilarCodeRuntimeCheckStatus::Contradicted,
        "{round:?}"
    );
    assert_eq!(
        round.left.as_ref().map(|side| side.text.as_str()),
        Some("-2")
    );
    assert_eq!(
        round.right.as_ref().map(|side| side.text.as_str()),
        Some("-3")
    );
    let input_id = round.input_id.as_deref().expect("an input id");
    assert_eq!(
        input_id,
        recorded_args::input_id(&[serde_json::json!(-2.5)])
    );

    assert_eq!(checks[2].status, SimilarCodeRuntimeCheckStatus::NotChecked);
    assert_eq!(
        checks[2].reason.as_deref(),
        Some("`one` takes 1 parameter and `two` takes 2 parameters")
    );
    assert_eq!(checks[3].status, SimilarCodeRuntimeCheckStatus::NotChecked);
    assert!(
        checks[3]
            .reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with("no recorded input of `unused`")),
        "{:?}",
        checks[3]
    );

    let mut second = claims();
    second.reverse();
    check_candidates(&mut second, &analysis);
    second.reverse();
    let json = |candidates: &[SimilarCodeReviewedCandidate]| {
        serde_json::to_string(candidates).expect("json")
    };
    assert_eq!(json(&first), json(&second));
}

/// A companion that answers each replay request with the result of `answer`
/// for the export and the seed of the request, and counts the requests.
struct FakeLink<F> {
    answer: F,
    requests: std::sync::Arc<std::sync::Mutex<Vec<(String, i64)>>>,
}

/// The answer of a fake companion to one replay request.
enum Answer {
    /// Each call returns this value.
    Value(serde_json::Value),
    /// Each call throws because the module did not load.
    LoadFailed,
    /// The request reaches its wall limit.
    WallTimeout,
}

impl<F: FnMut(&str, i64) -> Answer + Send> CompanionLink for FakeLink<F> {
    fn request(&mut self, request: &Request, _: Duration) -> Result<Response, LinkFault> {
        let Request::Replay(replay) = request else {
            return Err(LinkFault::Io("not a replay".to_owned()));
        };
        self.requests
            .lock()
            .map_err(|_| LinkFault::Io("a poisoned request log".to_owned()))?
            .push((replay.export.clone(), replay.seed));
        let (outcome, value, load_failed) = match (self.answer)(&replay.export, replay.seed) {
            Answer::Value(value) => (ReplayOutcome::Returned, value, false),
            Answer::LoadFailed => (
                ReplayOutcome::Threw,
                serde_json::json!({"$replay": "error", "name": "Error", "message": "gone"}),
                true,
            ),
            Answer::WallTimeout => return Err(LinkFault::Timeout),
        };
        let calls = (1..=replay.calls)
            .flat_map(|index| [(ReplaySide::Original, index), (ReplaySide::Mutant, index)])
            .map(|(side, index)| ReplayCall {
                side,
                index,
                outcome,
                value: value.clone(),
                text: value.to_string(),
                load_failed,
            })
            .collect();
        Ok(Response::Replay(ReplayResult {
            calls,
            duration_ms: 0,
        }))
    }

    fn shutdown(&mut self) {}
}

type Requests = std::sync::Arc<std::sync::Mutex<Vec<(String, i64)>>>;

fn fake(
    answer: impl FnMut(&str, i64) -> Answer + Send + 'static,
) -> (Box<dyn CompanionLink>, Requests) {
    let requests = Requests::default();
    let link = FakeLink {
        answer,
        requests: std::sync::Arc::clone(&requests),
    };
    (Box::new(link), requests)
}

fn fake_side(export: &str) -> Side {
    Side {
        file: format!("src/{export}.js"),
        source: String::new(),
        export: export.to_owned(),
        param_count: 1,
        inputs: Vec::new(),
    }
}

fn fake_pair() -> Pair {
    Pair {
        left: fake_side("left"),
        right: fake_side("right"),
        inputs: vec![stored("a", serde_json::json!(["number"]))],
    }
}

#[test]
fn a_module_that_does_not_load_is_not_checked_and_never_contradicted() {
    let (mut link, _) = fake(|export, _| {
        if export == "left" {
            Answer::LoadFailed
        } else {
            Answer::Value(serde_json::json!(3))
        }
    });

    let check = run_pair(&mut link, &fake_pair());

    assert_eq!(
        check.status,
        SimilarCodeRuntimeCheckStatus::NotChecked,
        "{check:?}"
    );
    assert!(
        check
            .reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with("`left` did not run: its module did not load")),
        "{check:?}"
    );
}

#[test]
fn a_wall_timeout_of_the_left_function_ends_the_check_before_the_right_call() {
    let (mut link, requests) = fake(|export, _| {
        if export == "left" {
            Answer::WallTimeout
        } else {
            Answer::Value(serde_json::json!(3))
        }
    });

    let check = run_pair(&mut link, &fake_pair());

    assert_eq!(
        check.status,
        SimilarCodeRuntimeCheckStatus::Timeout,
        "{check:?}"
    );
    let exports: Vec<String> = requests
        .lock()
        .expect("requests")
        .iter()
        .map(|(export, _)| export.clone())
        .collect();
    assert_eq!(exports, ["left"]);
}

#[test]
fn a_result_that_changes_with_the_seed_is_unstable_and_not_a_contradiction() {
    // The right module drew one value of `Math.random` at load, so its
    // function gets the next value of the same seed.
    let (mut link, _) = fake(|export, seed| {
        let offset = i64::from(export == "right");
        Answer::Value(serde_json::json!(seed * 10 + offset))
    });

    let check = run_pair(&mut link, &fake_pair());

    assert_eq!(
        check.status,
        SimilarCodeRuntimeCheckStatus::Unstable,
        "{check:?}"
    );
    assert_eq!(check.input_id.as_deref(), Some("a"));
}

#[test]
fn a_difference_that_a_second_clock_and_seed_repeat_is_a_contradiction() {
    let (mut link, requests) =
        fake(|export, _| Answer::Value(serde_json::json!(if export == "left" { -2 } else { -3 })));

    let check = run_pair(&mut link, &fake_pair());

    assert_eq!(
        check.status,
        SimilarCodeRuntimeCheckStatus::Contradicted,
        "{check:?}"
    );
    assert_eq!(
        check.left.as_ref().map(|side| side.text.as_str()),
        Some("-2")
    );
    assert_eq!(
        check.right.as_ref().map(|side| side.text.as_str()),
        Some("-3")
    );
    let seeds: Vec<i64> = requests
        .lock()
        .expect("requests")
        .iter()
        .map(|(_, seed)| *seed)
        .collect();
    assert_eq!(
        seeds,
        [FIRST.seed, FIRST.seed, CONFIRMATION.seed, CONFIRMATION.seed]
    );
}

#[test]
fn a_runner_that_cannot_run_leaves_each_claim_not_checked() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    fs::write(root.join("a.js"), "export const one = (a) => a;\n").expect("write");
    let analysis = AnalysisOptions {
        root: Some(root.join("missing")),
        ..AnalysisOptions::default()
    };
    let mut candidates = vec![claim(root, ("a.js", "one"), ("a.js", "one"))];

    check_candidates(&mut candidates, &analysis);

    let check = candidates[0].runtime_check.as_ref().expect("a check");
    assert_eq!(check.status, SimilarCodeRuntimeCheckStatus::NotChecked);
    assert!(
        check
            .reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with("the test runner cannot run")),
        "{check:?}"
    );
}
