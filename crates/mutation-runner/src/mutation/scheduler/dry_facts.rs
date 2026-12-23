//! The facts of the dry run that the scheduler reads.

use super::*;

/// The longest test error that a baseline failure keeps, in bytes. The
/// companion bounds the error too. This bound guards the pipe from the
/// companion.
const MAX_TEST_ERROR_BYTES: usize = 8 * 1024;

/// The error of a test from the companion, trimmed and cut at
/// [`MAX_TEST_ERROR_BYTES`]. Gives `None` for an error with no text.
pub(super) fn bounded_test_error(error: &str) -> Option<String> {
    let error = error.trim();
    if error.is_empty() {
        return None;
    }
    let kept = &error[..error.floor_char_boundary(MAX_TEST_ERROR_BYTES)];
    let ellipsis = if kept.len() < error.len() { "..." } else { "" };
    Some(format!("{kept}{ellipsis}"))
}

/// The facts of the dry run that the scheduler uses.
pub(super) struct DryRunFacts {
    /// Each passing test that is not in an excluded file, with its duration.
    pub(super) passing: BTreeMap<String, (String, f64)>,
    pub(super) covering: FxHashMap<String, BTreeSet<String>>,
    pub(super) static_ids: FxHashSet<String>,
    pub(super) baseline: Vec<BaselineFailure>,
    /// The setup time of each test file outside its tests.
    pub(super) file_setup: BTreeMap<String, f64>,
    /// The tests whose duration comes from a test run of the project. A
    /// loop timeout of a job with such a test is not final.
    pub(super) foreign_durations: FxHashSet<String>,
    /// The tests of each test file that passed in the dry run, in the order
    /// of the dry-run report. A mutant run that leaves out a test
    /// before its killer runs the killer in another state than the dry run
    /// (issue #6253).
    pub(super) file_order: FxHashMap<String, Vec<String>>,
    /// The ids that more than one test of a file has. Such an id does not
    /// name the same test in each run.
    pub(super) duplicates: FxHashSet<String>,
}

impl DryRunFacts {
    /// Empty facts for a run that skipped the switch dry run (for example an
    /// overlay-only plan).
    pub(super) fn empty() -> Self {
        Self {
            passing: BTreeMap::new(),
            covering: FxHashMap::default(),
            static_ids: FxHashSet::default(),
            baseline: Vec::new(),
            file_setup: BTreeMap::new(),
            foreign_durations: FxHashSet::default(),
            file_order: FxHashMap::default(),
            duplicates: FxHashSet::default(),
        }
    }

    /// True when no test of `tests` has a duration from a test run of the
    /// project, so a loop timeout of their job can settle.
    pub(super) fn measured(&self, tests: &[String]) -> bool {
        !tests
            .iter()
            .any(|test| self.foreign_durations.contains(test))
    }

    /// The setup time of the distinct test files of `tests`.
    pub(super) fn setup_of(&self, tests: &[String]) -> f64 {
        let files: BTreeSet<&str> = tests
            .iter()
            .filter_map(|test| self.passing.get(test).map(|(file, _)| file.as_str()))
            .collect();
        files
            .into_iter()
            .filter_map(|file| self.file_setup.get(file))
            .sum()
    }
}

