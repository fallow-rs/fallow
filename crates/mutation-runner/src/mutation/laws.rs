//! Adopted laws (`fallow mutation laws`).
//!
//! A law document names, for each law, an exported function, a predicate
//! over its results, the cases to check, a calibration and the authored
//! mutants that the law must catch. The project adopts the law, so the law
//! is the authority. Fallow decides only what the calls show: whether the
//! predicate accepts the two values of each case. It reports a case only
//! after the calibration shows that the law holds on a known case and
//! rejects a fixed wrong value.

use fallow_output::{
    MutationLawCalibrationResult, MutationLawCalibrationStatus, MutationLawCase,
    MutationLawCaseResult, MutationLawCaseVerdict, MutationLawChallengeResult,
    MutationLawChallengeStatus, MutationLawEquality, MutationLawInput, MutationLawPredicate,
    MutationLawPredicateKind, MutationLawsInput,
};
use rustc_hash::FxHashSet;
use serde::Deserialize;

use super::authored::{AuthoredMutantSpec, normalize_source, validate_authored_mutants};
use super::replay::canonical;
use crate::ProgrammaticError;

/// The largest law document that a run reads.
pub const MAX_LAWS_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// The clock and the seed of the calls of one observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixed {
    pub clock_ms: i64,
    pub seed: i64,
}

/// The clock and the seed of the first observation of a case, and of the
/// repeat that confirms a violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    pub first: Fixed,
    pub confirmation: Fixed,
}

/// The predicate of a checked law.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Predicate {
    Equals(serde_json::Value),
    Symmetry(usize, usize),
    RoundTrip(String),
    Idempotent,
}

impl Predicate {
    pub const fn kind(&self) -> MutationLawPredicateKind {
        match self {
            Self::Equals(_) => MutationLawPredicateKind::Equals,
            Self::Symmetry(..) => MutationLawPredicateKind::Symmetry,
            Self::RoundTrip(_) => MutationLawPredicateKind::RoundTrip,
            Self::Idempotent => MutationLawPredicateKind::Idempotent,
        }
    }
}

/// A law of a checked document, with root-relative paths in forward
/// slashes, the cases sorted by id and the challenge sorted by id.
#[derive(Debug, Clone, PartialEq)]
pub struct Law {
    pub id: String,
    pub file: String,
    pub export: String,
    pub predicate: Predicate,
    pub equality: MutationLawEquality,
    pub cases: Vec<MutationLawCase>,
    pub calibration: MutationLawCase,
    pub wrong: serde_json::Value,
    pub challenge: Vec<AuthoredMutantSpec>,
}

pub fn laws_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_LAWS_INVALID")
        .with_context("mutation.laws")
}

/// The tags of the replay encoding that an argument can hold.
const ARGUMENT_TAGS: [&str; 9] = [
    "undefined",
    "number",
    "bigint",
    "date",
    "regexp",
    "map",
    "set",
    "bytes",
    "object",
];

/// The first `$replay` tag in `value` that no argument can hold.
fn invalid_argument_tag(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Array(items) => items.iter().find_map(invalid_argument_tag),
        serde_json::Value::Object(map) => {
            if let Some(tag) = map.get("$replay") {
                let known = tag.as_str().is_some_and(|tag| ARGUMENT_TAGS.contains(&tag));
                if !known {
                    return Some(tag.to_string());
                }
            }
            map.values().find_map(invalid_argument_tag)
        }
        _ => None,
    }
}

/// `value` with each number as the number that JavaScript reads (`1.0`
/// and `1` are one value), the keys of each object in sorted order, and
/// the items of each `$replay` set and the entries of each `$replay` map in
/// canonical order. Two values that compare equal give the same bytes.
pub fn normalize(value: &serde_json::Value) -> serde_json::Value {
    fn js_numbers(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Number(number) => {
                let Some(float) = number.as_f64() else {
                    return value.clone();
                };
                // 2^53: above it, an integer has no exact f64 neighbor.
                if float.fract() == 0.0 && float.abs() < 9_007_199_254_740_992.0 {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "the value is an integer below 2^53"
                    )]
                    let integer = float as i64;
                    serde_json::Value::from(integer)
                } else {
                    serde_json::Number::from_f64(float)
                        .map_or_else(|| value.clone(), serde_json::Value::Number)
                }
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(js_numbers).collect())
            }
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), js_numbers(item)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let numbers = js_numbers(value);
    serde_json::from_str(&canonical(&numbers)).unwrap_or(numbers)
}

