//! Authored mutants (`fallow mutation --mutants`).
//!
//! A document of authored mutants is a JSON array of entries
//! `{id, source, find, replace, intent, author}`, with an optional
//! `source_sha256`. The plan applies each entry in memory as a mutant with
//! the operator `authored` (see `fallow_engine::mutation::AuthoredRequest`).
//! The report moves these mutants out of `mutants`, `functions` and
//! `summary` into its `authored` section, so the score of the operator
//! mutants does not change.

use std::borrow::Cow;
use std::fmt::Write as _;

use fallow_engine::mutation::{
    AuthoredBinding, AuthoredRejection, AuthoredRequest, MutationPlan, Operator,
};
use fallow_output::{
    AuthoredMutantMode, AuthoredMutantResult, AuthoredMutantRun, AuthoredMutantStatus,
    AuthoredNotAppliedReason, MutantResult, MutantStatus, MutationAuthoredOutput,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::scheduler::OverlayOutcome;
use crate::ProgrammaticError;

/// The largest document of authored mutants that a run reads.
pub const MAX_AUTHORED_INPUT_BYTES: usize = 16 * 1024 * 1024;

/// One entry of a document of authored mutants.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredMutantSpec {
    /// A unique id of the entry.
    pub id: String,
    /// The file path, relative to the project root.
    pub source: String,
    /// The text to replace. It must occur exactly once in the file.
    pub find: String,
    /// The replacement text.
    pub replace: String,
    /// What the edit breaks, in the words of the author.
    pub intent: String,
    /// The person or the tool that wrote the edit.
    pub author: String,
    /// The SHA-256 digest of the file bytes that the edit binds to, as hex.
    /// An entry without it binds to the current file.
    #[serde(default)]
    pub source_sha256: Option<String>,
}

pub fn authored_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_AUTHORED_INVALID")
        .with_context("mutation.mutants")
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The root-relative path of `source` with forward slashes, or `None` for a
/// path that is absolute or that leaves the root.
pub(super) fn normalize_source(source: &str) -> Option<String> {
    let source = source.replace('\\', "/");
    if source.starts_with('/') || source.get(1..2) == Some(":") {
        return None;
    }
    let mut parts = Vec::new();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Parses and checks a document of authored mutants.
///
/// # Errors
///
/// Returns a fail-closed error for a document over 16 MiB, a malformed
/// document, an unknown field, an empty or repeated `id`, an empty `find`,
/// a `source` that is absolute or leaves the project root, and a
/// `source_sha256` that is not 64 hex digits.
pub fn parse_authored_mutants(json: &[u8]) -> Result<Vec<AuthoredMutantSpec>, ProgrammaticError> {
    if json.len() > MAX_AUTHORED_INPUT_BYTES {
        return Err(authored_error(
            "the authored mutant document is larger than 16 MiB",
        ));
    }
    let mut specs: Vec<AuthoredMutantSpec> = serde_json::from_slice(json).map_err(|error| {
        authored_error(format!(
            "invalid authored mutant document (expected a JSON array of entries): {}",
            fallow_engine::saved_file::json_error_position(&error)
        ))
    })?;
    validate_authored_mutants(&mut specs)?;
    Ok(specs)
}

/// Checks and normalizes authored entries that a caller builds without a
/// document, with the rules of [`parse_authored_mutants`]: a unique
/// non-empty `id`, a non-empty `find`, a `source` inside the root, and a
/// 64-digit hex `source_sha256`. It sorts the entries by `id`.
///
/// # Errors
///
/// Returns the same errors as [`parse_authored_mutants`].
pub fn validate_authored_mutants(
    specs: &mut [AuthoredMutantSpec],
) -> Result<(), ProgrammaticError> {
    let mut ids = FxHashSet::default();
    for (index, spec) in specs.iter_mut().enumerate() {
        let entry = index + 1;
        if spec.id.trim().is_empty() {
            return Err(authored_error(format!(
                "authored mutant {entry} has an empty id"
            )));
        }
        if !ids.insert(spec.id.clone()) {
            return Err(authored_error(format!(
                "authored mutant {entry} repeats an id"
            )));
        }
        if spec.find.is_empty() {
            return Err(authored_error(format!(
                "authored mutant {entry} has an empty find text"
            )));
        }
        spec.source = normalize_source(&spec.source).ok_or_else(|| {
            authored_error(format!(
                "the source of authored mutant {entry} must be a path inside the project root"
            ))
        })?;
        if let Some(digest) = &mut spec.source_sha256 {
            if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(authored_error(format!(
                    "the source_sha256 of authored mutant {entry} must have 64 hex digits"
                )));
            }
            digest.make_ascii_lowercase();
        }
    }
    specs.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(())
}