pub(super) fn read_dry_run(
    plan: &SchedulePlan,
    caps: Capabilities,
    result: &DryRunResult,
) -> Result<DryRunFacts, ScheduleError> {
    let reported = result
        .hits
        .values()
        .flatten()
        .chain(&result.static_hits)
        .chain(
            result
                .file_hits
                .iter()
                .flat_map(|hits| hits.values().flatten()),
        );
    for id in reported {
        if !plan.known_ids.contains(id) {
            return Err(ScheduleError::UnknownHit(id.clone()));
        }
    }
    let mut baseline = Vec::new();
    let mut excluded_files = FxHashSet::default();
    let mut global_errors = Vec::new();
    for error in &result.unhandled_errors {
        match &error.file {
            Some(file) => {
                excluded_files.insert(file.clone());
                baseline.push(BaselineFailure {
                    file: Some(file.clone()),
                    test_id: None,
                    message: Some(error.message.clone()),
                    mutant_ids: Vec::new(),
                });
            }
            None => global_errors.push(error.message.clone()),
        }
    }
    if !global_errors.is_empty() {
        return Err(ScheduleError::Baseline(global_errors));
    }
    let mut passing = BTreeMap::new();
    for test in &result.tests {
        match test.status {
            TestStatus::Fail => baseline.push(BaselineFailure {
                file: Some(test.file.clone()),
                test_id: Some(test.test_id.clone()),
                message: test.message.as_deref().and_then(bounded_test_error),
                mutant_ids: Vec::new(),
            }),
            TestStatus::Pass if !excluded_files.contains(&test.file) => {
                passing.insert(
                    test.test_id.clone(),
                    (test.file.clone(), test.duration_ms.unwrap_or(0.0)),
                );
            }
            _ => {}
        }
    }
    baseline.sort();
    let mut covering: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
    if caps.per_test_attribution {
        for (test, ids) in &result.hits {
            if !passing.contains_key(test) {
                continue;
            }
            for id in ids {
                covering.entry(id.clone()).or_default().insert(test.clone());
            }
        }
    } else if let Some(file_hits) = &result.file_hits {
        for (file, ids) in file_hits {
            let tests: Vec<&String> = passing
                .iter()
                .filter(|(_, (test_file, _))| test_file == file)
                .map(|(test, _)| test)
                .collect();
            for id in ids {
                covering
                    .entry(id.clone())
                    .or_default()
                    .extend(tests.iter().map(|test| (*test).clone()));
            }
        }
    }
    let static_ids = result.static_hits.iter().cloned().collect();
    Ok(DryRunFacts {
        passing,
        covering,
        static_ids,
        baseline,
        file_setup: result.file_setup_ms.clone(),
        foreign_durations: FxHashSet::default(),
        file_order: passing_order(&result.tests),
        duplicates: result.duplicate_test_ids.iter().cloned().collect(),
    })
}

/// The passing tests of each test file, in the order of the dry-run report.
pub(super) fn passing_order(tests: &[DryTest]) -> FxHashMap<String, Vec<String>> {
    let mut order: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for test in tests.iter().filter(|test| test.status == TestStatus::Pass) {
        order
            .entry(test.file.clone())
            .or_default()
            .push(test.test_id.clone());
    }
    order
}

/// The covering tests of `mutant` from the dry run. A static mutant runs
/// each passing test of the dry-run files that load its module, and also the
/// tests that hit it at run time (for example through a dynamic `import()`).
/// A static map miss has no static test file, so it runs each passing
/// dry-run test.
pub(super) fn covering_tests(
    plan: &SchedulePlan,
    facts: &DryRunFacts,
    dry_files: &[String],
    mutant: &ScheduledMutant,
    static_mutant: bool,
    map_miss: bool,
) -> BTreeSet<String> {
    if !static_mutant {
        return facts.covering.get(&mutant.id).cloned().unwrap_or_default();
    }
    let files: FxHashSet<&String> = plan
        .file_test_files
        .get(&mutant.file)
        .into_iter()
        .flatten()
        .filter(|file| dry_files.contains(file))
        .collect();
    let mut tests: BTreeSet<String> = facts
        .passing
        .iter()
        .filter(|(_, (file, _))| map_miss || files.contains(file))
        .map(|(test, _)| test.clone())
        .collect();
    if let Some(runtime) = facts.covering.get(&mutant.id) {
        tests.extend(runtime.iter().cloned());
    }
    tests
}

/// Copies the test files, the duplicate test ids and their finding of the dry
/// run.
pub(super) fn record_dry_run(outcome: &mut ScheduleOutcome, dry: &DryRunResult) {
    outcome.test_files = dry
        .tests
        .iter()
        .map(|test| (test.test_id.clone(), test.file.clone()))
        .collect();
    outcome.duplicate_test_ids = reported_duplicates(dry);
    outcome.unloaded_paths.clone_from(&dry.unloaded_paths);
    outcome
        .findings
        .extend(duplicate_test_ids_finding(&outcome.duplicate_test_ids));
}