fn normalize_case(case: MutationLawCase) -> MutationLawCase {
    MutationLawCase {
        args: case.args.iter().map(normalize).collect(),
        id: case.id,
    }
}

fn check_case(
    law: &str,
    case: &MutationLawCase,
    predicate: &Predicate,
) -> Result<(), ProgrammaticError> {
    if case.id.trim().is_empty() {
        return Err(laws_error(format!("law `{law}`: a case has an empty `id`")));
    }
    if let Some(tag) = case.args.iter().find_map(invalid_argument_tag) {
        return Err(laws_error(format!(
            "law `{law}`: case `{}` holds the `$replay` tag {tag}, which no argument can hold",
            case.id
        )));
    }
    let needed = match predicate {
        Predicate::Equals(_) => 0,
        Predicate::Symmetry(first, second) => first.max(second).saturating_add(1),
        Predicate::RoundTrip(_) | Predicate::Idempotent => 1,
    };
    if case.args.len() < needed {
        return Err(laws_error(format!(
            "law `{law}`: case `{}` has {} arguments, and the predicate needs at least {needed}",
            case.id,
            case.args.len()
        )));
    }
    Ok(())
}

fn check_predicate(
    law: &str,
    predicate: MutationLawPredicate,
) -> Result<Predicate, ProgrammaticError> {
    Ok(match predicate {
        MutationLawPredicate::Equals { expected } => Predicate::Equals(normalize(&expected)),
        MutationLawPredicate::Symmetry {
            swap: [first, second],
        } => {
            if first == second {
                return Err(laws_error(format!(
                    "law `{law}`: the two `swap` positions must differ"
                )));
            }
            let index = |value: u32| usize::try_from(value).unwrap_or(usize::MAX);
            Predicate::Symmetry(index(first), index(second))
        }
        MutationLawPredicate::RoundTrip { inverse } => {
            if inverse.trim().is_empty() {
                return Err(laws_error(format!("law `{law}`: `inverse` is empty")));
            }
            Predicate::RoundTrip(inverse)
        }
        MutationLawPredicate::Idempotent => Predicate::Idempotent,
    })
}

fn check_law(input: MutationLawInput) -> Result<Law, ProgrammaticError> {
    let id = input.id;
    if id.trim().is_empty() {
        return Err(laws_error("a law has an empty `id`"));
    }
    if input.target.export.trim().is_empty() {
        return Err(laws_error(format!("law `{id}`: `target.export` is empty")));
    }
    let file = normalize_source(&input.target.file).ok_or_else(|| {
        laws_error(format!(
            "law `{id}`: `target.file` must be a path inside the project root, got `{}`",
            input.target.file
        ))
    })?;
    if let MutationLawEquality::Absolute { tolerance } = input.equality {
        if !(tolerance.is_finite() && tolerance >= 0.0) {
            return Err(laws_error(format!(
                "law `{id}`: `equality.tolerance` must be a finite number of at least 0"
            )));
        }
        // A wrong value of another type is rejected by any tolerance, so it
        // shows nothing about the tolerance.
        if finite_number(&input.calibration.wrong).is_none() {
            return Err(laws_error(format!(
                "law `{id}`: with `absolute` equality, `calibration.wrong` must be a finite number"
            )));
        }
    }
    let predicate = check_predicate(&id, input.predicate)?;
    if input.cases.is_empty() {
        return Err(laws_error(format!("law `{id}` has no cases")));
    }
    let mut seen = FxHashSet::default();
    for case in &input.cases {
        check_case(&id, case, &predicate)?;
        if !seen.insert(case.id.as_str()) {
            return Err(laws_error(format!(
                "law `{id}`: the case id `{}` occurs more than one time",
                case.id
            )));
        }
    }
    check_case(&id, &input.calibration.case, &predicate)?;
    let mut cases: Vec<MutationLawCase> = input.cases.into_iter().map(normalize_case).collect();
    cases.sort_by(|left, right| left.id.cmp(&right.id));
    let mut challenge: Vec<AuthoredMutantSpec> = input
        .challenge
        .into_iter()
        .map(|entry| AuthoredMutantSpec {
            id: entry.id,
            source: entry.source,
            find: entry.find,
            replace: entry.replace,
            intent: entry.intent,
            author: entry.author,
            source_sha256: None,
        })
        .collect();
    validate_authored_mutants(&mut challenge)
        .map_err(|error| laws_error(format!("law `{id}`: {}", error.message)))?;
    Ok(Law {
        file,
        export: input.target.export,
        predicate,
        equality: input.equality,
        cases,
        calibration: normalize_case(input.calibration.case),
        wrong: normalize(&input.calibration.wrong),
        challenge,
        id,
    })
}

