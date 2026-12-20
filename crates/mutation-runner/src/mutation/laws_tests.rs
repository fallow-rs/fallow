use serde_json::{Value, json};

use super::*;

const FIRST: Fixed = Fixed {
    clock_ms: 1,
    seed: 1,
};
const SECOND: Fixed = Fixed {
    clock_ms: 2,
    seed: 2,
};
const CLOCKS: Clocks = Clocks {
    first: FIRST,
    confirmation: SECOND,
};

type CallFn = dyn FnMut(&str, &[Value], Option<&str>, Fixed) -> Observed;

/// A caller that answers each call with a closure.
struct Fake(Box<CallFn>);

impl Caller for Fake {
    fn call(
        &mut self,
        export: &str,
        args: &[Value],
        active: Option<&str>,
        fixed: Fixed,
    ) -> Observed {
        (self.0)(export, args, active, fixed)
    }
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

/// A contrast function that rounds only its second argument, as in the
/// defect of the colord accessibility plugin: the order of the pair
/// changes the result.
fn asymmetric(args: &[Value]) -> Observed {
    let (a, b) = (number(&args[0]), (number(&args[1]) * 10.0).round() / 10.0);
    Observed::Value(json!(
        ((a.max(b) + 0.05) / (a.min(b) + 0.05) * 100.0).floor() / 100.0
    ))
}

fn symmetric(args: &[Value]) -> Observed {
    let (a, b) = (number(&args[0]), number(&args[1]));
    Observed::Value(json!(
        ((a.max(b) + 0.05) / (a.min(b) + 0.05) * 100.0).floor() / 100.0
    ))
}

fn document(laws: &Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "schema_version": "1", "laws": laws })).expect("JSON")
}

fn symmetry_law() -> Value {
    json!({
        "id": "contrast-symmetry",
        "target": { "file": "./laws/contrast.ts", "export": "contrast" },
        "predicate": { "kind": "symmetry", "swap": [0, 1] },
        "cases": [
            { "id": "pair", "args": [0.12, 0.66] },
            { "id": "equal", "args": [0.5, 0.5] }
        ],
        "calibration": { "case": { "id": "black-white", "args": [0, 1] }, "wrong": 1 }
    })
}

fn law(value: &Value) -> Law {
    parse_laws(&document(&json!([value])))
        .expect("a valid document")
        .remove(0)
}

fn error_message(laws: &Value) -> String {
    parse_laws(&document(laws))
        .expect_err("an invalid document")
        .message
}

#[test]
fn a_document_gives_laws_and_cases_sorted_by_id_with_normal_paths() {
    let mut second = symmetry_law();
    second["id"] = json!("a-law");
    let laws = parse_laws(&document(&json!([symmetry_law(), second]))).expect("valid");
    assert_eq!(laws[0].id, "a-law");
    assert_eq!(laws[1].file, "laws/contrast.ts");
    let ids: Vec<&str> = laws[1].cases.iter().map(|case| case.id.as_str()).collect();
    assert_eq!(ids, ["equal", "pair"]);
    assert_eq!(laws[1].predicate, Predicate::Symmetry(0, 1));
    assert_eq!(laws[1].equality, MutationLawEquality::Exact);
}

#[test]
fn a_document_that_breaks_a_rule_is_refused() {
    assert!(error_message(&json!([])).contains("no laws"));
    assert!(
        error_message(&json!([symmetry_law(), symmetry_law()]))
            .contains("occurs more than one time")
    );
    let mut law = symmetry_law();
    law["predicate"]["swap"] = json!([1, 1]);
    assert!(error_message(&json!([law])).contains("must differ"));
    let mut law = symmetry_law();
    law["predicate"]["swap"] = json!([0, 2]);
    assert!(error_message(&json!([law])).contains("needs at least 3"));
    let mut law = symmetry_law();
    law["predicate"]["swap"] = json!([0, u32::MAX]);
    assert!(error_message(&json!([law])).contains("needs at least"));
    let mut law = symmetry_law();
    law["cases"][1]["id"] = json!("pair");
    assert!(error_message(&json!([law])).contains("case id `pair`"));
    let mut law = symmetry_law();
    law["equality"] = json!({ "kind": "absolute", "tolerance": -0.1 });
    assert!(error_message(&json!([law])).contains("tolerance"));
    let mut law = symmetry_law();
    law["target"]["file"] = json!("../outside.ts");
    assert!(error_message(&json!([law])).contains("inside the project root"));
    let mut law = symmetry_law();
    law["extra"] = json!(true);
    assert!(error_message(&json!([law])).contains("invalid"));
}