/// The plan requests of `specs`.
pub fn requests(specs: &[AuthoredMutantSpec]) -> Vec<AuthoredRequest> {
    specs
        .iter()
        .map(|spec| AuthoredRequest {
            key: spec.id.clone(),
            file: spec.source.clone(),
            find: spec.find.clone(),
            replace: spec.replace.clone(),
            source_sha256: spec.source_sha256.clone(),
        })
        .collect()
}

/// The digest of one patch: the file path, the find text and the
/// replacement, each with its length. It is the `patch_sha256` of the
/// report entry, so a reader can check that a document entry is the patch
/// of the run.
#[must_use]
pub fn authored_patch_sha256(spec: &AuthoredMutantSpec) -> String {
    let mut buffer = Vec::new();
    for text in [&spec.source, &spec.find, &spec.replace] {
        buffer.extend_from_slice(&(text.len() as u64).to_le_bytes());
        buffer.extend_from_slice(text.as_bytes());
    }
    sha256_hex(&buffer)
}

/// The byte span of the `find` text of `spec` in `source`, the file text
/// without a byte order mark: the region that the run replaced. `None`
/// when the text does not occur exactly once.
#[must_use]
pub fn authored_region(spec: &AuthoredMutantSpec, source: &str) -> Option<(u32, u32)> {
    let start = fallow_engine::mutation::unique_match(source, &spec.find).ok()?;
    let end = start + spec.find.len();
    Some((u32::try_from(start).ok()?, u32::try_from(end).ok()?))
}

const fn not_applied(rejection: AuthoredRejection) -> AuthoredNotAppliedReason {
    match rejection {
        AuthoredRejection::OutOfScope => AuthoredNotAppliedReason::OutOfScope,
        AuthoredRejection::FileSkipped => AuthoredNotAppliedReason::FileSkipped,
        AuthoredRejection::UnsupportedFile => AuthoredNotAppliedReason::UnsupportedFile,
        AuthoredRejection::SourceChanged => AuthoredNotAppliedReason::SourceChanged,
        AuthoredRejection::NoMatch => AuthoredNotAppliedReason::NoMatch,
        AuthoredRejection::MultipleMatches => AuthoredNotAppliedReason::MultipleMatches,
        AuthoredRejection::ParseError => AuthoredNotAppliedReason::ParseError,
        AuthoredRejection::NoRuntimeChange => AuthoredNotAppliedReason::NoRuntimeChange,
        AuthoredRejection::NotSwitchable => AuthoredNotAppliedReason::NotSwitchable,
    }
}

/// The authored status of a run status, or the reason of a mutant that does
/// not apply. A survivor that does not type-check does not apply.
const fn run_status(
    status: MutantStatus,
) -> Result<AuthoredMutantStatus, AuthoredNotAppliedReason> {
    Ok(match status {
        MutantStatus::Killed => AuthoredMutantStatus::Killed,
        MutantStatus::Timeout => AuthoredMutantStatus::Timeout,
        MutantStatus::Survived => AuthoredMutantStatus::Survived,
        MutantStatus::NoCoverage => AuthoredMutantStatus::NoCoverage,
        MutantStatus::RuntimeError => AuthoredMutantStatus::RuntimeError,
        MutantStatus::Flaky => AuthoredMutantStatus::Flaky,
        MutantStatus::Pruned => AuthoredMutantStatus::Pruned,
        MutantStatus::Pending => AuthoredMutantStatus::Pending,
        MutantStatus::Equivalent => AuthoredMutantStatus::Equivalent,
        MutantStatus::NotKilledByTarget => AuthoredMutantStatus::NotKilledByTarget,
        MutantStatus::CompileError => return Err(AuthoredNotAppliedReason::TypeError),
    })
}

/// The facts of a run result that do not depend on time or on the cache.
fn run_facts(result: MutantResult) -> AuthoredMutantRun {
    let mut covering_tests = result.covering_tests;
    covering_tests.sort();
    AuthoredMutantRun {
        mutant_id: result.location.mutant_id,
        line: result.location.line,
        column: result.location.column,
        span: Some(result.location.span),
        function: result.location.function,
        mode: None,
        killed_by: result.killed_by,
        covering_tests,
    }
}