/// Refuses a key next to `kind` in a predicate or an equality whose kind
/// has no fields. Serde ignores such a key for a unit variant of a tagged
/// enum, also with `deny_unknown_fields`, so a typo would pass.
fn check_unit_kinds(raw: &serde_json::Value) -> Result<(), ProgrammaticError> {
    let laws = raw
        .get("laws")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    for law in laws {
        for (field, kind) in [("predicate", "idempotent"), ("equality", "exact")] {
            let Some(object) = law.get(field).and_then(serde_json::Value::as_object) else {
                continue;
            };
            if object.get("kind").and_then(serde_json::Value::as_str) != Some(kind) {
                continue;
            }
            if let Some(key) = object.keys().find(|key| key.as_str() != "kind") {
                return Err(laws_error(format!(
                    "the law document is invalid: `{field}` of kind `{kind}` has the unknown field `{key}`"
                )));
            }
        }
    }
    Ok(())
}

/// Parses and checks a law document. The laws come back sorted by id, so
/// the order of the document does not change the report.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_LAWS_INVALID` (exit 2) for a document that is
/// too large, is not valid JSON of the schema, has no law, repeats a law,
/// case or challenge id, or has a field that breaks a rule.
pub fn parse_laws(bytes: &[u8]) -> Result<Vec<Law>, ProgrammaticError> {
    if bytes.len() > MAX_LAWS_INPUT_BYTES {
        return Err(laws_error(format!(
            "the law document is larger than {MAX_LAWS_INPUT_BYTES} bytes"
        )));
    }
    let raw: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| laws_error(format!("the law document is invalid: {error}")))?;
    check_unit_kinds(&raw)?;
    let document: MutationLawsInput = Deserialize::deserialize(&raw)
        .map_err(|error| laws_error(format!("the law document is invalid: {error}")))?;
    if document.laws.is_empty() {
        return Err(laws_error("the law document has no laws"));
    }
    let mut seen = FxHashSet::default();
    let mut challenge_ids = FxHashSet::default();
    let mut laws = Vec::with_capacity(document.laws.len());
    for input in document.laws {
        if !seen.insert(input.id.clone()) {
            return Err(laws_error(format!(
                "the law id `{}` occurs more than one time",
                input.id
            )));
        }
        let law = check_law(input)?;
        for entry in &law.challenge {
            if !challenge_ids.insert(entry.id.clone()) {
                return Err(laws_error(format!(
                    "the challenge id `{}` occurs more than one time",
                    entry.id
                )));
            }
        }
        laws.push(law);
    }
    laws.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(laws)
}

/// The result of the calls of one export with one set of arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    /// Each call returned this value, in the replay encoding.
    Value(serde_json::Value),
    /// A call threw, timed out or did not run. The text says why.
    Error(String),
    /// The calls gave different results.
    Unstable(String),
}

/// Calls an export of the module of a law.
pub trait Caller {
    /// Calls `export` with `args` on the unchanged code (`active` is
    /// `None`) or on the mutant `active`.
    fn call(
        &mut self,
        export: &str,
        args: &[serde_json::Value],
        active: Option<&str>,
        fixed: Fixed,
    ) -> Observed;
}

/// The two values of one case, or why the case gives none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evaluation {
    Pair {
        left: serde_json::Value,
        right: serde_json::Value,
    },
    Error(String),
    Unstable(String),
}

/// Why an observation gave no value.
enum Unobserved {
    Error(String),
    Unstable(String),
}

