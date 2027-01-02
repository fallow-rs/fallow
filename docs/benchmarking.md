# Benchmarking

Fallow uses Criterion-compatible Rust benchmarks with CodSpeed simulation in
`.github/workflows/bench.yml`. The workflow is intentionally split into small
shards so PR feedback stays useful and noisy suites do not hide real
regressions.

## CLI binary size

The ledger is a ratchet for the Linux x86_64 musl CLI. Each accepted cut
lowers its budget. Intended growth requires an explicit budget change.
Release Validation checks both feature sets before publication.
A release is held if either stripped file exceeds its budget by more than
4,096 bytes. The same minimal build measured 44,573,512 bytes on devbox
and 44,569,416 bytes on the hosted runner with identical machine code size
and group totals. Allow one page for that difference. Group growth appears
in the log and job summary and does not hold a release.

The default branch schedules a check of `main` at 05:00 UTC each
day. A scheduled run uses `--check` with the same limits as a release. It
shows all group changes in the job summary. It then fails if a stripped
file exceeds its budget by more than 4,096 bytes. The error names the
budget file and the command that refreshes the budget. Repair the budget
or the size on that day, because the same growth holds the next release.
Group growth does not fail a scheduled run. An invalid measurement fails
every run. The scheduled run includes all validation jobs. The schedule
takes effect when the workflow reaches the default branch.

The release pull request runs the same check at the release version. See
"CLI size at the release version" in the
[release procedure](development/release-procedure.md).

To measure a branch, run
`gh workflow run release-validation.yml --ref <branch> -f ledger=true`.
Download the `binary-size` artifact. For intended growth, set the affected
`budget.minimal.stripped` or `budget.default.stripped` in
`benchmarks/ledger/binary-size.json` to the measured size in the same PR.
Give one line of reason in the PR body. Review all changes to the budgets.
After a cut, lower the affected file and group budgets. Use
`-f check_size=true` instead of `-f ledger=true` to check a branch against
its committed budgets with the same limits as a release.

Use Node 26, GNU binutils, musl-tools and the pinned Rust toolchain at the
repository root.

```bash
rustup target add x86_64-unknown-linux-musl
rustup component add llvm-tools
cargo install cargo-bloat --version 0.12.1 --locked
node scripts/binary-size-ledger.mjs --check
```

Use `--write` to refresh measurements and keep existing budgets. Use
`--write --update-budgets` to set all budgets for the platform to the new
measurements. The ledger dispatch uses this second form. Check the image,
compiler and binutils versions before accepting a new baseline.

Separate runners measure the `release-debug` CLI with and without default
features. Each build uses two Cargo jobs and a 12 GiB memory limit. The
runner agent stays outside that limit. The build runs at lower CPU and
I/O priority. Keep swap available. The runner samples memory, swap, disk
use and pressure on memory and I/O every 30 seconds.

