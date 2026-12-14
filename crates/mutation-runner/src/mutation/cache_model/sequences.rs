//! Warm equals cold over edit sequences of the result cache and of the
//! dry-run cache.
//!
//! The model of a warm run is the `--no-cache` run on the same tree. After
//! each step, the mutant statuses of the warm run must equal those of the
//! cache-free run. After the last step, a warm run with no edit must take
//! the dry run of each test file with no failed test and each result from
//! the cache, so a cache that never hits cannot pass.
//!
//! Each step runs the real runner twice, so PR CI runs the regression
//! sequences and [`PR_SEEDS`] only. Set
//! `FALLOW_MUTATION_CACHE_MODEL_SEEDS=<count>` and run the ignored sweep
//! test for a wide search. `FALLOW_MUTATION_CACHE_MODEL_SEED_START` sets its
//! first seed number. `FALLOW_MUTATION_CACHE_MODEL_REGRESSIONS=<text>` runs
//! only the regression sequences whose name contains the text. A failing
//! sequence prints its runner and steps. Add it to [`REGRESSIONS`] when you
//! fix the cause.

use super::project::{Project, available_runners, vitest_package};
use super::template::{Runner, Step, apply, failing_test_files};
use crate::mutation::ReachSelectionMode;

/// The seeds of the generated sequences in PR CI. One starts on Vitest and
/// one on Bun.
const PR_SEEDS: [u64; 2] = [0x5eed_0000, 0x5eed_0002];
/// The test files of the template.
const TEST_FILES: usize = 2;
/// The steps in one generated sequence.
const SEQUENCE_LEN: usize = 4;

/// A named sequence that once found, or was written for, a cache-key gap.
struct Regression {
    name: &'static str,
    runner: Runner,
    steps: &'static [Step],
}

/// The sequences of the reach selection. The warm run selects the dry-run
/// files by reach. A test file that stops calling the mutated function gets a
/// record without it, so a later change of the function body can leave the
/// file out of the dry run. The helper change is outside each function body
/// of a file that the test file loads, so it keeps the file.
const REACH_REGRESSIONS: &[Regression] = &[
    Regression {
        name: "reach: a body change after a test stops calling it",
        runner: Runner::Vitest,
        steps: &[
            Step::ToggleHelperCalls,
            Step::ToggleSourceForm,
            Step::ToggleSourceForm,
            Step::ToggleHelperCalls,
        ],
    },
    Regression {
        name: "reach: a helper change between body changes",
        runner: Runner::Vitest,
        steps: &[
            Step::ToggleSourceForm,
            Step::ToggleHelperCalls,
            Step::ToggleSourceForm,
            Step::ToggleHelperExact,
        ],
    },
    Regression {
        name: "reach: setup and config changes",
        runner: Runner::Vitest,
        steps: &[
            Step::ToggleHelperCalls,
            Step::ToggleSetupMode,
            Step::ToggleSourceForm,
            Step::ToggleSetupListed,
            Step::ToggleSourceForm,
        ],
    },
];

/// The reach sequences with the count of test files that each warm run
/// dry-runs: the first run, one run after each step, and the repeat run.
/// After the helper step, the first test file calls no mutated function.
const REACH_DRY_RUN_REGRESSIONS: &[FailureRegression] = &[
    FailureRegression {
        name: "reach: a type that the runner config imports with `import type`",
        steps: &[
            Step::ToggleHelperCalls,
            Step::ToggleConfigType,
            Step::ToggleConfigType,
        ],
        dry_runs: &[2, 2, 1, 1, 0],
    },
    FailureRegression {
        name: "reach: a new export that no test file imports",
        steps: &[
            Step::ToggleHelperCalls,
            Step::ToggleExtraExport,
            Step::ToggleExtraExport,
        ],
        dry_runs: &[2, 2, 1, 1, 0],
    },
    FailureRegression {
        name: "reach: a new export that a mock factory spreads into the mock",
        steps: &[
            Step::ToggleHelperCalls,
            Step::ToggleHelperSpread,
            Step::ToggleExtraExport,
            Step::ToggleExtraExport,
        ],
        dry_runs: &[2, 2, 2, 1, 1, 0],
    },
];

