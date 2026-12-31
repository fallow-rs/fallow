# `mutation --kill-matrix`: Redundant test evidence

```bash
fallow mutation --all --kill-matrix --format json --quiet
```

This opt-in mode runs all covering tests with bail disabled. It can increase execution time.
Read the matrix evidence status before you review candidates. Normal mode reports `kill-matrix-disabled` and no candidates.
Incomplete evidence also produces no candidates.

`kills` and `unique_kills` are arrays of mutant IDs.
Individual subsumers cover a candidate's full kill set. Other tests can also cover that set collectively.
Review each candidate separately, including equal kill sets. Removing equal candidates together can remove their shared protection.
A candidate does not prove safe removal. Baseline-failing tests cannot become candidates or subsumers.
After you remove a test, check the result with `--compare` and `--fail-on-regression` (see the regression gate).

Tests with runtime coverage and no observed kills appear separately. Zero kills do not prove that a test has no assertions.
Sole-file notes use observed instrumented-file coverage. Public-export notes use static test-file reach, without per-test export coverage claims.

The mutation JSON envelopes use the integer schema version `1`. The verdict document uses the string `"1"`.

The `kill_matrix` object has these fields:

| Field | Meaning |
|---|---|
| `status` | `complete`, `incomplete`, or `unavailable`, separate from mutation completion. |
| `reasons` | Evidence limitations, such as `kill-matrix-disabled`, `incomplete-mutant-results`, `baseline-failure`, `partial-mutation-run`, `missing-test-file-metadata`, or `unmatched-target`. |
| `tests` | Entries with `test_id`, `file`, `kills`, `unique_kills`, `subsuming_tests`, and `notes`. |
| `candidates` | Test IDs whose observed kill sets other tests cover. |
| `coverage_without_kills` | Test IDs with runtime coverage and no observed kills. |

Each mutant and attempt records `killing_tests` and `kill_matrix_complete`. The existing `killed_by` field keeps the first observed killer. Outside matrix mode, `killing_tests` is empty.

Matrix mode does not add the other tests of the covering test files to the retry of a survivor. A survivor that normal mode kills in that retry can stay `survived` in matrix mode, so the two modes can give different scores.

## `mutation --kill-matrix-for`: Check named tests

```bash
fallow mutation src/math.ts --kill-matrix-for "test/math.test.ts::adds" --format json --quiet
```

Use this mode to check whether specific tests are redundant without a full kill matrix. Repeat the flag for each target. A target is a test file (each test in it) or a test ID (`file::name`). It is exclusive with `--kill-matrix`.

- Only the mutants that a target test covers run. The other mutants are `pruned` with `prune_reason: "no-target-coverage"`.
- Each mutant runs its target tests with bail disabled. When no target kills it, the mutant is `not_killed_by_target`: no other test runs. After a target kill, the other covering tests run fastest first with bail enabled, up to the first failure. Only a kill by exactly one target test and no other test gets a retry. A retry that does not kill again with the same tests makes the mutant `flaky` and the target `incomplete`.
- This `target-first` mode has no score: `summary.score` is `null`, and `--min-score` exits `2`.
- `--kill-matrix-full` also runs the other covering tests of a mutant that no target kills, and retries the survivors as in normal mode. Each mutant then gets a normal status, and the run has a score. `kill_matrix.target_mode` is `target-first` or `full`. For deterministic tests, both modes give the same `kills`, `unique_kills` and `target_only_kills` for each target.
- `kill_matrix.targets` lists each target with the `test_ids` that it selects. A target that selects no test is `incomplete` with the reason `unmatched-target`, and the run goes on. The reason `not-a-test-file` means that the runner does not list the file. The reason `no-planned-code` means that the file reaches no planned code, for example a test that runs the code only in a child process. When no target selects a test, the run exits `2` with `FALLOW_MUTATION_TARGET_UNMATCHED`. When the dry run runs the file of no target, the run stops before the dry run. A test ID target that names a duplicate test ID (two tests of one file with the same title) exits `2` with `FALLOW_MUTATION_TARGET_DUPLICATE_TEST_ID`. A file target drops the duplicate IDs, and the `duplicate-test-ids` entry of `errors` names them.
- Each target has its own `status` (`complete` or `incomplete`) and `reasons`. Only the tests of a complete target can be candidates. `candidates` can be nonempty while the top-level `status` is `incomplete`.
- `kill_matrix.tests` has rows for target tests only. `unique_kills` are kills that no other test detects, target or not. `target_only_kills` lists kills that only other targets share, each with those `targets`. `subsuming_tests` is empty (note `subsumers-not-computed`).
- A target with kills and no `unique_kills` is a candidate. With `target_only_kills`, it stays redundant only while one of the sharing targets stays. Do not remove all sharing targets together.
- The evidence covers the planned scope only. A unique kill outside the scope is not visible.