/// The facts of a whole-file overlay result that do not depend on time or on
/// the cache.
fn overlay_facts(
    overlay: &fallow_engine::mutation::AuthoredOverlay,
    killed_by: Option<String>,
    mut covering_tests: Vec<String>,
) -> AuthoredMutantRun {
    covering_tests.sort();
    AuthoredMutantRun {
        mutant_id: overlay.id.as_str().to_owned(),
        line: overlay.line,
        column: overlay.column,
        span: Some(overlay.region),
        function: None,
        mode: Some(AuthoredMutantMode::Overlay),
        killed_by,
        covering_tests,
    }
}

/// The execution and filter context for whole-file overlay authored edits.
pub struct OverlaySplit<'a> {
    /// The results of the overlay pass, keyed by entry `id`. `None` when no
    /// tests ran.
    pub results: Option<&'a FxHashMap<String, OverlayOutcome>>,
    /// The mutant ids of overlay edits that failed `--typecheck`.
    pub compile_errors: &'a FxHashSet<String>,
    /// The `--mutant` filter ids of the run. Empty selects every edit.
    pub selected_ids: &'a [String],
    /// True for `--kill-matrix-for`, which reports overlay edits as
    /// `not-switchable`.
    pub kill_matrix_targets: bool,
}

fn overlay_entry(
    overlay: &fallow_engine::mutation::AuthoredOverlay,
    spec_id: &str,
    selected_ids: &FxHashSet<&str>,
    context: &OverlaySplit<'_>,
) -> (
    AuthoredMutantStatus,
    Option<AuthoredNotAppliedReason>,
    Option<AuthoredMutantRun>,
) {
    if context.kill_matrix_targets {
        return (
            AuthoredMutantStatus::DoesNotApply,
            Some(AuthoredNotAppliedReason::NotSwitchable),
            None,
        );
    }
    if !selected_ids.is_empty() && !selected_ids.contains(overlay.id.as_str()) {
        return (
            AuthoredMutantStatus::Pruned,
            None,
            Some(overlay_facts(overlay, None, Vec::new())),
        );
    }
    if context.compile_errors.contains(overlay.id.as_str()) {
        return (
            AuthoredMutantStatus::DoesNotApply,
            Some(AuthoredNotAppliedReason::TypeError),
            None,
        );
    }
    match context.results {
        Some(results) => match results.get(spec_id) {
            Some(result) => match run_status(result.status()) {
                Ok(status) => (
                    status,
                    None,
                    Some(overlay_facts(
                        overlay,
                        result.killed_by().cloned(),
                        result.covering_tests.clone(),
                    )),
                ),
                Err(reason) => (AuthoredMutantStatus::DoesNotApply, Some(reason), None),
            },
            None => (
                AuthoredMutantStatus::DoesNotApply,
                Some(AuthoredNotAppliedReason::NotSwitchable),
                None,
            ),
        },
        None => (
            AuthoredMutantStatus::NoCoverage,
            None,
            Some(overlay_facts(overlay, None, Vec::new())),
        ),
    }
}