/// A sequence with a failed test, and the count of test files that each warm
/// run dry-runs: the first run, one run after each step, and the repeat run.
/// A file with a failed test gets no stored facts, so it dry-runs in each
/// run. The facts of another file stay valid while the key of the failed
/// file stays the same.
struct FailureRegression {
    name: &'static str,
    steps: &'static [Step],
    dry_runs: &'static [usize],
}

const FAILURE_REGRESSIONS: &[FailureRegression] = &[
    FailureRegression {
        name: "dry run: a test file with a failed test",
        steps: &[Step::ToggleOtherFails],
        dry_runs: &[2, 2, 1],
    },
    FailureRegression {
        name: "dry run: a test that fails in one run and passes in the next",
        steps: &[Step::ToggleOtherFlaky, Step::ToggleOtherFlaky],
        dry_runs: &[2, 2, 1, 0],
    },
    FailureRegression {
        name: "dry run: a failed test file, then a change of the other file",
        steps: &[Step::ToggleOtherFails, Step::ToggleHelperExact],
        dry_runs: &[2, 2, 2, 1],
    },
];

const REGRESSIONS: &[Regression] = &[
    Regression {
        name: "vitest setup file",
        runner: Runner::Vitest,
        steps: &[Step::ToggleSetupMode],
    },
    Regression {
        name: "vitest config without the setup file",
        runner: Runner::Vitest,
        steps: &[Step::ToggleSetupListed],
    },
    Regression {
        name: "module that the test imports",
        runner: Runner::Vitest,
        steps: &[Step::ToggleHelperExact],
    },
    Regression {
        name: "package install with a lockfile change",
        runner: Runner::Vitest,
        steps: &[Step::ReinstallPackage],
    },
    Regression {
        name: "bun preload file (#3473)",
        runner: Runner::Bun,
        steps: &[Step::TogglePreloadMode],
    },
    Regression {
        name: "bunfig.toml without the preload file (#3473)",
        runner: Runner::Bun,
        steps: &[Step::TogglePreloadListed],
    },
    Regression {
        name: "bun preload file without @types/bun",
        runner: Runner::Bun,
        steps: &[Step::ToggleBunTypes, Step::TogglePreloadMode],
    },
    Regression {
        name: "dry run: a helper removes the hit of the mutant",
        runner: Runner::Vitest,
        steps: &[Step::ToggleHelperCalls, Step::ToggleHelperCalls],
    },
    Regression {
        name: "dry run: a source change gives new mutants",
        runner: Runner::Vitest,
        steps: &[Step::ToggleSourceForm, Step::ToggleHelperCalls],
    },
    Regression {
        name: "dry run: bun helper removes the hit of the mutant",
        runner: Runner::Bun,
        steps: &[Step::ToggleHelperCalls, Step::ToggleSourceForm],
    },
    Regression {
        name: "runner switch (#3473)",
        runner: Runner::Vitest,
        steps: &[Step::ToggleSetupMode, Step::SwitchRunner],
    },
];

/// Runs one sequence. Returns the first step where the warm run differs from
/// the cache-free run.
fn run_sequence(
    vitest: &std::path::Path,
    label: &str,
    runner: Runner,
    steps: &[Step],
) -> Result<Vec<usize>, String> {
    run_sequence_with(vitest, label, (runner, ReachSelectionMode::Off), steps)
}

/// [`run_sequence`] with the reach selection `reach` in each warm run. Gives
/// the count of test files that each warm run dry-ran.
fn run_sequence_with(
    vitest: &std::path::Path,
    label: &str,
    (runner, reach): (Runner, ReachSelectionMode),
    steps: &[Step],
) -> Result<Vec<usize>, String> {
    let project = Project::new(runner, vitest).with_reach(reach);
    let mut done: Vec<Step> = Vec::new();
    let mut dry_runs = Vec::new();
    for step in std::iter::once(None).chain(steps.iter().copied().map(Some)) {
        if let Some(step) = step {
            apply(&project.root, step);
            done.push(step);
        }
        let warm = project.run(true);
        dry_runs.push(warm.dry_run_misses);
        let cold = project.run(false);
        if warm.observation != cold.observation {
            return Err(format!(
                "{label}: the warm run differs from the cache-free run\n  runner: {runner:?}\n  steps: {done:?}\n  warm: {:?}\n  cold: {:?}",
                warm.observation, cold.observation
            ));
        }
    }
    let repeat = project.run(true);
    dry_runs.push(repeat.dry_run_misses);
    let cold = project.run(false);
    // A file that the reach record leaves out needs no dry run, so it counts
    // with the stored dry runs. A file with a failed test has no stored dry
    // run.
    let reused = repeat.dry_run_hits + repeat.reach_dropped;
    let expected = TEST_FILES - failing_test_files(&project.root);
    if reused != expected || repeat.observation != cold.observation {
        return Err(format!(
            "{label}: a warm run with no edit does not reuse the dry run of each test file with no failed test, or differs from the cache-free run\n  runner: {runner:?}\n  steps: {done:?}\n  stored or dropped dry runs: {reused} of {expected}\n  warm: {:?}\n  cold: {:?}",
            repeat.observation, cold.observation
        ));
    }
    Ok(dry_runs)
}