## `mutation --mutants`: Check authored mutants

```bash
fallow mutation src/retry.ts --mutants authored.json --format json --quiet
```

An authored mutant is an edit that you write, for example a retry that skips its write. The document is a JSON array of entries with `id`, `source` (a root-relative path), `find`, `replace`, `intent` and `author`, and an optional `source_sha256` of the file. Unknown fields, a repeated `id`, an empty `find` and a `source` outside the root exit `2` with `FALLOW_MUTATION_AUTHORED_INVALID` before a test runs.

- Fallow applies each switchable edit in memory as a mutant with the operator `authored`. An authored edit without a switch host that changes runtime code runs as a whole-file overlay in a separate runner process after the switch run, with its temporary overlay file removed when that process exits. No authored text stays after the run ends or after a signal stops the run. After a `SIGKILL` or a power loss, the text stays until the next `fallow mutation` run with the same cache directory starts.
- Read the `authored` section, not `mutants`. Authored mutants do not count in `summary`, `functions`, the score or the exit code.
- `authored.mutants[].status` is a run status (`killed`, `survived`, ...) or `does_not_apply`. A `survived` entry is behavior that no test protects. Write a test that fails on that edit.
- For `does_not_apply`, read `reason`: `no-match` and `multiple-matches` (the `find` text must occur exactly once, overlapping matches count), `source-changed`, `parse-error`, `type-error` (with `--typecheck`, also for an edit that a test killed), `no-runtime-change` (an edit without a switch host that changes only comments or erasable TypeScript syntax), `not-switchable` (for example an overlay edit during `--kill-matrix-for`), `unsupported-file`, `file-skipped`, `out-of-scope` (the scope of the run does not select the file; pass the file as a path unless `mutation.ignore` or `ignorePatterns` excludes it).
- The report holds `patch_sha256`, never the `find` or `replace` text. `result` holds `mutant_id`, `line`, `column`, `span`, `function`, optional `mode` (`"overlay"` for whole-file overlays, absent for switch runs), `killed_by` and `covering_tests` of an applied entry. `timings.overlay_ms` records the wall time of the overlay pass. A repeat run gives the same bytes.
- `fallow mutation tasks --mutants authored.json` lists each `survived` or `no_coverage` authored mutant (including whole-file overlays) as a task with `operator: "authored"` and an `authored` object (`id`, `author`, `intent`, and optional `mode: "overlay"`). The code comes from the document. Without the document, or with an entry whose `patch_sha256` differs, the task has no code and `stale_reason` is `patch-missing` or `patch-changed`.
- `fallow mutation inspect <id> --mutants authored.json` takes the entry `id` or the `mutant_id` of an authored mutant and includes `authored.mode` for whole-file overlays.
- `fallow mutation --recheck --mutants authored.json` runs each open authored mutant (including whole-file overlays) again, also with `--mutant <id>`. Each entry must have the `patch_sha256` of the report (else exit `2`, `FALLOW_MUTATION_AUTHORED_INVALID`), and its file the `source_sha256` of the report (else `FALLOW_MUTATION_SOURCE_CHANGED`). The merged report keeps `result.mode` on new and carried entries. Earlier `does_not_apply` entries (including `not-switchable` entries from older reports) are not selected; run `fallow mutation --mutants authored.json` again to run them.
- In `--verdicts`, a `review_key` can be the entry `id` or the `mutant_id` of an authored mutant. A verdict for a `survived` overlay result gives `equivalent`, and a verdict for `no-runtime-change` is `deferred`. The verdict changes only the `authored` section.
- `--typecheck` checks whole-file overlay edits too. An overlay edit that fails type-checking reports `does_not_apply` with `reason: "type-error"`.
- `--typecheck` checks the survivors after their tests. `--typecheck=all` (config `mutation.typecheck: "all"`) checks each covered mutant before its tests: a mutant with a new type error is `compile_error` with `rejected_before_tests: true` and runs no test. Such a mutant makes the evidence of `--kill-matrix` incomplete, so use `--typecheck` without `all` for matrix evidence. `--typecheck=all` also removes type-invalid mutants that a test would kill from the score, so compare scores of the same `typecheck.mode` only.
- `--mutants` does not combine with `--plan`.