#[test]
fn a_challenge_id_that_two_laws_share_is_refused() {
    let entry = json!({
        "id": "swap", "source": "src/a.ts", "find": "a", "replace": "b",
        "intent": "breaks it", "author": "maintainer"
    });
    let mut first = symmetry_law();
    first["challenge"] = json!([entry]);
    let mut second = symmetry_law();
    second["id"] = json!("other");
    second["challenge"] = json!([entry]);
    assert!(error_message(&json!([first, second])).contains("challenge id `swap`"));
}

#[test]
fn an_asymmetric_function_violates_the_symmetry_law_and_a_symmetric_one_holds() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, args, _, _| asymmetric(args)));
    let case = &law.cases[1];
    let result = check_case_verdict(&law, case, &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Violated);
    assert_ne!(result.left, result.right);
    let mut caller = Fake(Box::new(|_, args, _, _| symmetric(args)));
    let result = check_case_verdict(&law, case, &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Holds);
    assert_eq!(result.left, None);
}

#[test]
fn a_violation_that_changes_with_the_clock_is_unstable() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, args, _, fixed| {
        Observed::Value(json!(
            number(&args[0]) + f64::from(u8::from(fixed == SECOND))
        ))
    }));
    let result = check_case_verdict(&law, &law.cases[1], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Unstable);
}

#[test]
fn a_call_error_or_unstable_calls_decide_the_case() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, _, _, _| Observed::Error("threw".to_owned())));
    let result = check_case_verdict(&law, &law.cases[0], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Error);
    assert_eq!(result.reason.as_deref(), Some("threw"));
    let mut caller = Fake(Box::new(|_, _, _, _| {
        Observed::Unstable("differ".to_owned())
    }));
    let result = check_case_verdict(&law, &law.cases[0], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Unstable);
}

#[test]
fn calibration_passes_on_a_known_case_and_a_rejected_wrong_value() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, args, _, _| symmetric(args)));
    let calibration = calibrate(&law, &mut caller, FIRST);
    assert_eq!(calibration.status, MutationLawCalibrationStatus::Passed);
    assert!(calibration.accepts_unchanged && calibration.rejects_wrong);
}

#[test]
fn calibration_fails_when_the_tolerance_accepts_the_wrong_value() {
    let mut value = symmetry_law();
    value["equality"] = json!({ "kind": "absolute", "tolerance": 100.0 });
    let law = law(&value);
    let mut caller = Fake(Box::new(|_, args, _, _| symmetric(args)));
    let calibration = calibrate(&law, &mut caller, FIRST);
    assert_eq!(calibration.status, MutationLawCalibrationStatus::Failed);
    assert!(calibration.accepts_unchanged);
    assert!(!calibration.rejects_wrong);
    assert!(
        calibration
            .reason
            .expect("a reason")
            .contains("wrong value")
    );
}

#[test]
fn calibration_fails_when_the_law_does_not_hold_on_the_calibration_case() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, args, _, _| Observed::Value(args[0].clone())));
    let calibration = calibrate(&law, &mut caller, FIRST);
    assert_eq!(calibration.status, MutationLawCalibrationStatus::Failed);
    assert!(!calibration.accepts_unchanged);
    let mut caller = Fake(Box::new(|_, _, _, _| {
        Observed::Error("no module".to_owned())
    }));
    let calibration = calibrate(&law, &mut caller, FIRST);
    assert_eq!(calibration.status, MutationLawCalibrationStatus::Failed);
    assert!(calibration.reason.expect("a reason").contains("no module"));
}

#[test]
fn an_absolute_tolerance_compares_numbers_only() {
    let close = MutationLawEquality::Absolute { tolerance: 0.01 };
    assert!(values_equal(close, &json!(4.5), &json!(4.495)));
    assert!(!values_equal(close, &json!(4.5), &json!(4.48)));
    assert!(!values_equal(close, &json!("4.5"), &json!("4.495")));
    assert!(values_equal(
        MutationLawEquality::Exact,
        &json!({"a": 1, "b": 2}),
        &json!({"b": 2, "a": 1})
    ));
    assert!(!values_equal(
        MutationLawEquality::Exact,
        &json!(4.5),
        &json!(4.495)
    ));
}

