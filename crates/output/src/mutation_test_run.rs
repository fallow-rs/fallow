//! The reasons of `cache.test_run` of the `mutation` report: why the dry-run
//! facts of a test run were not used. This is the one list of the values;
//! the Vitest plugin of the test run writes the plugin reasons, and the
//! mutation run writes the others. A new value can come in a minor release,
//! so a consumer must accept an unknown value.

/// One reason, with its cause and what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestRunReason {
    /// The kebab-case value in `fallback_reasons` and `refused`.
    pub name: &'static str,
    /// True when the reason refuses each fact of a test run process.
    pub run_level: bool,
    /// What happened.
    pub cause: &'static str,
    /// What to do.
    pub action: &'static str,
}

const fn reason(
    name: &'static str,
    run_level: bool,
    cause: &'static str,
    action: &'static str,
) -> TestRunReason {
    TestRunReason {
        name,
        run_level,
        cause,
        action,
    }
}

/// Each reason of `cache.test_run`.
pub const TEST_RUN_REASONS: &[TestRunReason] = &[
    reason(
        "no-facts",
        true,
        "the plan of this scope exists, but no Vitest process wrote facts",
        "check that the Vitest config loads fallowMutation() from fallow/vitest, and that FALLOW_MUTATION_TEST_RUN reaches the Vitest process",
    ),
    reason(
        "other-scope",
        true,
        "a test run of this commit used other scope flags",
        "give the test step the scope flags of the mutation step",
    ),
    reason(
        "format-mismatch",
        true,
        "the facts or the plan have a format of another fallow version",
        "use one fallow version for the test step and the mutation step",
    ),
    reason(
        "other-plan",
        true,
        "the facts belong to an earlier plan step of the same scope",
        "run the test step again through fallow mutation test-run",
    ),
    reason(
        "unreadable",
        true,
        "a facts file is not a regular file, or does not parse",
        "run the test step again; a test run that stopped can leave such a file",
    ),
    reason(
        "root-differs",
        true,
        "the test run started in another directory, or with --root",
        "start the test command from the root of the mutation run, with no --root",
    ),
    reason(
        "config-differs",
        true,
        "the test run used another Vitest config file than the mutation run",
        "use the same config, or give it to the mutation run with --runner-config",
    ),
    reason(
        "projects-differ",
        true,
        "the test run ran other Vitest projects than the mutation run",
        "give both steps the same projects (--project for Vitest, --runner-project for fallow)",
    ),
    reason(
        "unhandled-error",
        true,
        "the test run had an error outside each test file",
        "fix the error; the mutation run reports it as a baseline failure",
    ),
    reason(
        "hits-not-recorded",
        true,
        "a test recorded a hit of instrumented code, but its facts have no hit",
        "report a bug; the mutation run did its own dry run",
    ),
    reason(
        "watch-mode",
        true,
        "the test run used watch mode",
        "run the tests with vitest run",
    ),
    reason(
        "test-name-filter",
        true,
        "the test run used a test name filter (-t)",
        "run each test in the test step",
    ),
    reason(
        "shard",
        true,
        "the test run used --shard",
        "run one test step without --shard, or do not wrap a sharded step",
    ),
    reason(
        "isolate-false",
        true,
        "the config sets isolate: false, so module state crosses test files",
        "no fix; do not wrap such a test step",
    ),
    reason(
        "vm-pool",
        true,
        "the test run used a vmThreads or vmForks pool",
        "use another pool, or do not wrap such a test step",
    ),
    reason(
        "coverage-enabled",
        true,
        "the test run had coverage on, so it ran the original code and gave no facts",
        "run coverage in a plain step, or opt in with fallowMutation({ coverage: true }) and do not use the coverage report of that step",
    ),
    reason(
        "coverage-custom",
        true,
        "the test run used a custom coverage provider",
        "use the v8 or the istanbul provider in the test step",
    ),
    reason(
        "cli-option",
        true,
        "the test command gave a Vitest option that can change the tests, their results or their hits",
        "move the option to the Vitest config, or remove it from the test command; the plugin line names the option",
    ),
    reason(
        "unknown-options",
        true,
        "Vitest gave the plugin no start options",
        "start the tests with the Vitest command line or its API",
    ),
    reason(
        "run-interrupted",
        true,
        "the test run stopped before its end",
        "run the test step to its end",
    ),
    reason(
        "bail",
        true,
        "--bail stopped the test run after a failure",
        "fix the failure, or run the test step without --bail",
    ),
    reason(
        "setup-file-count",
        true,
        "the setup file of fallow ran more than one time in a test file",
        "report a bug; the mutation run did its own dry run",
    ),
    reason(
        "not-in-test-run",
        false,
        "the test run did not run the test file",
        "run each test file of the plan in the test step",
    ),
    reason(
        "not-in-plan",
        false,
        "the test run ran a file that is not a test file of the plan",
        "no action; the file is not in the dry run",
    ),
    reason(
        "key-changed",
        false,
        "an input of the dry-run key changed after the test run (a test file, a file that it imports, the config, the lockfile or a version)",
        "run both steps on the same commit, with no build or install between them",
    ),
    reason(
        "file-in-two-runs",
        false,
        "two Vitest processes of the test step ran the test file",
        "run each test file in one process",
    ),
    reason(
        "failed-test",
        false,
        "a test of the file failed in the test run",
        "no action; the dry run of the file reports the failure",
    ),
    reason(
        "retried-test",
        false,
        "a test of the file passed only after a retry",
        "no action; the dry run of the file shows the flaky test",
    ),
    reason(
        "file-error",
        false,
        "the test file had an error",
        "no action; the dry run of the file reports the error",
    ),
    reason(
        "browser-project",
        false,
        "the test file ran in a browser project",
        "no action; browser projects get their own dry run",
    ),
    reason(
        "file-in-two-projects",
        false,
        "two Vitest projects of one run ran the test file",
        "no action; the dry run runs the file in each project",
    ),
    reason(
        "no-hit-record",
        false,
        "a test ran without the setup file of fallow",
        "check that no setupFiles entry of the config replaces the list",
    ),
    reason(
        "module-not-finished",
        false,
        "the test file did not finish",
        "no action; the dry run runs the file",
    ),
    reason(
        "unknown-mutant",
        false,
        "the facts name a mutant outside the plan",
        "no action; the dry run runs the file",
    ),
    reason(
        "bound-file-changed",
        false,
        "a test file of the same earlier dry run changed its key",
        "no action; the dry run runs the file",
    ),
];

/// The reason named `name`.
#[must_use]
pub fn test_run_reason(name: &str) -> Option<&'static TestRunReason> {
    TEST_RUN_REASONS.iter().find(|reason| reason.name == name)
}