## `mutation tasks`: Read the covering tests and the recheck command

Each entry of `tasks` has two optional fields for the next test:

| Field | Meaning |
|---|---|
| `covering_tests` | The test files that reached the mutant, as `{ "file", "tests" }`. The highest `tests` count is first, then the path order. Absent when no test reached the mutant. |
| `recheck` | The shell command that runs only this mutant again. Absent for a stale task. |

- For a new test, look first at the first file of `covering_tests`.
- A task does not say that a mutant is static. Find the `mutant_id` in `mutants[]` of the run report. When that entry has `static_mutant: true`, use `test_reach` of the task instead of `covering_tests`. Each test that loads the module covers a static mutant.
- Write the test, then run `recheck` from the project root. Add `--format json --quiet` to read the result.
- `recheck` repeats the `--report` and `--config` of the `tasks` call. For an authored task, it also repeats `--mutants`.
- A recheck runs the project tests. The result is in `recheck.mutants[0].outcome`. The exit code is `0` also when the mutant survives.
- `covering_test_files` has the same files in path order.

## `mutation export`: Give a report to a person or a dashboard

`fallow mutation export` reads the report of the last run, or `--report <file>`, and runs no code. Each mutated file must be as the run saw it, else the command exits `2`.

```bash
fallow mutation export -o mutation-report.json                         # schema JSON for a dashboard
fallow mutation export --export-format html -o mutation-report.html    # one HTML page for a reader
```

- Use HTML only when a person wants to read the report. For your own work, read `fallow mutation tasks --format json --quiet`.
- The HTML page has no script and sends no request. It holds file names, test names and code excerpts, so do not publish it for a private project without permission.
- `--format json` does not change the page. It gives structured errors.
- A partial run shows its reasons in the page. The score with uncovered mutants can be lower than `summary.score`.

## `mutation claims`: Check a defect claim against a control

```bash
fallow mutation claims --claims claims.json --format json --quiet
```

A claim names a test that fails on the current code, a control on which the test must pass, and a quoted authority. The document is `{"schema_version": "1", "claims": [...]}`. Each claim has `id`, `test` (`file` and the runner test `id`, as in `killed_by`), `authority` (`file`, 1-based `line`, `text`) and `control` with exactly one key: `ref` (a git ref) or `patch` (a root-relative patch that must not change the test file). An invalid document, a path outside the root, a missing test file, a ref that is not a commit and a patch that does not apply exit `2` with `FALLOW_MUTATION_CLAIMS_INVALID` before a test runs.

- The test runs 3 times on the current code, 3 times on the control and 3 times on a placebo: the current code in a separate checkout. A `ref` control runs the test file of the worktree on the code of the ref.
- Read `claims[].verdict`. The first rule that matches decides: `error-not-assertion`, `passes-on-current`, `unstable`, `fails-on-control`, `stale-authority`, `placebo-flip`, `confirmed`.
- Report a defect only for `confirmed`. `placebo-flip` means the result depends on the checkout (for example an ignored file), not on the code. `stale-authority` means the quoted text does not start on the cited line.
- A test can write project files. `changed_paths` lists each path that the runs changed. Fallow itself writes no project file.
- The exit code is `0` for each valid document. The command changes no mutation score and no gate. A repeat run gives the same bytes.
- The command runs the tests on the code of the control ref. Use only a ref that you trust.

