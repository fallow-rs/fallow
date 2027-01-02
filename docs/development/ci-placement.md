# CI placement

This document says where each check runs: on a pull request, on push to
`main`, on a schedule, or behind a label. Read it when you add or move a
workflow or a job. The local gate commands are in
[quality gates](quality-gates.md).

The repository uses the GitHub free plan: 20 concurrent jobs, and 5 of them on
macOS. Every job in a pull request run takes a runner slot from the other open
pull requests, so a long queue slows every pull request. For this reason, a
check runs on pull requests only when it must run there. The other checks run
on push to `main`, on a schedule, or with the `ci:perf` label. A failure that
shows only on `main` is fixed in the next commit on `main`. The release gate
stops a release until `main` is green.

Concurrency follows the same goal. On a pull request, a new push cancels the
older run. On `main`, a new push cancels the older push run of most
workflows, because `main` gets many merges a day and only the newest commit
needs a result. `CI` is the exception: a started push run on `main` always
finishes. The README badge shows the last `CI` run on `main`, and a cancelled
run shows as failing. Miri takes longer than the gap between most merges, so a
cancelling group left no finished `CI` run on `main`. The push runs of `CI`
still share one group, so a newer push replaces a run that waits in the queue.
In a burst of merges, `CI` then tests the newest commit and skips the queued
ones between. A replaced queued run shows as cancelled, and the README badge
can show that state until the next run finishes.
The release commit, with a message that starts with `chore: release v`, and
manual or scheduled runs get a concurrency group of their own. Nothing cancels
them, so the release gate always gets a result for the release commit.

On pull requests:

- `CI` (`ci.yml`). Its jobs include the required status checks on `main`.
- `Commitlint` (job `Commit messages`).
- `Protocol parity`, when `crates/cli/Cargo.toml` or `Cargo.lock` changes.
- `PGO Validate`, when `scripts/pgo-train.sh`,
  `.github/scripts/pgo-compare.mjs`, `.github/scripts/pgo-profile-match.mjs`,
  `.github/scripts/pgo-build-log.mjs`, `benchmarks/download-fixtures.mjs`,
  `.github/actions/setup-rust/**`, `.github/actions/pgo-train/**`,
  `.cargo/config.toml`, `release.yml`, `pgo-validate.yml`, `Cargo.toml`, or
  `rust-toolchain.toml` changes. It skips Dependabot Cargo branches. For
  `Cargo.toml`, it runs only when a `[profile.release]` or
  `[profile.release.package.*]` section changes. For `release.yml`, it runs
  only when the top-level `env` or the `pgo-profile` or `build` job changes.
  `scripts/pgo-validate-inputs.mjs` makes this decision and runs the
  comparison when it cannot read the diff. It
  compares a PGO build with a base build of the same pull request. A weekly
  run on `main` covers dependency changes.
- `PGO Release Profile` (`pgo-release-profile.yml`), only on the release pull
  request. Its path filter is `CHANGELOG.md`, which other pull requests do
  not change, and its jobs run only for a `chore/release-v*` branch of this
  repository. It trains the PGO profiles of the release ahead of the release
  dispatch. It is not a required check and has no push trigger, so it is not
  in `REQUIRED_WORKFLOWS`. Rule 3 of "Rule for new workflows" allows it.
- `Test GitHub Action`, when its own paths change.

On push to `main` only (each one also has `workflow_dispatch`):

- `Coverage`, with the coverage floor.
- `Cross-Architecture`.
- `Ecosystem CI`, when Rust sources or `tests/ecosystem/**` change. It is not
  a required check and its analysis step never fails, so it does not run on
  pull requests.
- `Fuzz Smoke`, which also runs every week.
- `Scorecard`.
- The Rust leg of `CodeQL`. Its analysis takes 45 to 75 minutes, longer than
  `CI` on most pull requests. It is not a required check, so
  `ship-wait-checks.mjs --commit` does not wait for a `CodeQL` run. It lists an
  unfinished run and fails on a failed one. A pull request analyzes Rust only when it
  changes `.github/codeql/**` or `codeql.yml`. The JavaScript and TypeScript
  leg and the Actions leg still run on each pull request. On `main`, a newer
  push replaces a queued analysis but never cancels a started one, because a
  cancelled analysis uploads a failed run to code scanning.