#[test]
fn round_trip_and_idempotent_feed_the_first_result_to_the_second_call() {
    let round_trip = law(&json!({
        "id": "round-trip",
        "target": { "file": "src/codec.ts", "export": "encode" },
        "predicate": { "kind": "round-trip", "inverse": "decode" },
        "cases": [{ "id": "text", "args": ["abc"] }],
        "calibration": { "case": { "id": "empty", "args": [""] }, "wrong": "x" }
    }));
    let mut caller = Fake(Box::new(|export, args, _, _| {
        match (export, args[0].as_str()) {
            ("encode", Some(text)) => Observed::Value(json!(format!("<{text}>"))),
            ("decode", Some(text)) => {
                Observed::Value(json!(text.trim_start_matches('<').trim_end_matches('>')))
            }
            _ => Observed::Error("unexpected call".to_owned()),
        }
    }));
    assert_eq!(
        evaluate(&round_trip, &round_trip.cases[0], &mut caller, None, FIRST),
        Evaluation::Pair {
            left: json!("abc"),
            right: json!("abc")
        }
    );
    let idempotent = law(&json!({
        "id": "idempotent",
        "target": { "file": "src/trim.ts", "export": "clamp" },
        "predicate": { "kind": "idempotent" },
        "cases": [{ "id": "high", "args": [12, 10] }],
        "calibration": { "case": { "id": "low", "args": [1, 10] }, "wrong": 2 }
    }));
    let mut caller = Fake(Box::new(|_, args, _, _| {
        Observed::Value(json!(number(&args[0]).min(number(&args[1])) + 1.0))
    }));
    assert_eq!(
        evaluate(&idempotent, &idempotent.cases[0], &mut caller, None, FIRST),
        Evaluation::Pair {
            left: json!(11),
            right: json!(11)
        }
    );
}

#[test]
fn a_challenge_mutant_is_caught_only_by_stable_values_that_break_the_law() {
    let law = law(&symmetry_law());
    let mut unchanged = Fake(Box::new(|_, args, _, _| symmetric(args)));
    let cases: Vec<MutationLawCaseResult> = law
        .cases
        .iter()
        .map(|case| check_case_verdict(&law, case, &mut unchanged, CLOCKS))
        .collect();
    let mut caller = Fake(Box::new(|_, args, active, _| match active {
        Some("breaks") => asymmetric(args),
        Some("throws") => Observed::Error("TypeError: boom".to_owned()),
        _ => symmetric(args),
    }));
    let caught = challenge_result(&law, ("swap", "breaks"), &cases, &mut caller, CLOCKS);
    assert_eq!(caught.status, MutationLawChallengeStatus::Caught);
    assert_eq!(caught.case.as_deref(), Some("pair"));
    let thrown = challenge_result(&law, ("throw", "throws"), &cases, &mut caller, CLOCKS);
    assert_eq!(thrown.status, MutationLawChallengeStatus::ErrorNotPredicate);
    let missed = challenge_result(&law, ("same", "same"), &cases, &mut caller, CLOCKS);
    assert_eq!(missed.status, MutationLawChallengeStatus::Missed);
    assert_eq!(missed.case, None);
}

#[test]
fn a_case_that_does_not_hold_on_the_unchanged_code_catches_no_mutant() {
    let law = law(&symmetry_law());
    let mut unchanged = Fake(Box::new(|_, args, _, _| asymmetric(args)));
    let cases: Vec<MutationLawCaseResult> = law
        .cases
        .iter()
        .map(|case| check_case_verdict(&law, case, &mut unchanged, CLOCKS))
        .collect();
    let mut caller = Fake(Box::new(|_, args, _, _| asymmetric(args)));
    let result = challenge_result(&law, ("swap", "breaks"), &cases, &mut caller, CLOCKS);
    assert_eq!(result.status, MutationLawChallengeStatus::Missed);
}