## `mutation verify-tests`: Check that changed tests detect the change

```bash
fallow mutation verify-tests --base origin/main --format json --quiet
```

Use this after you write a regression test for a fix. The command selects the runner test files that changed against the merge base of `--base` and `HEAD` (with the worktree changes). It runs each file 3 times on the head code, then 3 times on the base code with the head test file. Other changed files, such as fixtures and test helpers, stay at the base version.

- Read `test_files[].tests[].verdict`: `fail-to-pass` (the test detects the change), `passes-on-base`, `fails-on-head`, `setup-or-import-error`, `timeout` or `flaky`. A test that imports an export that the base code does not have is `setup-or-import-error`, not `fail-to-pass`.
- A file with `status` `no-tests` reported no test on the head code; `head_runs` tells why. With `production_changed` false, only test files differ from the base, so the tests run on the head code only and a green test is `passes-on-base`.
- Exit code `1` when `summary.passed` is false: a test does not pass on each head run, a file reports no test, or no test is `fail-to-pass` while production files changed. Exit code `2` for an invalid base ref (`FALLOW_MUTATION_VERIFY_TESTS_INVALID`). No selected test file exits `0`.
- The human output prints one count for the `passes-on-base` tests of each file. The JSON output lists each test.
- The command runs the project tests on the base code. Use only a base ref that you trust.

## `mutation laws`: Check the laws that a project adopts

```bash
fallow mutation laws --laws laws.json --format json --quiet
```

A law names an export (`target.file`, `target.export`), a predicate, the cases, a calibration and optional authored mutants. The document is `{"schema_version": "1", "laws": [...]}`. The predicate `kind` is `equals` (`expected`), `symmetry` (`swap`: two argument positions), `round-trip` (`inverse`: an export of the same module) or `idempotent`. `equality` is `exact` (default) or `absolute` with `tolerance`. `calibration` has a `case` on which the law must hold and a `wrong` value that the law must reject. `challenge` holds entries of the `--mutants` format. Arguments and values use the replay encoding. An invalid document, a missing target or challenge file and a challenge that gives no mutant exit `2` with `FALLOW_MUTATION_LAWS_INVALID` before a call runs.

- Read `laws[].calibration.status` first. When it is `failed`, each case is `not-checked`.
- Read `laws[].cases[].verdict`: `not-checked`, `error`, `unstable`, `violated` (with `left` and `right`) or `holds`. Report a defect only for `violated`, and name the law as its authority.
- Read `laws[].challenge[].status`: `caught`, `error-not-predicate` or `missed`. A throw of a mutant is no catch.
- A method is no export: add a small project module that calls it, and name that module as the target.
- The exit code is `0` for each valid document. The command changes no mutation score and no gate. A repeat run gives the same bytes. The calls run project code.

## Static survivors: Find the test file for an assertion

A mutant with `static_mutant: true` runs while a module loads, for example in `export const LABEL = "x"`. Each test that loads the module covers it, so `covering_tests` can list hundreds of tests. Do not read `covering_tests` to choose a test file for such a survivor. Read `test_reach` in the run report, in `fallow mutation tasks` or in `fallow mutation inspect`:

- `test_reach.tests` lists the test files that reference the export in `test_reach.export_name`. Add the assertion of the value to one of these files.
- `reach: "transitive"` with no `tests` means that no test file names the export. A test reaches it only through other modules. Assert the value through the module that uses it, or import the export in a test.
- `reach: "none"` with no `tests` means that tests load the file, but no test file names the export. Import the export in a test and assert the value.
- A static survivor outside each value export declaration has no `test_reach`.

## `mutation inspect --replay`: Find a test input for a survivor

```bash
fallow mutation inspect <mutant-id> --replay --args '[2, 3]' --format json --quiet
```

The replay calls the export that holds the mutated function with `--args` on the original and on the mutant, three times each, in turns. It runs project code, but no test. Read `replay.verdict`:

- `witness`: each side repeats its result, and the sides differ. Read `calls[]` of the `original` side. When its `outcome` is `returned`, write a test with this input that asserts that `value`. When its `outcome` is `threw`, assert that the call throws (`value.name`, `value.message`).
- `no_witness_found`: this input shows no difference. Try another input. This verdict never means that the mutant is equivalent.
- `unstable`: one side changes between calls (for example `crypto.randomUUID()`). Do not use the difference as a test oracle.
- `timeout`, `not_callable`, `not_replayable`: read `replay.reason`. A function that no callable export holds (a method of a class or of an object literal, or a local function) needs `--export <name>` of an export that calls it. `--call-timeout 30s` gives a slow call more time.

Without `--args`, the replay uses up to 3 inputs that `fallow mutation --record-args values` recorded (`replay.input.source` is `recorded`, with its `input_id`; `replay.inputs_checked` counts the inputs that ran). The values stay in the local cache, and the inspect output shows them, so keep that output local. The run report shows only counts and reasons under `recording`.

Each call runs in a new worker with a fresh module, a clock that starts at a fixed time, and a fixed `Math.random` seed. Arguments and results use the replay encoding: JSON, plus objects with a `$replay` tag for values that JSON cannot hold. Decode them when you write the test: `{"$replay": "undefined"}` is `undefined`, `{"$replay": "number", "value": "NaN"}` is `NaN`, `{"$replay": "bigint", "value": "12"}` is `12n`, and `map`, `set`, `date`, `regexp` and `bytes` are a `Map`, a `Set`, a `Date`, a `RegExp` and a typed array. Only the Vitest and `node:test` runners replay.

## `mutation --operators reverted-change`: Check that tests detect each change

```bash
fallow mutation --changed-since main --operators reverted-change --record-args values --format json --quiet
```

The opt-in operator `reverted-change` runs each changed function with its body at the merge base of the base ref. It needs a changed scope with a git base ref. A `--diff-file`, `--all` or path scope gives no such mutant, and `reverted_changes.note` says why.

The mutants stay out of `summary`, `functions`, the `mutation-min-score` and `mutation-min-coverage` gates, `fallow mutation tasks` and `--recheck`. Read the `reverted_changes` object:

| Field | Meaning |
|---|---|
| `counts` | The number of changed functions for each outcome. |
| `changes` | One entry for each changed function with a mutant: `mutant_id`, `file`, `function`, `function_line`, `status`, `outcome`, `inputs_checked`. |
| `skipped` | Changed functions without a mutant, with `reason`: `signature-changed`, `kind-changed`, `body-form-changed`, `directives-changed`, `empty-body`, `hoisting-changed` or `base-does-not-fit`. |

The `outcome` is `detected`, `unprotected`, `no_difference_found`, `survived`, `compile_error`, `no_coverage` or `inconclusive`. An `unprotected` change has a recorded input that gives a different result on the base body; read the `witness` of the mutant in the run report. A `no_difference_found` change is often a refactor. A surviving mutant reports an unprotected behavior change, not a defect.

Add `--divergences` to replay each recorded input of each changed function on the base body and on the head body, whatever the test result. It needs `--operators reverted-change` and `--record-args values`, or the run exits 2. Each change then has `divergences` (`input_id`, `export`, `base`, `head`; each side has `outcome`, `value`, `text`), `inputs_replayed` and `inputs_unstable`. A divergence is a behavior change, not a defect: an intended change diverges too. An `unprotected` change with a divergence is a behavior change that no test pins. The replay runs each recorded input in the cache. An input without a stable result, a module load that throws, an export that is no function, or a base body that throws a `ReferenceError` for a name that the head file removed, counts in `inputs_unstable` and is never a divergence. The base body runs in the head file, so a divergence is the behavior change of that function alone: the rest of the file stays at head. `--plan` refuses `--divergences`.

## `mutation --survivor-causes`: Why a survivor survived

```bash
fallow mutation --changed-since main --survivor-causes --format json --quiet
```

After the mutant runs, Fallow runs the tests once more with no active mutant. At each pure expression site (no call, assignment, update or `await`), the run compares the original value with the value of each mutant. Each `survived` mutant of such a site gets `cause`:

| `cause.kind` | `cause.wanted` | Next test |
|---|---|---|
| `branch-never-taken` | `true-condition` or `false-condition` | A test where the condition has that value |
| `not-infected` | `different-value` | Inputs where the original and the changed expression differ. `operands` lists up to 3 observed pairs that did not differ (numbers, booleans, `null`, `undefined` only) |
| `not-observed` | `assertion` | An assertion on the result in a test of `infected_by`: that test already changed the value |

`cause` is advisory. It never changes a status, the score or the exit code. `fallow mutation tasks` copies it into each survived task. A survivor of an impure site has no `cause`; `survivor_causes.unclassified` counts them, and `survivor_causes.error` says why the pass gave no observation.

Each `killed` mutant also has `failure_kind`: `assertion`, `error` or `timeout`. A kill by `error` can come from a crash of the changed code, not from a check of its result. `summary.killed_by_error` counts them; a cached or resumed kill has no `failure_kind`.

## `mutation test-run`: Dry-run facts from the test step

```bash
fallow mutation test-run --base main -- npx vitest run   # the test step, Vitest only
fallow mutation --base main --format json --quiet        # the mutation step, same scope, same workspace
```

The project needs `fallow` in `devDependencies` (the version of the CLI) and `plugins: [fallowMutation()]` from `fallow/vitest` in the Vitest config; the plugin does nothing in each other run. The wrapper exits with the exit code of the test command. When it cannot plan, it prints one line and runs the command without the plan. Use it in a CI job in which the next step runs `fallow mutation`, not for a local test run.

- Give both steps the same scope flags; in CI use the same ref string in both steps.
- `cache.test_run` absent means that no test step planned this scope or another scope of this commit.
- Read `cache.test_run.refused` first. When it is set, `fallback_reasons` holds that value for each file. `no-facts`: the Vitest config did not load the plugin, or the variable did not reach Vitest. `other-scope`: the scope flags differ.
- Runs with `--shard`, `-t`, `--no-isolate`, watch mode or a Vitest command-line option that can change the tests give no facts.
- A run with coverage on gives no facts (`coverage-enabled`) and stays a plain run. `fallowMutation({ coverage: true })` accepts the V8 and the Istanbul provider, but then the coverage report of the planned files is not valid.
## Gates: `--min-score` and `--min-coverage`

```bash
fallow mutation --min-score 80 --min-coverage 80 --format json --quiet
```

- When `errors[]` has the code `unreliable-baseline`, tests that passed in the dry run and in a later run also failed with no active mutant, for example because the host had no free network port. A run with a minimum then exits `2` with `FALLOW_MUTATION_UNRELIABLE_BASELINE`, and its gate entries are `skipped`. The completion is `partial`. Do not use the results. Run again, for example with a lower `--concurrency`. A report without this code is not proof of a reliable run.
- When the tests share files, a database or a port, parallel companions can cause wrong kills. After the retries, one companion runs the doubtful kills again. A kill after an earlier pass that does not repeat is `survived`, and each other one is `flaky`. Some wrong kills can stay, and the score does not count a `flaky` mutant. For an exact score of such a project, use `--concurrency 1 --no-cache`.
- When `errors[]` has the code `unproven-kill`, no control run proves the kill of that mutant: its killing test also fails with no active mutant, or the control runs gave no result. The mutant is `runtime_error` and not in `summary.score`, but the `--min-score` gate counts it as a survivor. The gate entry gives their number in `observed_adjustment.count`. When each kill of a run is unproven, `summary.score` is `null` and the gate compares 0%. Repair the flaky test, then run again.
- `summary.unchecked_kills` counts `pending` mutants whose kill had no control run before the time budget or a signal ended the run (`pending_reason` `time-budget` or `interrupted`). `summary.no_passing_test` counts `pending` mutants that did not run because their tests no longer pass (`pending_reason` `no-passing-test`). The gates leave both groups out, so read these counts before you trust a passed gate.
- `--min-score <0-100>` (or `mutation.minScore`) compares `summary.score * 100` against the minimum and emits `gate_outcomes["mutation-min-score"]`. `no_coverage` mutants stay out of `summary.score`.
- `--min-coverage <0-100>` (or `mutation.minCoverage`) compares `summary.coverage * 100` against the minimum and emits `gate_outcomes["mutation-min-coverage"]`. Because `summary.coverage` measures the full plan, this gate works on both capped (`--max-mutants`) and uncapped runs.
- Each CLI flag overrides its config key. Either failing gate exits with code `1`. When the measured value is `null`, that gate reports `status: "skipped"` and exits `0`. `--recheck` conflicts with both flags and ignores both config keys.