/// A xorshift generator, so a seed gives the same sequence on every platform.
pub(super) struct SeqRng(u64);

impl SeqRng {
    /// Mixes `seed` with splitmix64 first. Raw xorshift keeps the low bits
    /// of a small seed, so near seeds would give the same first picks.
    pub(super) fn new(seed: u64) -> Self {
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self((z ^ (z >> 31)).max(1))
    }

    pub(super) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub(super) fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        let index = usize::try_from(self.below(items.len() as u64)).expect("index fits");
        items[index]
    }

    /// A number below `bound`.
    pub(super) fn below(&mut self, bound: u64) -> u64 {
        (self.next() >> 32) % bound
    }
}

/// The start runner and the steps of `seed`. Without Bun, the sequence
/// stays on Vitest.
fn generate(seed: u64, runners: &[Runner]) -> (Runner, Vec<Step>) {
    let mut rng = SeqRng::new(seed);
    let runner = rng.pick(runners);
    let steps: Vec<Step> = Step::ALL
        .into_iter()
        .filter(|&step| step != Step::SwitchRunner || runners.contains(&Runner::Bun))
        .collect();
    (
        runner,
        std::iter::repeat_with(|| rng.pick(&steps))
            .take(SEQUENCE_LEN)
            .collect(),
    )
}