fn observed(result: Observed) -> Result<serde_json::Value, Unobserved> {
    match result {
        Observed::Value(value) => Ok(normalize(&value)),
        Observed::Error(reason) => Err(Unobserved::Error(reason)),
        Observed::Unstable(reason) => Err(Unobserved::Unstable(reason)),
    }
}

fn evaluate_pair(
    law: &Law,
    case: &MutationLawCase,
    caller: &mut dyn Caller,
    active: Option<&str>,
    fixed: Fixed,
) -> Result<(serde_json::Value, serde_json::Value), Unobserved> {
    let export = law.export.as_str();
    let mut call = |export: &str, args: &[serde_json::Value]| {
        observed(caller.call(export, args, active, fixed))
    };
    match &law.predicate {
        Predicate::Equals(expected) => Ok((expected.clone(), call(export, &case.args)?)),
        Predicate::Symmetry(first, second) => {
            let left = call(export, &case.args)?;
            let mut swapped = case.args.clone();
            swapped.swap(*first, *second);
            Ok((left, call(export, &swapped)?))
        }
        Predicate::RoundTrip(inverse) => {
            let value = call(export, &case.args)?;
            let right = call(inverse, &[value])?;
            Ok((case.args[0].clone(), right))
        }
        Predicate::Idempotent => {
            let left = call(export, &case.args)?;
            let mut args = case.args.clone();
            args[0] = left.clone();
            Ok((left, call(export, &args)?))
        }
    }
}

/// The two values of `case`. The calls run on the unchanged code, or on the
/// mutant `active`.
pub fn evaluate(
    law: &Law,
    case: &MutationLawCase,
    caller: &mut dyn Caller,
    active: Option<&str>,
    fixed: Fixed,
) -> Evaluation {
    match evaluate_pair(law, case, caller, active, fixed) {
        Ok((left, right)) => Evaluation::Pair { left, right },
        Err(Unobserved::Error(reason)) => Evaluation::Error(reason),
        Err(Unobserved::Unstable(reason)) => Evaluation::Unstable(reason),
    }
}

/// The finite number of `value`: a JSON number, or the `$replay` number
/// tag of `-0`. `None` for each other value, also `NaN` and the infinities.
fn finite_number(value: &serde_json::Value) -> Option<f64> {
    let number = match value {
        serde_json::Value::Number(number) => number.as_f64(),
        serde_json::Value::Object(map)
            if map.get("$replay").and_then(serde_json::Value::as_str) == Some("number") =>
        {
            map.get("value")
                .and_then(serde_json::Value::as_str)
                .and_then(|text| text.parse::<f64>().ok())
        }
        _ => None,
    }?;
    number.is_finite().then_some(number)
}

/// True when the predicate accepts `left` and `right` under `equality`.
pub fn values_equal(
    equality: MutationLawEquality,
    left: &serde_json::Value,
    right: &serde_json::Value,
) -> bool {
    if let MutationLawEquality::Absolute { tolerance } = equality
        && let (Some(left), Some(right)) = (finite_number(left), finite_number(right))
    {
        return (left - right).abs() <= tolerance;
    }
    canonical(left) == canonical(right)
}

/// Runs the calibration of `law` on the unchanged code.
pub fn calibrate(law: &Law, caller: &mut dyn Caller, fixed: Fixed) -> MutationLawCalibrationResult {
    let failed = |accepts_unchanged: bool, rejects_wrong: bool, reason: String| {
        MutationLawCalibrationResult {
            status: MutationLawCalibrationStatus::Failed,
            accepts_unchanged,
            rejects_wrong,
            reason: Some(reason),
        }
    };
    let (left, right) = match evaluate(law, &law.calibration, caller, None, fixed) {
        Evaluation::Pair { left, right } => (left, right),
        Evaluation::Error(reason) | Evaluation::Unstable(reason) => {
            return failed(
                false,
                false,
                format!("the calibration case gave no values: {reason}"),
            );
        }
    };
    let accepts_unchanged = values_equal(law.equality, &left, &right);
    let rejects_wrong = !values_equal(law.equality, &left, &law.wrong);
    let reason = match (accepts_unchanged, rejects_wrong) {
        (true, true) => {
            return MutationLawCalibrationResult {
                status: MutationLawCalibrationStatus::Passed,
                accepts_unchanged,
                rejects_wrong,
                reason: None,
            };
        }
        (false, _) => format!(
            "the law does not hold on the calibration case: {} and {}",
            canonical(&left),
            canonical(&right)
        ),
        (true, false) => format!(
            "the law accepts the wrong value {} in place of {}",
            canonical(&law.wrong),
            canonical(&right)
        ),
    };
    failed(accepts_unchanged, rejects_wrong, reason)
}