#[test]
fn numbers_compare_as_javascript_numbers_in_the_document_and_the_results() {
    let mut value = symmetry_law();
    value["predicate"] = json!({ "kind": "equals", "expected": 1.0 });
    value["calibration"]["wrong"] = json!(1.0);
    let law = law(&value);
    let mut caller = Fake(Box::new(|_, _, _, _| Observed::Value(json!(1))));
    let result = check_case_verdict(&law, &law.cases[0], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Holds);
    let calibration = calibrate(&law, &mut caller, FIRST);
    assert_eq!(calibration.status, MutationLawCalibrationStatus::Failed);
    assert!(!calibration.rejects_wrong);
    assert_eq!(
        normalize(&json!({ "b": [2.0, 0.5], "a": 1 })).to_string(),
        r#"{"a":1,"b":[2,0.5]}"#
    );
}

#[test]
fn a_violation_whose_repeat_throws_is_an_error() {
    let law = law(&symmetry_law());
    let mut caller = Fake(Box::new(|_, args, _, fixed| {
        if fixed == SECOND {
            Observed::Error("`ratio` threw: TypeError: boom".to_owned())
        } else {
            Observed::Value(args[0].clone())
        }
    }));
    let result = check_case_verdict(&law, &law.cases[1], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Error);
}

#[test]
fn a_set_in_another_item_order_repeats_the_violation_with_the_same_bytes() {
    let mut value = symmetry_law();
    value["predicate"] = json!({ "kind": "equals", "expected": null });
    let law = law(&value);
    let mut caller = Fake(Box::new(|_, _, _, fixed| {
        let values = if fixed == SECOND {
            json!([2, 1])
        } else {
            json!([1, 2])
        };
        Observed::Value(json!({ "values": values, "$replay": "set" }))
    }));
    let result = check_case_verdict(&law, &law.cases[0], &mut caller, CLOCKS);
    assert_eq!(result.verdict, MutationLawCaseVerdict::Violated);
    assert_eq!(
        result.right.expect("right").to_string(),
        r#"{"$replay":"set","values":[1,2]}"#
    );
}

#[test]
fn an_unknown_key_of_a_predicate_or_an_equality_without_fields_is_refused() {
    let mut value = symmetry_law();
    value["predicate"] = json!({ "kind": "idempotent", "typo": true });
    assert!(error_message(&json!([value])).contains("invalid"));
    let mut value = symmetry_law();
    value["equality"] = json!({ "kind": "exact", "tolerance": 12 });
    assert!(error_message(&json!([value])).contains("invalid"));
    let mut value = symmetry_law();
    value["predicate"] = json!({ "kind": "idempotent" });
    value["equality"] = json!({ "kind": "exact" });
    assert_eq!(law(&value).predicate, Predicate::Idempotent);
}

#[test]
fn an_argument_with_an_unknown_replay_tag_is_refused_before_any_call() {
    let mut value = symmetry_law();
    value["cases"][0]["args"] = json!([{ "$replay": "bad-tag" }, 1]);
    assert!(error_message(&json!([value])).contains("bad-tag"));
    let mut value = symmetry_law();
    value["calibration"]["case"]["args"] = json!([[{ "$replay": 3 }], 1]);
    assert!(error_message(&json!([value])).contains("no argument can hold"));
    let mut value = symmetry_law();
    value["cases"][0]["args"] =
        json!([{ "$replay": "undefined" }, { "$replay": "set", "values": [1] }]);
    assert_eq!(law(&value).cases.len(), 2);
}

#[test]
fn negative_zero_is_a_finite_number_for_an_absolute_tolerance() {
    let close = MutationLawEquality::Absolute { tolerance: 0.0 };
    let negative_zero = json!({ "$replay": "number", "value": "-0" });
    assert!(values_equal(close, &json!(0), &negative_zero));
    let not_a_number = json!({ "$replay": "number", "value": "NaN" });
    assert!(!values_equal(close, &json!(0), &not_a_number));
}

#[test]
fn an_absolute_tolerance_needs_a_numeric_wrong_value() {
    let mut value = symmetry_law();
    value["equality"] = json!({ "kind": "absolute", "tolerance": 1e12 });
    value["calibration"]["wrong"] = json!("x");
    assert!(error_message(&json!([value])).contains("must be a finite number"));
}