fn run_seeds(seeds: impl IntoIterator<Item = u64>) {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let runners = available_runners();
    let failures: Vec<String> = seeds
        .into_iter()
        .filter_map(|seed| {
            let (runner, steps) = generate(seed, &runners);
            run_sequence(&vitest, &format!("seed {seed:#x}"), runner, &steps).err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The steps of the test run sequence: a hit removed and back, a setup
/// change, new mutants, and a failed test file that must dry-run.
const TEST_RUN_STEPS: &[Step] = &[
    Step::ToggleHelperCalls,
    Step::ToggleSetupMode,
    Step::ToggleSourceForm,
    Step::ToggleOtherFails,
    Step::ToggleHelperCalls,
    Step::ToggleOtherFails,
];

#[test]
fn test_run_facts_give_the_runs_of_a_cache_free_run() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let project = Project::new(Runner::Vitest, &vitest).with_test_run();
    let mut done: Vec<Step> = Vec::new();
    let mut used = Vec::new();
    for step in std::iter::once(None).chain(TEST_RUN_STEPS.iter().copied().map(Some)) {
        if let Some(step) = step {
            apply(&project.root, step);
            done.push(step);
        }
        project.run_tests();
        let warm = project.run(true);
        used.push(warm.test_run_used);
        let cold = project.run(false);
        assert_eq!(
            warm.observation, cold.observation,
            "a run on test run facts differs from the cache-free run\n  steps: {done:?}"
        );
    }
    assert!(
        used.iter().all(|&files| files > 0),
        "each run used the facts of a test file: {used:?}"
    );
    assert_eq!(
        used.last().copied(),
        Some(TEST_FILES),
        "with no failed test, each test file came from the test run: {used:?}"
    );
}

/// The edits between a test run and the mutation run that make the facts of
/// the test run stale: a helper that the test imports, the setup file, the
/// config, and a package install with a lockfile change.
const STALE_STEPS: &[Step] = &[
    Step::ToggleHelperCalls,
    Step::ToggleSetupMode,
    Step::ToggleHelperExact,
    Step::ToggleSetupListed,
    Step::ReinstallPackage,
];

#[test]
fn stale_test_run_facts_give_the_runs_of_a_cache_free_run() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let project = Project::new(Runner::Vitest, &vitest).with_test_run();
    for &step in STALE_STEPS {
        project.run_tests();
        apply(&project.root, step);
        let warm = project.run(true);
        let cold = project.run(false);
        assert_eq!(
            warm.observation, cold.observation,
            "a run on the facts of a test run before {step:?} differs from the cache-free run"
        );
    }
}

#[test]
fn regression_sequences_match_cache_free_runs() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let runners = available_runners();
    let filter = std::env::var("FALLOW_MUTATION_CACHE_MODEL_REGRESSIONS").unwrap_or_default();
    let selected: Vec<&Regression> = REGRESSIONS
        .iter()
        .filter(|regression| regression.name.contains(&filter))
        .collect();
    assert!(
        !selected.is_empty(),
        "no regression sequence name contains {filter:?}"
    );
    let failures: Vec<String> = selected
        .into_iter()
        .filter(|regression| {
            runners.contains(&regression.runner)
                && (runners.contains(&Runner::Bun)
                    || !regression.steps.contains(&Step::SwitchRunner))
        })
        .filter_map(|regression| {
            run_sequence(
                &vitest,
                regression.name,
                regression.runner,
                regression.steps,
            )
            .err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn failed_test_sequences_match_cache_free_runs_and_bound_the_dry_run() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let failures: Vec<String> = FAILURE_REGRESSIONS
        .iter()
        .filter_map(|regression| {
            match run_sequence(&vitest, regression.name, Runner::Vitest, regression.steps) {
                Err(failure) => Some(failure),
                Ok(dry_runs) if dry_runs != regression.dry_runs => Some(format!(
                    "{}: the warm runs dry-run {dry_runs:?} test files, expected {:?}",
                    regression.name, regression.dry_runs
                )),
                Ok(_) => None,
            }
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn reach_selection_sequences_match_cache_free_runs() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let failures: Vec<String> = REACH_REGRESSIONS
        .iter()
        .filter_map(|regression| {
            let mode = (regression.runner, ReachSelectionMode::On);
            run_sequence_with(&vitest, regression.name, mode, regression.steps).err()
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn reach_selection_sequences_bound_the_dry_run() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let failures: Vec<String> = REACH_DRY_RUN_REGRESSIONS
        .iter()
        .filter_map(|regression| {
            let mode = (Runner::Vitest, ReachSelectionMode::On);
            match run_sequence_with(&vitest, regression.name, mode, regression.steps) {
                Err(failure) => Some(failure),
                Ok(dry_runs) if dry_runs != regression.dry_runs => Some(format!(
                    "{}: the warm runs dry-run {dry_runs:?} test files, expected {:?}",
                    regression.name, regression.dry_runs
                )),
                Ok(_) => None,
            }
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn the_generator_varies_the_start_runner_and_the_steps() {
    let both = [Runner::Vitest, Runner::Bun];
    let starts: Vec<Runner> = PR_SEEDS
        .iter()
        .map(|&seed| generate(seed, &both).0)
        .collect();
    assert!(
        both.iter().all(|runner| starts.contains(runner)),
        "the PR seeds start on each runner: {starts:?}"
    );
    let sequences: std::collections::BTreeSet<String> = (0..100)
        .map(|n| format!("{:?}", generate(0x5eed_0000 + n, &both)))
        .collect();
    assert!(
        sequences.len() >= 90,
        "near seeds give other sequences: {} of 100 distinct",
        sequences.len()
    );
    let vitest_starts = (0..100)
        .filter(|&n| generate(0x5eed_0000 + n, &both).0 == Runner::Vitest)
        .count();
    assert!(
        (25..=75).contains(&vitest_starts),
        "a seed range starts on both runners: {vitest_starts} of 100 on Vitest"
    );
}

#[test]
fn generated_sequences_match_cache_free_runs() {
    run_seeds(PR_SEEDS);
}

/// The wide search. It is too slow for PR CI.
#[test]
#[ignore = "wide seed search; set FALLOW_MUTATION_CACHE_MODEL_SEEDS"]
fn seed_sweep_matches_cache_free_runs() {
    let number = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |value| {
            value
                .parse()
                .unwrap_or_else(|_| panic!("{name} must be a number, got {value:?}"))
        })
    };
    let count = number("FALLOW_MUTATION_CACHE_MODEL_SEEDS", 20);
    let start = number("FALLOW_MUTATION_CACHE_MODEL_SEED_START", 0);
    run_seeds((start..start + count).map(|n| 0x5eed_0000 + n));
}