/// The duplicate test ids of the dry run, without the ids of a file that an
/// unhandled error excludes. No test of such a file gives evidence.
pub(super) fn reported_duplicates(dry: &DryRunResult) -> Vec<String> {
    let excluded: FxHashSet<&String> = dry
        .unhandled_errors
        .iter()
        .filter_map(|error| error.file.as_ref())
        .collect();
    let file_of: FxHashMap<&String, &String> = dry
        .tests
        .iter()
        .map(|test| (&test.test_id, &test.file))
        .collect();
    dry.duplicate_test_ids
        .iter()
        .filter(|id| file_of.get(id).is_none_or(|file| !excluded.contains(file)))
        .cloned()
        .collect()
}

/// The most test ids that the duplicate finding names.
const MAX_DUPLICATE_IDS_SHOWN: usize = 5;

/// The finding for tests that share a test id in the dry run. The companion
/// numbers such tests in report order, so a kill or a survival of one of
/// them can belong to the other. The verdicts of the other tests stay valid.
fn duplicate_test_ids_finding(ids: &[String]) -> Option<ScheduleFinding> {
    if ids.is_empty() {
        return None;
    }
    let shown: Vec<&str> = ids
        .iter()
        .take(MAX_DUPLICATE_IDS_SHOWN)
        .map(String::as_str)
        .collect();
    let more = ids.len() - shown.len();
    let tail = if more == 0 {
        String::new()
    } else {
        format!(" and {more} more")
    };
    Some(ScheduleFinding {
        code: fallow_output::DUPLICATE_TEST_IDS_CODE,
        message: format!(
            "{} dry-run test ids belong to tests with the same title: {}{tail}; the runner numbers them in report order, so their kill evidence is not reliable (for example `test.each` without unique titles); give each test a unique title",
            ids.len(),
            shown.join(", ")
        ),
        mutant_id: None,
        stderr_tail: None,
    })
}

/// Compare accepted hits with the static map. A job can also include tests
/// that did not hit the mutant, so only the dry-run facts give evidence.
pub(super) fn reach_audit(
    plan: &SchedulePlan,
    facts: &DryRunFacts,
    dry_files: &[String],
    shares: &[super::dry_phase::ShareFacts],
) -> fallow_output::MutationReachAudit {
    let mut edges = BTreeMap::<(&str, &str), BTreeSet<&str>>::new();
    let mut static_files: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    // A module-load hit belongs to the whole share. Only a single-file
    // share identifies which test file loaded the module.
    let passing_files: FxHashSet<_> = facts.passing.values().map(|(file, _)| file).collect();
    for share in shares {
        if let [file] = share.files.as_slice()
            && passing_files.contains(file)
        {
            for id in &share.static_hits {
                if facts.static_ids.contains(id) {
                    static_files.entry(id).or_default().push(file);
                }
            }
        }
    }
    for mutant in plan
        .mutants
        .iter()
        .chain(&plan.unreached)
        .chain(&plan.pending)
        .chain(&plan.sampled_out)
    {
        let planned = plan.file_test_files.get(&mutant.file);
        let tests = facts
            .covering
            .get(&mutant.id)
            .into_iter()
            .flatten()
            .filter_map(|test| facts.passing.get(test).map(|(file, _)| file.as_str()));
        let loads = static_files
            .get(mutant.id.as_str())
            .into_iter()
            .flatten()
            .copied();
        for test_file in tests.chain(loads) {
            if !planned.is_some_and(|files| {
                files
                    .binary_search_by(|path| path.as_str().cmp(test_file))
                    .is_ok()
            }) {
                edges
                    .entry((test_file, &mutant.file))
                    .or_default()
                    .insert(&mutant.id);
            }
        }
    }
    fallow_output::MutationReachAudit {
        test_files: dry_files.to_vec(),
        unplanned_edges: edges
            .into_iter()
            .map(
                |((test_file, file), mutants)| fallow_output::MutationUnplannedEdge {
                    test_file: test_file.to_owned(),
                    file: file.to_owned(),
                    mutants: mutants.into_iter().map(str::to_owned).collect(),
                },
            )
            .collect(),
    }
}