- `osv-scanner ignores`, which also runs every week. It fails when an
  `IgnoredVulns` entry matches no advisory in its lockfile.

Each night on `main`, on the push of the release commit, and on a pull
request only with the `ci:perf` label:

- `Benchmarks` (CodSpeed). Every CodSpeed job lives in this workflow, because
  CodSpeed takes the results for one commit from one workflow run. Other
  pushes to `main` start the workflow, but every job skips. See
  [Benchmarking](../benchmarking.md#when-codspeed-runs).

Add the `ci:perf` label to a pull request that changes a hot path. The label event starts the run.
Add the `ci:walltime` label to a pull request from a branch of this
repository to measure the head commit with the CodSpeed walltime jobs. That label event starts one walltime run, and a later push does
not start it again. A pull request
without the label starts these workflows, but every job skips and uses no
runner, except one.

The `Perf label for cache formats` job of `Benchmarks` runs on each pull
request event that the workflow paths match, also on a label event. It fails when the branch bumps
`CACHE_VERSION` or `DUPLICATION_CACHE_VERSION` (`crates/extract/src/cache/types.rs`)
or `GRAPH_CACHE_VERSION` (`crates/graph/src/cache/mod.rs`) and the pull
request has no `ci:perf` label. The benchmarks load and save these caches,
so a format change can change the time of each warm run. Add the label to
fix the failure. The label event starts a new run, and the job passes.

```bash
node scripts/check-perf-label.mjs --base origin/main --labels-json '[]'
```

By hand only: `Release Instrument` (`release-instrument.yml`). It builds and
tests `@fallow-cli/instrument` on eight platforms, with two builds and two
tests on macOS runners. On pull requests, the `Instrument package` job of `CI` packs
the Linux x64 addon and tests that tarball. Run the workflow with
`publish=false` on a branch that changes the build or the core version.

`CI` uses no macOS runner. The `VS Code target host` job runs the Linux and
Windows legs. The darwin-x64 leg runs in `Release Validation`: every night, on the
release pull request, and in a release without a validation proof. The release `vscode-host-smoke`
job also loads the darwin-x64 extension before the publish jobs can start. On
busy days, the macOS queue held a `CI` run on `main` for up to two hours.

On a schedule only: `Branch Coverage`, `Ecosystem (Full)`, `Oracle Seeds`,
and `Release Validation`. `Branch Coverage` runs every week and with
`workflow_dispatch`. It runs `cargo llvm-cov --branch` on the pinned nightly of
`Fuzz Smoke`, because `--branch` needs a nightly compiler. It writes line and
branch coverage to the job summary. It has no floor and does not gate a
release.

`Release Validation` runs all its jobs every night on `main`, so a fault or a
changed runner image shows the next morning and not on the day of a release. A
scheduled run fails when the CLI is above the budget in
`benchmarks/ledger/binary-size.json`, with the same limits as a release. See
[CLI binary size](../benchmarking.md#cli-binary-size). One run takes about 520
runner-minutes (140 on macOS), so the nightly runs take about 15,600
runner-minutes each month. All of them use free standard runners.

`Release Validation` also runs on the release pull request, and the release
reuses that result. See "Validation of the release pull request" in the
[release procedure](release-procedure.md). Another pull request starts a run
only when it changes `CHANGELOG.md`, and then every job is skipped.

`Oracle Seeds` runs every day and with `workflow_dispatch`. It runs the
ignored seed sweep of the cache model tests over a wide seed range. Pull
request CI runs the same tests with the fixed `PR_SEEDS` only. Each scheduled
run starts at a new seed number, so the sweep searches new sequences. A
failure writes the failing template and steps to the job summary, with the
seed range that runs them again. Add the sequence to `REGRESSIONS` in
`crates/engine/tests/integration/cache_model/sequences.rs` when you fix the
cause. The sweep does not gate a release.

`scripts/warm-parity.mjs` is the long form of the same check on a built
binary. It changes a project copy, runs with the earlier cache, and compares
the report with a `--no-cache` run. It covers changes that the Rust model does
not make: a git branch switch, a damaged cache file, two processes at once,
and two fallow versions on one cache. Run it by hand before you merge a change
to a cache key or to the content of a cache. Add each failure to `REGRESSIONS`.

```bash
node scripts/warm-parity.mjs --bin target/release/fallow --work /tmp/warm-parity \
  --project monorepo --project tests/fixtures/nextjs-project --sequences 2000
```

`--warnings` also compares the warning lines on stderr. `--other-bin` names a
second fallow binary. Without it, the `other-binary` step does nothing.
Three results of the harness are known:

- [#6993](https://github.com/fallow-rs/fallow/issues/6993) is open. A warm run
  does not repeat the warning about a `tsconfig.json` that does not load. Only
  a run with `--warnings` shows it.
- [#6992](https://github.com/fallow-rs/fallow/issues/6992) is closed as not
  planned. A warm run can keep an `unresolved-import` finding after the folder
  of an installed package goes away, when the import has a query such as
  `?raw`. No public project showed it.
- [#6994](https://github.com/fallow-rs/fallow/issues/6994) is closed as not
  planned. The report can be wrong after the `damage-cache` step. Only
  constructed damage shows it. A crash or a hang of a release binary after
  this step is a defect.

A second job runs the seed sweep of the mutation result cache model in
`crates/mutation-runner/src/mutation/cache_model`. Each of its steps runs the real Vitest
or `bun test` runner, so a step costs much more than an analysis run. Pull
request CI runs its regression sequences, two fixed seeds, and the read-set
tests in the `Test` job, which installs Node, Bun and the
`tools/mutation-runner` packages. The scheduled job runs 100 new seeds a day.

The same job runs the seed sweep of the reach selection differential in
`crates/mutation-runner/src/mutation/cache_model/reach_differential.rs`. Each seed
generates a small Vitest project and one change of it (see `reach_gen.rs`).
The test writes the reach record before the change. After the change, it
compares a run with `--reach-selection on` with a full run: reach selection
off, no cache, and the kill matrix. A dropped test file must cover no mutant
and fail no test of the full run, and must kill no static mutant. Each
mutant must get the same status in both runs. A failing seed prints the
smallest project that still differs. Pull request CI runs `PR_SEEDS` and the
named projects of `REGRESSIONS`. Each named project fails when the fix of one
known wrong drop is taken out. Run more seeds by hand:

```bash
FALLOW_MUTATION_E2E_REQUIRED=1 FALLOW_MUTATION_REACH_MODEL_SEEDS=50 \
  FALLOW_MUTATION_REACH_MODEL_SEED_START=1000 \
  cargo test -p fallow-mutation-runner --lib mutation::cache_model::reach_differential::reach_seed_sweep -- --ignored --exact
```

The scheduled job also runs 100 new seeds of the reach selection differential a day.

A third job runs the seed sweep of the permutation oracle in
`crates/cli/tests/integration/permutation`. The test build of the CLI has the
`permutation-hook` feature of `fallow-config`. With `FALLOW_PERMUTATION_SEED`
set, the hook permutes the files and config candidates of the parallel source
walk and the discovered workspace list. The oracle runs `dead-code`, `duplication`,
`health`, `audit` and `trace` in each `--format` on a generated monorepo,
with and without the seed, and the output bytes must be the same. Only the
measured durations and the telemetry run id are removed before the compare.
The oracle fails when a run without the seed exits 2, so a command and format
pair that the CLI rejects cannot pass. A separate test shows that the test
binary has the hook. Pull request CI runs one fixed project seed with two
permutation seeds per template. The scheduled job runs 60 new project seeds a
day.

A fourth job runs the seed sweep of the platform oracle in
`crates/cli/tests/integration/platform`. Each seed generates a project, writes
it once with LF line endings and once with CRLF or mixed line endings, and
compares the output of `dead-code`, `duplication`, `health` and `audit` in each
format. It also saves a baseline in each form and applies it in the other
form. Pull request CI runs fixed seeds and the seam property tests, which feed
backslash and drive-root paths into the path key code. The scheduled job runs
40 new seeds a day.

A fifth job runs the seed sweep of the surface differential in
`crates/mcp/tests/integration/surface_differential`. The oracle generates a
monorepo and runs each surface on its real path: the `fallow` binary, the
`fallow-mcp` binary over stdio (typed route and CLI route), the `fallow-lsp`
binary over the Language Server Protocol, the `fallow_engine::programmatic` calls of the Node
bindings, and the built Node bindings when `FALLOW_SURFACE_NODE_ADDON` names
the `crates/napi` directory. It compares normalized facts, not wire formats:

- the dead-code findings with paths, lines, columns and finding ids, and the
  editor diagnostics at the same positions with the same ids;
- the clone groups and families in report order, on each scope that covers
  every file (`--changed-since`, an empty `--baseline`, and `audit`);
- each dependency and export trace against the report;
- the effect of `FALLOW_CACHE_DIR` and `FALLOW_CACHE_MAX_SIZE` on each
  surface;
- the effect of each config option in `options.rs` on each CLI format, the MCP
  server, and the language server. A separate test verifies that `CASES` and
  `pending_options.txt` cover every option in `schema.json`. Known gaps live in
  `GAPS` and fail as soon as a surface starts showing the effect.

Pull request CI runs three fixed project seeds without the Node bindings in
the `fallow-mcp` integration tests. The scheduled job builds the Node
bindings and runs 100 new project seeds a day. On pull requests, the `Check`
partitions also run the report comparisons between the CLI and MCP. The
`NAPI package` job runs them with the built addon. The tests compare each
gate and analysis on one fixture through the CLI, MCP and each available
Node export.

By hand only: `VS Code Watch Loop` (`workflow_dispatch`). It builds the CLI,
the language server and the extension of the selected ref on Linux and on
Windows. Then it drives a real VS Code with
`editors/vscode/scripts/watch-loop-harness.mjs`. The harness saves
`.fallowrc.json` once and counts the analysis runs, the cancelled runs and the
`[error]` lines of the Output channel for 60 seconds. A second scenario
rewrites the config with the same bytes each second, as a virus scanner or a
sync client does. The job fails when a scenario starts more than 2 runs, any
cancelled run, or any `[error]` line. The job summary gives the counts, and the
artifact holds the screenshots and the logs. The `repository` input opens a
public project in place of the small fixture. Start it for a change to the
watched-file events, the analysis scheduler or the stderr log filter. A full
run takes about 10 minutes and needs a Windows runner, so it does not run on
pull requests or in a release.

## Oracle proof

An oracle is a test that compares two results that must agree, for example a
warm cache run and a `--no-cache` run. The cache model tests in
`crates/engine/tests/integration/cache_model` are an oracle. The result
cache model tests in `crates/mutation-runner/src/mutation/cache_model`, the permutation
oracle in `crates/cli/tests/integration/permutation`, the platform oracle in
`crates/cli/tests/integration/platform` and the surface differential in
`crates/mcp/tests/integration/surface_differential` are others. Each
oracle must fail on the parent of a named fix commit and pass on the fix
commit, or it does not catch that bug class. `node scripts/oracle-proof.mjs <oracle>` shows this.
It checks out `fix^` and `fix` in temporary worktrees, puts the current oracle
on each commit, builds it, and runs it. A build failure is a tool error (exit
2), not a failing oracle. `--list` names the oracles and their fix commits. A
fix commit can narrow the oracle to its own tests, when the commit does not
have a later fix that the other tests need, and it can name its own build
command for a commit with an older test layout. To add an oracle, add a module
under `scripts/oracle-proof/` with its fix commits, its port step and its
commands, and register it in `ORACLES`.

## Prose-only main scheduling

CI and Coverage still start on every push to main. Ordinary CI pull requests
keep shallow change-detection checkout and skip the main-only detector setup.
Their shared
`scripts/ci-change-policy.mjs` helper compares the full pushed range from the
event's `before` SHA to its `after` SHA. Only modifications confined to
`docs/development/ai-tooling.md` and `docs/development/review-routing.md`
skip heavy CI jobs and fresh coverage. Typos, script policy tests, formatting,
and documentation checks still run. These guides have no runtime or build
consumers. Keep the allowlist explicit and review consumers before extending it.

A newer push can replace the queued run of the previous commit. The helper
skips only when the push run of the same workflow on the `before` commit
succeeded. It reads that run through the Actions API with the job token. A
missing, cancelled, skipped or failed run, or an API error, runs full checks.

Mixed changes, other Markdown (including embedded documentation), generated
contracts, unknown paths, additions, deletions, renames, empty ranges and failed
detection run full checks. The release subject `chore: release v` always runs
full checks, and manual coverage runs do too. The CI aggregate includes change
detection, so a detector job failure cannot become successful skipped evidence.
Coverage falls back to computation on detector failure and publishes only after
successful fresh computation. Supersession and release concurrency remain as
specified above.

## Pull-request-only CI jobs

The `Cache replay` job (`cache-replay`) in `ci.yml` runs on pull requests
only. It runs when a pull request changes one of these paths:

- `crates/extract/src/**`
- `crates/graph/src/**`
- `crates/types/src/**`
- `crates/core/src/package_credits.rs`
- `crates/core/src/plugins/**`
- `crates/config/src/config/resolution.rs`
- `scripts/compare-binaries.mjs`
- `scripts/lib/worktree.mjs`

The job builds a debug binary of the merge base and of the pull request head.
Then it runs `scripts/compare-binaries.mjs --cache-replay` on `fastify` and
`vue-core`. A `STALE` or `ERROR` line fails the job. When the replay wrote
output before the failure, the job uploads it as the `cache-replay`
artifact. The step summary gives the cache version advice only for a `STALE`
line. The duplication sources are not in the list: the replay cannot count
the duplication token cache on a small project. It restores the
Rust cache of the Check jobs and never saves a cache.

Rule 2 of "Rule for new workflows" allows this job. It compares the pull
request with its base branch. A push to `main` has no base to compare, so the
job skips every push, also the push of the release commit.

`PULL_REQUEST_ONLY_JOBS` in `scripts/workflow-policy.test.mjs` lists each
such job. The policy test requires every other `ci.yml` job with an `if:` to
run on the release push. For a job in the list, the test checks these rules:

- Its `if:` is false for every push, also the release push.
- Its `if:` is true for a pull request when its filter output is `true`.
- Its `if:` is false for a pull request with any other filter output.
- Its `if:` does not use `always()`.
- The aggregate `CI` job needs it, passes a skipped result and fails on a
  failed result.

Add a job to the list only when it compares the pull request with its base
branch. The test does not read the `if:` text to find these jobs.

## Rust cache retention

`.github/actions/setup-rust` saves a Rust cache only on `main`, and pull
request jobs restore it. The repository cache limit is 30 GB. When the caches
pass the limit, GitHub evicts the oldest entries within hours. A cache that a
daily or weekly run saves is then gone before its next run, and it evicts the
caches that pull request jobs restore. On pull requests, a cache miss made
`Windows path and subprocess handling` about 4 minutes slower. Each workflow
without a push trigger therefore passes `save-if: 'false'`. `release.yml` keeps
its caches, because a re-run of a failed release job reuses them.
`release-validation.yml`
saves only for a release or a manual run on `main`, not for its nightly run.
Its Windows test and lint jobs only restore the `windows-debug` entry, which
`Windows path and subprocess handling` in `ci.yml` saves.
`PGO Validate` and `PGO Release Profile` call `.github/actions/pgo-train`
with `save-cache: 'false'`: they restore the caches of the release but never
save one. `scripts/workflow-policy.test.mjs` checks this rule.

The `Check` jobs used the target cache of mr-boxington (mbx) 2.0 from
2026-12-04 to 2026-12-07. Each save on `main` made the entry larger: it grew
from 4.9 GB to 10.2 GB in three days. The restore time grew with the entry,
and after two days the `Check` jobs were slower than with `rust-cache`. Do not use the mbx target cache again until it limits the
size of its entry.

## Parallel heavy jobs

The slowest `CI` jobs have parts that run in parallel:

- `Check (1/4)` through `Check (4/4)` each build every test binary and run a
  quarter of the nextest suite (`--partition hash:N/4`). `Check (1/4)` also
  runs the coverage producer conformance check.
- `Minimal CLI and signed mutation` runs the `--no-default-features` build and
  signed mutation extension checks in parallel with `Check`.
- `Feature-gated checks` runs the runtime-coverage stub sidecar tests and the
  schema drift gate in parallel with `Check`.
- `Lint and contracts` runs both Clippy passes, `cargo fmt --check`, the
  contract bundle drift gate and the staged subgenerator tests.
- `NAPI package` runs the NAPI build and smoke test. On `main` the build uses
  the `napi-release` profile and takes about 7 minutes, so it runs beside the
  lint steps and not after them.
- `Windows path and subprocess handling` runs the Windows nextest selection
  and the PowerShell 5.1 fix-plan check. `Windows clippy` runs the platform
  Clippy pass in parallel, and `Windows drift harness` runs the drift harness
  on Windows. The three Windows jobs have the same trigger.
- `Miri` runs `cargo miri test` for `fallow-types`, `fallow-io`, `fallow-graph` and
  `fallow-extract` as parallel processes in one step. The Miri interpreter
  uses one core, so the job takes as long as the slowest process.
  `fallow-graph` runs as four shards with test name filters. The last shard
  skips every filter of the other three, so each test runs exactly once.
  Do not use `cargo miri nextest run`: it starts a new Miri process for each
  test, and each start costs seconds. A test that only checks safe logic at
  scale gets `#[cfg_attr(miri, ignore = "too slow under Miri: ...")]`. Miri
  looks for undefined behavior, and the normal test run still covers the
  logic. One such test once took 16 minutes under Miri.
  Before a push, run
  `cargo +<MIRI_TOOLCHAIN> miri test -p <crate> --lib --tests -- --skip proptests`
  when a change adds a file system call or a `par_iter` to code that the
  Miri crates test. `MIRI_TOOLCHAIN` is set in the `miri` job of
  `.github/workflows/ci.yml`.

`Check`, `Lint and contracts` and `NAPI package` have the same trigger. Only
`Check (1/4)` and `Lint and contracts` may use the runner that the
`heavy-runner` selector step picks, because the Blacksmith credit model
reserves those two jobs. Each split job uses one more runner slot in a run. `scripts/workflow-policy.test.mjs` asserts that each moved step runs in
exactly one of these jobs.

## Release validation jobs

`release-validation.yml` splits its slow checks into parallel jobs:

- `Windows tests (1/4)` through `Windows tests (4/4)` each build every test
  binary and run a quarter of the nextest suite.
- `arm64 correctness (macos-15, 1/2)` and `arm64 correctness (macos-15, 2/2)`
  each run half of the nextest suite on Apple Silicon.
  `arm64 correctness (ubuntu-24.04-arm, 1/1)` runs the complete suite in one
  job.
- `arm64 NAPI package (macos-15)`, `arm64 NAPI package (ubuntu-24.04-arm)` and
  `Windows NAPI package` build the NAPI addon and run its smoke test.
- `Drift harness (full run, 1/4)` through `Drift harness (full run, 4/4)` each
  run 128 cases for each invariant with their own random seed. The total is
  512 cases.

Each step outside the nextest suite runs in one partition of its runner.

`arm64 NAPI package (macos-15)` and `Windows NAPI package` build the addon with
thin LTO and 16 codegen units, because the shipped profile (fat LTO, one
codegen unit) takes much longer. On these targets, validation tests the addon
code with a fast build. The release run tests the release build: `build-napi`
in `release.yml` runs the same smoke test on the addon file that it uploads.
On macOS, that file has the shipped bytes. Windows gets its Authenticode
signature later, in `authenticode`, so the test reads the Windows addon before
that signature. The fast build is allowed only for a target that `build-napi`
tests.

`arm64 NAPI package (ubuntu-24.04-arm)` keeps the shipped profile. The release
cross-compiles that addon and cannot load it, so this job is the only test of
that target with fat LTO.

`build-napi` runs the smoke test only where the runner can load its own target:
macOS arm64, Linux x64 with glibc, Windows x64 and Windows arm64. The other
four addons are cross-compiled, and no job loads the shipped file:
macOS x64, Linux arm64 with glibc, and both musl addons.

`scripts/workflow-policy.test.mjs` checks the partition counts, the drift
total, the NAPI profile and the smoke test legs.
`scripts/release-validation-policy.test.mjs` checks the triggers, the job
conditions and the use of the result in `release.yml`.

`scripts/release-validation-plan.mjs` reads the job names from the workflow
file. Use only plain `${{ matrix.<key> }}` values in a job name, and literal
values in a matrix. For any other form, the release finds no proof and runs the
validation again.

## Rule for new workflows

A job that runs on pull requests must meet one of these conditions:

1. It is a required status check on `main`.
2. It catches a bug class that `main` cannot catch one commit later. An example
   is a comparison of the pull request with its base.
3. It runs only on the release pull request (branch `chore/release-v*` of
   this repository) and makes an artifact or a result that the release reuses. The
   release must not depend on it: when the job fails or does not run, the
   release does the work itself.

Put every other job on push to `main`, on a schedule, or behind the `ci:perf`
label. When you add a workflow that runs on push to `main`, or move a check
from pull requests to `main`, update `REQUIRED_WORKFLOWS` in
`scripts/verify-release-ci.mjs`.

## Release gate

A release must not sign or publish unless every check passed on the release
commit. The `release-ci` job in `release.yml` runs
`scripts/verify-release-ci.mjs --sha "$GITHUB_SHA"` in parallel with the build
jobs. Every signing and publication job needs `release-ci`. The script reads
the workflow runs for the release SHA and:

- requires a successful run of each workflow in `REQUIRED_WORKFLOWS`;
- requires every other push run on that SHA to end as success, skipped, or
  neutral;
- ignores pull request runs and the release workflows;
- uses the newest run per workflow, and the latest attempt of that run;
- waits while a run is queued or in progress, and polls every 60 s for up to
  150 min (`--timeout-minutes`).

Path filters can skip a required workflow on a release commit. Run the gate
locally with `--dispatch-missing --no-wait` before the release dispatch. After
the grace period, the script starts each missing workflow once with
`gh workflow run <file> --ref main` and exits. Without `--no-wait`, it waits
for the results. It starts runs only while `main` on GitHub is the release
commit. Outside GitHub Actions, the token defaults to `gh auth token` and
`--repo` defaults to the `origin` remote.

The release procedure tells you how to fix a missing or failed run.

## CI metrics

`node scripts/ci-metrics.mjs` reads recent completed runs with `gh api`. It
prints the queue time, run time, and wall time as p50 and p90 per workflow and
per job, and the number of jobs per pull request run. Use `--limit`,
`--workflow`, `--event`, and `--json` to select and export the data. Measure
before and after a CI change.

## Optional bounded Blacksmith Miri trial

Miri uses `ubuntu-26.04` by default. A maintainer can opt in to a small trial
with the repository variable `BLACKSMITH_MIRI_ALLOCATION` on `fallow-rs/fallow`:

```json
{"month":"2026-09","firstRunNumber":100,"slots":2}
```

These are example values, not an active allocation. Before setting the variable,
check Blacksmith's current allowance, consumption, and running jobs across the
whole organization. Choose the current UTC month and a future CI workflow run
number. Do not set an organization-wide variable with this name: CI run numbers
are unique within this workflow, not across repositories or workflows.

Each slot reserves 150 equivalent 2-vCPU minutes: the existing Miri timeout of
60 minutes on a 4-vCPU runner consumes up to 120, with 30 reserved for overhead.
The three-key allocation permits at most 16 slots, reserving at most 2,400
equivalent minutes. An extended allocation accepts exactly these five keys:

```json
{"month":"2026-09","firstRunNumber":100,"slots":2,"budgetCredits":8000,"priorReservedCredits":0}
```

This example does not activate a larger allowance. `budgetCredits` is a positive
safe integer up to 8,000. `priorReservedCredits` is a nonnegative safe integer
no greater than that budget. The new slots must fit the remaining envelope:
`slots <= floor((budgetCredits - priorReservedCredits) / 150)`. The original
three-key schema keeps its 2,400-credit cap. Partial schemas, extra keys, numeric
strings, unsafe integers and malformed values fail closed to GitHub.

Before authorizing more than 2,400 credits, manually confirm the organization's
larger allowance for that UTC month. Leave at least 20% of the confirmed
allowance as organization headroom and reduce the envelope for other usage and
outstanding reservations. An offered allowance is not an active allowance.
Use fewer slots when other usage reduces available capacity.

The allocation covers a fixed range of CI run numbers, so concurrent runs
cannot claim the same slot. Slots spent on skipped, cancelled, ineligible, or
failed CI runs are not recycled. Only the first attempt of a push to `main` or
an internal pull request may use Blacksmith. Forks, Dependabot, and every rerun
use GitHub. The runner expression checks the attempt again because rerunning
failed jobs can reuse a successful selector's old output.

Allocations expire at the end of their UTC month and never renew automatically.
Keep a ledger before replacing a variable. Reserve all earlier windows in full,
including unused slots, and include their sum in `priorReservedCredits`. Include
comparison work if it shares this envelope. Replacement windows must start
strictly after every earlier window ends. Never overlap windows, move them
backwards or recycle reservations. The stateless parser checks arithmetic in
one record; it cannot validate truthful history. Reconfirm allowance and usage
at each month change, including carried-over work. Removing the variable
disables new selections; it does not stop already selected or running jobs.

The selectors are steps of the `Detect changes` job, so `Check`, `Lint and
contracts` and `Miri` wait for no extra runner. A separate selector job added
its own queue wait, about 2 minutes at the median and up to 8 minutes at p90
on pull requests. The steps check out `scripts/` from `main` into
`.ci-selectors` and run the helper from there, with read-only access. An old helper rejects extended allocations and uses GitHub until
the new helper is merged. A failed selector step discards even partial output,
so Miri uses GitHub. Direct local tests do not establish live extended selection.
An unavailable Blacksmith runner after selection does not migrate an existing
job: cancel or rerun that job on GitHub. Miri's checks, toolchain, cache, and timeout
remain the same; a selector failure does not suppress them. Miri restores caches
on pull requests and saves them only on `main`. Type-aware benchmarks cancel
superseded runs of the same pull request. Push and manual runs use distinct
concurrency groups and are never cancelled by that policy.

This is a bounded trial allocation, not a live billing integration or an
organization-wide spending limit. Provider billing rules, cleanup overhead, and
other workflows can affect total usage. Verify those separately before enabling
the trial. No Blacksmith API token, paid storage, or other add-on is required.

## Optional bounded Blacksmith heavy jobs

`Check` uses GitHub by default. Set the repository variable
`BLACKSMITH_HEAVY_ALLOCATION` only after confirming the current monthly
allowance, usage and organization headroom:

```json
{"month":"2026-09","budgetCredits":2280,"priorReservedCredits":2100,"allocations":[{"workflow":"ci.yml","job":"check","firstRunNumber":12345,"slots":1}]}
```

This example activates nothing. Each 4-vCPU Ubuntu 24.04 Check slot reserves
180 credits, because one slot gives the runner to two parallel 30-minute jobs:
`Check` and `Lint and contracts`. Each job costs its timeout at 2 credits per
minute plus 30 credits for its own runner start, checkout and cache overhead.
A Check slot is 2 x (30 x 2 + 30) = 180.

When a change raises a slot cost, update `BLACKSMITH_HEAVY_ALLOCATION` in the
same step. Otherwise the selector rejects the complete record, and both jobs
fall back to GitHub-hosted runners.

The only supported pair is `ci.yml/check`. A record with another pair, for
example `release.yml/drift-full`, is invalid. Release validation uses only
GitHub-hosted runners. The window must fit the budget. Duplicate pairs,
malformed fields, unsafe numbers, expired months and budgets above 8,000 fail
closed. Confirm larger allowances before use.

The heavy prior must cover the live same-month Miri variable's full cumulative
reservation. Invalid Miri accounting rejects heavy admission. Keep a manual
ledger of all earlier heavy and Miri windows when replacing either variable.
Reserve skipped and cancelled slots in full. Start replacement windows after
previous endpoints; never recycle slots or renew automatically. Earlier-month
Miri windows expire, but already-running work still needs manual accounting.
Avoid month-end admission when queue delay could cross billing months.

Selectors use trusted `main` code with read-only permissions. CI publishes
each selection as an output of `Detect changes`. Missing variables
skip startup. Failed selection, unknown callers, forks, Dependabot and reruns
use GitHub while substantive validation still runs. Only CI main pushes and
internal PRs are eligible.
Verify actual runner placement and results before claiming an enabled trial or
a speed improvement. Reservations estimate cost; they do not enforce billing.