The build keeps full debug information while rustc generates code. rustc
generates different code without it. In the
[hosted comparison](https://github.com/fallow-rs/fallow/actions/runs/49634636317),
`debug = 0` changed the stripped files by 24,664 bytes for minimal and
16,472 bytes for default.

The fat LTO step does not need the debug information, but loads it into
memory. `scripts/size-rustc-wrapper.sh` removes it with `opt --strip-debug`
from each library that Cargo compiles only to LTO bitcode. `oxc_sourcemap` is
also a `cdylib`, so Cargo adds object code to it and to its dependencies. The
wrapper does not change these libraries. On one commit, the stripped size of
both builds is equal with and without this step. At most six group totals
change, each by 16 bytes or less. `cargo-bloat` reads only the symbol table.

The measurement fails when Cargo compiles libraries and the wrapper strips
none of them. The size build uses the folder `binary-size` below the target
folder. Cargo does not rebuild a library when the wrapper changes, so a shared
folder would mix stripped libraries into a `release-debug` profiling build.

| Build | LTO input | Runs | Peak swap | Build time |
|---|---|---:|---:|---:|
| Default | With debug information | 1 | 22.6 GiB | 65 min |
| Default | Without debug information | 4 | 10.6 to 12.5 GiB | 24 to 33 min |
| Minimal | With debug information | 1 | 19.5 GiB | 45 min |
| Minimal | Without debug information | 4 | 10.4 to 12.2 GiB | 18 to 29 min |

The rows with debug information come from
[this validation run](https://github.com/fallow-rs/fallow/actions/runs/53195116190).
The other rows come from runs
[53214838633](https://github.com/fallow-rs/fallow/actions/runs/53214838633),
[53221497442](https://github.com/fallow-rs/fallow/actions/runs/53221497442) and
[53226307418](https://github.com/fallow-rs/fallow/actions/runs/53226307418).
They had no Rust cache.

The job adds a 36 GiB swap file. `fallow-core` and `fallow-engine` compile at
the same time and use most of the remaining swap.
[With one Cargo job](https://github.com/fallow-rs/fallow/actions/runs/53210289348/job/164777327894),
the default build uses no swap, but takes 35 minutes.

When the kernel kills a build process, the job fails at once. The error
annotation names the memory limit, the peak memory and the peak swap. A
third job checks both measurements against the same commit. A missing or
invalid measurement holds the release with `CLI size measurement did not
complete`. A file above the limit holds it with `CLI size above budget`.

The npm multicall package also includes LSP
and MCP. To compare release builds, dispatch `binary-size-pgo.yml` with
the `profile` artifact ID of a trusted Linux x86_64 musl release. The
`binary-size-pgo` artifact contains both sizes. PGO offsets can change.
In the recorded calibration, the stripped minimal gate build was
2,015,144 bytes smaller than the minimal release with PGO.

Each build records the 300 largest symbols by default. For a detailed
comparison, add `--symbols 100000` after `--measure "$BUILD"` in the hosted
job on both test branches. Compare symbols by name and add the sizes of
entries with the same name. The symbol limit does not affect group totals.

Crate sizes estimate machine code after LTO. Groups can overlap.
`clapRuntime` excludes the symbols in `clapDerive`.
Skill and rule totals include compressed files and matching
rule strings. On Apple silicon, put Homebrew LLVM on PATH and run the Node
commands with the native Rust target. Mach-O symbol sizes are estimates
from adjacent addresses. The two constant sections use separate segment
names. Use `--write` to set the first macOS budgets.

## When CodSpeed runs

Every CodSpeed job lives in `.github/workflows/bench.yml`. CodSpeed takes the
results for one commit from one workflow run. When a second workflow uploads
for the same commit, CodSpeed marks the run with "Benchmarks ran in several CI
workflows". One run may carry simulation and walltime results, and two runs of
the same workflow on one commit are fine.

- Each night at 06:00 UTC, a full run measures the `main` HEAD: every
  simulation shard, the CLI instruction counts and the walltime jobs.
- A push to `main` measures only the release commit (`chore: release v`),
  because `scripts/verify-release-ci.mjs` reads that result before a release.
  That run has the Rust shards and the walltime jobs. The other pushes skip
  every job.
- A pull request with the `ci:perf` label runs the affected simulation shards
  and the CLI instruction counts. CodSpeed compares it with the latest `main`
  commit that has a run, usually the last nightly run. The comparison then
  also holds the changes merged after that run. For a precise result, start a
  run on `main` first with `gh workflow run bench.yml`.
  The last line of the CodSpeed comment names the measured commit and the
  `main` commit that it compares with. A footnote there says when the base is
  not the newest `main` commit. Read that line before you act on a regression.
- When a pull request from a branch of this repository gets the
  `ci:walltime` label, one run measures its head commit with the walltime
  jobs only. The run does not need `ci:perf`,
  and it skips the simulation jobs. A later push does not start the walltime
  jobs again. To measure a new commit, remove the label and add it again.
- `gh workflow run bench.yml --ref <branch>` measures a branch with the
  simulation jobs. Add `-f walltime=true` for the walltime jobs too. A plain
  dispatch never waits on a macro runner, so the dispatch of
  `scripts/verify-release-ci.mjs --dispatch-missing` cannot hold a release.

Only the release push saves the Rust caches of these jobs. The
`fallow-benchmarks` shards save none. The repository
cache is over its limit, and a nightly cache is gone before the next night.

Simulation jobs run with `RAYON_NUM_THREADS=1`. Rayon splits work adaptively
when a thread steals a job, so with more than one thread the simulated
instruction count changes between runs of the same code. A benchmark takes its
thread count from `bench_threads()` in `crates/benchmarks/benches/support/threads.rs`,
which follows that variable and keeps four threads for a local run.
`scripts/check-benchmark-harness.py` rejects a simulation job without the
variable and a literal thread count in a benchmark file. It also rejects a
literal thread argument to `resolve()` and a call to
`AnalysisSession::load_default`, because the file walk of that call uses every
CPU. Benchmarks outside `crates/benchmarks` include the same helper with a
`#[path]` module.

Simulation leaves syscall time out of the value. A benchmark that CodSpeed
marks "dominated by syscalls" does not show file-system cost, so do not use it
to judge an I/O change. The walltime jobs (below) measure that cost.

Most fallow benchmarks get this warning even when they do no I/O. The analysis
runs on a rayon pool, and the bench thread waits on a futex until a pool worker
finishes. CodSpeed counts that wait as syscall time. For example,
`workspace_file_bucketing` is pure in-memory work, but CodSpeed reports 10
syscalls that take more time than the work itself. The simulated value still
counts the instructions of the worker, so the warning alone is no reason to
distrust a result.

Every simulation job sets `cycle-estimation: 'false'`, so each instruction has
the same cost and the value follows the instruction count. The cycle estimate
of CodSpeed adds a cost for cache misses from a cache model of the physical
CPU. The hosted runners change between Intel and AMD CPUs from run to run, so
that estimate moves on the same code. The instruction count does not use the
cache model, but it still depends on the CPU features. Code in the standard
library and in dependencies selects a SIMD path at run time, so a change
between Intel and AMD, or between a CPU with AVX-512 and one without it, moves
the count by up to about 30% on the same code. CodSpeed lists these benchmarks
under "Environment Differences". Treat such a change as a hardware change
until a run on the same CPU shows it again.

Thus a change of cache locality or memory layout, for example a new
struct layout or a `Vec` that becomes a hash map, does not show in these
shards. The simulation value also does not count system calls, so a new
`canonicalize`, `stat` or file read on a hot path does not show in these
shards. The walltime jobs show both costs for the CLI. For a Rust component,
use the local walltime retain gates below.

`scripts/check-benchmark-harness.py` rejects a simulation job without the
setting. The Rust shards set it in #5197. Each value dropped once at that change,
because the value no longer holds the cache-miss cost. Do not compare a run
from before that change with a run after it.

`cargo codspeed build` and `cargo bench` use `[profile.bench]` in the root
`Cargo.toml`. It inherits `release` but uses thin LTO, because fat LTO of the
`fallow-benchmarks` crate graph runs the CodSpeed runner out of memory. Do not
compare instruction counts across a change to this profile: the codegen
changes, so CodSpeed records a one-time baseline shift.

The `cargo-codspeed` tool adds full debug information (`-Cdebuginfo=2`).
Two concurrent compilers can use more than the 16 GB of memory on the runner
and push gigabytes into swap. Both the fast and full simulation jobs compile
the large crates with `CARGO_BUILD_JOBS=1` to keep peak memory inside RAM. The
shards still run in parallel.
Each shard adds 8 GiB of swap on the temporary disk (`scripts/ci-add-swap.sh`)
before the build.

The `fallow-benchmarks` shards share one dependency graph. The
`benchmark-dependencies` job compiles that graph once: it builds the empty
`dependencies` bench and uploads `target/` as an artifact. Each shard unpacks
the artifact and compiles only its own bench with thin LTO. That step uses
`CARGO_BUILD_JOBS=2`, because one crate with two LTO threads stays inside the
memory limit. Both jobs set the same fixed time on the sources, because Cargo
compares file times to find changed crates. When Cargo compiles a dependency
again in a shard, the shard shows a warning and builds with one job, so it is
slow. The artifact expires after one day. After that, a rerun of only the
failed shards cannot find it, so rerun the full workflow.

The `fallow-core` and `fallow-engine` shards run in the `benchmark-crates` job.
They compile their own dependencies and do not wait for the shared job. A Rust
cache cannot replace the shared job: `Swatinem/rust-cache` does not keep the
workspace crates, and they take most of the build time.

The job count does not change the instruction counts, because each
crate compiles to the same code. The build runs through
`scripts/ci-with-resource-log.sh`, which prints the available memory, the used
swap and the available disk every 30 seconds. When a runner stops in "Build
benchmark shard" with exit code 143 and no compiler error, read the last
`resources:` lines of the job log to find the resource that ran out.

The Rust benchmark crates use CodSpeed's official Criterion compatibility
layer. Keep its major version aligned with `cargo-codspeed` so both simulation
and walltime result collection remain available.

Fast PR shards are selected by `.github/scripts/generate-benchmark-matrix.mjs`.
Like Oxc's benchmark workflow, this keeps the tracked surface broad while only
running the shards affected by a given change. Manual and merge-queue runs use
the full fast matrix, and global benchmark or Cargo changes fall back to all
fast shards. The shared fixtures under `crates/benchmarks/benches/support/`
count as a global benchmark change.

## Walltime jobs

The `walltime-cli` and `type-aware` jobs of `.github/workflows/bench.yml` run
walltime benchmarks on a CodSpeed Macro Runner, a dedicated bare-metal ARM64
(Graviton) machine.
The hardware is the same for each run, so the values are comparable between
runs. CodSpeed marks walltime from a shared GitHub-hosted runner as unreliable,
so no other job uses walltime.

- The release CLI on the pinned corpus of `benchmarks/cli-instructions.sh`,
  cold and warm. This is the real cost of file reads and other syscalls that
  the simulation leaves out. Each benchmark writes its JSON report to a file in
  `target/cli-instructions/reports`, not to the stdout of the CodSpeed runner.
  See [Report files](#report-files).
- The optional TypeScript semantic companion. Simulation cannot measure the
  interpreted Node.js process or its child process, so
  `tools/type-aware-sidecar/bench/session.mjs` uses the supported Tinybench
  integration to track cold Program construction and warm persistent-session
  reuse as distinct benchmarks.

The CodSpeed Hobby plan of the fallow-rs organization gives about 1,560 macro
runner minutes per month. One run of the two jobs uses about 4 of these
minutes. These jobs run in the nightly run, on the release commit, in a
dispatch with `-f walltime=true`, and on the label event of `ci:walltime`.
Each label event starts one run, and a later push starts none, so pushes to
a labeled pull request use no more minutes. The label has no effect on a pull
request from a fork: the fork gets no OIDC token for the upload, and its code
does not run on the macro runner. The pull request paths include
`tools/type-aware-sidecar/**`, so a change of the companion alone can get a
run. The release build runs on a free
`ubuntu-22.04-arm` GitHub runner, the same Ubuntu release as the macro runner
image, and the macro runner job only measures. On the release commit, the
walltime jobs usually end before the slowest simulation shard, so the release gate
does not wait longer.

### Report files

The CodSpeed runner copies the stdout of a benchmark to the job log. It reads
1 KB at a time and scans the unfinished line again after each read. A JSON
report is one line, so the read time grows with the square of the report size.
Fallow waits when the pipe is full, and the walltime then includes that wait.
A report of 1.8 MB added about two seconds to a run of 0.3 seconds.

The walltime commands therefore start through `sh -c` with `exec` and send
stdout to a file. `exec` replaces the shell, so the measured process is fallow.
The exec harness stops the job when a run does not exit 0. After the
measurement, the job checks the report of the last round of each benchmark and
prints its size and `elapsed_ms`:

```bash
benchmarks/cli-instructions.sh check-reports --walltime --fallow-bin target/release/fallow
```

Compare `elapsed_ms` with the walltime to find large delays only, such as a
wait for a slow reader. The two values differ in a normal run:

- `elapsed_ms` of the bare command stops before fallow serializes and writes
  the report. These costs grow with the report size.
- The walltime also holds the start of `sh`, the open of the report file, and
  the start and exit of fallow.
- The report comes from the last round, and CodSpeed takes its value from all
  rounds.

The `cli ... (cold)` and `cli ... (warm)` walltime values dropped once when
the reports moved to files, because the values no longer hold the wait for the
reader. Do not compare a run from before that change with a run after it.

## Local walltime retain gates

Rust walltime retain gates are a local, manual procedure. Trustworthy
wall-clock numbers for release-LTO builds need dedicated hardware, and a shared
CI runner does not qualify: its variance swamps the five to ten percent deltas
a retain gate decides on, so a green-but-noisy lane would be worse than none.

Run one on a quiet machine, and check the load average first, because a loaded
machine can inflate a single benchmark several times over:

```bash
uptime
cargo codspeed build -p fallow-benchmarks --bench component_cache --features codspeed
codspeed run -m walltime -- cargo codspeed run -p fallow-benchmarks --bench component_cache
```

Measure the base and head commits the same way, and do not compare values
across different benchmarks. The upload succeeds before the follow-up poll
finishes, so a `Waiting for results...` timeout is server-side processing
rather than a failed run: read the numbers from the CodSpeed dashboard instead
of waiting on the poll. Simulation mode cannot run locally on macOS, since its
valgrind executor is unsupported there.

## Work counters and the process clock

A benchmark measures a code path in process. Two `--performance` fields
measure a whole CLI run, and they need no benchmark harness:

- `counters` holds exact work counts for a dead-code run: source files and
  bytes read, parse cache bytes read, bytes through the CSS comment mask,
  specifier resolutions and distinct specifiers, resolver calls and
  canonicalize calls. These counts do not change with the thread count or
  the machine, so compare two runs with exact equality. A ratio of
  `resolve_specifier_calls` to `unique_specifiers` above 1.0 shows bindings
  that share a specifier. The resolver runs at most once for each distinct
  specifier in a file. A specifier that returns before the resolver, such as
  an external URL, an `npm:` or `jsr:` specifier or a static directory
  mapping, makes no resolver call. Thus `oxc_resolve_calls` minus
  `unique_specifiers` is a net value: the fallback calls are at least this
  difference. The parse masks the comments of
  each stylesheet once, so `css_masked_bytes` is equal to the size of the
  parsed stylesheets. A higher value shows a repeated mask.
- The health timings hold `git_log_bytes`. This count also changes with the
  churn window and the date, because commits move out of a relative window.
  Compare it only for runs on the same day with the same window.
- `process` holds the spans outside the pipeline: startup, thread pool,
  config, git, analysis, the work after the analysis, and output. Only a
  standalone `dead-code` run reports it, because only that command clocks
  its report output. `spans` gives the parent of each stage, so you can see
  which stages run before the `total_ms` clock starts. The config load
  discovers the workspaces, so `workspaces` is a child of `config`. The
  other stages are children of `analysis`.

Use the counters as the metric when a change removes repeated work. Use the
process spans to find the largest cost outside the pipeline. Measure the wall
time of a release build outside the process as the median of many runs, and
compare it with the sum of the process spans. The process clock starts in
`main` and stops when the report prints. The loader time before `main` and
the teardown after the report are outside it. On a small project, such as
`editors/vscode`, the spans cover about 88% of the external wall time for
this reason.

`performance_counters_are_exact_on_pinned_fixtures` in
`crates/cli/tests/integration/check_tests.rs` pins the counts for three fixtures. Update a
pinned number only when the work changed on purpose, and give the reason in the
commit. Drift invariant I9 checks that the counters do not depend on the
thread count.

## Peak memory

Three values describe the memory of a run. Measure all three before you
change the memory use:

- The peak RSS (`maximum resident set size` of `/usr/bin/time -l` on macOS).
  It also counts the pages that the allocator freed but the kernel did not
  take back yet.
- The peak physical footprint (`peak memory footprint` of `/usr/bin/time -l`
  on macOS). It counts only the dirty pages, so it shows a change of the
  pages that the allocator keeps.
- The peak live heap: the largest sum of the allocated and not yet freed
  bytes. Get it with a counter in a wrapper of the global allocator. Use
  `dhat` (the `dhat` crate as the global allocator) to get the live bytes
  of each allocation site at that peak. `dhat` serializes the allocations,
  so use the counter for the value and `dhat` for the breakdown.

### Measurements on `tldraw`

The values below come from a bare run of a release build with thin LTO and
mimalloc v3, with `--format json --no-cache`. Each row is the median of 9 to
11 interleaved runs, with the range in parentheses.

| `--threads` | Peak RSS | Peak footprint | Peak live heap |
| --- | --- | --- | --- |
| 1 | 323 MB (317 to 333) | 273 MB (269 to 291) | 192 to 201 MB |
| 8 | 374 MB (363 to 389) | 338 MB (326 to 353) | 206 to 209 MB |
| 16 | not measured | not measured | 211 to 215 MB |

A run of `fallow --version` has a footprint of 8 MB.

The live heap peaks at the end of the parse, when the resolve and the clone
detection start. At that time `dhat` attributes the 216 MB of live heap as
follows:

| Data | Live bytes | Blocks |
| --- | --- | --- |
| Module data of the parse (`fallow_extract`) | 92 MB | 1.6 million |
| Duplication tokens of the shared parse | 72 MB | 17 thousand |
| Import resolution (`fallow_graph`) | 17 MB | 200 thousand |
| Clone detection | 15 MB | 3 thousand |
| Compiled regular expressions and globs | 13 MB | 24 thousand |
| Other | 8 MB | 62 thousand |

The live heap grows by less than 15 MB from 1 to 16 threads. The footprint
grows by 65 MB from 1 to 8 threads. Thus the thread count changes the pages
that mimalloc keeps, not the live data. At 8 threads mimalloc keeps about
130 MB of dirty pages above the live heap. A run allocates 2.26 GB in total,
so the pages that mimalloc keeps come from short-lived allocations.

### Changes that were measured

| Change | Live heap | Footprint | Wall time |
| --- | --- | --- | --- |
| `shrink_to_fit` on the token buffers of each file | -16 MB | no change | no change |
| Worker stack of 256 MiB, so a large file parses on its worker and not on a new thread (300 threads to 29) | not measured | no change | no change |
| `MIMALLOC_PURGE_DELAY=0` or `1` | no change | -38 to -43 MB at 8 threads, -10 MB at 1 thread | +14 to +18 ms (+4%), CPU time +2.5% |

The RSS did not change in any row. A smaller live heap does not lower the
footprint, because mimalloc keeps the freed pages. Only a change of the page
purge lowers the footprint, and it costs wall time. Fallow keeps the default
purge delay. A user who needs a smaller footprint can set
`MIMALLOC_PURGE_DELAY=0` in the environment.

A target for the footprint must come from fewer short-lived allocations or
from a cheaper purge, not from a smaller live heap. Measure the footprint at
the default thread count, and compare the median of at least 9 interleaved
runs.

## Whole-binary instruction counts

The Criterion shards measure code paths in process. They do not see process
startup, config loading, the report output or the interaction between stages.
The `cli-instructions` job of `.github/workflows/bench.yml` runs the release binary under
CodSpeed CPU simulation with the exec harness, so each run of the whole CLI
gets an instruction-based value:

- Projects: preact, zod and vue-core, each at a pinned commit.
- Commands: `dead-code`. The lane does not run `audit`, because `audit`
  reads the changeset with git and the harness does not count child
  processes.
- Cache states: cold (`--no-cache`) and warm (a cache that the prepare step
  fills). The prepare step runs each command once, so the warm benchmark is
  the second run on that cache.

`benchmarks/cli-instructions.sh` owns the corpus and the benchmark list. It
passes `--threads 1`, because the CLI does not read `RAYON_NUM_THREADS`. It
also passes a config that changes each `error` rule to `warn`, because the
exec harness rejects a non-zero exit. The config does not change the analysis
work. The action sets `cycle-estimation: false`, so each instruction has the
same cost and the value follows the instruction count.

The simulation does not count the child processes, for example `git` in
`audit`, or the time in system calls.

Under callgrind with one thread, the instruction count of each benchmark
differed by less than 0.1% between runs. A regression threshold of 2% is safe.

The job needs a release build. It runs in the nightly run on main and on a
pull request with the `ci:perf` label. Run the same steps locally on Linux:

```bash
cargo build --release -p fallow-cli
benchmarks/cli-instructions.sh prepare --fallow-bin target/release/fallow
benchmarks/cli-instructions.sh commands --fallow-bin target/release/fallow
```

Each line of `commands` gives a benchmark name and its command. Run a command
under `valgrind --tool=callgrind` to get its instruction count. Valgrind is
not available on macOS.

### Challenge suite

`--suite challenge` selects a second benchmark list for walltime runs. It
measures what a user waits for on the first run in a repository: cold
`dead-code` with the default thread count. No CI job runs this suite.

- Projects: vue-core, TanStack Query, Astro and Next.js, each at a pinned
  commit. They have from about 500 to about 20,000 source files.
- Cache state: cold only. A warm run also depends on what an earlier run
  stored, so it can reward a change to the cache content.
- The default thread count makes the result depend on the CPU count. Compare
  results from one machine only.
- The CodSpeed comment on a pull request does not show this suite. It shows
  the simulation shards and the CLI instruction counts, compared with the
  latest measured `main` commit (see [When CodSpeed runs](#when-codspeed-runs)).

```bash
cargo build --release -p fallow-cli
benchmarks/cli-instructions.sh prepare --suite challenge --fallow-bin target/release/fallow
benchmarks/cli-instructions.sh config --suite challenge --fallow-bin target/release/fallow > codspeed.yml
codspeed run -m walltime --config codspeed.yml
benchmarks/cli-instructions.sh check-reports --suite challenge \
  --fallow-bin target/release/fallow --base-bin <base fallow>
```

A faster binary must report the same findings. With `--base-bin`,
`check-reports` runs the base binary on the same projects and compares its
reports with the reports of the measured runs. It ignores `elapsed_ms` and
the telemetry run ID, and fails on any other difference. Build both binaries from the same version.

Then compare both binaries on projects that are not in the suite. A change
that depends on the benchmark projects shows there:

```bash
node scripts/compare-binaries.mjs --base <base fallow> --head target/release/fallow \
  --command dead-code --project <project> --project <other project>
```

## Shards

Fast PR shards:

- `fallow-core/analysis`: core parser, graph, cache, resolver, and duplicate
  detector paths. `star_barrel_monorepo/{8,32,128}` scales the package count of a
  monorepo with `export *` barrels and one import for each package through the
  root barrel. Compare the ratio between sizes: the work must grow linearly.
- `fallow-core/entry_point_discovery`: entry-point discovery on a monorepo
  fixture, covering root-package discovery, per-workspace discovery, and
  plugin-glob discovery (triggered by `crates/core/src/discover/` changes).
  The package-shaped probes scale package count rather than source size,
  because that half of the stage is filesystem probing per `package.json`
  entry field. The plugin-glob probes scale pattern count instead: compiling
  the pattern set and matching it against every discovered file is CPU work
  that does no filesystem probing, and measurement on real projects put it at
  roughly 78 to 88 percent of the stage.
- `fallow-engine/duplication_detect`: duplicate-detection engine paths (triggered by
  `crates/engine/`, `crates/extract/`, `crates/io/`, and `crates/types/` changes).
- `fallow-engine/similar_code`: similar-code vector validation, retrieval,
  ranking, and the vector cache (triggered by `crates/engine/src/similar_code.rs`
  and its bench file).
- `fallow-benchmarks/programmatic_stable`: deterministic programmatic API,
  session reuse, warm parse-cache, health-cache, dead-code analysis and compact
  JSON rendering, the HEAD and base audit analyses over two prepared trees
  (no git), fix dry-run planning, opt-in security and rule-pack policy
  analysis, list inventory rendering, and Viz HTML payload paths.
- `fallow-benchmarks/representative_sources`: focused source-shape extraction
  probes.
- `fallow-benchmarks/component_cache`: extraction cache store save (also after a one-file edit, above the eviction trigger and above the cap), store load,
  and cached-module to module-info conversion.
- `fallow-benchmarks/component_config`: config loading, resolution, workspace
  discovery, and workspace diagnostics.
- `fallow-benchmarks/component_engine`: typed engine session loading, parser
  reuse, project-analysis artifacts, guard policy resolution, warm symbol trace
  traversal, and suppression inventory analysis.
- `fallow-benchmarks/component_graph`: project-state construction.
- `fallow-benchmarks/component_output`: output envelope serialization and CI
  comment rendering.
- `fallow-benchmarks/lsp_save_publish`: the language server work of one save
  (analysis, diagnostic build, and publish plan) for a cold first run, a save
  after one file changed, and a no-op save. Each case asserts its publish
  count. A fourth case converts the diagnostic columns of one 5,000-line
  file to UTF-16.
- `fallow-benchmarks/realistic_monorepo`: deterministic 16-package pnpm
  monorepo corpus covering default and `--production` dead-code analysis,
  workspace and plugin discovery with `node_modules` pruning, and duplication
  detection under token-cache pressure. See `crates/benchmarks/README.md`.

Full main/manual shards:

- `fallow-core/scaling_analysis`: larger synthetic scaling probes.
- `fallow-engine/duplication_pipeline`: full duplicate-detection pipelines at large
  project sizes.

`programmatic_commands` still exists for local walltime investigation, but it
contains git/audit scenarios and must not run in the fast CodSpeed matrix.
Deterministic command paths, including circular-dependency analysis, belong in
`programmatic_stable` so CodSpeed tracks them continuously.
`large_analysis` likewise remains available as a local-only high-cost analysis
suite; its archived identities no longer run in CodSpeed CI.

## Adding Benchmarks

Use the smallest shard that matches the path being measured:

- Add stable API/session/cache coverage to `programmatic_stable`.
- Add source-shape extraction probes to `representative_sources`.
- Add architecture-layer probes to the matching `component_*` shard.
- Add engine-level duplicate-detection probes to `duplication_detect`; keep only
  broad parser, graph, and cache probes in `analysis`.
- Add entry-point discovery probes to `entry_point_discovery`.
- Add large synthetic or high-variance probes only to full shards.

Keep benchmark names globally unique across `crates/*/benches/*.rs`.
Benchmarks in `programmatic_stable` must use the `stable_` prefix because they
are part of the fast PR regression signal.

## Mutation runs on Vitest projects

`scripts/mutation-bench.mjs` measures `fallow mutation` on three public Vitest
projects at pinned commits (unjs/defu, unjs/cookie-es and unjs/ufo) and checks
the targets of issue #4341. It needs `git`, `pnpm` and `/usr/bin/time`, and
it does not run in pull-request CI.

```bash
cargo build --release -p fallow-cli --bin fallow
cp target/release/fallow /tmp/fallow-candidate
node scripts/mutation-bench.mjs --bin /tmp/fallow-candidate --base <base fallow> --runs 3 --check
```

- Each run is `fallow mutation --all --concurrency 2 --no-cache --format
  json` in a clone under `target/mutation-bench` (`--workdir` changes it).
  The first run of a fresh clone fills the caches of Vite, so compare the
  later runs.
- With `--base`, the base binary and `--bin` run as interleaved pairs, so
  that other work on the host changes both sides. Copy each binary out of
  `target/` first, because a build replaces it.
- The CPU time is user plus system time of the run and its child processes,
  from `time -p`. Under host load, CPU time is more stable than wall time,
  but a busy host still raises it. Record the load with the results.
- Each run must give the verdicts of the first run. A difference, and with
  `--check` a missed target, makes the exit code 1. `--json` prints each
  run as JSON.

## Mutation signal on fix commits

`scripts/mutation-signal.mjs` measures how the output of `fallow mutation`
relates to fix commits of public projects. The ledger is
`benchmarks/mutation-signal.json`. See the section "Signal on fix commits" in
[mutation-testing.md](mutation-testing.md) for the selection rule, the facts
and the results. The script does not run in pull-request CI.

## Validation

Run this before changing benchmark matrices or bench targets:

```bash
node --test .github/scripts/generate-benchmark-matrix.test.mjs
python3 scripts/check-benchmark-harness.py
cargo check -p fallow-benchmarks --benches
cargo check -p fallow-core --benches
```

For local signal, prefer targeted Criterion runs:

```bash
cargo bench -p fallow-benchmarks --bench programmatic_stable <filter> -- --sample-size 10
cargo bench -p fallow-core --bench analysis <filter> -- --sample-size 10
npm run bench --prefix tools/type-aware-sidecar
```

Use CodSpeed CI as the release-grade signal. Local `cargo codspeed` runs are
useful smoke checks, but the GitHub workflow is the source of truth for tracked
performance reports.

For correctness or output-contract release evidence on public projects, use the
separate public smoke conformance lane:

```bash
npm run conformance:public-smoke
```

That lane writes compact summaries under `target/public-smoke-conformance/` and
does not report timing data.