/// The plan and the results without the authored mutants, and the authored
/// section. `results` is in plan order. A plan without authored edits comes
/// back as it is.
pub fn split<'p>(
    plan: &'p MutationPlan,
    specs: &[AuthoredMutantSpec],
    results: Vec<MutantResult>,
    overlays: &OverlaySplit<'_>,
) -> (
    Cow<'p, MutationPlan>,
    Vec<MutantResult>,
    Option<MutationAuthoredOutput>,
) {
    if specs.is_empty() {
        return (Cow::Borrowed(plan), results, None);
    }
    let mut scored_plan = Vec::with_capacity(plan.mutants.len());
    let mut scored = Vec::with_capacity(results.len());
    let mut authored_results: FxHashMap<String, MutantResult> = FxHashMap::default();
    for (planned, result) in plan.mutants.iter().zip(results) {
        if planned.mutant.operator == Operator::Authored {
            authored_results.insert(planned.mutant.id.as_str().to_owned(), result);
        } else {
            scored_plan.push(planned.clone());
            scored.push(result);
        }
    }
    let outcomes: FxHashMap<&str, _> = plan
        .authored
        .iter()
        .map(|outcome| (outcome.key.as_str(), outcome))
        .collect();
    let selected: FxHashSet<&str> = overlays.selected_ids.iter().map(String::as_str).collect();
    let mutants = specs
        .iter()
        .map(|spec| {
            let outcome = outcomes.get(spec.id.as_str());
            let (status, reason, result) = match outcome.map(|outcome| &outcome.binding) {
                Some(AuthoredBinding::Switch(id)) => match authored_results
                    .remove(id.as_str())
                    .ok_or(AuthoredNotAppliedReason::NotSwitchable)
                {
                    Ok(result) => match run_status(result.status) {
                        Ok(status) => (status, None, Some(run_facts(result))),
                        Err(reason) => (AuthoredMutantStatus::DoesNotApply, Some(reason), None),
                    },
                    Err(reason) => (AuthoredMutantStatus::DoesNotApply, Some(reason), None),
                },
                Some(AuthoredBinding::Overlay(overlay)) => {
                    overlay_entry(overlay, spec.id.as_str(), &selected, overlays)
                }
                Some(AuthoredBinding::Rejected(rejection)) => (
                    AuthoredMutantStatus::DoesNotApply,
                    Some(not_applied(*rejection)),
                    None,
                ),
                None => (
                    AuthoredMutantStatus::DoesNotApply,
                    Some(AuthoredNotAppliedReason::OutOfScope),
                    None,
                ),
            };
            AuthoredMutantResult {
                id: spec.id.clone(),
                author: spec.author.clone(),
                intent: spec.intent.clone(),
                file: spec.source.clone(),
                patch_sha256: authored_patch_sha256(spec),
                source_sha256: outcome.and_then(|outcome| outcome.source_sha256.clone()),
                status,
                reason,
                result,
            }
        })
        .collect();
    let plan = MutationPlan {
        mutants: scored_plan,
        ..plan.clone()
    };
    (
        Cow::Owned(plan),
        scored,
        Some(MutationAuthoredOutput::new(mutants)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::scheduler::{Killers, MutantVerdict, SettledVerdict};
    use super::*;

    fn entry(id: &str, source: &str) -> String {
        format!(
            r#"{{"id":"{id}","source":"{source}","find":"a","replace":"b","intent":"i","author":"x"}}"#
        )
    }

    #[test]
    fn a_valid_document_parses_sorted_with_normalized_paths() {
        let json = format!(
            "[{},{}]",
            entry("b", "./src/a.ts"),
            entry("a", "src\\\\b.ts")
        );
        let specs = parse_authored_mutants(json.as_bytes()).expect("valid");
        let ids: Vec<_> = specs
            .iter()
            .map(|spec| (spec.id.as_str(), spec.source.as_str()))
            .collect();
        assert_eq!(ids, [("a", "src/b.ts"), ("b", "src/a.ts")]);
    }

    #[test]
    fn invalid_documents_fail_closed() {
        let cases = [
            format!("[{},{}]", entry("a", "src/a.ts"), entry("a", "src/b.ts")),
            format!("[{}]", entry(" ", "src/a.ts")),
            format!("[{}]", entry("a", "../outside.ts")),
            format!("[{}]", entry("a", "/etc/passwd")),
            r#"[{"id":"a","source":"a.ts","find":"","replace":"b","intent":"i","author":"x"}]"#.to_owned(),
            r#"[{"id":"a","source":"a.ts","find":"a","replace":"b","intent":"i","author":"x","extra":1}]"#.to_owned(),
            r#"[{"id":"a","source":"a.ts","find":"a","replace":"b","intent":"i","author":"x","source_sha256":"xyz"}]"#.to_owned(),
            r#"{"mutants":[]}"#.to_owned(),
        ];
        for case in cases {
            let error = parse_authored_mutants(case.as_bytes()).expect_err(&case);
            assert_eq!(
                error.code.as_deref(),
                Some("FALLOW_MUTATION_AUTHORED_INVALID"),
                "{case}"
            );
        }
    }

    #[test]
    fn a_direct_caller_gets_the_document_rules() {
        let spec = |id: &str, find: &str| AuthoredMutantSpec {
            id: id.to_owned(),
            source: "./src/a.ts".to_owned(),
            find: find.to_owned(),
            replace: "b".to_owned(),
            intent: String::new(),
            author: String::new(),
            source_sha256: None,
        };
        let mut twice = vec![spec("private-id", "x"), spec("private-id", "y")];
        let error = validate_authored_mutants(&mut twice).expect_err("a repeated id");
        assert!(error.message.contains("mutant 2"), "{}", error.message);
        assert!(!error.message.contains("private-id"), "{}", error.message);
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_AUTHORED_INVALID")
        );
        let mut valid = vec![spec("b", "x"), spec("a", "y")];
        validate_authored_mutants(&mut valid).expect("valid");
        assert_eq!(valid[0].id, "a");
        assert_eq!(valid[0].source, "src/a.ts");
    }

    #[test]
    fn the_patch_digest_covers_path_find_and_replace() {
        let spec = |find: &str, replace: &str| AuthoredMutantSpec {
            id: "a".to_owned(),
            source: "src/a.ts".to_owned(),
            find: find.to_owned(),
            replace: replace.to_owned(),
            intent: String::new(),
            author: String::new(),
            source_sha256: None,
        };
        assert_eq!(
            authored_patch_sha256(&spec("ab", "c")),
            authored_patch_sha256(&spec("ab", "c"))
        );
        assert_ne!(
            authored_patch_sha256(&spec("ab", "c")),
            authored_patch_sha256(&spec("a", "bc"))
        );
        assert_eq!(authored_patch_sha256(&spec("ab", "c")).len(), 64);
    }

    fn overlay_outcome(status: MutantStatus, killed_by: Option<&str>) -> OverlayOutcome {
        OverlayOutcome {
            verdict: MutantVerdict::Settled(SettledVerdict::from_store(
                status,
                Killers {
                    killed_by: killed_by.map(str::to_owned),
                    ..Killers::default()
                },
            )),
            covering_tests: vec!["test/limit.test.ts::checks".to_owned()],
            cached: false,
            resumed: false,
            retried: false,
            patch_sha256: "0".repeat(64),
            cache_key: None,
        }
    }

    fn overlay_plan(entries: &[(&str, &str)]) -> MutationPlan {
        use fallow_engine::mutation::{
            AuthoredOutcome, AuthoredOverlay, MutantId, MutationPlanCounts,
        };
        MutationPlan {
            id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
            files: Vec::new(),
            mutants: Vec::new(),
            equivalents: Vec::new(),
            test_files: Vec::new(),
            reach_files: Vec::new(),
            test_file_reach: std::collections::BTreeMap::new(),
            support_files: Vec::new(),
            counts: MutationPlanCounts::default(),
            no_test_files: false,
            framework_config_checked: false,
            probes: None,
            config_support_files: Vec::new(),
            setup_support_files: Vec::new(),
            imports_root_manifest: false,
            content_files: Vec::new(),
            skipped_files: Vec::new(),
            unmatched_paths: Vec::new(),
            reverts_skipped: Vec::new(),
            skipped_tests: Vec::new(),
            changed_test_files: Vec::new(),
            authored: entries
                .iter()
                .map(|(key, id)| AuthoredOutcome {
                    key: (*key).to_owned(),
                    file: "src/limit.ts".to_owned(),
                    source_sha256: Some("ab".repeat(32)),
                    binding: AuthoredBinding::Overlay(AuthoredOverlay {
                        id: MutantId((*id).to_owned()),
                        region: (13, 22),
                        replacement: "LIMIT = 'bad'".to_owned(),
                        line: 1,
                        column: 13,
                        changes_imports: false,
                    }),
                })
                .collect(),
            overlay_sources: std::collections::BTreeMap::new(),
            overlay_file_test_files: std::collections::BTreeMap::new(),
            server_fn_imports: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn a_typecheck_compile_error_marks_an_overlay_edit_as_type_error() {
        let spec = |id: &str| AuthoredMutantSpec {
            id: id.to_owned(),
            source: "src/limit.ts".to_owned(),
            find: "LIMIT = 3".to_owned(),
            replace: "LIMIT = 'bad'".to_owned(),
            intent: "type error".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        };
        let plan = overlay_plan(&[("bad", "ov-bad"), ("good", "ov-good")]);
        let mut results = FxHashMap::default();
        results.insert(
            "bad".to_owned(),
            overlay_outcome(MutantStatus::Killed, Some("test/limit.test.ts::checks")),
        );
        results.insert(
            "good".to_owned(),
            overlay_outcome(MutantStatus::Survived, None),
        );
        let mut compile_errors = FxHashSet::default();
        compile_errors.insert("ov-bad".to_owned());
        let specs = vec![spec("bad"), spec("good")];
        let (_, _, authored) = split(
            &plan,
            &specs,
            Vec::new(),
            &OverlaySplit {
                results: Some(&results),
                compile_errors: &compile_errors,
                selected_ids: &[],
                kill_matrix_targets: false,
            },
        );
        let authored = authored.expect("authored section");
        assert_eq!(authored.mutants[0].id, "bad");
        assert_eq!(
            authored.mutants[0].status,
            AuthoredMutantStatus::DoesNotApply
        );
        assert_eq!(
            authored.mutants[0].reason,
            Some(AuthoredNotAppliedReason::TypeError)
        );
        assert!(authored.mutants[0].result.is_none());
        assert_eq!(authored.mutants[1].id, "good");
        assert_eq!(authored.mutants[1].status, AuthoredMutantStatus::Survived);
        assert_eq!(
            authored.mutants[1].result.as_ref().and_then(|r| r.mode),
            Some(AuthoredMutantMode::Overlay)
        );
    }
}