## Gate: `--compare` with `--fail-on-regression`

```bash
fallow mutation src --format json --quiet -o .fallow/before.json   # old tests
fallow mutation src --compare .fallow/before.json --fail-on-regression --format json --quiet
```

Use this gate after you remove or change tests over unchanged production code. Use the same paths and options for both runs, and leave out `--kill-matrix`, because it makes more mutants `flaky`. Without `--fail-on-regression`, `--compare` lists the changes and exits `0`.

- Exit `0`, `compare.gate.verdict: "pass"`: this run detects each mutant that the saved report detects.
- Exit `1`, verdict `fail`: `compare.regressed` mutants are now `survived` or `no_coverage`. Read `compare.mutants[]` with `change: "regressed"`. `previous_killing_tests` names the tests that detected each one. Restore such a test, or add an assertion that detects the mutant.
- Exit `2`, code `FALLOW_MUTATION_COMPARE_INCOMPLETE`: no verdict. The `message` has the causes and `help` has the repair. Do not read this as a pass or as a loss. `compare.gate.reasons[]` in the report file has `reason` (`no-detected-mutant`, `production-changed`, `file-not-in-run`, `no-digest`, `mutant-not-in-run`, `no-test-result`, `flaky` or `clock-timeout`) with `files` or `mutants`. A partial run has no `compare` object.
- `gate_outcomes["mutation-regression"]` has the same verdict, with `status: "skipped"` when there is none.
- A pass does not prove that a removed test is safe to delete. A test can protect a contract that no mutant changes. Never delete a test only because this gate passes.

## Setup timeout

`--setup-timeout <duration>` (default `2m`) sets the wait limit for runner startup, each dry-run test file, and reload. Set `mutation.setupTimeout` in config to persist a longer value such as `"5m"`; `--setup-timeout` takes precedence. Multi-file dry runs reset this timer after each completed test file, while a single hung file still fails at the limit.

## Skipping static mutants

`--ignore-static` (or `mutation.ignoreStatic: true` in config, default `false`) skips covered static mutants without running tests. Pass `--no-ignore-static` on the CLI to run static mutants when `mutation.ignoreStatic` is `true`.

- Skipped static mutants get `status: "pruned"`, `prune_reason: "ignored-static"`, and `static_mutant: true`.
- They stay out of `summary.score` and `functions[].score`, and leave `completion.status` as `complete`.
- `summary.ignored_static` reports the skipped static count and is omitted when `0`.
- `summary.coverage` still counts them as covered because the dry run proved test reach.
- Uncovered static mutants stay `no_coverage`. Authored mutants (`--mutants`) stay unaffected.
- `--plan` rejects `--ignore-static` and `--no-ignore-static` with exit code `2` because static mutants require a dry run. `--recheck` rejects both flags and ignores `mutation.ignoreStatic`.

## `mutation --plan --skipped`: List the equivalent mutants

```bash
fallow mutation --plan --skipped --format json --quiet
```

A plan and a run leave out the mutants that a syntactic rule proves equivalent, such as `x * 1` to `x / 1`. No test can kill these mutants, so do not write a test for them.
The reason `literal-truth` also has duplicates: the edit of `if ("a")` to `if ("")` gives the same program as the kept `negate-condition` mutant `if (false)`. A test can kill both. Write the test for the kept mutant in `mutants`.
This command runs no code. It adds `skipped` (`mutant_id`, `operator`, `reason`, `location`, `change`) and `counts.skipped_by_reason`. The records are not in `mutants` or `counts.total`.
The reasons are `identity-operand`, `literal-truth`, `void-operand`, `bare-string`, `proven-comparison`, and `never-nullish`. `--skipped` without `--plan` exits with code 2.