/// The verdict of one case on the unchanged code. A violation counts only
/// when the calls with the `confirmation` clock and seed give the same two
/// values again.
pub fn check_case_verdict(
    law: &Law,
    case: &MutationLawCase,
    caller: &mut dyn Caller,
    clocks: Clocks,
) -> MutationLawCaseResult {
    let result = |verdict, reason: Option<String>| MutationLawCaseResult {
        id: case.id.clone(),
        verdict,
        left: None,
        right: None,
        reason,
    };
    let (left, right) = match evaluate(law, case, caller, None, clocks.first) {
        Evaluation::Pair { left, right } => (left, right),
        Evaluation::Error(reason) => return result(MutationLawCaseVerdict::Error, Some(reason)),
        Evaluation::Unstable(reason) => {
            return result(MutationLawCaseVerdict::Unstable, Some(reason));
        }
    };
    if values_equal(law.equality, &left, &right) {
        return result(MutationLawCaseVerdict::Holds, None);
    }
    match evaluate(law, case, caller, None, clocks.confirmation) {
        Evaluation::Pair {
            left: repeated_left,
            right: repeated_right,
        } if repeated_left == left && repeated_right == right => {}
        Evaluation::Error(reason) => return result(MutationLawCaseVerdict::Error, Some(reason)),
        _ => {
            return result(
                MutationLawCaseVerdict::Unstable,
                Some("the violation did not repeat with another fixed clock and seed".to_owned()),
            );
        }
    }
    MutationLawCaseResult {
        left: Some(left),
        right: Some(right),
        ..result(MutationLawCaseVerdict::Violated, None)
    }
}

/// The results of the cases of a law whose calibration failed.
pub fn not_checked(law: &Law) -> Vec<MutationLawCaseResult> {
    law.cases
        .iter()
        .map(|case| MutationLawCaseResult {
            id: case.id.clone(),
            verdict: MutationLawCaseVerdict::NotChecked,
            left: None,
            right: None,
            reason: None,
        })
        .collect()
}

/// The result of the authored mutant `id` (its document id) with the
/// mutant id `mutant`. Only a case that holds on the unchanged code can
/// catch the mutant. A catch needs stable values that the predicate rejects
/// with both fixed clocks and seeds. A throw, a timeout or unstable values
/// of the mutant are no catch.
pub fn challenge_result(
    law: &Law,
    (id, mutant): (&str, &str),
    cases: &[MutationLawCaseResult],
    caller: &mut dyn Caller,
    clocks: Clocks,
) -> MutationLawChallengeResult {
    let mut failed = false;
    for (case, result) in law.cases.iter().zip(cases) {
        if result.verdict != MutationLawCaseVerdict::Holds {
            continue;
        }
        match evaluate(law, case, caller, Some(mutant), clocks.first) {
            Evaluation::Pair { left, right } if !values_equal(law.equality, &left, &right) => {
                let repeated = evaluate(law, case, caller, Some(mutant), clocks.confirmation);
                if repeated == (Evaluation::Pair { left, right }) {
                    return MutationLawChallengeResult {
                        id: id.to_owned(),
                        status: MutationLawChallengeStatus::Caught,
                        case: Some(case.id.clone()),
                    };
                }
                failed = true;
            }
            Evaluation::Pair { .. } => {}
            Evaluation::Error(_) | Evaluation::Unstable(_) => failed = true,
        }
    }
    MutationLawChallengeResult {
        id: id.to_owned(),
        status: if failed {
            MutationLawChallengeStatus::ErrorNotPredicate
        } else {
            MutationLawChallengeStatus::Missed
        },
        case: None,
    }
}

#[cfg(test)]
#[path = "laws_tests.rs"]
mod tests;
